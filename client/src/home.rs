//! 집 출구 연결(`homevpn connect <집 이름> [--path auto|direct|relay]`).
//!
//! 클라우드 출구와 달리 어댑터가 살아 있어야 터널이 흐르므로 connect가 앞에서 계속 돈다.
//! disconnect는 그 프로세스를 끝낸 뒤 클라우드 출구와 같은 순서로 정리한다.
//!
//! 차단표는 처음에 건다. 이 프로세스의 소켓만(Linux는 표시 FWMARK, Windows는 실행 파일로 구별) 바깥으로 나갈 수 있고,
//! 나갈 곳은 단계마다 좁힌다: 제어 서버와 STUN → 그에 더해 중계 서버와 Home Agent가 알려 준 후보
//! → ICE가 고른 상대 하나(중계면 중계 서버).
//! 복구할 때 다시 부르는 제어 서버는 마지막 단계에도 남긴다.
//!
//! 이어졌던 경로가 끊기면 RECOVERING으로 바꾸고 같은 집으로 처음부터 다시 잇는다. 그동안 차단표, 터널 인터페이스,
//! 터널 경로, DNS는 그대로라 일반 트래픽은 터널로만 향하고, 갈 곳이 없어 사라진다.

use crate::config::{Config, Exit, Home};
use crate::control::{self, ControlClient, ControlError, Offer};
#[cfg(target_os = "linux")]
use crate::holder;
use crate::ice::{Ended, IceLink};
use crate::net;
use crate::plan::{self, Destination, Event, LinkPath, PathMode, Saved, State, INTERFACE};
use crate::signals;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 중계한 바이트를 status가 볼 수 있게 남기는 간격.
const RELAY_BYTES_INTERVAL: Duration = Duration::from_secs(10);
const LOOP_WAIT: Duration = Duration::from_millis(200);
/// 상대 후보 조회 간격. 실서버 제어 서버의 출발지별 연결 제한(분당 120회) 안에 머물게 한다(15초 시도에 최대 30회).
const OFFER_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// 복구는 5분 동안 되풀이하므로 조회를 줄여 같은 제한(분당 120회) 안에 머문다.
const RECOVERY_POLL_INTERVAL: Duration = Duration::from_secs(1);
const RECOVERY_LIMIT: Duration = Duration::from_secs(5 * 60);
/// 한 번의 복구 시도와 대기가 연결 제한 시간보다 이만큼 넘게 걸리면 절전한 것으로 본다.
const SLEPT: Duration = Duration::from_secs(60);
/// 복구 시도 사이의 대기(초). 마지막 값을 되풀이한다.
const RECOVERY_DELAYS: [u64; 4] = [1, 2, 5, 10];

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

/// status가 연결 프로세스가 살아 있는지 본 뒤에 부른다. 핸드셰이크가 있고, 터널 안에서 Agent가 응답해야 한다.
pub fn alive(home: &Home) -> bool {
    net::handshake_done(&tunnel_exit(
        home,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
    ))
    .unwrap_or(false)
        && (0..3).any(|_| net::ping(home.tunnel_check_ip))
}

fn relay_bytes_path(config: &Config) -> PathBuf {
    config.state_dir.join("relay_bytes")
}

/// 상태 파일과 따로 두고 fsync하지 않는다. 어댑터와 같은 스레드라 디스크를 기다리면 그동안 온 패킷을 잃는다.
fn store_relay_bytes(config: &Config, bytes: u64) {
    let _ = std::fs::write(relay_bytes_path(config), bytes.to_string());
}

pub fn forget_relay_bytes(config: &Config) {
    let _ = std::fs::remove_file(relay_bytes_path(config));
}

/// 이 연결에서 중계 서버와 주고받은 바이트(IP·UDP 헤더 포함). 직접이면 0, 모르면 None.
pub fn relay_bytes(config: &Config, path: Option<LinkPath>) -> Option<u64> {
    match path? {
        LinkPath::Direct => Some(0),
        LinkPath::Relay => std::fs::read_to_string(relay_bytes_path(config))
            .ok()?
            .parse()
            .ok(),
    }
}

