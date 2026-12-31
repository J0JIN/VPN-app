//! 연결 프로세스가 살아 있는 동안 차단이 사라지면 다시 건다. 관리자 권한의 다른 프로그램은 언제든 지울 수 있으므로 1초 남짓의 틈은 남는다.
//! 따로 도는 스레드에서 본다. 전달 고리에서 보면 필터 엔진이 바쁠 때 패킷이 멈춘다.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const INTERVAL: Duration = Duration::from_secs(1);
/// 한 연결에서 적는 줄 수. 다른 프로그램이 계속 지우면 매초 적게 된다.
const LINES: usize = 200;
const STOPPED: &str =
    "감시가 멈춤. 차단이 사라져도 스스로 다시 걸지 않음(상태 조회는 계속 맞는 값을 답함)";

/// 되돌리는 차례. 허용은 있었던 것만 다시 넣는다. 차단과 허용은 세션이 달라 한 트랜잭션으로 묶을 수 없고, 그 사이에는 모두 막힌다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Block,
    TunnelPermit,
    HomePermits,
}

/// 차단이 사라졌으면 다시 걸고 허용을 되돌린다. 터널과 허용의 잠금을 쥔 채 부른다. 차단을 확인하지 못하면 아무것도 바꾸지 않고 실패한다.
/// owed는 차단만 걸고 허용을 다 넣지 못했다는 표시다. 그러면 다음에는 허용만 넣는다.
/// 차단이 사라졌던 것은 화면에 나오지 않아 note가 유일한 흔적이다. 허용을 넣기 전에 적는다.
pub fn repair(
    owed: &AtomicBool,
    present: impl Fn() -> Result<bool, String>,
    mut act: impl FnMut(Step) -> Result<(), String>,
    mut note: impl FnMut(&str),
) -> Result<(), String> {
    let unreadable = |error| format!("차단이 있는지 확인하지 못함: {error}");
    if !present().map_err(unreadable)? {
        let (found, started) = (utc_clock(), Instant::now());
        let restored = act(Step::Block);
        let confirmed = present();
        if confirmed == Ok(false) {
            let cause = restored
                .err()
                .unwrap_or_else(|| "걸었지만 확인되지 않음".into());
            return Err(format!(
                "차단이 없음을 보고 다시 걸지 못했음: {cause}. 보호되지 않았을 수 있음"
            ));
        }
        owed.store(true, Ordering::Relaxed);
        let result = match (&confirmed, &restored) {
            (Ok(_), _) => "다시 걸었음. 그 사이 보호되지 않았을 수 있음",
            (Err(_), Ok(())) => "다시 걸었지만 확인하지 못함. 보호되지 않을 수 있음",
            (Err(_), Err(_)) => "다시 걸었는지 알 수 없음. 보호되지 않을 수 있음",
        };
        note(&format!(
            "차단이 사라진 것을 UTC {found}에 보고 {}ms 만에 {result}",
            started.elapsed().as_millis()
        ));
        // 확인됐으면 차단은 걸었지만 디스크에 저장하지 못한 것이다.
        if let Err(error) = restored {
            note(&error);
        }
        confirmed.map_err(unreadable)?;
    } else if !owed.load(Ordering::Relaxed) {
        return Ok(());
    }
    act(Step::TunnelPermit)
        .and_then(|()| act(Step::HomePermits))
        .map_err(|error| format!("차단은 있지만 허용을 다시 넣지 못함: {error}"))?;
    owed.store(false, Ordering::Relaxed);
    Ok(())
}

/// 평소의 확인은 잠금 없이 한다. 필터 엔진이 답하지 않아 여기서 멈춰도 끝내기가 잠금을 얻는다.
/// off는 잠근 뒤에 본다. 끝내기가 먼저 세우고 잠그므로, 거둔 허용을 다시 여는 일이 없다.
pub fn turn<G>(
    off: &AtomicBool,
    owed: &AtomicBool,
    present: impl Fn() -> Result<bool, String>,
    hold: impl FnOnce() -> G,
    mut act: impl FnMut(&mut G, Step) -> Result<(), String>,
    mut note: impl FnMut(&str),
) -> Result<(), String> {
    let there = present().map_err(|error| format!("차단이 있는지 확인하지 못함: {error}"))?;
    if there && !owed.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut held = hold();
    // 여기서 그만두면 터널이 있을 때는 끝내기가 차단을 확인하고, 다시 걸면 적는다.
    if off.load(Ordering::SeqCst) {
        return Ok(());
    }
    // 잠그는 사이 서비스 등이 먼저 걸었다. 허용은 그때 함께 지워졌다.
    if !there && present() == Ok(true) {
        owed.store(true, Ordering::Relaxed);
        note(&format!(
            "차단이 사라졌다가 되돌리기 전에 이미 다시 걸려 있었음(UTC {}). 그 사이 보호되지 않았을 수 있음",
            utc_clock()
        ));
    }
    repair(owed, present, |step| act(&mut held, step), note)
}

