//! homevpn: 클라우드 출구에 연결하는 CLI.
//!
//!   homevpn connect <출구 이름> [--path auto|direct|relay]
//!   homevpn status [--json]
//!   homevpn disconnect
//!   homevpn service install <사용자 SID> | uninstall   (Windows)
//!
//! 설정 파일은 HOMEVPN_CONFIG(기본 /etc/homevpn/config.json)에서 읽는다.
//! 상주 서비스가 없어도 된다(Windows의 서비스는 화면의 요청을 이 명령들로 바꿔 부른다). 연결 상태는 커널 WireGuard와 규칙이 유지하고, 상태 파일이 되돌릴 정보를 갖는다.

#[cfg(target_os = "linux")]
mod agent;
mod config;
mod control;
mod egress;
#[cfg(target_os = "linux")]
#[path = "platform/linux_holder.rs"]
mod holder;
mod home;
mod ice;
#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("homevpn은 Linux와 Windows만 지원한다");
#[cfg_attr(target_os = "linux", path = "platform/linux.rs")]
#[cfg_attr(windows, path = "platform/windows/mod.rs")]
mod net;
#[cfg(target_os = "linux")]
mod peer;
mod plan;
#[cfg(target_os = "linux")]
mod quota;
#[cfg(target_os = "linux")]
mod relay;
#[cfg(windows)]
#[path = "platform/windows/service/mod.rs"]
mod service;
#[cfg_attr(windows, path = "platform/windows/signals.rs")]
mod signals;
mod turn;

use config::{Config, Exit};
use plan::{Event, PathMode, Saved, State};
use std::fs;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(not(windows))]
const USAGE: &str =
    "사용법: homevpn connect <출구 이름> [--path auto|direct|relay] | status [--json] | disconnect";
#[cfg(windows)]
const USAGE: &str = "사용법: homevpn connect <출구 이름> [--path auto|direct|relay] | status [--json] | disconnect | service install <사용자 SID> | service uninstall";

fn log(message: &str) {
    // eprintln은 쓰지 못하면 패닉한다. 디스크가 차 기록 파일에 못 써도 연결 프로세스가 끝나면 안 된다.
    let _ = writeln!(std::io::stderr(), "homevpn: {message}");
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

#[cfg(target_os = "linux")]
const DEFAULT_CONFIG: &str = "/etc/homevpn/config.json";
/// 폴더는 관리자만 쓸 수 있게 만들어 둔다(docs/usage.md). ProgramData의 기본 권한으로는 일반 사용자도 새 폴더를 만들 수 있다.
#[cfg(windows)]
const DEFAULT_CONFIG: &str = r"C:\ProgramData\HomeVPN\config.json";

fn config_path() -> String {
    std::env::var("HOMEVPN_CONFIG").unwrap_or_else(|_| DEFAULT_CONFIG.into())
}

fn load_config() -> Result<Config, String> {
    let path = config_path();
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("설정 파일 {path} 읽기 실패: {error}"))?;
    config::parse(&text)
}

fn state_path(config: &Config) -> PathBuf {
    state_file_in(&config.state_dir)
}

fn state_file_in(state_dir: &Path) -> PathBuf {
    state_dir.join("state.json")
}

/// 연결 프로세스가 state_dir에 쓰는 파일 전부. 연결하기 전에 검사하므로 쓰는 파일을 늘리면 여기에도 넣는다.
#[cfg(windows)]
fn written_paths(config: &Config) -> [PathBuf; 3] {
    let state = state_path(config);
    let temporary = net::temporary_path(&state);
    [state, temporary, home::relay_bytes_path(config)]
}

/// 해제할 때 지우기 전에 상태 파일의 앞부분에 덮어쓰는 표시. 뒤에는 옛 내용이 남는다. 전원이 끊겨 지운 파일이 되살아나도 해제된 것으로 읽는다.
/// scripts/windows-unblock.ps1도 같은 값을 쓴다.
const RELEASED: &str = "RELEASED";

fn load_saved(config: &Config) -> Result<Option<Saved>, String> {
    let path = state_path(config);
    match fs::read(&path) {
        Ok(bytes) if bytes.starts_with(RELEASED.as_bytes()) => Ok(None),
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("상태 파일 {} 해석 실패: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("상태 파일 {} 읽기 실패: {error}", path.display())),
    }
}

/// 손으로 복구할 때 그대로 복사할 수 있도록 resolv.conf 원본은 상태 파일과 따로 둔다.
#[cfg(target_os = "linux")]
fn resolv_original_path(config: &Config) -> PathBuf {
    config.state_dir.join("resolv.conf.original")
}

fn write_durable(config: &Config, path: &Path, text: &str) -> Result<(), String> {
    net::write_private_durable(&config.state_dir, path, text)
        .map_err(|error| format!("{} 저장 실패: {error}", path.display()))
}

fn store(config: &Config, saved: &Saved) -> Result<(), String> {
    let text = serde_json::to_string_pretty(saved).expect("상태는 항상 JSON으로 바뀜");
    write_durable(config, &state_path(config), &text)
}

/// 해제한 뒤 상태 파일을 지운다. 지우기만 하면 곧바로 전원이 끊겼을 때 되살아나므로 먼저 표시를 쓴다.
/// 관리자 권한으로 쓰므로 trusted가 받아들인 파일에만 쓴다. 표시를 쓰지 못해도 지운다. 여기서 멈추면 해제가 끝나지 않는다.
#[cfg(windows)]
fn forget_state(
    path: &Path,
    trusted: impl FnOnce(&Path) -> Result<(), String>,
    warn: impl FnOnce(&str),
) -> Result<(), String> {
    let missing = matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound);
    if missing {
        return Ok(());
    }
    if let Err(error) =
        trusted(path).and_then(|()| mark_released(path).map_err(|error| error.to_string()))
    {
        warn(&format!("경고: 해제한 것을 상태 파일에 저장하지 못함({error}). 곧바로 PC가 꺼지면 다시 켰을 때 막힌 것으로 보일 수 있음. 그때는 homevpn disconnect"));
    }
    remove_state(path)
}