/// 상대 후보의 IPv4 주소. 연결성 검사 동안 이 주소들로만 UDP를 내보낸다.
/// 중계 후보로는 중계 서버를 거쳐서만 보내므로 넣지 않는다.
fn candidate_addresses(offer: &Offer) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = offer
        .candidates
        .iter()
        .filter(|line| line.split_whitespace().nth(7) != Some("relay"))
        .filter_map(|line| line.split_whitespace().nth(4)?.parse().ok())
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

/// 연결 시도의 실패. fatal이면 복구 중이라도 다시 시도하지 않는다(폐기, 다른 공개키, 한도 소진).
struct Failure {
    error: String,
    fatal: bool,
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self {
            error,
            fatal: false,
        }
    }
}

impl From<&str> for Failure {
    fn from(error: &str) -> Self {
        error.to_string().into()
    }
}

fn control_error(error: ControlError) -> Failure {
    let fatal = matches!(&error, ControlError::Rejected { reason, .. }
        if ["revoked_device", "unregistered_device", "pair_not_approved"].contains(&reason.as_str()));
    Failure {
        error: error.to_string(),
        fatal,
    }
}

struct Recovery {
    /// 끊긴 경로가 중계였는지
    was_relayed: bool,
    /// 중계를 쓰다 한도가 소진됐다. 직접 연결을 한 번만 더 시도한다.
    last_chance: bool,
}

struct Tunnel {
    link: IceLink,
    loopback: UdpSocket,
    wireguard: SocketAddr,
    exit: Exit,
}

/// 자격 증명을 받아 중계 서버에 할당한다. 안쪽 값은 중계 서버의 주소나 중계를 쓰지 못하는 까닭이고,
/// 바깥 오류는 차단표를 바꾸지 못한 것이다(auto라도 이 시도를 끝낸다).
fn add_relay(
    home: &Home,
    control: &ControlClient,
    session: &str,
    link: &mut IceLink,
) -> Result<Result<SocketAddrV4, String>, String> {
    let credentials = match control.relay_credentials(session) {
        Ok(credentials) => credentials,
        Err(error) => return Ok(Err(control::relay_refusal(&error))),
    };
    if let Some(percent) = credentials.used_percent {
        crate::log(&format!("이번 달 중계 한도의 {percent}%를 씀"));
    }
    net::apply_home_killswitch(&[
        Destination::Tcp(home.control_server),
        Destination::Udp(home.stun_server),
        Destination::Udp(credentials.server),
    ])?;
    Ok(link
        .add_relay(&credentials, &signals::stopping)
        .map(|()| credentials.server))
}