/// off가 설 때까지 되풀이한다. 같은 실패가 이어지면 한 번만 적고, 풀리면 풀렸다고 적는다. 패닉으로 끝나도 연결은 그대로 둔다.
/// 감시가 멈췄다는 것은 줄 수의 한도가 없는 log로 적는다.
pub fn run(
    off: &AtomicBool,
    interval: Duration,
    mut turn: impl FnMut() -> Result<(), String>,
    mut note: impl FnMut(&str),
    mut log: impl FnMut(&str),
) {
    let watched = catch_unwind(AssertUnwindSafe(|| {
        let mut failing = None;
        loop {
            std::thread::sleep(interval);
            if off.load(Ordering::SeqCst) {
                return;
            }
            let failure = turn().err();
            // 보는 사이에 끝내기가 시작됐으면 풀린 것이 아니다.
            if off.load(Ordering::SeqCst) {
                return;
            }
            if failure != failing {
                note(&match &failure {
                    Some(error) => format!("{error}. 계속 다시 해 봄(UTC {})", utc_clock()),
                    None => format!("앞의 실패가 풀림. 차단이 있음(UTC {})", utc_clock()),
                });
                failing = failure;
            }
        }
    }));
    if watched.is_err() {
        log(STOPPED);
    }
}

/// 한 연결에서 LINES줄까지만 적는다. 누가 적었는지는 log가 붙인다. written은 지금까지 적으려 한 줄 수다.
pub fn note(written: &AtomicUsize, text: &str, log: impl FnOnce(&str)) {
    match written.fetch_add(1, Ordering::Relaxed) {
        before if before < LINES => log(text),
        LINES => log(&format!(
            "기록이 많아 이 연결에서는 더 적지 않음(UTC {})",
            utc_clock()
        )),
        _ => {}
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

    /// 차단과 두 허용을 흉내 낸다. 차단을 걸면 진짜처럼 허용이 모두 지워진다. failing은 실패할 단계다.
    #[derive(Default)]
    struct Fake {
        blocked: Cell<bool>,
        permits: Cell<[bool; 2]>,
        failing: Cell<Option<Step>>,
        done: RefCell<Vec<Step>>,
        notes: RefCell<Vec<String>>,
        off: AtomicBool,
        owed: AtomicBool,
    }

    impl Fake {
        fn block(&self) {
            self.blocked.set(true);
            self.permits.set([false; 2]);
        }

        fn act(&self, step: Step) -> Result<(), String> {
            self.done.borrow_mut().push(step);
            assert!(step == Block || self.blocked.get(), "차단 없이 허용을 엶");
            if self.failing.get() == Some(step) {
                return Err("실패".into());
            }
            let [tunnel, home] = self.permits.get();
            match step {
                Block => self.block(),
                TunnelPermit => self.permits.set([true, home]),
                HomePermits => self.permits.set([tunnel, true]),
            }
            Ok(())
        }

        fn note(&self, text: &str) {
            self.notes.borrow_mut().push(text.into());
        }

        fn turn(&self) -> Result<(), String> {
            self.turn_with(|| Ok(self.blocked.get()), || ())
        }

        fn turn_with(
            &self,
            present: impl Fn() -> Result<bool, String>,
            hold: impl FnOnce(),
        ) -> Result<(), String> {
            let act = |(): &mut (), step| self.act(step);
            turn(&self.off, &self.owed, present, hold, act, |text| {
                self.note(text)
            })
        }

        fn took(&self) -> Vec<Step> {
            self.done.take()
        }
    }

    #[test]
    fn does_nothing_while_the_block_is_there_or_unreadable() {
        let fake = Fake::default();
        fake.blocked.set(true);
        assert_eq!(fake.turn(), Ok(()));
        for owed in [false, true] {
            fake.owed.store(owed, Ordering::Relaxed);
            let error = fake.turn_with(|| Err("잠김".into()), || ()).unwrap_err();
            assert!(error.contains("확인하지 못함") && !error.contains("차단이 없음"));
        }
        assert_eq!(fake.took(), []);
        assert!(fake.notes.take().is_empty());
    }

    #[test]
    fn restores_the_block_before_the_permits() {
        let fake = Fake::default();
        assert_eq!(fake.turn(), Ok(()));
        assert_eq!(fake.took(), [Block, TunnelPermit, HomePermits]);
        assert_eq!(fake.turn(), Ok(()));
        assert_eq!(fake.took(), []);
    }

    /// 차단을 걸지 못했으면 허용을 열지 않는다. 허용을 넣지 못했으면 다음 차례에 허용만 다시 넣는다.
    #[test]
    fn retries_only_what_failed() {
        let fake = Fake::default();
        fake.failing.set(Some(Block));
        assert!(fake.turn().unwrap_err().contains("차단이 없음"));
        assert_eq!(fake.took(), [Block]);
        assert!(!fake.owed.load(Ordering::Relaxed));
        for (failing, expected) in [
            (TunnelPermit, &[Block, TunnelPermit][..]),
            (HomePermits, &[TunnelPermit, HomePermits][..]),
        ] {
            fake.failing.set(Some(failing));
            assert!(fake.turn().unwrap_err().contains("차단은 있지만"));
            assert_eq!(fake.took(), expected);
        }
        fake.failing.set(None);
        assert_eq!(fake.turn(), Ok(()));
        assert_eq!(fake.took(), [TunnelPermit, HomePermits]);
        assert_eq!(fake.turn(), Ok(()));
        assert_eq!(fake.took(), []);
    }

    /// 연결 단계는 turn을 거치지 않고 부른다. 확인하지 못한 것을 없는 것으로 보고 다시 걸면 안 된다.
    #[test]
    fn repairs_nothing_when_the_block_is_unreadable() {
        for owed in [false, true] {
            let fake = Fake::default();
            fake.owed.store(owed, Ordering::Relaxed);
            let result = repair(
                &fake.owed,
                || Err("잠김".into()),
                |step| fake.act(step),
                |text| fake.note(text),
            );
            assert!(result.unwrap_err().contains("확인하지 못함"));
            assert_eq!(fake.took(), []);
            assert!(fake.notes.take().is_empty());
            assert_eq!(fake.owed.load(Ordering::Relaxed), owed);
        }
    }

    /// 사라졌던 것은 허용을 넣지 못했거나 다시 건 뒤 확인하지 못했어도 적힌다.
    #[test]
    fn notes_the_loss_even_when_the_rest_fails() {
        let fake = Fake::default();
        fake.failing.set(Some(TunnelPermit));
        assert!(fake.turn().is_err());
        let notes = fake.notes.take();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("사라진 것을") && notes[0].contains("다시 걸었음"));

        let fake = Fake::default();
        let present = || match fake.blocked.get() {
            true => Err("잠김".into()),
            false => Ok(false),
        };
        assert!(fake.turn_with(present, || ()).is_err());
        assert_eq!(fake.took(), [Block]);
        assert!(fake.owed.load(Ordering::Relaxed));
        let notes = fake.notes.take();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("확인하지 못함"));
    }

    /// 걸었지만 디스크에 저장하지 못한 것은 차단이 있는 것이다. 허용까지 되돌린다.
    #[test]
    fn restores_the_permits_when_only_the_disk_failed() {
        let fake = Fake::default();
        let act = |step| {
            fake.act(step)?;
            if step == Block {
                return Err("저장 실패".into());
            }
            Ok(())
        };
        let present = || Ok(fake.blocked.get());
        assert_eq!(
            repair(&fake.owed, present, act, |text| fake.note(text)),
            Ok(())
        );
        assert_eq!(fake.took(), [Block, TunnelPermit, HomePermits]);
        assert_eq!(fake.notes.take()[1], "저장 실패");
    }

    /// 끝내기가 확인 앞에 시작했든, 없음을 본 뒤 잠그기 전에 시작했든 되돌리지 않는다.
    #[test]
    fn leaves_everything_once_turned_off() {
        for during_check in [false, true] {
            let fake = Fake::default();
            fake.off.store(!during_check, Ordering::SeqCst);
            let hold = || fake.off.store(true, Ordering::SeqCst);
            assert_eq!(fake.turn_with(|| Ok(false), hold), Ok(()));
            assert_eq!(fake.took(), []);
        }
    }

    /// 잠그는 사이 차단이 다시 걸리고 끝내기도 시작했으면 허용을 되돌릴 것으로 남기지 않고, 적지도 않는다.
    #[test]
    fn owes_nothing_once_turned_off() {
        let fake = Fake::default();
        let hold = || {
            fake.block();
            fake.off.store(true, Ordering::SeqCst);
        };
        assert_eq!(fake.turn_with(|| Ok(fake.blocked.get()), hold), Ok(()));
        assert!(!fake.owed.load(Ordering::Relaxed));
        assert_eq!(fake.took(), []);
        assert!(fake.notes.take().is_empty());
    }

    /// 서비스는 다른 프로세스라 잠금과 상관없이 어느 단계 앞뒤에서든 새로 걸어 허용까지 지울 수 있다.
    /// 끝에는 늘 차단이 있고, 차단 없이 허용을 여는 때가 없다. 허용은 서비스가 건 뒤의 단계만큼만 남는다.
    #[test]
    fn ends_blocked_however_the_service_interleaves() {
        for (at, permits) in [
            // 감시가 잠그는 사이: 차단은 두고 허용만 되돌린다.
            (0, [true, true]),
            (1, [true, true]),
            (2, [true, true]),
            (3, [false, true]),
            // 감시가 끝난 뒤: 차단이 있어 다음 차례에도 알아채지 못한다.
            (4, [false, false]),
        ] {
            let fake = Fake::default();
            let (count, served) = (Cell::new(0), Cell::new(0));
            let service = || {
                if count.replace(count.get() + 1) == at {
                    served.set(served.get() + 1);
                    fake.block();
                }
            };
            let act = |(): &mut (), step| {
                service();
                fake.act(step)
            };
            let present = || Ok(fake.blocked.get());
            let note = |text: &str| fake.note(text);
            assert_eq!(
                turn(&fake.off, &fake.owed, present, service, act, note),
                Ok(())
            );
            service();
            assert_eq!(served.get(), 1, "{at}");
            assert_eq!(fake.turn(), Ok(()));
            assert_eq!(fake.notes.take().len(), 1, "{at}");
            assert!(fake.blocked.get(), "{at}");
            assert_eq!(fake.permits.get(), permits, "{at}");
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
                let (off, owed) = (AtomicBool::new(false), AtomicBool::new(false));
                turn(&off, &owed, present, || held.lock(), |_, _| Ok(()), |_| ())
            });
            started.recv().unwrap();
            assert!(held.try_lock().is_ok());
            drop(release);
        });
    }

    #[test]
    fn notes_changes_once_and_survives_a_panic() {
        let failure = |text: &str| Err(text.to_string());
        let mut outcomes = [
            Ok(()),
            failure("차단이 없음"),
            failure("차단이 없음"),
            failure("잠김"),
            Ok(()),
            Ok(()),
        ]
        .into_iter();
        let (notes, logs) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        run(
            &AtomicBool::new(false),
            Duration::ZERO,
            || outcomes.next().expect("시험이 일부러 내는 패닉"),
            |text| notes.borrow_mut().push(text.to_string()),
            |text| logs.borrow_mut().push(text.to_string()),
        );
        let notes = notes.into_inner();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].contains("차단이 없음"));
        assert!(notes[1].contains("잠김"));
        assert!(notes[2].contains("풀림"));
        assert_eq!(logs.into_inner(), [STOPPED]);
    }

    /// 보는 사이에 끄면 실패가 풀렸다고 적지 않는다.
    #[test]
    fn says_nothing_once_turned_off() {
        let off = AtomicBool::new(false);
        let mut turns = 0;
        let mut notes = 0;
        run(
            &off,
            Duration::ZERO,
            || {
                turns += 1;
                if turns == 1 {
                    return Err("잠김".into());
                }
                off.store(true, Ordering::SeqCst);
                Ok(())
            },
            |_| notes += 1,
            |_| panic!("감시가 멈췄다고 적음"),
        );
        assert_eq!((turns, notes), (2, 1));
    }

    #[test]
    fn stops_noting_after_the_limit() {
        let written = AtomicUsize::new(0);
        let mut lines = Vec::new();
        for _ in 0..LINES + 5 {
            note(&written, "지움", |line| lines.push(line.to_string()));
        }
        assert_eq!(lines.len(), LINES + 1);
        assert!(lines[LINES].contains("더 적지 않음"));
    }
}