fn remove_state(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("상태 파일 삭제 실패: {error}"))
        }
        _ => Ok(()),
    }
}

/// 있던 파일에 덮어쓰고 디스크에 내린다. 비우고 쓰면 도중에 전원이 끊겼을 때 빈 파일이 남을 수 있다. 새 파일로 바꿔 넣으면 바꾼 이름이 디스크에 남는다는 보장이 없다.
#[cfg(windows)]
fn mark_released(path: &Path) -> std::io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).open(path)?;
    std::io::Write::write_all(&mut file, RELEASED.as_bytes())?;
    file.sync_all()
}

fn read_private_key(path: &Path) -> Result<[u8; 32], String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("개인키 파일 {} 읽기 실패: {error}", path.display()))?;
    config::decode_key(&text).map_err(|error| format!("개인키 파일 {}: {error}", path.display()))
}

/// 피어 인증(핸드셰이크), 터널 내부 응답, 송신 IP, 터널을 거친 전달을 차례로 확인한다. 모두 통과해야 연결 완료다.
fn verify(exit: &Exit, reach_check: SocketAddrV4, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let expired = || Instant::now() >= deadline;
    // 핸드셰이크는 보낼 트래픽이 있어야 시작되므로 터널 주소로 ping을 보낸다.
    while !net::handshake_done(exit)? {
        if expired() {
            return Err(
                "게이트웨이 핸드셰이크 시간 초과(게이트웨이에 닿지 않거나 피어 인증 실패)".into(),
            );
        }
        net::ping(exit.tunnel_check_ip);
    }
    log("피어 인증(핸드셰이크) 확인");
    while !net::ping(exit.tunnel_check_ip) {
        if expired() {
            return Err(format!("터널 내부 응답 없음({})", exit.tunnel_check_ip));
        }
    }
    log("터널 내부 응답 확인");
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now()) / 2;
        let attempt_timeout = remaining.clamp(Duration::from_millis(100), Duration::from_secs(2));
        match egress::egress_ip(exit, attempt_timeout) {
            Ok(seen) if seen == exit.expected_egress_ip => break,
            Ok(seen) => {
                return Err(format!(
                    "송신 IP 불일치: 확인 서버가 본 주소 {seen}, 기대한 주소 {}",
                    exit.expected_egress_ip
                ))
            }
            Err(error) if expired() => return Err(format!("송신 IP 확인 실패: {error}")),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    log("송신 IP 확인");
    check_forwarding(reach_check, exit.tunnel_address, deadline, &|| false)?;
    log("전달 확인");
    Ok(())
}

