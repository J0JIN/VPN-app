//! 연결 프로세스가 살아 있는 동안 차단이 사라지면 다시 건다. 관리자 권한의 다른 프로그램은 언제든 지울 수 있으므로 1초 남짓의 틈은 남는다.
//! 따로 도는 스레드에서 본다. 전달 고리에서 보면 필터 엔진이 바쁠 때 패킷이 멈춘다.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const INTERVAL: Duration = Duration::from_secs(1);
const STOPPED: &str =
    "감시가 멈춤. 차단이 사라져도 스스로 다시 걸지 않음(상태 조회는 계속 맞는 값을 답함)";

/// 되돌리는 차례. 허용은 있었던 것만 다시 넣는다. 차단과 허용은 세션이 달라 한 트랜잭션으로 묶을 수 없고, 그 사이에는 모두 막힌다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Block,
    TunnelPermit,
    HomePermits,
}

/// 되돌린 것이 있으면 그 설명. 터널과 허용의 잠금을 쥔 채 부른다. 차단을 확인하지 못하면 아무것도 바꾸지 않고 실패한다.
/// owed는 차단만 걸고 허용을 다 넣지 못했다는 표시다. 그러면 다음에는 허용만 넣는다.
pub fn repair(
    owed: &AtomicBool,
    present: impl Fn() -> Result<bool, String>,
    mut act: impl FnMut(Step) -> Result<(), String>,
) -> Result<Option<&'static str>, String> {
    let mut done = "허용을 다시 넣음";
    if !present()? {
        let restored = act(Step::Block);
        let confirmed = present();
        if confirmed == Ok(false) {
            return Err(restored
                .err()
                .unwrap_or_else(|| "다시 걸었지만 확인되지 않음".into()));
        }
        owed.store(true, Ordering::Relaxed);
        confirmed?;
        // 차단은 걸었지만 디스크에 저장하지 못한 것이다.
        if let Err(error) = restored {
            crate::log(&error);
        }
        done = "차단이 사라져 다시 걸었음. 그 사이 보호되지 않았을 수 있음";
    } else if !owed.load(Ordering::Relaxed) {
        return Ok(None);
    }
    act(Step::TunnelPermit)?;
    act(Step::HomePermits)?;
    owed.store(false, Ordering::Relaxed);
    Ok(Some(done))
}

/// 평소의 확인은 잠금 없이 한다. 필터 엔진이 답하지 않아 여기서 멈춰도 끝내기가 잠금을 얻는다.
/// off는 잠근 뒤에 본다. 끝내기가 먼저 세우고 잠그므로, 거둔 허용을 다시 여는 일이 없다.
pub fn turn<G>(
    off: &AtomicBool,
    owed: &AtomicBool,
    present: impl Fn() -> Result<bool, String>,
    hold: impl FnOnce() -> G,
    mut act: impl FnMut(&mut G, Step) -> Result<(), String>,
) -> Result<Option<&'static str>, String> {
    if present()? && !owed.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let mut held = hold();
    if off.load(Ordering::SeqCst) {
        return Ok(None);
    }
    repair(owed, present, |step| act(&mut held, step))
}

/// off가 설 때까지 되풀이한다. 같은 결과가 이어지면 한 번만 적는다. 패닉으로 끝나도 연결은 그대로 둔다.
pub fn run(
    off: &AtomicBool,
    interval: Duration,
    mut turn: impl FnMut() -> Result<Option<&'static str>, String>,
    mut log: impl FnMut(&str),
) {
    let watched = catch_unwind(AssertUnwindSafe(|| {
        let mut told = None;
        loop {
            std::thread::sleep(interval);
            if off.load(Ordering::SeqCst) {
                return;
            }
            let (clock, started) = (utc_clock(), Instant::now());
            let outcome = turn().transpose();
            if outcome != told {
                let took = started.elapsed().as_millis();
                match &outcome {
                    Some(Ok(done)) => log(&format!("감시: {done}(UTC {clock}에 보기 시작해 {took}ms 뒤 끝남)")),
                    Some(Err(error)) => log(&format!("감시: 차단을 확인하거나 되돌리지 못함(UTC {clock}). 계속 다시 해 봄: {error}")),
                    None => {}
                }
            }
            told = outcome;
        }
    }));
    if watched.is_err() {
        log(STOPPED);
    }
}

