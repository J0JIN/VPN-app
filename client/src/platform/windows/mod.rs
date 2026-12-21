//! Windows에서 시스템에 실제로 적용하는 부분: WFP 차단표, WireGuardNT 터널, 터널 어댑터의 주소·경로·DNS, 상태 파일.
//! 터널은 그것을 만든 프로세스가 살아 있는 동안만 있다. 그래서 connect가 CONNECTED 뒤에도 끝나지 않고 터널을 유지하고,
//! disconnect는 이름 있는 이벤트로 그 프로세스에 끝내라고 알린다. 그 프로세스가 죽으면 터널은 사라지고 차단표는 남는다.

mod ip;
mod rules;
mod tunnel;
mod wfp;

use crate::config::Exit;
use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
    SYNCHRONIZATION_SYNCHRONIZE,
};

const ADAPTER_NAME: &str = "HomeVPN";
/// 고정 GUID. 연결할 때마다 새 네트워크(프로필)로 잡히지 않게 한다.
const ADAPTER_GUID: GUID = GUID::from_u128(0x189dd6bb_52a1_4bd9_b013_efa1e822bab4);
/// Global 이름 공간이라 관리자 권한이 있어야 만들 수 있다. 만든 프로세스의 기본 권한을 따른다.
const DISCONNECT_EVENT: &str = "Global\\HomeVPN-disconnect";
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

struct Held {
    /// 먼저 놓여 어댑터가 지워진 뒤에 이벤트가 닫힌다. disconnect는 이벤트가 사라지는 것을 끝으로 본다.
    adapter: tunnel::Adapter,
    disconnect: OwnedHandle,
}

static HELD: Mutex<Option<Held>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<Held>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn event_name() -> Vec<u16> {
    DISCONNECT_EVENT.encode_utf16().chain([0]).collect()
}

