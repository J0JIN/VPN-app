//! 집 출구 연결(`homevpn connect <집 이름> [--path direct]`). Linux 전용.
//!
//! 클라우드 출구와 달리 어댑터가 살아 있어야 터널이 흐르므로 connect가 앞에서 계속 돈다.
//! disconnect는 그 프로세스를 끝낸 뒤 클라우드 출구와 같은 순서로 정리한다.
//!
//! 차단표는 처음에 건다. 표시(FWMARK)를 단 이 프로세스의 소켓만 바깥으로 나갈 수 있고, 나갈 곳은 단계마다 좁힌다:
//! 제어 서버와 STUN → 그에 더해 Home Agent가 알려 준 후보 → 제어 서버와 ICE가 고른 상대 하나.

use crate::config::{Config, Exit, Home};
use crate::control::{ControlClient, ControlError, Offer};
use crate::ice::{Ended, IceLink};
use crate::net;
use crate::plan::{self, Event, Saved, State, FWMARK, INTERFACE};
use crate::signals::{self, INTERRUPTED, STOP};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LOOP_WAIT: Duration = Duration::from_millis(200);
/// 상대 후보 조회 간격. 실서버 제어 서버의 출발지별 연결 제한(분당 120회) 안에 머물게 한다(15초 시도에 최대 30회).
const OFFER_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// disconnect가 연결 프로세스의 종료를 기다리는 시간. 넘으면 SIGKILL한다.
const STOP_WAIT: Duration = Duration::from_secs(5);

fn pid_path(config: &Config) -> PathBuf {
    config.state_dir.join("connect.pid")
}

/// 연결 프로세스는 pid 파일에 배타 잠금을 쥔 채 돈다. 잠금은 프로세스가 끝나면 커널이 푼다.
/// 그래서 pid 번호 재사용이나 실행 파일 교체(업그레이드)와 상관없이 살아 있는지 알 수 있다.
fn try_lock(file: &File) -> bool {
    lock_command(file, libc::F_OFD_SETLK).is_ok()
}

/// 다른 프로세스가 잠금을 쥐고 있는지 본다. 묻기만 하고 쥐지 않으므로, 그 순간에 시작한 connect가 거부되지 않는다.
/// 조회가 실패하면 쥐고 있는 것으로 본다.
fn is_locked(file: &File) -> bool {
    !matches!(lock_command(file, libc::F_OFD_GETLK), Ok(libc::F_UNLCK))
}

