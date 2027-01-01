//! Windows에서 시스템에 실제로 적용하는 부분: WFP 차단표, WireGuardNT 터널, 터널 어댑터의 주소·경로·DNS, 상태 파일.
//! 터널은 그것을 만든 프로세스가 살아 있는 동안만 있다. 그래서 connect가 CONNECTED 뒤에도 끝나지 않고 터널을 유지하고,
//! disconnect는 이름 있는 이벤트로 그 프로세스에 끝내라고 알린다. 그 프로세스가 죽으면 터널과 터널 허용은 사라지고 차단표는 남는다.
//! 시스템을 바꾸는 명령(connect, disconnect)은 먼저 private namespace를 만들어 소유권을 얻고 프로세스가 끝날 때 놓는다.
//! 그래서 둘이 겹치지 않고, disconnect는 진행 중인 connect도 기다린다.

mod ip;
mod rules;
mod socket;
mod tunnel;
mod watch;
mod wfp;

pub use socket::{
    bind_udp, host_addresses, keep_outside_tunnel, raw_socket, readable,
    tcp_connect_outside_tunnel, RawSocket,
};

use crate::config::Exit;
use crate::plan::{Destination, INTERFACE};
use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, WinBuiltinAdministratorsSid, SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::System::Threading::{
    AddSIDToBoundaryDescriptor, ClosePrivateNamespace, CreateBoundaryDescriptorW, CreateEventW,
    CreatePrivateNamespaceW, DeleteBoundaryDescriptor, OpenEventW, OpenPrivateNamespaceW, SetEvent,
    WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE, PROCESS_SYNCHRONIZE,
};

/// 고정 GUID. 연결할 때마다 새 네트워크(프로필)로 잡히지 않게 한다.
const ADAPTER_GUID: GUID = GUID::from_u128(0x189dd6bb_52a1_4bd9_b013_efa1e822bab4);
/// 드라이버를 쥐는 어댑터. 옛 판이 띄운 프로세스가 쥐고 있을 수 있어 이름, GUID, 네임스페이스는 판이 바뀌어도 그대로 둔다. 사용자의 네트워크 연결 목록에 보일 수 있는 이름이다.
const KEPT_ADAPTER: &str = "HomeVPN Keep";
const KEPT_ADAPTER_GUID: GUID = GUID::from_u128(0x5c0e3f0a_6d7b_4c1e_9a52_3b8f1d2e7c64);
/// 관리자 SID를 경계로 둔 private namespace. 일반 사용자는 이 이름을 먼저 만들거나 열 수 없다.
const NAMESPACE: &str = "HomeVPN";
const KEEP_NAMESPACE: &str = "HomeVPN-keep";
const HELD_EVENT: &str = "HomeVPN-keep\\held";
const DISCONNECT_EVENT: &str = "HomeVPN\\disconnect";
/// SYSTEM과 관리자만 모든 권한. 기본 권한으로 두면 SYSTEM이 만든 것을 관리자가 끝내지 못한다.
const ADMIN_ONLY: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)";
/// 드라이버를 쥐지 못한 연결을 해제할 때 더 기다리는 시간. 어댑터 만들기는 실패하는 데 약 15초 걸리므로 한 번 더 해 볼 수 있다.
const HOLD_WAIT: Duration = Duration::from_secs(20);
/// 쥐지 못한 프로세스가 연결이 시작되기를 기다리는 시간.
const HOLD_IDLE: Duration = Duration::from_secs(60);
/// 서비스가 띄운 연결 프로세스에만 있는 환경 변수. 이 연결에는 드라이버를 쥐는 프로세스가 있어야 한다.
pub const STARTED_BY_SERVICE: &str = "HOMEVPN_STARTED_BY_SERVICE";
pub const DRIVER_NOT_HELD: &str = "WireGuard 드라이버를 안전하게 내리지 못해 해제를 멈춤. 차단은 유지됨. 앱에서 다시 해제하고, 그래도 안 되면 PC를 다시 시작한 뒤 해제할 것";
/// 차단이 없거나 확인하지 못해 터널을 지우지 않았다. 지금 막혀 있다고도, 다시 시작한 뒤 막혀 있다고도 말할 수 없다.
pub const BLOCK_NOT_CONFIRMED: &str = "차단을 확인하지 못해 해제를 멈춤. 일부가 보호되지 않을 수 있음. 잠시 뒤 다시 해제하고, 그래도 안 되면 PC를 다시 시작할 것(다시 시작하면 인터넷이 보호 없이 열릴 수 있음)";

/// 터널과 그 허용 필터. 필드는 적힌 순서로 놓이므로 허용이 먼저 사라진다.
struct Tunnel {
    permit: Option<wfp::TunnelPermit>,
    adapter: tunnel::Adapter,
}