/// 차단표, 후보 교환, ICE, WireGuard, 정책 라우팅, DNS까지. 검증은 어댑터가 도는 동안 한다.
fn establish(
    config: &Config,
    home: &Home,
    mode: PathMode,
    saved: &mut Saved,
    deadline: Instant,
    mut recovery: Option<&mut Recovery>,
) -> Result<Tunnel, Failure> {
    let control_server = Destination::Tcp(home.control_server);
    net::apply_home_killswitch(&[control_server.clone(), Destination::Udp(home.stun_server)])?;
    crate::log("차단표 적용");
    // 처음 연결할 때는 아직 터널 경로가 없다. 복구할 때는 바깥 주소가 바뀌었을 수 있다.
    #[cfg(target_os = "linux")]
    if recovery.is_some() {
        net::allow_replies(&net::host_addresses(&[INTERFACE])?)?;
    }
    let control = ControlClient::new(
        home.control_server,
        &home.control_certificate,
        &home.control_key,
        &home.control_ca,
    )?
    .outside_tunnel();
    let mut link = IceLink::gather(
        home.stun_server,
        &[INTERFACE],
        true,
        true,
        mode,
        &signals::stopping,
    )?;
    // 연결 시도마다 새 세션을 연다. 지난 시도의 후보를 받지 않고, Agent는 새 세션을 보고 이 시도에 붙는다.
    let session = control
        .open_session(&home.peer, true)
        .map_err(control_error)?;
    if crate::config::decode_key(&session.peer_wg_pubkey) != Ok(home.public_key) {
        return Err(Failure {
            error: "제어 서버가 준 Home Agent 공개키가 설정의 public_key와 다름".into(),
            fatal: true,
        });
    }
    let relay = match mode {
        PathMode::Direct => Err("--path direct".to_string()),
        PathMode::Auto | PathMode::Relay => add_relay(home, &control, &session.session, &mut link)?,
    };
    let exhausted = matches!(&relay, Err(error) if error == control::RELAY_QUOTA_EXHAUSTED);
    if let Some(recovery) = recovery.as_deref_mut() {
        recovery.last_chance = exhausted && recovery.was_relayed;
    }
    match (&relay, mode) {
        (Err(error), PathMode::Relay) => {
            return Err(Failure {
                error: error.clone(),
                fatal: exhausted,
            })
        }
        (Err(error), PathMode::Auto) => crate::log(&format!("중계 없이 직접 연결만 시도: {error}")),
        _ => {}
    }
    control
        .put_offer(&session.session, &link.local_offer())
        .map_err(control_error)?;
    let offer = loop {
        if let Some(offer) = control.get_offer(&session.session).map_err(control_error)? {
            break offer;
        }
        if signals::stopping() {
            return Err("중단됨".into());
        }
        if Instant::now() >= deadline {
            return Err("Home Agent 응답 없음(후보 교환 시간 초과)".into());
        }
        std::thread::sleep(if recovery.is_some() {
            RECOVERY_POLL_INTERVAL
        } else {
            OFFER_POLL_INTERVAL
        });
    };
    net::apply_home_killswitch(&plan::check_destinations(
        home.control_server,
        home.stun_server,
        candidate_addresses(&offer),
        relay.as_ref().ok().copied(),
        mode,
    ))?;
    crate::log("후보 교환");
    link.start(&offer, true, &|_| true)?;
    link.connect(deadline, &signals::stopping)
        .map_err(|error| match (&relay, mode) {
            (Err(reason), PathMode::Auto) => format!("{error}(중계 없음: {reason})"),
            _ => error,
        })?;
    // 여기부터 호스트의 경로와 DNS를 바꾼다. 그 사이 disconnect가 왔으면 바꾸지 않고 멈춘다.
    if signals::stopping() {
        return Err("중단됨".into());
    }
    let pair = link.pair().expect("연결되면 선택된 쌍이 있음");
    let (path, remote) = match (link.relayed(), relay, pair[1].1) {
        (true, Ok(server), _) => (LinkPath::Relay, server),
        (false, _, SocketAddr::V4(remote)) if mode != PathMode::Relay => (LinkPath::Direct, remote),
        _ => return Err("선택된 경로가 요청과 맞지 않음".into()),
    };
    // 이제 나갈 곳은 선택된 상대(중계면 중계 서버) 하나다. 선택된 쌍이 다른 상대로 바뀌면 막혀 경로 단절이 된다.
    // 제어 서버는 복구할 때 다시 부르므로 남긴다.
    net::apply_home_killswitch(&[control_server, Destination::Udp(remote)])?;
    crate::log(&format!(
        "ICE 연결: {} {} ↔ {} {}",
        pair[0].0, pair[0].1, pair[1].0, pair[1].1
    ));
    // 상대 주소는 이 판에서는 쓰지 않는다. 상대 주소로 경로 규칙을 만들던 옛 판이 상태 파일을 읽을 수 있게 남긴다.
    saved.gateway = *remote.ip();
    saved.path = Some(path);
    store_relay_bytes(config, link.relay_bytes());
    crate::store(config, saved)?;

    // 어댑터 소켓을 WireGuard 설정보다 먼저 연다. 커널이 고른 포트라 다른 프로세스가 미리 잡을 수 없다.
    let loopback = net::bind_udp(Ipv4Addr::LOCALHOST)
        .map_err(|error| format!("어댑터 바인드 실패: {error}"))?;
    let SocketAddr::V4(adapter) = loopback
        .local_addr()
        .map_err(|error| format!("어댑터 주소 확인 실패: {error}"))?
    else {
        return Err("어댑터 주소가 IPv4가 아님".into());
    };
    let exit = tunnel_exit(home, adapter);
    let private_key = crate::read_private_key(&config.private_key_file)?;
    if recovery.is_some() {
        net::set_peer(&exit, &private_key)?;
    } else {
        net::setup_tunnel(&exit, &private_key)?;
        net::setup_routing(None)?;
        #[cfg(target_os = "linux")]
        net::allow_replies(&net::host_addresses(&[INTERFACE])?)?;
    }
    let wireguard = SocketAddr::from((Ipv4Addr::LOCALHOST, net::tunnel_listen_port()?));
    crate::log("터널과 정책 라우팅 적용");
    #[cfg(target_os = "linux")]
    {
        // 복구할 때도 부른다. 회선이 바뀌면 네트워크 관리자가 새 회선의 DNS로 다시 썼을 수 있다.
        crate::apply_dns(config, &exit)?;
        crate::log("DNS 설정");
    }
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
        match crate::egress::egress_ip_at(exit.egress_check, attempt) {
            Ok(address) => break address,
            Err(error) if expired() => return Err(format!("진단 포트 확인 실패: {error}")),
            Err(_) => std::thread::sleep(LOOP_WAIT),
        }
    };
    crate::log(&format!("집 송신 IP(Agent 진단 포트): {home_ip}"));
    let target = exit.reach_check.expect("집 출구는 전달 확인 대상이 있음");
    crate::check_forwarding(target, exit.tunnel_address, deadline, &cancelled)?;
    crate::log("전달 확인");
    Ok(home_ip)
}

