//! 종료(SIGTERM, SIGINT)와 통계 요청(SIGUSR1) 신호. 처리기는 원자 변수만 바꾸고, 루프가 그것을 본다.

use std::sync::atomic::{AtomicBool, Ordering};

pub static STOP: AtomicBool = AtomicBool::new(false);
/// SIGINT(Ctrl+C)였는지. 집 출구 연결은 disconnect가 보내는 SIGTERM과 구별해 알린다.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
pub static STATS_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(signal: libc::c_int) {
    if signal == libc::SIGUSR1 {
        STATS_REQUESTED.store(true, Ordering::Relaxed);
    } else {
        if signal == libc::SIGINT {
            INTERRUPTED.store(true, Ordering::Relaxed);
        }
        STOP.store(true, Ordering::Relaxed);
    }
}

pub fn install() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGUSR1] {
        // SAFETY: 처리기는 원자 변수에 쓰기만 하므로 신호 처리기 안에서 안전하다.
        unsafe {
            libc::signal(
                signal,
                on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t,
            )
        };
    }
}

pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}