static TUNNEL: Mutex<Option<Tunnel>> = Mutex::new(None);
/// TUNNEL과 함께 잠글 때는 이것을 먼저 잠근다.
static HOME_PERMITS: Mutex<Option<wfp::HomePermits>> = Mutex::new(None);
/// 끝내기로 했으니 차단을 감시하지 말라는 표시. 다시 내리지 않는다.
static WATCH_OFF: AtomicBool = AtomicBool::new(false);
/// 차단만 다시 걸고 허용을 다 넣지 못했다는 표시. 두 잠금을 쥔 채 바꾼다.
static PERMITS_OWED: AtomicBool = AtomicBool::new(false);
/// 이 연결에서 차단의 감시와 되돌리기가 적은 줄 수.
static WATCH_LINES: AtomicUsize = AtomicUsize::new(0);
/// 소유권을 얻은 뒤 만든 이벤트. 이것도 네임스페이스도 닫지 않는다. 프로세스가 끝날 때 닫혀야 다음 명령이
/// 상태 파일 쓰기까지 끝난 것으로 볼 수 있다.
static DISCONNECT: OnceLock<OwnedHandle> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn tunnel() -> MutexGuard<'static, Option<Tunnel>> {
    lock(&TUNNEL)
}

/// Win32에 넘기는 NUL로 끝나는 UTF-16 문자열.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn os_error(call: &str, error: std::io::Error) -> String {
    if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
        return format!("{call} 실패: 관리자 권한 필요");
    }
    format!("{call} 실패: {error}")
}

fn last_error() -> std::io::Error {
    std::io::Error::last_os_error()
}

fn is_code(error: &std::io::Error, codes: &[u32]) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| codes.contains(&(code as u32)))
}

/// 관리자 그룹 SID를 넣은 경계로 네임스페이스를 만들거나 연다. 안쪽 Err는 그 호출의 오류다.
fn with_boundary(
    name: &str,
    call: impl FnOnce(*const std::ffi::c_void) -> HANDLE,
) -> Result<Result<HANDLE, std::io::Error>, String> {
    // SID의 최대 크기는 68바이트(SECURITY_MAX_SID_SIZE)이고 4바이트 정렬이 필요하다.
    let mut sid = [0u32; 17];
    let mut size = size_of_val(&sid) as u32;
    let sid: *mut std::ffi::c_void = sid.as_mut_ptr().cast();
    unsafe {
        if CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            std::ptr::null_mut(),
            sid,
            &mut size,
        ) == 0
        {
            return Err(os_error("CreateWellKnownSid", last_error()));
        }
        let mut boundary = CreateBoundaryDescriptorW(wide(name).as_ptr(), 0);
        if boundary.is_null() {
            return Err(os_error("CreateBoundaryDescriptorW", last_error()));
        }
        if AddSIDToBoundaryDescriptor(&mut boundary, sid) == 0 {
            let error = os_error("AddSIDToBoundaryDescriptor", last_error());
            DeleteBoundaryDescriptor(boundary);
            return Err(error);
        }
        let handle = call(boundary);
        let error = last_error();
        DeleteBoundaryDescriptor(boundary);
        Ok(if handle.is_null() {
            Err(error)
        } else {
            Ok(handle)
        })
    }
}

fn admin_only() -> Result<SECURITY_ATTRIBUTES, String> {
    security_attributes(ADMIN_ONLY)
}

/// SDDL로 만든 보안 속성. 풀지 않는다(disconnect가 기다리며 되풀이해도 한 번에 수십 바이트이고, 서비스는 한 번만 부른다).
pub fn security_attributes(sddl: &str) -> Result<SECURITY_ATTRIBUTES, String> {
    let mut descriptor = std::ptr::null_mut();
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(os_error("보안 설명자 만들기", last_error()));
    }
    Ok(SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    })
}

/// 이 이름을 차지하면 true, 다른 프로세스가 가지고 있으면 false. 핸들은 프로세스가 끝날 때 닫힌다.
fn create_namespace(name: &str, security: &SECURITY_ATTRIBUTES) -> Result<bool, String> {
    let namespace = with_boundary(name, |boundary| unsafe {
        CreatePrivateNamespaceW(security, boundary, wide(name).as_ptr())
    })?;
    match namespace {
        Ok(_) => Ok(true),
        Err(error) if is_code(&error, &[ERROR_ALREADY_EXISTS]) => Ok(false),
        Err(error) => Err(os_error("CreatePrivateNamespaceW", error)),
    }
}