enum Outcome {
    Stopped,
    /// 연결된 뒤 경로가 끊김
    Cut,
    Failed {
        event: Event,
        error: String,
    },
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
    let mut next_relay_bytes = Instant::now();
    let mut tick = |link: &IceLink| {
        if link.relayed() && Instant::now() >= next_relay_bytes {
            store_relay_bytes(config, link.relay_bytes());
            next_relay_bytes = Instant::now() + RELAY_BYTES_INTERVAL;
        }
        if signals::stopping() {
            stop_adapter.store(true, Ordering::Relaxed);
        }
        if saved.state == State::Connected {
            return;
        }
        match result.lock().expect("검증 결과 잠금").take() {
            None => {}
            Some(Ok(_)) => {
                saved.last_checked_unix = Some(crate::now_unix());
                saved.state = plan::transition(saved.state, Event::Verified)
                    .expect("CONNECTING이나 RECOVERING에서 검증 통과");
                saved.error = None;
                if let Err(error) = crate::store(config, saved) {
                    store_error = Some(error);
                    stop_adapter.store(true, Ordering::Relaxed);
                }
                let path = if link.relayed() { "relay" } else { "direct" };
                crate::log(&format!("{name}: CONNECTED (경로 {path})"));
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
    if tunnel.link.relayed() {
        store_relay_bytes(config, tunnel.link.relay_bytes());
    }
    if signals::stopping() {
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
        (_, _, Ok(Ended::PathFailed)) if connected => return Outcome::Cut,
        (_, _, Ok(Ended::PathFailed)) => PATH_CUT.into(),
        (_, _, Ok(Ended::Stopped)) => "어댑터 중단".into(),
        (_, _, Err(error)) => format!("어댑터 오류: {error}"),
    };
    Outcome::Failed { event, error }
}

const PATH_CUT: &str = "경로 단절(ICE 동의 확인 실패 또는 이 기기의 주소가 사라짐)";

/// 끊긴 경로를 같은 집으로 다시 잇는다. 다른 출구는 시도하지 않고 --path도 처음 값을 지킨다.
fn recover(config: &Config, name: &str, home: &Home, mode: PathMode, saved: &mut Saved) -> Outcome {
    let blocked = |error: String| Outcome::Failed {
        event: Event::VerificationFailed,
        error: format!("{error}: {PATH_CUT}"),
    };
    let mut limit = Instant::now() + RECOVERY_LIMIT;
    let mut recovery = Recovery {
        was_relayed: saved.path == Some(LinkPath::Relay),
        last_chance: false,
    };
    saved.state =
        plan::transition(saved.state, Event::PathLost).expect("CONNECTED에서 경로가 끊김");
    saved.error = Some(PATH_CUT.into());
    if let Err(error) = crate::store(config, saved) {
        return blocked(error);
    }
    crate::log(&format!("{name}: RECOVERING ({PATH_CUT})"));
    for attempt in 0.. {
        let started = Instant::now();
        let timeout = Duration::from_secs(config.connect_timeout_seconds);
        let deadline = limit.min(Instant::now() + timeout);
        let error = match establish(config, home, mode, saved, deadline, Some(&mut recovery)) {
            Ok(mut tunnel) => match run_tunnel(config, &mut tunnel, saved, name, deadline) {
                Outcome::Failed {
                    event: Event::VerificationFailed,
                    error,
                } => error,
                outcome => return outcome,
            },
            Err(_) if signals::stopping() => return Outcome::Stopped,
            Err(failure) if failure.fatal => return blocked(failure.error),
            Err(failure) => failure.error,
        };
        if recovery.last_chance {
            return blocked(control::RELAY_QUOTA_EXHAUSTED.into());
        }
        crate::log(&format!("{name}: 복구 시도 실패({error})"));
        saved.error = Some(format!("{PATH_CUT}. 복구 시도 실패: {error}"));
        // 쓰지 못해도 복구는 계속한다. 상태는 이미 RECOVERING으로 남아 있다.
        let _ = crate::store(config, saved);
        let delay = RECOVERY_DELAYS[attempt.min(RECOVERY_DELAYS.len() - 1)];
        let resume = limit.min(Instant::now() + Duration::from_secs(delay));
        while Instant::now() < resume {
            if signals::stopping() {
                return Outcome::Stopped;
            }
            std::thread::sleep(LOOP_WAIT.min(resume.saturating_duration_since(Instant::now())));
        }
        // Windows의 Instant는 절전한 시간도 센다. 한 번의 시도는 이렇게 길 수 없으므로 자다 깬 것이다. 5분을 새로 센다.
        if started.elapsed() > timeout + SLEPT {
            limit = Instant::now() + RECOVERY_LIMIT;
        }
        if Instant::now() >= limit {
            return blocked(format!("5분 안에 복구하지 못함({error})"));
        }
    }
    unreachable!("복구 반복은 안에서만 끝난다")
}

pub fn connect(
    config: &Config,
    name: &str,
    home: &Home,
    mode: PathMode,
) -> Result<ExitCode, String> {
    let previous = crate::load_saved(config)?;
    // Windows는 부르는 쪽(main)이 이미 소유권을 얻었다.
    #[cfg(target_os = "linux")]
    if let Some(pid) = holder::running_pid(config) {
        return match previous {
            Some(saved)
                if saved.exit == name
                    && saved.state == State::Connected
                    && mode.accepts(saved.path) =>
            {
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
            #[cfg(target_os = "linux")]
            crate::refuse_other_connection(config, false)?;
            Saved {
                exit: name.into(),
                gateway: Ipv4Addr::UNSPECIFIED,
                state: State::Disconnected,
                last_checked_unix: None,
                error: None,
                path: None,
            }
        }
    };
    saved.state = plan::transition(saved.state, Event::ConnectRequested)?;
    saved.error = None;
    saved.path = None;
    forget_relay_bytes(config);
    crate::store(config, &saved)?;
    #[cfg(target_os = "linux")]
    let _pid_lock = holder::hold(config)?;
    signals::install();
    let deadline = Instant::now() + Duration::from_secs(config.connect_timeout_seconds);
    let mut outcome = match establish(config, home, mode, &mut saved, deadline, None) {
        Ok(mut tunnel) => run_tunnel(config, &mut tunnel, &mut saved, name, deadline),
        Err(_) if signals::stopping() => Outcome::Stopped,
        Err(failure) => Outcome::Failed {
            event: Event::VerificationFailed,
            error: failure.error,
        },
    };
    while matches!(outcome, Outcome::Cut) {
        outcome = recover(config, name, home, mode, &mut saved);
    }
    let (event, error) = match outcome {
        // Ctrl+C: 사용자가 이 명령을 끝냈다. 해제가 아니므로 차단 상태로 남기고 알린다.
        Outcome::Stopped if signals::interrupted() => (
            if saved.state == State::Connected {
                Event::CheckFailed
            } else {
                Event::VerificationFailed
            },
            if cfg!(windows) {
                "연결 프로세스 중단(Ctrl+C, 창 닫기, 로그오프나 종료)"
            } else {
                "연결 프로세스 중단(Ctrl+C)"
            }
            .to_string(),
        ),
        // disconnect(또는 서비스 관리자)가 끝내라고 했다. 정리는 disconnect가 한다.
        Outcome::Stopped => {
            // Windows의 터널은 이 프로세스의 것이라 여기서 내린다.
            #[cfg(windows)]
            crate::close_tunnel(config, &mut saved)?;
            return Ok(ExitCode::SUCCESS);
        }
        Outcome::Cut => (Event::CheckFailed, PATH_CUT.to_string()),
        Outcome::Failed { event, error } => (event, error),
    };
    saved.last_checked_unix = Some(crate::now_unix());
    crate::block(config, &mut saved, event, error)?;
    // 다른 프로그램이 차단 필터를 지웠을 수 있다. 터널을 내린 뒤라 다시 걸어도 된다.
    #[cfg(windows)]
    if !net::killswitch_present() {
        crate::log(&match net::restore_home_killswitch() {
            Ok(()) => "차단표가 없어 다시 걸었음. 그 사이 보호되지 않았을 수 있음".to_string(),
            Err(error) => {
                format!("차단표가 없어 다시 걸다가 실패: {error}. 그 사이 보호되지 않았을 수 있음")
            }
        });
    }
    crate::store(config, &saved)?;
    #[cfg(target_os = "linux")]
    let _ = std::fs::remove_file(holder::pid_path(config));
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
    fn candidate_addresses_are_unique_ipv4() {
        let offer = Offer {
            ufrag: "u".into(),
            pwd: "p".into(),
            candidates: vec![
                "1 1 udp 2130706431 10.2.0.2 40000 typ host".into(),
                "2 1 udp 1694498815 203.0.113.20 50000 typ srflx raddr 10.2.0.2 rport 40000".into(),
                "3 1 udp 1694498815 203.0.113.20 50001 typ srflx raddr 10.2.0.3 rport 40001".into(),
                "4 1 udp 2130706431 2001:db8::2 40002 typ host".into(),
                "5 1 udp 16777215 203.0.113.1 49152 typ relay raddr 0.0.0.0 rport 0".into(),
                "broken".into(),
            ],
        };
        assert_eq!(
            candidate_addresses(&offer),
            vec![Ipv4Addr::new(10, 2, 0, 2), Ipv4Addr::new(203, 0, 113, 20)]
        );
    }
}