/// 기록 파일에는 시각이 없다.
fn utc_clock() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs();
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        now.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::Step::*;
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::{mpsc, Mutex};

    /// 차단이 있는지와 한 일의 차례를 흉내 낸다. failing은 실패할 단계다.
    #[derive(Default)]
    struct Fake {
        blocked: Cell<bool>,
        failing: Cell<Option<Step>>,
        done: RefCell<Vec<Step>>,
    }

    impl Fake {
        fn act(&self, step: Step) -> Result<(), String> {
            self.done.borrow_mut().push(step);
            if self.failing.get() == Some(step) {
                return Err("실패".into());
            }
            if step == Block {
                self.blocked.set(true);
            }
            Ok(())
        }

        fn turn(
            &self,
            off: &AtomicBool,
            owed: &AtomicBool,
        ) -> Result<Option<&'static str>, String> {
            let present = || Ok(self.blocked.get());
            turn(off, owed, present, || (), |(), step| self.act(step))
        }

        fn took(&self) -> Vec<Step> {
            self.done.take()
        }
    }

    /// 서지 않은 표시
    fn clear() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn does_nothing_while_the_block_is_there_or_unreadable() {
        let fake = Fake::default();
        fake.blocked.set(true);
        assert_eq!(fake.turn(&clear(), &clear()), Ok(None));
        for owed in [false, true] {
            let unreadable = || Err("잠김".to_string());
            let result = turn(
                &clear(),
                &owed.into(),
                unreadable,
                || (),
                |(), step| fake.act(step),
            );
            assert_eq!(result, Err("잠김".into()));
        }
        assert_eq!(fake.took(), []);
    }

    #[test]
    fn restores_the_block_before_the_permits() {
        let (fake, owed) = (Fake::default(), AtomicBool::new(false));
        assert!(fake.turn(&clear(), &owed).unwrap().is_some());
        assert_eq!(fake.took(), [Block, TunnelPermit, HomePermits]);
        assert_eq!(fake.turn(&clear(), &owed), Ok(None));
        assert_eq!(fake.took(), []);
    }

    /// 차단을 걸지 못했으면 허용을 열지 않는다. 허용을 넣지 못했으면 다음 차례에 허용만 다시 넣는다.
    #[test]
    fn retries_only_what_failed() {
        let (fake, owed) = (Fake::default(), AtomicBool::new(false));
        fake.failing.set(Some(Block));
        assert!(fake.turn(&clear(), &owed).is_err());
        assert_eq!(fake.took(), [Block]);
        assert!(!owed.load(Ordering::Relaxed));
        for (failing, expected) in [
            (TunnelPermit, &[Block, TunnelPermit][..]),
            (HomePermits, &[TunnelPermit, HomePermits][..]),
        ] {
            fake.failing.set(Some(failing));
            assert!(fake.turn(&clear(), &owed).is_err());
            assert_eq!(fake.took(), expected);
        }
        fake.failing.set(None);
        assert!(fake.turn(&clear(), &owed).unwrap().is_some());
        assert_eq!(fake.took(), [TunnelPermit, HomePermits]);
        assert_eq!(fake.turn(&clear(), &owed), Ok(None));
    }

    /// 걸었지만 디스크에 저장하지 못한 것은 차단이 있는 것이다. 허용까지 되돌린다.
    #[test]
    fn restores_the_permits_when_only_the_disk_failed() {
        let (fake, owed) = (Fake::default(), AtomicBool::new(false));
        let result = repair(
            &owed,
            || Ok(fake.blocked.get()),
            |step| {
                fake.act(step)?;
                if step == Block {
                    Err("저장 실패".into())
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.unwrap().is_some());
        assert_eq!(fake.took(), [Block, TunnelPermit, HomePermits]);
    }

    /// 끝내기가 확인 앞에 시작했든, 없음을 본 뒤 잠그기 전에 시작했든 되돌리지 않는다.
    #[test]
    fn leaves_everything_once_turned_off() {
        for during_check in [false, true] {
            let fake = Fake::default();
            let off = AtomicBool::new(!during_check);
            let hold = || off.store(true, Ordering::SeqCst);
            let result = turn(
                &off,
                &clear(),
                || Ok(false),
                hold,
                |(), step| fake.act(step),
            );
            assert_eq!(result, Ok(None));
            assert_eq!(fake.took(), []);
        }
    }

    /// 잠그는 사이 서비스가 다시 걸었으면 걸지 않는다.
    #[test]
    fn looks_again_after_locking() {
        let fake = Fake::default();
        let present = || Ok(fake.blocked.get());
        let hold = || fake.blocked.set(true);
        assert_eq!(
            turn(&clear(), &clear(), present, hold, |(), step| fake.act(step)),
            Ok(None)
        );
        assert_eq!(fake.took(), []);
    }

    /// 서비스는 다른 프로세스라 잠금과 상관없이 어느 단계 앞뒤에서든 새로 걸 수 있다. 끝에는 늘 차단이 있다.
    #[test]
    fn ends_blocked_however_the_service_interleaves() {
        for at in 0..4 {
            let (fake, owed) = (Fake::default(), AtomicBool::new(false));
            let count = Cell::new(0);
            let service = || {
                if count.replace(count.get() + 1) == at {
                    fake.blocked.set(true);
                }
            };
            let _ = turn(
                &clear(),
                &owed,
                || Ok(fake.blocked.get()),
                service,
                |(), step| {
                    service();
                    fake.act(step)
                },
            );
            assert!(fake.blocked.get());
        }
    }

    /// 필터 엔진이 답하지 않아 확인이 멈춰 있어도 끝내기는 잠금을 얻는다.
    #[test]
    fn a_stuck_check_does_not_hold_the_lock() {
        let held = Mutex::new(());
        let (checking, started) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let held = &held;
            scope.spawn(move || {
                let present = || {
                    checking.send(()).unwrap();
                    let _ = released.recv();
                    Ok(true)
                };
                turn(&clear(), &clear(), present, || held.lock(), |_, _| Ok(()))
            });
            started.recv().unwrap();
            assert!(held.try_lock().is_ok());
            drop(release);
        });
    }

    #[test]
    fn records_changes_once_and_survives_a_panic() {
        let mut outcomes = [
            Ok(None),
            Ok(Some("다시 걺")),
            Ok(Some("다시 걺")),
            Err("잠김".to_string()),
            Err("잠김".to_string()),
            Ok(None),
            Ok(Some("다시 걺")),
        ]
        .into_iter();
        let lines = RefCell::new(Vec::new());
        let next = || outcomes.next().expect("시험이 일부러 내는 패닉");
        run(&clear(), Duration::ZERO, next, |line| {
            lines.borrow_mut().push(line.to_string())
        });
        let lines = lines.into_inner();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[1].contains("잠김"));
        assert_eq!(lines[3], STOPPED);
        run(
            &true.into(),
            Duration::ZERO,
            || panic!("끈 뒤에 봄"),
            |_| panic!("끈 뒤에 적음"),
        );
    }
}