/// 소유권을 얻으면 true, 다른 homevpn이 쥐고 있으면 false.
fn claim() -> Result<bool, String> {
    let security = admin_only()?;
    if !create_namespace(NAMESPACE, &security)? {
        return Ok(false);
    }
    let event = unsafe { CreateEventW(&security, 1, 0, wide(DISCONNECT_EVENT).as_ptr()) };
    if event.is_null() {
        return Err(os_error("CreateEventW", last_error()));
    }
    DISCONNECT
        .set(unsafe { OwnedHandle::from_raw_handle(event) })
        .map_err(|_| "이 프로세스가 이미 소유권을 가지고 있음".to_string())?;
    Ok(true)
}

/// 소유한 프로세스가 있으면 그 네임스페이스를 연 채로 work를 부른다. 없으면 None.
/// 바로 닫는다. 열어 두면 다음 명령이 이미 있는 것으로 볼 수 있다.
fn with_holder<T>(work: impl FnOnce() -> T) -> Result<Option<T>, String> {
    with_namespace(NAMESPACE, work)
}

fn with_namespace<T>(name: &str, work: impl FnOnce() -> T) -> Result<Option<T>, String> {
    let namespace = with_boundary(name, |boundary| unsafe {
        OpenPrivateNamespaceW(boundary, wide(name).as_ptr())
    })?;
    let namespace = match namespace {
        Ok(namespace) => namespace,
        Err(error) if is_code(&error, &[ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]) => {
            return Ok(None)
        }
        Err(error) => return Err(os_error("OpenPrivateNamespaceW", error)),
    };
    let result = work();
    unsafe { ClosePrivateNamespace(namespace, 0) };
    Ok(Some(result))
}

/// connect나 disconnect를 하고 있는 프로세스가 없다고 확인했는지. 확인하지 못하면(권한 등) false.
pub fn holder_missing() -> bool {
    holder_present() == Ok(false)
}

/// connect나 disconnect를 하고 있는 프로세스가 있는지. 없는 것과 확인하지 못한 것을 가른다.
pub fn holder_present() -> Result<bool, String> {
    with_holder(|| ()).map(|found| found.is_some())
}

pub fn temporary_path(path: &Path) -> std::path::PathBuf {
    path.with_extension("tmp")
}

