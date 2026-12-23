//! 집 출구의 연결 프로세스를 끝내는 요청: disconnect의 이벤트와 콘솔의 Ctrl+C, 창 닫기, 로그오프, 종료.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows_sys::core::BOOL;
use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// 창 닫기의 처리기가 돌아가면 Windows가 바로 프로세스를 끝낸다. 정리할 동안 붙잡는다(약 5초가 지나면 Windows가 끝낸다).
const CLOSE_WAIT: Duration = Duration::from_secs(10);

/// Windows가 새 스레드에서 부른다.
unsafe extern "system" fn on_console_event(event: u32) -> BOOL {
    INTERRUPTED.store(true, Ordering::Relaxed);
    if !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        std::thread::sleep(CLOSE_WAIT);
    }
    1
}

/// 실패하면 Ctrl+C가 프로세스를 바로 끝낸다. 그래도 차단표는 남으므로 연결을 막지 않는다.
pub fn install() {
    unsafe { SetConsoleCtrlHandler(Some(on_console_event), 1) };
}

pub fn stopping() -> bool {
    INTERRUPTED.load(Ordering::Relaxed) || crate::net::disconnect_requested()
}

/// 사용자가 이 명령을 끝냈는지. disconnect도 왔으면 정리는 그쪽이 하므로 아니라고 본다.
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed) && !crate::net::disconnect_requested()
}