/// 터널을 거쳐 출구 밖의 대상과 TCP 연결이 맺어지는지 본다. 출구의 전달과 주소 변환이 동작한다는 증거다.
/// 연결만 보고 응답은 읽지 않으므로 대상이 무엇을 답하든 송신 IP 판정에는 영향이 없다.
/// 집 출구에서는 대상이 차단표가 허용한 제어 서버일 수 있다. 터널 밖으로 이어진 연결은 증거가 아니므로 내 주소도 본다.
/// cancelled가 참이 되면 마감 전에 멈춘다.
fn check_forwarding(
    target: SocketAddrV4,
    tunnel_address: Ipv4Addr,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    loop {
        if cancelled() {
            return Err("중단됨".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now()) / 2;
        let attempt = remaining.clamp(Duration::from_millis(100), Duration::from_secs(2));
        match TcpStream::connect_timeout(&target.into(), attempt) {
            Ok(stream) => {
                return match stream.local_addr() {
                    Ok(local) if local.ip() == tunnel_address => Ok(()),
                    local => Err(format!(
                        "전달 확인 실패({target}): 터널 밖으로 이어짐({local:?})"
                    )),
                }
            }
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("전달 확인 실패({target}): {error}"))
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn apply(config: &Config, exit: &Exit, reach_check: SocketAddrV4) -> Result<(), String> {
    // 차단표를 먼저 건다. 이후 어느 단계에서 실패하거나 죽어도 평문으로 나가지 않는다.
    net::apply_killswitch(exit)?;
    log("차단표 적용");
    let private_key = read_private_key(&config.private_key_file)?;
    net::setup_tunnel(exit, &private_key)?;
    net::setup_routing(Some(*exit.endpoint.ip()))?;
    log("터널과 정책 라우팅 적용");
    // Windows는 DNS를 터널 어댑터에만 넣으므로(setup_tunnel) 바꿀 시스템 파일이 없다.
    #[cfg(target_os = "linux")]
    {
        apply_dns(config, exit)?;
        log("DNS 설정");
    }
    verify(
        exit,
        reach_check,
        Duration::from_secs(config.connect_timeout_seconds),
    )
}

#[cfg(target_os = "linux")]
fn apply_dns(config: &Config, exit: &Exit) -> Result<(), String> {
    let current = net::read_resolv_conf()?;
    let original_path = resolv_original_path(config);
    if plan::is_new_original(&current, original_path.exists()) {
        write_durable(config, &original_path, &current)?;
    }
    // 제자리에 쓰므로 도중에 멈추면 파일이 빈다. 같은 내용이면 쓰지 않는다.
    let wanted = plan::resolv_conf(exit);
    if current == wanted {
        return Ok(());
    }
    net::write_resolv_conf(&wanted)
}

/// 차단 상태에서는 터널도 내린다. 출구 검증에 실패한 터널로 트래픽이 나가면 안 되기 때문이다.
/// 차단표는 남아 있으므로 평문으로도 나가지 않는다.
fn block(config: &Config, saved: &mut Saved, event: Event, error: String) -> Result<(), String> {
    saved.state = plan::transition(saved.state, event)?;
    saved.error = Some(error.clone());
    if let Err(remove_error) = close_tunnel(config, saved) {
        saved.error = Some(format!("{error}; 터널 내리기 실패: {remove_error}"));
    }
    // 터널을 만들기 전에 실패했거나, 지운 뒤에 다른 프로그램이 차단 필터를 지웠을 수 있다. 터널이 없으므로 다시 걸어도 된다.
    #[cfg(windows)]
    if !net::killswitch_present() {
        log(&match net::restore_home_killswitch() {
            Ok(()) => "차단표가 없어 다시 걸었음. 그 사이 보호되지 않았을 수 있음".to_string(),
            Err(error) => {
                format!("차단표가 없어 다시 걸다가 실패: {error}. 그 사이 보호되지 않았을 수 있음")
            }
        });
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn close_tunnel(_config: &Config, _saved: &mut Saved) -> Result<(), String> {
    net::remove_tunnel()
}

/// 연결 프로세스가 자기 터널을 지운다. 차단을 확인하고, 드라이버가 내려가지 않을 때만 지운다. 그 전에는 막힌 것으로 기록하고 기다린다.
/// 차단 없이 지우면 터널로 가던 것이 평문으로 나가고, 드라이버가 내려가면 Windows가 멈출 수 있다.
/// 끝내 되지 않으면 돌아오지 않고, 해제는 시간이 지나 실패한다.
#[cfg(windows)]
fn close_tunnel(config: &Config, saved: &mut Saved) -> Result<(), String> {
    // 켜 두면 여기서 거둔 허용을 다시 열 수 있다.
    net::stop_watching();
    // 지울 터널이 없으면 기다릴 까닭도 없다. 기다리면 차단을 걸 수 없는 PC에서 실패한 연결이 끝나지 않는다.
    if !net::has_tunnel() {
        return net::remove_tunnel();
    }
    let exit = saved.exit.clone();
    let cause = saved.error.take();
    // 상태를 쓰지 못해도 기다린다. 그동안 조회는 터널이 응답하지 않는 것으로 본다.
    let record = |saved: &mut Saved, error: String| {
        log(&error);
        saved.state = State::Blocked;
        saved.error = Some(error);
        if let Err(error) = store(config, saved) {
            log(&error);
        }
    };
    let waited = keep_until_safe(
        || stop_sending(config, &exit, net::remove_peers),
        net::killswitch_present,
        // 어느 출구든 바깥 허용이 없는 차단을 건다. 곧 내릴 터널이라 클라우드 출구의 게이트웨이 허용도 필요 없다.
        net::restore_home_killswitch,
        net::lower_tunnel,
        || !net::tunnel_unheld(),
        |unblocked| {
            let waiting = unblocked.unwrap_or_else(|| net::DRIVER_NOT_HELD.into());
            record(
                saved,
                match &cause {
                    Some(cause) => format!("{cause}; {waiting}"),
                    None => waiting,
                },
            )
        },
        Duration::from_secs(1),
    );
    net::remove_tunnel()?;
    if waited {
        record(
            saved,
            cause.unwrap_or_else(|| "터널을 내림. 이제 해제하거나 다시 연결할 수 있음".into()),
        );
    } else {
        saved.error = cause;
    }
    Ok(())
}

/// 클라우드 출구의 터널은 게이트웨이로 직접 보내므로, 차단을 걸 수 없어 터널을 남겨도 아무 데도 보내지 않게 피어를 뺀다.
/// 집 출구는 이 프로세스가 전달을 끝내 이미 아무 데도 보내지 않는다.
#[cfg(windows)]
fn stop_sending(
    config: &Config,
    exit: &str,
    remove_peers: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if !config.exits.contains_key(exit) {
        return Ok(());
    }
    let started = Instant::now();
    remove_peers()?;
    log(&format!(
        "터널로 보내기를 멈춤({}ms)",
        started.elapsed().as_millis()
    ));
    Ok(())
}

/// 차단을 확인해 내린 것과 지워도 드라이버가 내려가지 않는 것(held)이 함께 맞을 때까지 기다린다. 한쪽을 기다리는 사이 다른 쪽이 바뀔 수 있다.
/// held가 아닌 동안에도 차단이 사라졌으면 다시 걸고, 확인되는 대로 내린다. 보내기는 차단을 보기 전에 멈추고, 멈추지 못해도 이어 간다.
/// 해제 요청은 해제가 실패로 끝난 뒤에도 남으므로 여기서 보지 않는다. 차단을 확인하지 못하는 까닭(되면 None)은 바뀔 때만 알린다.
/// 한 번이라도 기다렸으면 true.
#[cfg(windows)]
fn keep_until_safe(
    mut stop_sending: impl FnMut() -> Result<(), String>,
    blocked: impl Fn() -> bool,
    mut restore: impl FnMut() -> Result<(), String>,
    mut lower: impl FnMut(),
    mut held: impl FnMut() -> bool,
    mut tell: impl FnMut(Option<String>),
    interval: Duration,
) -> bool {
    let mut lowered = false;
    let mut told = None;
    let mut stopped = None;
    loop {
        if !lowered && stopped != Some(Ok(())) {
            let result = stop_sending();
            if let Err(error) = &result {
                if stopped.as_ref() != Some(&result) {
                    log(error);
                }
            }
            stopped = Some(result);
        }
        let result = net::when_blocked(&blocked, &mut restore, || {
            if !std::mem::replace(&mut lowered, true) {
                lower();
            }
        });
        let safe = result.is_ok();
        if safe && held() {
            return told.is_some();
        }
        if told != Some(safe) {
            tell(result.err().map(|cause| {
                format!("차단을 확인하지 못함. 보호되지 않을 수 있어 터널을 지우지 않고 기다림. {cause}")
            }));
            told = Some(safe);
        }
        std::thread::sleep(interval);
    }
}

fn connect(config: &Config, name: &str, mode: PathMode) -> Result<ExitCode, String> {
    config.check_names()?;
    // 연결하는 동안 관리자 권한으로 이 폴더에 쓴다. 소유권을 얻기 전에 거부해 도는 연결을 건드리지 않는다.
    #[cfg(windows)]
    service::check_state_dir(&config.state_dir, &written_paths(config))?;
    if let Some(home) = config.homes.get(name) {
        #[cfg(windows)]
        net::claim_connection()?;
        return home::connect(config, name, home, mode);
    }
    let exit = config
        .exits
        .get(name)
        .ok_or_else(|| format!("설정에 없는 출구: {name}"))?;
    if mode == PathMode::Relay {
        return Err(format!("클라우드 출구 {name}에는 중계가 없음"));
    }
    let reach_check = exit.required_reach_check(name)?;
    // Windows의 터널은 그것을 만든 프로세스가 살아 있는 동안만 있다. 다른 connect가 있으면 건드리지 않는다.
    #[cfg(windows)]
    net::claim_connection()?;
    let mut saved = match load_saved(config)? {
        Some(saved) if saved.exit != name => {
            return Err(format!(
                "출구 {}의 연결 상태가 남아 있음. 출구를 바꾸려면 먼저 homevpn disconnect",
                saved.exit
            ))
        }
        Some(saved) => saved,
        None => {
            #[cfg(target_os = "linux")]
            refuse_other_connection(config, false)?;
            Saved {
                exit: name.into(),
                gateway: *exit.endpoint.ip(),
                state: State::Disconnected,
                last_checked_unix: None,
                error: None,
                path: None,
            }
        }
    };
    // 같은 출구라도 설정에서 게이트웨이 주소가 바뀌었으면 이전 주소의 규칙을 먼저 지운다.
    if saved.gateway != *exit.endpoint.ip() {
        net::remove_routing(Some(saved.gateway));
        saved.gateway = *exit.endpoint.ip();
    }
    saved.state = plan::transition(saved.state, Event::ConnectRequested)?;
    saved.error = None;
    store(config, &saved)?;

    let result = apply(config, exit, reach_check);
    // 연결하는 동안 disconnect가 왔으면 그쪽이 차단표와 상태 파일을 정리한다. 여기서 상태를 쓰면 지운 것을 되살린다.
    #[cfg(windows)]
    if net::disconnect_requested() {
        close_tunnel(config, &mut saved)?;
        log(&format!("{name}: disconnect 요청으로 연결을 중단함"));
        return Ok(ExitCode::from(1));
    }
    saved.last_checked_unix = Some(now_unix());
    match result {
        Ok(()) => saved.state = plan::transition(saved.state, Event::Verified)?,
        Err(error) => block(config, &mut saved, Event::VerificationFailed, error)?,
    }
    let stored = store(config, &saved);
    #[cfg(windows)]
    if stored.is_err() {
        close_tunnel(config, &mut saved)?;
    }
    stored?;
    match &saved.error {
        None => {
            log(&format!("{name}: CONNECTED"));
            #[cfg(windows)]
            {
                log(
                    "이 프로세스가 터널을 유지한다. 끊으려면 다른 관리자 창에서 homevpn disconnect",
                );
                let waited = net::hold_until_disconnect();
                close_tunnel(config, &mut saved)?;
                waited?;
                log(&format!("{name}: 터널을 내림(disconnect 요청)"));
            }
            Ok(ExitCode::SUCCESS)
        }
        Some(error) if net::killswitch_present() => {
            log(&format!(
                "{name}: BLOCKED ({error}). 차단 상태를 유지한다. 해제하려면 homevpn disconnect"
            ));
            Ok(ExitCode::from(1))
        }
        Some(error) => {
            log(&format!("{name}: BLOCKED ({error}). {}", plan::UNPROTECTED));
            Ok(ExitCode::from(2))
        }
    }
}

/// 앱이 쓴 resolv.conf인데 이 설정의 상태 디렉터리에 상태도 원본도 없으면 다른 설정(state_dir)으로 연결 중이다.
#[cfg(target_os = "linux")]
fn refuse_other_connection(config: &Config, has_state: bool) -> Result<(), String> {
    if !has_state
        && !resolv_original_path(config).exists()
        && net::read_resolv_conf().is_ok_and(|text| text.starts_with(plan::RESOLV_MARKER))
    {
        return Err(format!(
            "{}는 homevpn이 쓴 내용인데 원본이 상태 디렉터리 {}에 없음. 연결할 때와 같은 설정(HOMEVPN_CONFIG)으로 disconnect할 것",
            net::RESOLV_CONF,
            config.state_dir.display()
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn restore_dns(config: &Config) -> Result<(), String> {
    let managed_elsewhere = match fs::symlink_metadata(net::RESOLV_CONF) {
        Ok(metadata) => metadata.file_type().is_symlink(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    let original_path = resolv_original_path(config);
    let original = match fs::read_to_string(&original_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{} 읽기 실패: {error}", original_path.display())),
    };
    // 연결 중에 DNS 관리자가 링크로 바꿨거나 지웠으면 그쪽이 관리한다. 여기서 멈추면 disconnect가 끝나지 않아 네트워크가 잠긴다.
    let decision = if managed_elsewhere {
        plan::DnsRestore::ChangedByOther
    } else {
        plan::dns_restore(&net::read_resolv_conf()?, &original)
    };
    match decision {
        plan::DnsRestore::WriteOriginal => net::write_resolv_conf(&original)?,
        plan::DnsRestore::AlreadyOriginal => {}
        plan::DnsRestore::ChangedByOther => log(&format!(
            "{}을 다른 프로그램이 바꿔서 그대로 둠",
            net::RESOLV_CONF
        )),
    }
    fs::remove_file(&original_path)
        .map_err(|error| format!("{} 삭제 실패: {error}", original_path.display()))
}

/// 상태 파일이 없어도 앱이 만드는 항목(차단표, 터널, 정책 규칙)은 지운다. 반복 호출해도 안전하다.
fn disconnect(config: &Config) -> Result<ExitCode, String> {
    // 집 출구의 연결 프로세스가 돌고 있으면 먼저 끝낸다. 그 뒤에 상태를 읽어야 그 프로세스가 마지막에 남긴
    // 상대 주소(경로 규칙)를 지울 수 있고, 그 프로세스가 정리 뒤에 상태를 다시 쓰지 않는다.
    #[cfg(target_os = "linux")]
    holder::stop(config)?;
    // 상태 파일이 깨져도 정리는 계속한다. 남은 것은 게이트웨이 경로 규칙 하나뿐이고 평문을 내보내지 않는다.
    let saved = load_saved(config).unwrap_or_else(|error| {
        log(&format!(
            "상태 파일을 읽지 못해 없는 것으로 보고 정리함: {error}"
        ));
        None
    });
    // 그대로 정리하면 DNS를 되돌릴 수 없으므로 차단표를 남기고 멈춘다.
    #[cfg(target_os = "linux")]
    refuse_other_connection(config, saved.is_some())?;
    match &saved {
        Some(saved) => net::remove_routing(Some(saved.gateway)),
        // 어느 게이트웨이였는지 모르므로 설정의 모든 출구 주소에 대해 앱 규칙(31999)을 지운다.
        None => {
            net::remove_routing(None);
            for exit in config.exits.values() {
                net::remove_routing(Some(*exit.endpoint.ip()));
            }
        }
    }
    // 앞 단계가 실패했으면 차단표를 남겨 평문으로 나가지 않게 한다. 다시 disconnect하면 이어서 정리한다.
    // 연결 중인 connect는 검증을 마친 뒤에야 요청을 본다. 그 앞의 필터 엔진, 디스크 저장, 어댑터를 각각 5초까지 기다린다
    // (터널 허용을 더할 때의 엔진과, 사라진 차단을 되돌리는 중이라 잠금을 기다리는 시간은 세지 않음).
    #[cfg(windows)]
    net::stop_holder(Duration::from_secs(config.connect_timeout_seconds + 15))?;
    #[cfg(windows)]
    service::stop_starting(config)?;
    net::remove_tunnel()?;
    #[cfg(target_os = "linux")]
    restore_dns(config)?;
    net::remove_killswitch()?;
    #[cfg(windows)]
    forget_state(&state_path(config), service::check_admin_only, log)?;
    #[cfg(target_os = "linux")]
    remove_state(&state_path(config))?;
    home::forget_relay_bytes(config);
    log(if saved.is_some() {
        "DISCONNECTED"
    } else {
        "이미 해제된 상태(남은 항목 확인 후 정리)"
    });
    Ok(ExitCode::SUCCESS)
}

/// 연결 상태라면 터널이 살아 있는지 다시 확인해 마지막 확인 시각을 갱신한다. 조회는 터널을 바꾸지 않는다.
/// 상주 서비스가 없으므로 조회할 때 확인하지 않으면 끊긴 터널을 연결로 보고하게 된다.
/// Windows에서는 상태 파일을 쓰지 않는다. 연결 프로세스나 disconnect의 쓰기와 겹치면 지운 상태가 되살아난다.
/// Linux의 클라우드 출구에는 연결 프로세스가 없어, 확인한 시각을 조회가 남긴다.
fn status(config: &Config, json: bool) -> Result<ExitCode, String> {
    let mut saved = match load_saved(config) {
        Ok(saved) => saved,
        // 조회가 실패로 끝나면 화면에서 해제할 수도 없다. disconnect는 깨진 상태 파일도 정리한다.
        // Linux에서 열 수도 없는 것(권한 없는 사용자)은 깨진 것이 아니므로 그대로 실패한다. Windows의 조회는 관리자 권한으로만 돈다.
        Err(error) if cfg!(windows) || fs::File::open(state_path(config)).is_ok() => {
            let report = plan::unreadable(
                format!("{error}. disconnect하면 정리됨"),
                net::killswitch_state()?,
            );
            print_status(&report, json);
            return Ok(ExitCode::SUCCESS);
        }
        Err(error) => return Err(error),
    };
    let exit = saved
        .as_ref()
        .and_then(|saved| config.exits.get(&saved.exit));
    let mut tunnel_dead = false;
    if let Some(checked) = saved
        .as_ref()
        .filter(|saved| saved.state == State::Connected)
    {
        let alive = match exit {
            Some(exit) => {
                net::handshake_done(exit).unwrap_or(false)
                    && (0..3).any(|_| net::ping(exit.tunnel_check_ip))
            }
            None => {
                !connection_process_missing(config, &checked.exit)
                    && config.homes.get(&checked.exit).is_some_and(home::alive)
            }
        };
        // 확인하는 동안 집 출구의 연결 프로세스가 상태나 경로를 바꿨으면 그것을 따른다.
        saved = load_saved(config)?;
        if let Some(current) = saved
            .as_mut()
            .filter(|current| current.state == State::Connected)
        {
            current.last_checked_unix = Some(now_unix());
            if cfg!(target_os = "linux") {
                store(config, current)?;
            }
            tunnel_dead = !alive;
        }
    }
    // 연결 시도나 복구 중에 죽은 연결 프로세스. 상태 파일은 CONNECTING이나 RECOVERING으로 남아 있다.
    if let Some(saved) = saved.as_mut().filter(|saved| {
        matches!(saved.state, State::Connecting | State::Recovering)
            && connection_process_missing(config, &saved.exit)
    }) {
        saved.state = plan::transition(saved.state, Event::VerificationFailed)?;
        saved.error = Some(
            "연결 프로세스 없음(연결 도중 끝남, 차단표는 유지). 다시 connect하거나 disconnect"
                .into(),
        );
    }
    if let Some(saved) = saved.as_mut().filter(|_| tunnel_dead) {
        // 이번 보고에만 반영하고 터널은 그대로 둔다. 차단표가 평문을 막고, 일시적 손실이면 다음 조회에서 회복된다.
        saved.state = plan::transition(saved.state, Event::CheckFailed)?;
        saved.error = Some(if connection_process_missing(config, &saved.exit) {
            "연결 프로세스 없음(터널로 흐르지 않음, 차단표는 유지). 다시 connect하거나 disconnect"
                .into()
        } else {
            "터널 응답 없음(터널은 유지, 회복되면 다음 조회에서 CONNECTED). 계속되면 disconnect 뒤 다시 connect".into()
        });
    }
    // 상태 파일만 지워졌으면 해제된 것처럼 보여도 인터넷은 막혀 있다. 그대로 알린다.
    // 이때는 차단표가 온전한지가 아니라 풀 것이 남았는지를 본다.
    let mut killswitch_active = saved.is_none() && net::killswitch_leftover()?;
    if killswitch_active {
        // 상태를 읽은 뒤에 시작한 연결이 건 차단표일 수 있다.
        saved = load_saved(config)?;
    }
    if saved.is_some() {
        killswitch_active = net::killswitch_state()?;
    }
    let exit = saved
        .as_ref()
        .and_then(|saved| config.exits.get(&saved.exit));
    let mut report = plan::status(saved.as_ref(), exit, killswitch_active);
    if exit.is_none() {
        report.relay_bytes = home::relay_bytes(config, report.path);
    }
    print_status(&report, json);
    Ok(ExitCode::SUCCESS)
}

fn print_status(report: &plan::Status, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(report).expect("상태 출력은 항상 JSON으로 바뀜")
        );
    } else {
        // JSON과 같은 표기(CONNECTED 등)를 쓴다.
        let state = serde_json::to_value(report.state).expect("상태는 항상 JSON으로 바뀜");
        println!(
            "{} {} {}",
            state.as_str().unwrap_or("-"),
            report.exit.as_deref().unwrap_or("-"),
            report.error.as_deref().unwrap_or("")
        );
    }
}

/// 터널을 유지해야 할 프로세스가 없는지. Linux의 클라우드 출구는 커널이 유지하므로 해당하지 않는다.
#[cfg(target_os = "linux")]
fn connection_process_missing(config: &Config, name: &str) -> bool {
    config.homes.contains_key(name) && holder::running_pid(config).is_none()
}

#[cfg(windows)]
fn connection_process_missing(_config: &Config, _name: &str) -> bool {
    net::holder_missing()
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let run = || -> Result<ExitCode, String> {
        match arguments.as_slice() {
            ["connect", name] => connect(&load_config()?, name, PathMode::Auto),
            ["connect", name, "--path", path] => {
                let mode = PathMode::parse(path).ok_or(USAGE)?;
                connect(&load_config()?, name, mode)
            }
            // 실험망 전용(lab.sh). 설정 파일을 쓰지 않는다.
            #[cfg(target_os = "linux")]
            ["peer", rest @ ..] => peer::run(rest),
            // 집 PC의 Home Agent. 설정은 HOMEVPN_AGENT_CONFIG(기본 /etc/homevpn/agent.json).
            #[cfg(target_os = "linux")]
            ["agent"] => agent::run(),
            // Agent가 정리 없이 죽은 뒤 남은 nft 표, 인터페이스, ip_forward를 되돌린다(systemd ExecStopPost).
            #[cfg(target_os = "linux")]
            ["agent", "cleanup"] => agent::cleanup(),
            // 설정, 개인키, 인증서를 읽어 보기만 한다(설치 스크립트가 서비스를 켜기 전에).
            #[cfg(target_os = "linux")]
            ["agent", "check"] => agent::check(),
            // 서울 서버의 집 중계(TURN). 사용량 파일은 처음 설치할 때 init으로 만든다.
            #[cfg(target_os = "linux")]
            ["relay", "init", usage] => relay::init(usage),
            #[cfg(target_os = "linux")]
            ["relay", rest @ ..] => relay::run(rest),
            ["disconnect"] => disconnect(&load_config()?),
            ["status"] => status(&load_config()?, false),
            ["status", "--json"] => status(&load_config()?, true),
            #[cfg(windows)]
            ["service", "install", sid] => service::install(sid),
            #[cfg(windows)]
            ["service", "uninstall"] => service::uninstall(),
            #[cfg(windows)]
            ["service", "run", sid] => service::run(sid),
            // 설치 프로그램이 부른다.
            #[cfg(windows)]
            ["service", "check"] => service::check(),
            // 서비스가 자식으로 부른다. 설정을 읽지 않고 연결과 차단을 푼다. 상태 파일은 폴더를 받았을 때만 지운다.
            #[cfg(windows)]
            ["service", "release"] => service::release_without_config(None),
            #[cfg(windows)]
            ["service", "release", state_dir] => {
                service::release_without_config(Some(Path::new(state_dir)))
            }
            // 서비스가 띄운다. 직접 실행하면 그 창과 함께 끝나 드라이버가 내려갈 수 있어 사용법에 적지 않는다.
            #[cfg(windows)]
            ["hold-driver"] => net::hold_driver(),
            _ => Err(USAGE.into()),
        }
    };
    match run() {
        Ok(code) => code,
        Err(error) => {
            log(&error);
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarding_check_rejects_connections_outside_the_tunnel() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(target) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let check = |tunnel| check_forwarding(target, tunnel, deadline, &|| false);
        assert_eq!(check(Ipv4Addr::LOCALHOST), Ok(()));
        assert!(check(Ipv4Addr::new(10, 99, 0, 1))
            .unwrap_err()
            .contains("터널 밖으로 이어짐"));
    }

    /// 차례마다 (보내기를 멈출 수 있는지, 차단이 있는지, 다시 걸 수 있는지, 쥐고 있는지). 끝날 때까지 한 일을 차례 번호와 함께 돌려준다.
    #[cfg(windows)]
    fn wait_until_safe(turns: &[(bool, bool, bool, bool)]) -> Vec<(usize, &'static str)> {
        // 차례는 차단을 처음 확인할 때 시작한다. 다시 걸었으면 한 번 더 확인한다. 보내기는 첫 확인 앞에서 멈춘다.
        let started = std::cell::Cell::new(0);
        let turn = || started.get() - 1;
        let restored = std::cell::Cell::new(None);
        let done = std::cell::RefCell::new(Vec::new());
        let note = |what| done.borrow_mut().push((turn(), what));
        let waited = keep_until_safe(
            || {
                let stopped = turns[started.get()].0;
                let what = if stopped { "멈춤" } else { "못 멈춤" };
                done.borrow_mut().push((started.get(), what));
                stopped.then_some(()).ok_or("실패".into())
            },
            || {
                restored.take().unwrap_or_else(|| {
                    started.set(started.get() + 1);
                    turns[turn()].1
                })
            },
            || {
                restored.set(Some(turns[turn()].2));
                turns[turn()].2.then_some(()).ok_or("실패")?;
                note("다시 걺");
                Ok(())
            },
            || note("내림"),
            || turns[turn()].3,
            |unblocked| {
                note(match unblocked {
                    Some(_) => "차단 없음을 알림",
                    None => "기다림을 알림",
                })
            },
            Duration::ZERO,
        );
        assert_eq!(turn() + 1, turns.len());
        assert_eq!(waited, turns.len() > 1);
        done.into_inner()
    }

    /// 보통의 해제는 기다리지 않고 아무것도 알리지 않는다. 보내기는 차단을 보기 전에 멈춘다.
    #[cfg(windows)]
    #[test]
    fn an_ordinary_close_tells_nothing() {
        assert_eq!(
            wait_until_safe(&[(true, true, true, true)]),
            [(0, "멈춤"), (0, "내림")]
        );
        assert_eq!(
            wait_until_safe(&[(true, false, true, true)]),
            [(0, "멈춤"), (0, "다시 걺"), (0, "내림")]
        );
    }

    /// 드라이버를 쥐었어도 차단을 걸 수 없으면 지우지 않고, 걸리면 지운다.
    #[cfg(windows)]
    #[test]
    fn keeps_a_held_tunnel_until_blocked() {
        assert_eq!(
            wait_until_safe(&[
                (true, false, false, true),
                (true, false, false, true),
                (true, false, true, true),
            ]),
            [
                (0, "멈춤"),
                (0, "차단 없음을 알림"),
                (2, "다시 걺"),
                (2, "내림")
            ]
        );
    }

    /// 보내기를 멈추지 못해도 차단 확인으로 이어 간다. 내리기 전에는 다시 해 보고, 내렸거나 멈췄으면 더 하지 않는다.
    #[cfg(windows)]
    #[test]
    fn a_failure_to_stop_sending_does_not_stop_the_close() {
        assert_eq!(
            wait_until_safe(&[(false, true, true, false), (false, true, true, true)]),
            [(0, "못 멈춤"), (0, "내림"), (0, "기다림을 알림")]
        );
        assert_eq!(
            wait_until_safe(&[
                (false, false, false, true),
                (true, false, false, true),
                (true, true, true, true),
            ]),
            [
                (0, "못 멈춤"),
                (0, "차단 없음을 알림"),
                (1, "멈춤"),
                (2, "내림")
            ]
        );
    }

    /// 처음에 차단을 확인하지 못했어도, 쥘 때까지 기다리지 않고 확인되는 대로 내린다. 내리기는 한 번만 한다.
    #[cfg(windows)]
    #[test]
    fn lowers_the_tunnel_before_the_driver_is_held() {
        assert_eq!(
            wait_until_safe(&[
                (true, false, false, false),
                (true, false, false, false),
                (true, true, true, false),
                (true, true, true, true),
            ]),
            [
                (0, "멈춤"),
                (0, "차단 없음을 알림"),
                (2, "내림"),
                (2, "기다림을 알림"),
            ]
        );
    }

    /// 쥐지 못한 동안 차단이 사라지면, 쥘 때까지 기다리지 않고 다시 건다.
    #[cfg(windows)]
    #[test]
    fn restores_the_block_before_the_driver_is_held() {
        assert_eq!(
            wait_until_safe(&[
                (true, true, true, false),
                (true, false, true, false),
                (true, true, true, true)
            ]),
            [
                (0, "멈춤"),
                (0, "내림"),
                (0, "기다림을 알림"),
                (1, "다시 걺")
            ]
        );
    }

    /// 내린 뒤에 쥐었어도 차단이 없으면 끝내지 않는다.
    #[cfg(windows)]
    #[test]
    fn keeps_the_tunnel_until_held_and_blocked() {
        assert_eq!(
            wait_until_safe(&[
                (true, true, true, false),
                (true, false, false, true),
                (true, true, true, false),
                (true, true, true, true),
            ]),
            [
                (0, "멈춤"),
                (0, "내림"),
                (0, "기다림을 알림"),
                (1, "차단 없음을 알림"),
                (2, "기다림을 알림"),
            ]
        );
    }

    #[cfg(windows)]
    fn seoul_config() -> Config {
        config::parse(
            r#"{"private_key_file": "k", "state_dir": "s", "connect_timeout_seconds": 5,
                "exits": {"seoul": {"endpoint": "203.0.113.10:51820",
                "public_key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
                "tunnel_address": "10.66.0.2/32", "tunnel_check_ip": "10.66.0.1",
                "dns": ["10.66.0.1"], "egress_check": "192.0.2.10:80",
                "expected_egress_ip": "203.0.113.10"}}}"#,
        )
        .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn only_a_cloud_tunnel_has_its_peers_removed() {
        let failing = || Err("실패".to_string());
        assert_eq!(
            stop_sending(&seoul_config(), "seoul", failing),
            Err("실패".into())
        );
        assert_eq!(stop_sending(&seoul_config(), "home", failing), Ok(()));
    }

    pub fn state_fixture(name: &str) -> (Config, Saved) {
        let config = Config {
            private_key_file: PathBuf::new(),
            state_dir: std::env::temp_dir().join(format!("homevpn-{name}-{}", std::process::id())),
            connect_timeout_seconds: 1,
            exits: Default::default(),
            homes: Default::default(),
        };
        fs::create_dir_all(&config.state_dir).unwrap();
        let saved = Saved {
            exit: "home".into(),
            gateway: Ipv4Addr::LOCALHOST,
            state: State::Connected,
            last_checked_unix: Some(1),
            error: None,
            path: None,
        };
        (config, saved)
    }

    /// 쓰다 만 상태 파일이 꺼짐으로 읽히면 안 된다. 어디서 잘려도, 0으로 채워져도 읽기 실패다.
    #[test]
    fn damaged_state_file_is_never_read_as_disconnected() {
        let (config, saved) = state_fixture("state");
        let text = serde_json::to_string_pretty(&saved).unwrap().into_bytes();
        let read = |bytes: &[u8]| {
            fs::write(state_path(&config), bytes).unwrap();
            load_saved(&config)
        };
        for length in 0..text.len() {
            assert!(read(&text[..length]).is_err(), "{length}바이트에서 잘림");
        }
        assert!(read(&vec![0; text.len()]).is_err());
        assert_eq!(read(&text), Ok(Some(saved)));
        fs::remove_dir_all(&config.state_dir).unwrap();

        let report = plan::unreadable("깨짐".into(), true);
        assert_eq!(report.state, State::Blocked);
        assert!(report.killswitch_active);
        let report = plan::unreadable("깨짐".into(), false);
        assert!(report.error.unwrap().contains(plan::UNPROTECTED));
    }

    /// 앞에 있는 다 쓰인 표시만 해제된 것이다. 쓰다 만 표시는 읽기 실패이고, 다른 자리의 표시는 뜻이 없다.
    #[test]
    fn only_a_complete_mark_is_read_as_released() {
        let (config, saved) = state_fixture("released");
        let path = state_path(&config);
        let text = serde_json::to_string_pretty(&saved).unwrap().into_bytes();
        for length in 1..RELEASED.len() {
            let half = [&RELEASED.as_bytes()[..length], &text[length..]].concat();
            fs::write(&path, half).unwrap();
            assert!(load_saved(&config).is_err(), "표시를 {length}바이트만 씀");
        }
        for start in 1..=text.len() {
            let elsewhere = [&text[..start], RELEASED.as_bytes(), &text[start..]].concat();
            fs::write(&path, elsewhere).unwrap();
            assert_ne!(
                load_saved(&config),
                Ok(None),
                "표시가 {start}바이트 뒤에 있음"
            );
        }
        let rest = &text[RELEASED.len()..];
        fs::write(&path, [RELEASED.as_bytes(), rest].concat()).unwrap();
        assert_eq!(load_saved(&config), Ok(None));
        fs::remove_dir_all(&config.state_dir).unwrap();
    }

    /// 표시는 파일을 비우지 않고 앞부분에만 쓴다.
    #[cfg(windows)]
    #[test]
    fn the_mark_overwrites_only_the_beginning() {
        let (config, saved) = state_fixture("mark");
        store(&config, &saved).unwrap();
        let path = state_path(&config);
        let text = fs::read(&path).unwrap();
        mark_released(&path).unwrap();
        let rest = &text[RELEASED.len()..];
        assert_eq!(
            fs::read(&path).unwrap(),
            [RELEASED.as_bytes(), rest].concat()
        );
        fs::remove_dir_all(&config.state_dir).unwrap();

        let script = include_str!("../../scripts/windows-unblock.ps1");
        assert!(script.contains(&format!("'{RELEASED}'")));
    }

    /// 지운 뒤에도 내용을 볼 수 있게 같은 파일에 이름을 하나 더 붙여 둔다.
    #[cfg(windows)]
    #[test]
    fn a_released_state_is_marked_only_where_it_is_trusted() {
        let (config, saved) = state_fixture("forget");
        let path = state_path(&config);
        let kept = config.state_dir.join("kept");
        for (trusted, refuses) in [(true, false), (false, true)] {
            store(&config, &saved).unwrap();
            fs::hard_link(&path, &kept).unwrap();
            let before = fs::read(&kept).unwrap();
            let warnings = std::cell::Cell::new(0);
            let warn = |_: &str| warnings.set(warnings.get() + 1);
            if trusted {
                forget_state(&path, |_| Ok(()), warn).unwrap();
            } else {
                // 임시 폴더는 일반 사용자가 바꿀 수 있다.
                forget_state(&path, service::check_admin_only, warn).unwrap();
            }
            assert!(!path.exists());
            assert_eq!(fs::read(&kept).unwrap() == before, refuses);
            assert_eq!(warnings.get() == 1, refuses);
            fs::remove_file(&kept).unwrap();
        }
        // 없는 파일은 알릴 것이 없다.
        let unexpected = |_: &str| panic!("없는 파일에 경고함");
        forget_state(&path, |_| Err("부르면 안 됨".into()), unexpected).unwrap();
        fs::remove_dir_all(&config.state_dir).unwrap();
    }

    /// 이 설정에는 reach_check가 없다. 거부가 빠져도 소유권을 얻기 전에 그 오류로 끝나므로 이 PC의 차단을 건드리지 않는다.
    #[cfg(windows)]
    #[test]
    fn an_untrusted_state_dir_is_refused_before_anything_changes() {
        let (mut config, _) = state_fixture("refused");
        fs::remove_dir_all(&config.state_dir).unwrap();
        config.exits = seoul_config().exits;
        let error = connect(&config, "seoul", PathMode::Auto).unwrap_err();
        assert!(error.contains("관리자만 바꿀 수 있어야"), "{error}");
        assert!(!config.state_dir.exists());
    }

    /// 상태 파일 자리에 폴더가 있으면 바꿔 넣기가 실패해 임시 파일이 남는다. 그래서 쓰는 파일이 모두 보인다.
    #[cfg(windows)]
    #[test]
    fn every_file_a_connection_writes_is_checked() {
        let (config, saved) = state_fixture("written");
        fs::create_dir(state_path(&config)).unwrap();
        assert!(store(&config, &saved).is_err());
        home::store_relay_bytes(&config, 1);
        let mut written: Vec<PathBuf> = fs::read_dir(&config.state_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        written.sort();
        let mut checked = written_paths(&config);
        checked.sort();
        assert_eq!(written, checked);
        fs::remove_dir_all(&config.state_dir).unwrap();
    }

    /// 조회의 나머지(차단 읽기)는 권한에 따라 실패할 수 있어 결과는 보지 않는다.
    #[cfg(windows)]
    #[test]
    fn status_does_not_write_the_state() {
        let (config, saved) = state_fixture("status");
        store(&config, &saved).unwrap();
        let _ = status(&config, false);
        assert_eq!(load_saved(&config), Ok(Some(saved)));
        fs::remove_dir_all(&config.state_dir).unwrap();
    }
}