/// 임시 파일에 쓰고 디스크에 내린 뒤 이름을 바꾼다. std의 rename은 Windows에서 기존 파일을 바꿔 넣는다.
/// 디렉터리는 std로 fsync할 수 없다. 권한은 디렉터리에서 물려받는다(상태 파일에는 비밀값이 없다).
pub fn write_private_durable(directory: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = temporary_path(path);
    fs::create_dir_all(directory)?;
    let mut file = fs::File::create(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

pub fn apply_killswitch(exit: &Exit) -> Result<(), String> {
    let rules = rules::killswitch_rules(exit.endpoint);
    wfp::apply(&rules)?;
    watch_killswitch(rules);
    Ok(())
}

/// 이 프로세스가 건 차단을 끝내기 전까지 감시한다. 사라지면 rules로 다시 걸고, 있었던 허용을 다시 넣는다.
fn watch_killswitch(rules: Vec<rules::Rule>) {
    static STARTED: Once = Once::new();
    let turn = move || {
        watch::turn(
            &WATCH_OFF,
            &PERMITS_OWED,
            wfp::present,
            || (lock(&HOME_PERMITS), tunnel()),
            |(permits, tunnel), step| match step {
                watch::Step::Block => wfp::apply_quietly(&rules).map(drop),
                watch::Step::TunnelPermit => renew_tunnel_permit(tunnel.as_ref()),
                watch::Step::HomePermits => {
                    permits.as_ref().map_or(Ok(()), |permits| permits.renew())
                }
            },
            watch_note,
        )
    };
    STARTED.call_once(|| {
        let watching = std::thread::Builder::new()
            .spawn(move || watch::run(&WATCH_OFF, watch::INTERVAL, turn, watch_note, crate::log));
        if let Err(error) = watching {
            crate::log(&format!(
                "감시를 시작하지 못함({error}). 차단이 사라져도 스스로 다시 걸지 않음"
            ));
        }
    });
}

fn watch_note(text: &str) {
    watch::note(&WATCH_LINES, text, |line| {
        crate::log(&format!("감시: {line}"))
    });
}

/// 터널을 내리기 전에 부른다. 되돌리는 중이면 그것은 끝까지 하고, 부르는 쪽이 터널의 잠금을 얻을 때 기다리게 된다.
pub fn stop_watching() {
    WATCH_OFF.store(true, Ordering::SeqCst);
}

/// 있었던 터널 허용만 다시 넣는다.
fn renew_tunnel_permit(tunnel: Option<&Tunnel>) -> Result<(), String> {
    tunnel
        .and_then(|tunnel| tunnel.permit.as_ref())
        .map_or(Ok(()), |permit| permit.renew())
}

/// 집 출구가 나갈 수 있는 곳을 destinations로 바꾼다. 처음 부를 때 차단표를 건다. 영구 차단표에는 바깥 허용을 두지 않으므로
/// 프로세스가 죽거나 재부팅하면 허용만 사라진다. 바꾸지 못하면 이전 단계의 허용도 거둔다.
pub fn apply_home_killswitch(destinations: &[Destination]) -> Result<(), String> {
    let mut permits = lock(&HOME_PERMITS);
    let current = permits.take();
    let tunnel = tunnel();
    // 이미 걸었으면(다음 단계, 복구) 차단이 사라졌을 때만 다시 건다. 차단이 없거나 확인하지 못했는데 허용만 여는 일이 없게 한다.
    if tunnel.is_some() || current.is_some() {
        let act = |step| match step {
            watch::Step::Block => wfp::apply_quietly(&rules::base_rules()).map(drop),
            watch::Step::TunnelPermit => renew_tunnel_permit(tunnel.as_ref()),
            // 바로 아래에서 새 허용을 넣는다.
            watch::Step::HomePermits => Ok(()),
        };
        // 감시가 되돌린 것과 기록에서 갈린다.
        let note = |text: &str| watch_note(&format!("연결 단계에서 {text}"));
        watch::repair(&PERMITS_OWED, wfp::present, act, note)?;
    } else {
        let rules = rules::base_rules();
        wfp::apply(&rules)?;
        watch_killswitch(rules);
    }
    let mut current = match current {
        Some(current) => current,
        None => wfp::HomePermits::open()?,
    };
    current.replace(rules::home_rules(destinations))?;
    *permits = Some(current);
    Ok(())
}

/// 바깥 허용이 없는 차단표를 다시 건다. 해제가 드라이버를 기다리는 동안 매초 부를 수 있어 저장했다는 글은 적지 않는다. 터널 허용도 함께 지우므로 터널을 내렸거나 곧 내릴 때만 부른다.
pub fn restore_home_killswitch() -> Result<(), String> {
    wfp::apply_quietly(&rules::base_rules()).map(drop)
}

/// 재부팅 뒤에도 영구 필터는 남지만, 다른 프로그램이 지웠을 수 있어 보고 전에 실제로 확인한다.
/// 확인하지 못하면 없는 것으로 본다. 틀려도 "보호되지 않음" 쪽으로 틀린다. 화면에 알릴 때는 `killswitch_state`를 쓴다.
pub fn killswitch_present() -> bool {
    wfp::present().unwrap_or(false)
}

/// 차단이 걸린 것을 확인한 뒤에만 then을 한다. 다른 프로그램이 지웠으면 다시 걸고, 그래도 없으면 까닭을 돌려주고 하지 않는다.
pub fn when_blocked<T>(
    blocked: impl Fn() -> bool,
    restore: impl FnOnce() -> Result<(), String>,
    then: impl FnOnce() -> T,
) -> Result<T, String> {
    // 감시와 따로 센다. 감시가 다 썼어도 여기의 첫 줄은 남아야 한다.
    static LINES: AtomicUsize = AtomicUsize::new(0);
    let note = |text: &str| watch::note(&LINES, text, crate::log);
    when_blocked_noting(blocked, restore, then, note)
}

/// 해제가 기다리는 동안 매초 부를 수 있어 note는 적는 줄 수를 제한한다.
fn when_blocked_noting<T>(
    blocked: impl Fn() -> bool,
    restore: impl FnOnce() -> Result<(), String>,
    then: impl FnOnce() -> T,
    note: impl Fn(&str),
) -> Result<T, String> {
    if blocked() {
        return Ok(then());
    }
    let restored = restore();
    if !blocked() {
        return Err(restored
            .err()
            .unwrap_or_else(|| "다시 걸었지만 확인되지 않음".into()));
    }
    note("차단이 없거나 확인하지 못해 다시 걸었음. 그 사이 보호되지 않았을 수 있음");
    // 차단은 걸었지만 디스크에 저장하지 못한 것이다.
    if let Err(error) = restored {
        note(&error);
    }
    Ok(then())
}

/// 없는 것과 확인하지 못한 것을 가른다.
pub fn killswitch_state() -> Result<bool, String> {
    wfp::present().map_err(|error| format!("차단을 확인하지 못함: {error}"))
}

/// 해제로 지울 것이 남았는지. 보호되는지는 `killswitch_state`로 본다.
pub fn killswitch_leftover() -> Result<bool, String> {
    wfp::leftover().map_err(|error| format!("차단을 확인하지 못함: {error}"))
}

/// 없어도 성공한다. 앱이 만든 provider, sublayer, 필터만 지운다.
pub fn remove_killswitch() -> Result<(), String> {
    wfp::remove()
}

/// 지금의 차단 설정(푼 것도)을 디스크에 저장한다. remove_killswitch는 저장하지 못해도 성공하므로 확실해야 하는 쪽이 부른다.
pub fn save_killswitch() -> Result<(), String> {
    wfp::flush().map(|_| ())
}

/// 다른 connect가 이미 있으면 그 터널과 차단표를 건드리지 않고 거부한다.
pub fn claim_connection() -> Result<(), String> {
    if claim()? {
        return Ok(());
    }
    Err(
        "다른 homevpn이 연결 중이거나, 터널을 유지하거나, 해제하고 있음. homevpn status로 확인하고, 끊으려면 homevpn disconnect"
            .into(),
    )
}

/// 연결하는 동안 disconnect가 요청됐는지. 그랬다면 CONNECTED로 기록하지 않고 끝낸다.
pub fn disconnect_requested() -> bool {
    DISCONNECT.get().is_some_and(|event| unsafe {
        WaitForSingleObject(event.as_raw_handle(), 0) == WAIT_OBJECT_0
    })
}

/// 어댑터를 만들고 설정한 뒤, 터널 허용을 더하고 올린다. 주소, MTU, DNS는 이 어댑터에만 넣는다.
/// 중간에 실패해도 어댑터는 남는다. 부르는 쪽이 close_tunnel로 지운다(그 위의 주소, DNS도 함께).
pub fn setup_tunnel(exit: &Exit, private_key: &[u8; 32]) -> Result<(), String> {
    let adapter = tunnel::Adapter::create(INTERFACE, &ADAPTER_GUID)?;
    let mut tunnel = tunnel();
    let Tunnel { permit, adapter } = tunnel.insert(Tunnel {
        permit: None,
        adapter,
    });
    adapter.configure(exit, private_key)?;
    let luid = adapter.luid();
    *permit = Some(wfp::TunnelPermit::add(luid)?);
    adapter.up()?;
    ip::set_address(luid, exit.tunnel_address, exit.tunnel_prefix)?;
    ip::set_mtu_and_metric(luid)?;
    ip::set_dns(luid, &exit.dns)
}

/// 연결의 어댑터가 살아 있고, 쥐는 프로세스가 있지만 아직 쥐지 못했는지.
fn hold_pending() -> bool {
    tunnel::present(&ADAPTER_GUID) != Some(false) && matches!(driver_holder(), Ok(Some(false)))
}

/// 연결 프로세스가 자기 어댑터를 바로 지울지. 명령줄로만 연결했으면 쥐는 프로세스가 없는 것이 보통이라 전처럼 지운다.
/// 서비스가 띄운 연결에서 없으면 사라진 것이다. 확인하지 못해도 쥐지 못한 것으로 본다.
fn may_remove_now(holder: &Result<Option<bool>, String>, by_service: bool) -> bool {
    match holder {
        Ok(Some(held)) => *held,
        Ok(None) => !by_service,
        Err(_) => false,
    }
}

/// 연결의 어댑터가 살아 있고 드라이버를 쥔 프로세스가 없는지. 이때 연결 프로세스를 끝내면 드라이버가 내려간다.
/// 어댑터를 확인하지 못하면 살아 있는 것으로 본다.
pub fn tunnel_holds_driver_alone() -> bool {
    tunnel::present(&ADAPTER_GUID) != Some(false) && !matches!(driver_holder(), Ok(Some(true)))
}

/// 이 프로세스가 만든 터널이 있는지.
pub fn has_tunnel() -> bool {
    tunnel().is_some()
}

/// 이 프로세스가 지금 터널을 지우면 드라이버가 내려가는지.
pub fn tunnel_unheld() -> bool {
    let by_service = std::env::var_os(STARTED_BY_SERVICE).is_some();
    tunnel().is_some() && !may_remove_now(&driver_holder(), by_service)
}

/// 어댑터와 경로는 두고 피어만 뺀다. 터널로 간 것은 보낼 곳이 없어 버려진다. 평문으로 바뀌지 않으므로 차단을 보기 전에 불러도 된다.
pub fn remove_peers() -> Result<(), String> {
    tunnel()
        .as_ref()
        .map_or(Ok(()), |tunnel| tunnel.adapter.remove_peers())
}

/// 어댑터는 두고 트래픽만 끊는다. 차단이 걸린 것을 확인한 뒤에만 부른다. 차단이 없으면 터널로 가던 것이 평문으로 나간다.
pub fn lower_tunnel() {
    lock(&HOME_PERMITS).take();
    if let Some(tunnel) = tunnel().as_mut() {
        // 허용이 없으면 어댑터를 내리지 못해도 터널로 나가지 않는다.
        tunnel.permit = None;
        if let Err(error) = tunnel.adapter.down() {
            crate::log(&error);
        }
    }
}

/// 마지막 어댑터가 사라져 드라이버(WireGuardNT 1.1)가 내려가는 순간 Windows가 멈출 수 있다. 쓰지 않는 어댑터 하나를
/// Windows가 끝날 때까지 쥐어 내려가지 않게 한다. 서비스가 띄우고, 서비스가 멈추거나 지워져도 남는다.
/// SYSTEM으로 늘 떠 있으므로 아무 입력도 받지 않는다. 주소와 키를 넣지 않고 올리지도 않는다.
pub fn hold_driver() -> Result<ExitCode, String> {
    let security = admin_only()?;
    if !create_namespace(KEEP_NAMESPACE, &security)? {
        return Ok(ExitCode::SUCCESS);
    }
    // 어댑터보다 먼저 만든다. 쥔 뒤에 실패해 끝나면 그때 드라이버가 내려간다.
    let held = unsafe { CreateEventW(&security, 1, 0, wide(HELD_EVENT).as_ptr()) };
    if held.is_null() {
        return Err(os_error("CreateEventW", last_error()));
    }
    let _adapter = loop {
        match tunnel::Adapter::create(KEPT_ADAPTER, &KEPT_ADAPTER_GUID) {
            Ok(adapter) => break adapter,
            Err(error) => wait_for_tunnel(error)?,
        }
    };
    unsafe { SetEvent(held) };
    loop {
        std::thread::park();
    }
}

/// 다시 쥐어 볼 수 있을 때까지 기다린다. 다른 어댑터가 없을 때 되풀이하면 실패할 때마다 드라이버가 내려갈 수 있어
/// 연결의 어댑터가 살아 있을 때만 한다. 연결 프로세스가 없으면 error로 끝난다. 다음 연결 때 서비스가 다시 띄운다.
fn wait_for_tunnel(error: String) -> Result<(), String> {
    let failed = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if tunnel::present(&ADAPTER_GUID) == Some(true) {
            return Ok(());
        }
        if failed.elapsed() >= HOLD_IDLE && holder_missing() {
            return Err(error);
        }
    }
}

/// 드라이버를 쥐는 프로세스가 있으면 이미 쥐었는지. 없으면 None.
pub fn driver_holder() -> Result<Option<bool>, String> {
    with_namespace(KEEP_NAMESPACE, || {
        let event = unsafe { OpenEventW(PROCESS_SYNCHRONIZE, 0, wide(HELD_EVENT).as_ptr()) };
        if event.is_null() {
            return false;
        }
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        unsafe { WaitForSingleObject(event.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    })
}

/// 쥐던 프로세스가 끝나고 남은 어댑터의 등록을 지운다. 그 프로세스가 있으면 건드리지 않고 false(지우면 드라이버가 내려간다).
/// 이름을 차지한 채 지워, 막 뜨는 프로세스가 만든 어댑터를 지우는 일이 없다.
pub fn forget_kept_adapter() -> Result<bool, String> {
    if !create_namespace(KEEP_NAMESPACE, &admin_only()?)? {
        return Ok(false);
    }
    tunnel::remove_leftover(&KEPT_ADAPTER_GUID).map(|()| true)
}

/// 피어를 지우고 다시 넣는다. 같은 피어라도 이전 핸드셰이크 기록이 사라져 새 핸드셰이크를 하게 된다(가상 머신에서 확인).
/// 연결 확인이 이름 풀이를 보지 않으므로 DNS도 다시 넣는다.
pub fn set_peer(exit: &Exit, private_key: &[u8; 32]) -> Result<(), String> {
    let tunnel = tunnel();
    let adapter = &tunnel.as_ref().ok_or("터널 어댑터가 없음")?.adapter;
    adapter.configure(exit, private_key)?;
    ip::set_dns(adapter.luid(), &exit.dns)
}

/// 터널 어댑터에 전체 IPv4 경로를 둔다. WireGuardNT가 게이트웨이로 가는 자기 패킷이 터널로 되돌아가지 않게 경로를 고르므로
/// 게이트웨이 주소의 예외 경로는 두지 않는다.
pub fn setup_routing(_gateway: Option<Ipv4Addr>) -> Result<(), String> {
    let luid = tunnel()
        .as_ref()
        .map(|tunnel| tunnel.adapter.luid())
        .ok_or("터널 어댑터가 없음")?;
    ip::add_full_tunnel_routes(luid)
}

/// 경로는 터널 어댑터에만 있어서 어댑터가 지워지면 함께 사라진다.
pub fn remove_routing(_gateway: Option<Ipv4Addr>) {}

/// 이 프로세스가 쥔 터널과 집 출구의 허용을 놓는다. 다른 프로세스의 터널은 stop_holder로 끝낸다.
pub fn remove_tunnel() -> Result<(), String> {
    lock(&HOME_PERMITS).take();
    tunnel().take();
    Ok(())
}

/// CONNECTED 뒤 disconnect 요청이 올 때까지 기다린다. 실패해도 부르는 쪽은 터널을 내린다(차단표는 남는다).
pub fn hold_until_disconnect() -> Result<(), String> {
    let event = DISCONNECT.get().ok_or("disconnect 이벤트가 없음")?;
    let result = unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) };
    if result != WAIT_OBJECT_0 {
        return Err(format!(
            "disconnect 기다리기 실패({result}): {}. 터널을 내렸고 차단표는 남음",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// with_holder 안에서만 부른다. 소유자가 아직 이벤트를 만들기 전이거나 막 끝났으면 이벤트가 없다. 다음 차례에 다시 본다.
fn request_disconnect() -> Result<(), String> {
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, wide(DISCONNECT_EVENT).as_ptr()) };
    if event.is_null() {
        let error = last_error();
        if is_code(&error, &[ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]) {
            return Ok(());
        }
        return Err(os_error("OpenEventW", error));
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(os_error("SetEvent", last_error()));
    }
    Ok(())
}

/// 터널을 유지하는 connect 프로세스에 끝내라고 알리고, 끝나면 소유권을 넘겨받는다. 그 뒤로 이 프로세스가 끝날 때까지
/// 새 connect는 거부되므로 정리하는 동안 새 차단표를 지우는 일이 없다. 끝나지 않으면 실패해 차단표를 남긴다.
/// 연결 중인 connect는 검증을 마친 뒤에야 끝나므로 `timeout`은 연결 제한 시간보다 길어야 한다.
/// 드라이버를 쥐지 못한 연결은 쥘 때까지 끝나지 않으므로 HOLD_WAIT만큼 더 기다린다.
pub fn stop_holder(timeout: Duration) -> Result<(), String> {
    let released = || {
        let claimed = claim()?;
        if !claimed {
            with_holder(request_disconnect)?.transpose()?;
        }
        Ok(claimed)
    };
    wait_released(
        timeout,
        HOLD_WAIT,
        released,
        hold_pending,
        killswitch_present,
        tunnel_holds_driver_alone,
    )
}

/// 기다리는 동안 한 번이라도 드라이버를 쥐지 못한 것을 보면 extra만큼 더 기다린다. 그 뒤에 쥐어도 늘린 한도는 그대로 둔다.
/// 연결 프로세스는 쥔 것을 본 뒤에야 정리하고 끝난다.
fn wait_released(
    timeout: Duration,
    extra: Duration,
    mut released: impl FnMut() -> Result<bool, String>,
    pending: impl Fn() -> bool,
    blocked: impl Fn() -> bool,
    alone: impl Fn() -> bool,
) -> Result<(), String> {
    let started = Instant::now();
    let mut limit = timeout;
    while !released()? {
        if limit == timeout && pending() {
            limit += extra;
        }
        if started.elapsed() >= limit {
            // 보호되지 않을 수 있다는 것이 더 급하므로 먼저 본다.
            if !blocked() {
                return Err(BLOCK_NOT_CONFIRMED.into());
            }
            if alone() {
                return Err(DRIVER_NOT_HELD.into());
            }
            return Err(
                "터널을 유지하는 connect 프로세스가 끝나지 않음(차단표는 유지). 해제 요청은 전달했으니 잠시 뒤 다시 homevpn disconnect"
                    .into(),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// 이 프로세스가 쥔 터널이 있으면 그것을, 없으면(status) 이름으로 연 어댑터를 본다. 어댑터가 없으면 false.
/// 연결 프로세스가 없으면 터널도 없으므로 wireguard.dll을 부르지 않는다. 어댑터 열기에는 시간 제한이 없고,
/// 죽은 프로세스가 남긴 장치를 정리하기도 해서 조회가 시스템을 바꾼다.
pub fn handshake_done(exit: &Exit) -> Result<bool, String> {
    if let Some(tunnel) = tunnel().as_ref() {
        return tunnel.adapter.handshake_done(&exit.public_key);
    }
    if holder_missing() {
        return Ok(false);
    }
    match tunnel::Adapter::open(INTERFACE)? {
        Some(adapter) => adapter.handshake_done(&exit.public_key),
        None => Ok(false),
    }
}

/// 터널의 WireGuard가 듣는 UDP 포트. 어댑터가 루프백에서 온 데이터그램의 출처를 확인하는 데 쓴다.
pub fn tunnel_listen_port() -> Result<u16, String> {
    tunnel()
        .as_ref()
        .ok_or("터널 어댑터가 없음")?
        .adapter
        .listen_port()
}

/// Windows ping은 "대상 호스트에 연결할 수 없음" 응답에도 종료 코드 0을 낼 수 있어 응답 줄(TTL=)로 판정한다.
pub fn ping(address: Ipv4Addr) -> bool {
    Command::new("ping")
        .args(["-n", "1", "-w", "1000", &address.to_string()])
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("TTL="))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_the_tunnel_only_when_held_or_without_the_service() {
        for by_service in [true, false] {
            assert!(may_remove_now(&Ok(Some(true)), by_service));
            assert!(!may_remove_now(&Ok(Some(false)), by_service));
            assert!(!may_remove_now(&Err("확인 실패".into()), by_service));
        }
        assert!(may_remove_now(&Ok(None), false));
        assert!(!may_remove_now(&Ok(None), true));
    }

    /// (처음 차단이 있는지, 다시 걸기의 결과, 다시 건 뒤 차단이 있는지) -> 한 일의 차례. 다시 걸기의 결과가 아니라 차단을 보고 정한다.
    #[test]
    fn acts_only_after_the_block_is_confirmed() {
        let failed = || Err("실패".to_string());
        for (present, restored, after, expected) in [
            (true, Ok(()), true, &["함"][..]),
            (false, Ok(()), true, &["다시 걺", "함"][..]),
            // 걸었지만 디스크에 저장하지 못함
            (false, failed(), true, &["다시 걺", "함"][..]),
            (false, failed(), false, &["다시 걺"][..]),
            (false, Ok(()), false, &["다시 걺"][..]),
        ] {
            let blocked = std::cell::Cell::new(present);
            let done = std::cell::RefCell::new(Vec::new());
            let result = when_blocked(
                || blocked.get(),
                || {
                    done.borrow_mut().push("다시 걺");
                    blocked.set(after);
                    restored
                },
                || done.borrow_mut().push("함"),
            );
            assert_eq!(done.into_inner(), expected);
            assert_eq!(result.is_ok(), expected.contains(&"함"));
            assert_ne!(result, Err(String::new()));
        }
    }

    /// 매초 지워져도 첫 줄은 남고 한도에서 멈춘다.
    #[test]
    fn repeated_restores_stop_noting() {
        let written = AtomicUsize::new(0);
        let lines = std::cell::RefCell::new(Vec::new());
        let note = |text: &str| {
            watch::note(&written, text, |line| {
                lines.borrow_mut().push(line.to_string())
            })
        };
        for _ in 0..1000 {
            let blocked = std::cell::Cell::new(false);
            let restore = || {
                blocked.set(true);
                Err("저장 실패".to_string())
            };
            let result = when_blocked_noting(|| blocked.get(), restore, || (), note);
            assert_eq!(result, Ok(()));
        }
        let lines = lines.into_inner();
        assert!(lines[0].contains("다시 걸었음"));
        assert_eq!(lines[1], "저장 실패");
        assert!(lines.last().unwrap().contains("더 적지 않음"));
        assert_eq!(lines.len(), 201);
    }

    fn release(held_at: u64, released_at: u64, blocked: bool, alone: bool) -> Result<(), String> {
        let started = Instant::now();
        let passed = |at| started.elapsed() >= Duration::from_millis(at);
        wait_released(
            Duration::from_millis(500),
            Duration::from_millis(1000),
            || Ok(passed(released_at)),
            || !passed(held_at),
            || blocked,
            || alone,
        )
    }

    /// 한도 직전에 쥐어도, 한도를 넘겨 쥐어도 연결 프로세스가 정리하고 끝날 때까지 기다린다.
    #[test]
    fn waits_longer_once_the_driver_was_not_held() {
        assert_eq!(release(350, 800, true, false), Ok(()));
        assert_eq!(release(700, 1000, true, false), Ok(()));
        let never = u64::MAX;
        assert_eq!(
            release(never, never, true, true),
            Err(DRIVER_NOT_HELD.into())
        );
        for alone in [true, false] {
            assert_eq!(
                release(0, never, false, alone),
                Err(BLOCK_NOT_CONFIRMED.into())
            );
        }
        let started = Instant::now();
        assert_ne!(release(0, never, true, false), Err(DRIVER_NOT_HELD.into()));
        assert!(started.elapsed() < Duration::from_millis(1000));
    }
}