fn open_event(access: u32) -> Option<OwnedHandle> {
    let handle = unsafe { OpenEventW(access, 0, event_name().as_ptr()) };
    (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// 임시 파일에 쓰고 디스크에 내린 뒤 이름을 바꾼다. std의 rename은 Windows에서 기존 파일을 바꿔 넣는다.
/// 디렉터리는 std로 fsync할 수 없다. 권한은 디렉터리에서 물려받는다(상태 파일에는 비밀값이 없다).
pub fn write_private_durable(directory: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::create_dir_all(directory)?;
    let mut file = fs::File::create(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

pub fn apply_killswitch(exit: &Exit) -> Result<(), String> {
    wfp::apply(&rules::killswitch_rules(exit.endpoint, None))
}

/// 재부팅 뒤에도 영구 필터는 남지만, 다른 프로그램이 지웠을 수 있어 보고 전에 실제로 확인한다.
pub fn killswitch_present() -> bool {
    wfp::present()
}

/// 없어도 성공한다. 앱이 만든 provider, sublayer, 필터만 지운다.
pub fn remove_killswitch() -> Result<(), String> {
    wfp::remove()
}

/// 터널을 유지하는 다른 connect 프로세스가 있으면 거부한다. 그 터널과 차단표를 건드리지 않기 위해서다.
pub fn refuse_if_held() -> Result<(), String> {
    if open_event(SYNCHRONIZATION_SYNCHRONIZE).is_some() {
        return Err(
            "다른 homevpn connect 프로세스가 터널을 유지하고 있음. homevpn status로 확인하고, 끊으려면 homevpn disconnect"
                .into(),
        );
    }
    Ok(())
}

/// 어댑터를 만들고 설정한 뒤, 터널 허용을 더한 차단표로 바꾸고 올린다. 주소, MTU, DNS는 이 어댑터에만 넣는다.
/// 중간에 실패하면 어댑터가 놓이며 지워진다(그 위의 주소, DNS도 함께).
pub fn setup_tunnel(exit: &Exit, private_key: &[u8; 32]) -> Result<(), String> {
    let adapter = tunnel::Adapter::create(ADAPTER_NAME, &ADAPTER_GUID)?;
    adapter.configure(exit, private_key)?;
    let luid = adapter.luid();
    // 이전 차단표를 지우고 다시 거는 것이 한 트랜잭션이라 그 사이에 빈틈이 없다.
    wfp::apply(&rules::killswitch_rules(exit.endpoint, Some(luid)))?;
    adapter.up()?;
    ip::set_address(luid, exit.tunnel_address, exit.tunnel_prefix)?;
    ip::set_mtu_and_metric(luid)?;
    ip::set_dns(luid, &exit.dns)?;
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, event_name().as_ptr()) };
    if event.is_null() {
        return Err(format!(
            "disconnect 이벤트 만들기 실패: {}",
            std::io::Error::last_os_error()
        ));
    }
    let disconnect = unsafe { OwnedHandle::from_raw_handle(event) };
    *held() = Some(Held {
        adapter,
        disconnect,
    });
    Ok(())
}

/// 터널 어댑터에 전체 IPv4 경로를 둔다. WireGuardNT가 게이트웨이로 가는 자기 패킷이 터널로 되돌아가지 않게 경로를 고르므로
/// 게이트웨이 주소의 예외 경로는 두지 않는다.
pub fn setup_routing(_gateway: Ipv4Addr) -> Result<(), String> {
    let luid = held()
        .as_ref()
        .map(|held| held.adapter.luid())
        .ok_or("터널 어댑터가 없음")?;
    ip::add_full_tunnel_routes(luid)
}

/// 경로는 터널 어댑터에만 있어서 어댑터가 지워지면 함께 사라진다.
pub fn remove_routing(_gateway: Option<Ipv4Addr>) {}

/// 이 프로세스가 쥔 터널을 놓는다. 다른 프로세스의 터널은 stop_holder로 끝낸다.
pub fn remove_tunnel() -> Result<(), String> {
    held().take();
    Ok(())
}

/// CONNECTED 뒤 disconnect 요청이 올 때까지 기다렸다가 터널을 놓는다.
pub fn hold_until_disconnect() {
    let Some(event) = held().as_ref().map(|held| held.disconnect.as_raw_handle()) else {
        return;
    };
    // HELD는 이 함수가 놓기 전까지 그대로라 핸들이 살아 있다.
    unsafe { WaitForSingleObject(event, INFINITE) };
    held().take();
}

/// 터널을 유지하는 connect 프로세스에 끝내라고 알리고, 그 프로세스가 터널을 놓을 때까지 기다린다.
/// 그런 프로세스가 없으면 바로 성공한다. 끝나지 않으면 실패해 차단표를 남긴다.
pub fn stop_holder() -> Result<(), String> {
    let Some(event) = open_event(EVENT_MODIFY_STATE) else {
        return Ok(());
    };
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(format!(
            "disconnect 이벤트 알리기 실패: {}",
            std::io::Error::last_os_error()
        ));
    }
    drop(event);
    let deadline = Instant::now() + STOP_TIMEOUT;
    while open_event(SYNCHRONIZATION_SYNCHRONIZE).is_some() {
        if Instant::now() >= deadline {
            return Err("터널을 유지하는 connect 프로세스가 끝나지 않음(차단표는 유지)".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// 이 프로세스가 쥔 터널이 있으면 그것을, 없으면(status) 이름으로 연 어댑터를 본다. 어댑터가 없으면 false.
pub fn handshake_done(exit: &Exit) -> Result<bool, String> {
    if let Some(held) = held().as_ref() {
        return held.adapter.handshake_done(&exit.public_key);
    }
    match tunnel::Adapter::open(ADAPTER_NAME)? {
        Some(adapter) => adapter.handshake_done(&exit.public_key),
        None => Ok(false),
    }
}

/// Windows ping은 "대상 호스트에 연결할 수 없음" 응답에도 종료 코드 0을 낼 수 있어 응답 줄(TTL=)로 판정한다.
pub fn ping(address: Ipv4Addr) -> bool {
    Command::new("ping")
        .args(["-n", "1", "-w", "1000", &address.to_string()])
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("TTL="))
}