/// 파일 전체의 배타 잠금에 대한 fcntl 명령. 커널이 채운 l_type을 돌려준다.
fn lock_command(file: &File, command: libc::c_int) -> std::io::Result<libc::c_int> {
    // SAFETY: flock은 정수뿐인 C 구조체라 0이 유효하다. OFD 명령은 l_pid가 0이어야 한다.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    // SAFETY: fd는 file이 가진 열린 파일이고, lock은 호출 동안 살아 있다.
    if unsafe { libc::fcntl(file.as_raw_fd(), command, &mut lock) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(lock.l_type.into())
}

/// 살아 있는 연결 프로세스(pid 파일의 잠금을 쥔 프로세스)의 pid.
pub fn running_pid(config: &Config) -> Option<u32> {
    let mut file = File::open(pid_path(config)).ok()?;
    if !is_locked(&file) {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

/// pid 파일을 만들고 잠근다. 돌려준 파일을 연결 프로세스가 끝날 때까지 쥐고 있어야 한다.
fn hold_pid_file(config: &Config) -> Result<File, String> {
    let path = pid_path(config);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| format!("{} 열기 실패: {error}", path.display()))?;
    if !try_lock(&file) {
        return Err("다른 연결 프로세스가 있음. 먼저 homevpn disconnect".into());
    }
    file.set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| write!(file, "{}", std::process::id()))
        .map_err(|error| format!("{} 쓰기 실패: {error}", path.display()))?;
    Ok(file)
}

/// 연결 프로세스를 끝내고 끝날 때까지 기다린다. 기다리지 않으면 그 프로세스가 정리 뒤에 상태 파일을 다시 쓸 수 있다.
pub fn stop(config: &Config) -> Result<(), String> {
    if let Some(pid) = running_pid(config) {
        let signal = |number| {
            // SAFETY: kill은 메모리를 건드리지 않는다. pid는 잠금을 쥔 연결 프로세스다.
            unsafe { libc::kill(pid as libc::pid_t, number) };
        };
        let running = || running_pid(config).is_some();
        signal(libc::SIGTERM);
        let deadline = Instant::now() + STOP_WAIT;
        while running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if running() {
            crate::log(&format!("연결 프로세스({pid})가 끝나지 않아 강제 종료"));
            signal(libc::SIGKILL);
            while running() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    match fs::remove_file(pid_path(config)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{} 삭제 실패: {error}", pid_path(config).display()))
        }
        _ => Ok(()),
    }
}

/// WireGuard에 쓰는 출구 정보. 집 모드에서 WireGuard의 상대는 루프백의 어댑터다.
fn tunnel_exit(home: &Home, adapter: SocketAddrV4) -> Exit {
    Exit {
        endpoint: adapter,
        public_key: home.public_key,
        tunnel_address: home.tunnel_address,
        tunnel_prefix: home.tunnel_prefix,
        tunnel_check_ip: home.tunnel_check_ip,
        dns: home.dns.clone(),
        egress_check: SocketAddrV4::new(home.tunnel_check_ip, home.diagnostic_port),
        expected_egress_ip: Ipv4Addr::UNSPECIFIED,
        reach_check: Some(home.reach_check),
    }
}

/// status가 부른다. 연결 프로세스가 살아 있고, 핸드셰이크가 있고, 터널 안에서 Agent가 응답해야 한다.
pub fn alive(config: &Config, home: &Home) -> bool {
    running_pid(config).is_some()
        && net::handshake_done(&tunnel_exit(
            home,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        ))
        .unwrap_or(false)
        && (0..3).any(|_| net::ping(home.tunnel_check_ip))
}

fn killswitch(home: &Home, peers: &[String]) -> Result<(), String> {
    let control = home.control_server;
    let mut destinations = vec![format!(
        "ip daddr {} tcp dport {}",
        control.ip(),
        control.port()
    )];
    destinations.extend(peers.iter().cloned());
    net::apply_killswitch_rules(&plan::killswitch_ruleset_marked(&destinations))
}

/// 상대 후보의 IPv4 주소. 연결성 검사 동안 이 주소들로만 UDP를 내보낸다.
fn candidate_addresses(offer: &Offer) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = offer
        .candidates
        .iter()
        .filter_map(|line| line.split_whitespace().nth(4)?.parse().ok())
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

fn control_error(error: ControlError) -> String {
    error.to_string()
}

struct Tunnel {
    link: IceLink,
    loopback: UdpSocket,
    wireguard: SocketAddr,
    exit: Exit,
}

/// 차단표, 후보 교환, ICE, WireGuard, 정책 라우팅, DNS까지. 검증은 어댑터가 도는 동안 한다.
fn establish(
    config: &Config,
    home: &Home,
    saved: &mut Saved,
    deadline: Instant,
) -> Result<Tunnel, String> {
    let stun = format!(
        "ip daddr {} udp dport {}",
        home.stun_server.ip(),
        home.stun_server.port()
    );
    killswitch(home, std::slice::from_ref(&stun))?;
    crate::log("차단표 적용");
    let control = ControlClient::new(
        home.control_server,
        &home.control_certificate,
        &home.control_key,
        &home.control_ca,
    )?
    .with_mark(FWMARK);
    let mut link = IceLink::gather(home.stun_server, &[INTERFACE], true, Some(FWMARK))?;
    // 연결 시도마다 새 세션을 연다. 지난 시도의 후보를 받지 않고, Agent는 새 세션을 보고 이 시도에 붙는다.
    let session = control
        .open_session(&home.peer, true)
        .map_err(control_error)?;
    if crate::config::decode_key(&session.peer_wg_pubkey) != Ok(home.public_key) {
        return Err("제어 서버가 준 Home Agent 공개키가 설정의 public_key와 다름".into());
    }
    control
        .put_offer(&session.session, &link.local_offer())
        .map_err(control_error)?;
    let offer = loop {
        if let Some(offer) = control.get_offer(&session.session).map_err(control_error)? {
            break offer;
        }
        if STOP.load(Ordering::Relaxed) {
            return Err("중단됨".into());
        }
        if Instant::now() >= deadline {
            return Err("Home Agent 응답 없음(후보 교환 시간 초과)".into());
        }
        std::thread::sleep(OFFER_POLL_INTERVAL);
    };
    let peers: Vec<String> = candidate_addresses(&offer)
        .iter()
        .map(|address| format!("ip daddr {address} meta l4proto udp"))
        .chain([stun])
        .collect();
    killswitch(home, &peers)?;
    crate::log("후보 교환");
    link.start(&offer, true, &|_| true)?;
    link.connect(deadline, &|| STOP.load(Ordering::Relaxed))?;
    // 여기부터 호스트의 경로와 DNS를 바꾼다. 그 사이 disconnect가 왔으면 바꾸지 않고 멈춘다.
    if STOP.load(Ordering::Relaxed) {
        return Err("중단됨".into());
    }
    let pair = link.pair().expect("연결되면 선택된 쌍이 있음");
    let SocketAddr::V4(remote) = pair[1].1 else {
        return Err("선택된 상대 주소가 IPv4가 아님".into());
    };
    // 이제 나갈 곳은 제어 서버와 선택된 상대 하나다. 선택된 쌍이 다른 상대로 바뀌면 막혀 경로 단절이 된다.
    killswitch(
        home,
        &[format!(
            "ip daddr {} udp dport {}",
            remote.ip(),
            remote.port()
        )],
    )?;
    crate::log(&format!(
        "ICE 연결: {} {} ↔ {} {}",
        pair[0].0, pair[0].1, pair[1].0, pair[1].1
    ));
    // 해제할 때 지울 경로 규칙(상대 주소는 main)을 알 수 있게 먼저 남긴다.
    saved.gateway = *remote.ip();
    crate::store(config, saved)?;

    // 어댑터 소켓을 WireGuard 설정보다 먼저 연다. 커널이 고른 포트라 다른 프로세스가 미리 잡을 수 없다.
    let loopback = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| format!("어댑터 바인드 실패: {error}"))?;
    let SocketAddr::V4(adapter) = loopback
        .local_addr()
        .map_err(|error| format!("어댑터 주소 확인 실패: {error}"))?
    else {
        return Err("어댑터 주소가 IPv4가 아님".into());
    };
    let exit = tunnel_exit(home, adapter);
    let private_key = crate::read_private_key(&config.private_key_file)?;
    net::setup_tunnel(&exit, &private_key)?;
    net::setup_routing(*remote.ip())?;
    let wireguard = SocketAddr::from((Ipv4Addr::LOCALHOST, net::tunnel_listen_port()?));
    crate::log("터널과 정책 라우팅 적용");
    crate::apply_dns(config, &exit)?;
    crate::log("DNS 설정");
    Ok(Tunnel {
        link,
        loopback,
        wireguard,
        exit,
    })
}

/// 피어 인증(핸드셰이크), 터널 내부 응답, Agent의 진단 포트(집 송신 IP), 터널을 거친 전달을 차례로 확인한다.
/// 진단 포트는 Agent 자신이 답하므로 집 PC의 전달 고장은 전달 확인(reach_check)이 잡는다.
/// abandoned가 서면(어댑터가 끝남, 종료 신호) 마감을 기다리지 않고 멈춘다.
fn verify(exit: &Exit, deadline: Instant, abandoned: &AtomicBool) -> Result<Ipv4Addr, String> {
    let cancelled = || abandoned.load(Ordering::Relaxed);
    let expired = || cancelled() || Instant::now() >= deadline;
    while !net::handshake_done(exit)? {
        if expired() {
            return Err("Home Agent 핸드셰이크 시간 초과(피어 인증 실패 또는 경로 문제)".into());
        }
        net::ping(exit.tunnel_check_ip);
    }
    crate::log("피어 인증(핸드셰이크) 확인");
    while !net::ping(exit.tunnel_check_ip) {
        if expired() {
            return Err(format!("터널 내부 응답 없음({})", exit.tunnel_check_ip));
        }
    }
    crate::log("터널 내부 응답 확인");
    let home_ip = loop {
        let remaining = deadline.saturating_duration_since(Instant::now()) / 2;
        let attempt = remaining.clamp(Duration::from_millis(100), Duration::from_secs(2));
        match net::egress_ip_at(exit.egress_check, attempt) {
            Ok(address) => break address,
            Err(error) if expired() => return Err(format!("진단 포트 확인 실패: {error}")),
            Err(_) => std::thread::sleep(LOOP_WAIT),
        }
    };
    crate::log(&format!("집 송신 IP(Agent 진단 포트): {home_ip}"));
    let target = exit.reach_check.expect("집 출구는 전달 확인 대상이 있음");
    crate::check_forwarding(target, deadline, &cancelled)?;
    crate::log("전달 확인");
    Ok(home_ip)
}

enum Outcome {
    Stopped,
    Failed { event: Event, error: String },
}

/// 어댑터를 돌리며 다른 스레드에서 검증한다. 검증도 어댑터를 거쳐야 하므로 같은 스레드에서 할 수 없다.
fn run_tunnel(
    config: &Config,
    tunnel: &mut Tunnel,
    saved: &mut Saved,
    name: &str,
    deadline: Instant,
) -> Outcome {
    let result: Arc<Mutex<Option<Result<Ipv4Addr, String>>>> = Arc::new(Mutex::new(None));
    let abandoned = Arc::new(AtomicBool::new(false));
    let verifier = {
        let result = result.clone();
        let abandoned = abandoned.clone();
        let exit = tunnel.exit.clone();
        std::thread::spawn(move || {
            let verdict = verify(&exit, deadline, &abandoned);
            *result.lock().expect("검증 결과 잠금") = Some(verdict);
        })
    };
    let stop_adapter = AtomicBool::new(false);
    let mut failure = None;
    let mut store_error = None;
    let mut tick = |_: &IceLink| {
        if STOP.load(Ordering::Relaxed) {
            stop_adapter.store(true, Ordering::Relaxed);
        }
        if saved.state != State::Connecting {
            return;
        }
        match result.lock().expect("검증 결과 잠금").take() {
            None => {}
            Some(Ok(_)) => {
                saved.last_checked_unix = Some(crate::now_unix());
                saved.state = plan::transition(saved.state, Event::Verified)
                    .expect("CONNECTING에서 검증 통과");
                if let Err(error) = crate::store(config, saved) {
                    store_error = Some(error);
                    stop_adapter.store(true, Ordering::Relaxed);
                }
                crate::log(&format!("{name}: CONNECTED (경로 direct)"));
            }
            Some(Err(error)) => {
                failure = Some(error);
                stop_adapter.store(true, Ordering::Relaxed);
            }
        }
    };
    let ended = tunnel
        .link
        .forward(&tunnel.loopback, tunnel.wireguard, &stop_adapter, &mut tick);
    abandoned.store(true, Ordering::Relaxed);
    let _ = verifier.join();
    if STOP.load(Ordering::Relaxed) {
        return Outcome::Stopped;
    }
    let connected = saved.state == State::Connected;
    let event = if connected {
        Event::CheckFailed
    } else {
        Event::VerificationFailed
    };
    let error = match (failure, store_error, ended) {
        (Some(error), _, _) | (_, Some(error), _) => error,
        (_, _, Ok(Ended::PathFailed)) => "경로 단절(ICE 동의 확인 실패)".into(),
        (_, _, Ok(Ended::Stopped)) => "어댑터 중단".into(),
        (_, _, Err(error)) => format!("어댑터 오류: {error}"),
    };
    Outcome::Failed { event, error }
}

pub fn connect(config: &Config, name: &str, home: &Home) -> Result<ExitCode, String> {
    let previous = crate::load_saved(config)?;
    if let Some(pid) = running_pid(config) {
        return match previous {
            Some(saved) if saved.exit == name && saved.state == State::Connected => {
                crate::log(&format!("{name}: 이미 연결됨(연결 프로세스 {pid})"));
                Ok(ExitCode::SUCCESS)
            }
            _ => Err(format!(
                "연결 프로세스({pid})가 이미 있음. 먼저 homevpn disconnect"
            )),
        };
    }
    let mut saved = match previous {
        Some(saved) if saved.exit != name => {
            return Err(format!(
                "출구 {}의 연결 상태가 남아 있음. 출구를 바꾸려면 먼저 homevpn disconnect",
                saved.exit
            ))
        }
        // 연결 프로세스가 죽은 뒤 다시 연결한다. 이전 상대의 경로 규칙과 터널을 지운다. 차단표는 새로 건다.
        Some(saved) => {
            net::remove_routing(Some(saved.gateway));
            net::remove_tunnel()?;
            saved
        }
        None => {
            crate::refuse_other_connection(config, false)?;
            Saved {
                exit: name.into(),
                gateway: Ipv4Addr::UNSPECIFIED,
                state: State::Disconnected,
                last_checked_unix: None,
                error: None,
            }
        }
    };
    saved.state = plan::transition(saved.state, Event::ConnectRequested)?;
    saved.error = None;
    crate::store(config, &saved)?;
    let _pid_lock = hold_pid_file(config)?;
    signals::install();
    let deadline = Instant::now() + Duration::from_secs(config.connect_timeout_seconds);
    let outcome = match establish(config, home, &mut saved, deadline) {
        Ok(mut tunnel) => run_tunnel(config, &mut tunnel, &mut saved, name, deadline),
        Err(_) if STOP.load(Ordering::Relaxed) => Outcome::Stopped,
        Err(error) => Outcome::Failed {
            event: Event::VerificationFailed,
            error,
        },
    };
    let (event, error) = match outcome {
        // Ctrl+C: 사용자가 이 명령을 끝냈다. 해제가 아니므로 차단 상태로 남기고 알린다.
        Outcome::Stopped if INTERRUPTED.load(Ordering::Relaxed) => (
            if saved.state == State::Connected {
                Event::CheckFailed
            } else {
                Event::VerificationFailed
            },
            "연결 프로세스 중단(Ctrl+C)".to_string(),
        ),
        // disconnect(또는 서비스 관리자)가 보낸 SIGTERM. 정리는 disconnect가 한다.
        Outcome::Stopped => return Ok(ExitCode::SUCCESS),
        Outcome::Failed { event, error } => (event, error),
    };
    saved.last_checked_unix = Some(crate::now_unix());
    crate::block(&mut saved, event, error)?;
    crate::store(config, &saved)?;
    let _ = fs::remove_file(pid_path(config));
    let error = saved.error.as_deref().unwrap_or("");
    if net::killswitch_present() {
        crate::log(&format!(
            "{name}: BLOCKED ({error}). 차단 상태를 유지한다. 해제하려면 homevpn disconnect"
        ));
        Ok(ExitCode::from(1))
    } else {
        crate::log(&format!("{name}: BLOCKED ({error}). {}", plan::UNPROTECTED));
        Ok(ExitCode::from(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_does_not_block_connect_but_a_running_connection_does() {
        let state_dir =
            std::env::temp_dir().join(format!("homevpn-pid-lock-{}", std::process::id()));
        fs::create_dir_all(&state_dir).unwrap();
        let config = Config {
            private_key_file: PathBuf::new(),
            state_dir: state_dir.clone(),
            connect_timeout_seconds: 1,
            exits: Default::default(),
            homes: Default::default(),
        };
        drop(hold_pid_file(&config).unwrap());
        let finished = AtomicBool::new(false);
        let refused = std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !finished.load(Ordering::Relaxed) {
                        running_pid(&config);
                    }
                });
            }
            let refused = (0..5000)
                .filter(|_| hold_pid_file(&config).is_err())
                .count();
            finished.store(true, Ordering::Relaxed);
            refused
        });
        assert_eq!(refused, 0, "status를 부르는 동안 connect가 거부됨");

        let held = hold_pid_file(&config).unwrap();
        assert_eq!(running_pid(&config), Some(std::process::id()));
        assert!(hold_pid_file(&config).is_err());
        // 연결 프로세스가 띄운 자식이 더 오래 살아도 잠금은 남지 않는다.
        let mut child = std::process::Command::new("sleep")
            .arg("10")
            .spawn()
            .unwrap();
        drop(held);
        // 자식은 exec한 뒤에 fd를 닫으므로 잠깐 기다릴 수 있다. 자식은 그보다 오래 산다.
        let released = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            running_pid(&config).is_none()
        });
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(released, "자식 프로세스가 잠금을 쥔 채 남음");
        fs::remove_file(pid_path(&config)).unwrap();
        fs::remove_dir(&state_dir).unwrap();
    }

    #[test]
    fn candidate_addresses_are_unique_ipv4() {
        let offer = Offer {
            ufrag: "u".into(),
            pwd: "p".into(),
            candidates: vec![
                "1 1 udp 2130706431 10.2.0.2 40000 typ host".into(),
                "2 1 udp 1694498815 203.0.113.20 50000 typ srflx raddr 10.2.0.2 rport 40000".into(),
                "3 1 udp 1694498815 203.0.113.20 50001 typ srflx raddr 10.2.0.3 rport 40001".into(),
                "4 1 udp 2130706431 2001:db8::2 40002 typ host".into(),
                "broken".into(),
            ],
        };
        assert_eq!(
            candidate_addresses(&offer),
            vec![Ipv4Addr::new(10, 2, 0, 2), Ipv4Addr::new(203, 0, 113, 20)]
        );
    }
}
