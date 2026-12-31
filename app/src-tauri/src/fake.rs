//! 화면만 띄워 볼 때 쓰는 가짜 서비스. `--features fake`로만 빌드되고 릴리스 빌드에서는 컴파일되지 않는다.
//! 실제 파이프, 권한, 상대 검증, 줄 형식, 실제로 걸리는 시간은 흉내 내지 않는다.
//!
//! 조작: 임시 폴더의 `homevpn-fake.txt`에 한 줄에 하나씩 적으면 다음 요청 때 읽고 파일을 지운다.
//!   config ok|missing|unreadable|empty|onlyhome|twohomes   설정 파일(missing과 unreadable이면 상태 조회도 실패하고,
//!                                          차단표와 연결 프로세스가 있는지만 준다. 연결된 상태면 프로세스가 있다)
//!   service ok|stopped|hung|missing        서비스
//!   state off|connecting|connected|recovering|blocked|lost   (lost는 차단됨인데 출구를 모름)
//!   exit home|seoul                        지금 상태의 출구
//!   path direct|relay
//!   rules on|off                           차단 규칙(off면 보호되지 않음. 꺼짐에서 on이면 꺼짐인데 차단이 남음)
//!   wait on|off                            차단됨인데 서비스가 스스로 복구를 기다리는 구간
//!   next direct|relay|fail|stay|stop       다음 연결의 결과(stay는 연결 중에 머문다.
//!                                          stop은 받아들여진 뒤 12초 동안 시작하는 중이다가 말없이 앞의 꺼짐으로 돌아온다)
//!   leave fast|never|instant               해제에 걸리는 시간(서울 연결의 취소는 fast여도 느리다.
//!                                          instant는 해제하는 중을 보이지 않고 바로 꺼진다)
//!   pending connect|long|off               다른 곳에서 시작한 연결을 서비스가 막 받은 때(10초 동안, long은 30초. 상태는 그대로 둔다)
//!   stale on|off                           해제의 답 직후 한 번은 해제 전의 상태를 준다(서비스가 앞의 답을 되풀이하는 것)
//!   tray <항목의 글>                         트레이 메뉴의 그 항목을 누른 것처럼 한다(예: tray 연결 해제…)
//!   tray (창 닫기)                           창의 닫기 단추를 누른 것처럼 한다
//!   fail connect|disconnect|start          다음 그 명령이 실패한다
//!   fail disabled                          다음 서비스 시작이 "사용 안 함"으로 실패한다
//!   fail held                              다음 연결이나 해제가 driver_not_held로 실패하고 차단됨으로 남는다
//!   fail unconfirmed                       다음 연결이나 해제가 block_not_confirmed로 실패하고 차단 없는 차단됨으로 남는다
//!   lose connect|disconnect|start          다음 그 명령이 답 없이 끊긴다(가짜에서는 명령도 실행되지 않는다)

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::service::{
    Active, ActiveState, Exit, Exits, Health, Kind, Path, Refused, Reply, Unreachable,
};

const START_TIME: Duration = Duration::from_secs(1);
const CONNECT_TIME: Duration = Duration::from_secs(3);
const STOP_TIME: Duration = Duration::from_secs(12);
const LEAVE_TIME: Duration = Duration::from_secs(1);
const CLOUD_CANCEL_TIME: Duration = Duration::from_secs(6);

#[derive(Default)]
struct Fake {
    config: String,
    service: String,
    next: String,
    leave: String,
    fail: Option<String>,
    lose: Option<String>,
    active: Option<Active>,
    /// 꺼짐인데 차단이 남았다.
    off_rules: bool,
    /// 연결을 받았지만 차단을 아직 확인하지 못한 동안.
    starting_until: Option<Instant>,
    connecting_until: Option<Instant>,
    connected_at: Option<Instant>,
    /// 해제가 진행 중이다. 안쪽이 None이면 끝나지 않는다.
    leaving_until: Option<Option<Instant>>,
    /// 차단됨인데 출구를 모른다.
    lost: bool,
    stale: bool,
    tray: Option<String>,
    stale_reply: Option<Reply>,
}

static FAKE: Mutex<Option<Fake>> = Mutex::new(None);

fn with<T>(run: impl FnOnce(&mut Fake) -> T) -> T {
    let mut guard = FAKE.lock().unwrap();
    let fake = guard.get_or_insert_with(Fake::default);
    // 시험은 조작 파일을 읽지 않는다(창을 눌러 보는 스크립트와 같은 파일이라 겹치면 흔들린다).
    let file = std::env::temp_dir().join("homevpn-fake.txt");
    if let Some(text) = std::fs::read_to_string(&file).ok().filter(|_| !cfg!(test)) {
        let _ = std::fs::remove_file(&file);
        text.lines().for_each(|line| fake.command(line));
    }
    fake.tick();
    run(fake)
}

fn kind(exit: &str) -> Kind {
    if exit == "home" {
        Kind::Home
    } else {
        Kind::Cloud
    }
}

fn error(exit: &str) -> String {
    match kind(exit) {
        Kind::Home => "Home Agent 응답 없음(후보 교환 시간 초과)".into(),
        Kind::Cloud => "터널 응답 없음(터널은 유지, 회복되면 다음 조회에서 CONNECTED)".into(),
    }
}

impl Fake {
    fn command(&mut self, line: &str) {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
            return;
        };
        match name {
            "config" => self.config = value.into(),
            "service" => self.service = value.into(),
            "next" => self.next = value.into(),
            "leave" => self.leave = value.into(),
            "fail" => self.fail = Some(value.into()),
            "lose" => self.lose = Some(value.into()),
            "stale" => self.stale = value == "on",
            // 항목의 글에는 빈칸이 있다. 줄의 나머지를 통째로 쓴다.
            "tray" => {
                self.tray = line
                    .trim()
                    .strip_prefix("tray")
                    .map(|label| label.trim().into())
            }
            "pending" => {
                let seconds = match value {
                    "connect" => Some(10),
                    "long" => Some(30),
                    _ => None,
                };
                self.starting_until =
                    seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
            }
            "state" => {
                self.leaving_until = None;
                self.connecting_until = None;
                self.starting_until = None;
                self.lost = value == "lost";
                self.off_rules |= self.lost;
                let exit = self
                    .active
                    .take()
                    .map_or("home".into(), |active| active.exit);
                self.active = match value {
                    "connecting" => Some(ActiveState::Connecting),
                    "connected" => Some(ActiveState::Connected),
                    "recovering" => Some(ActiveState::Recovering),
                    "blocked" => Some(ActiveState::Blocked),
                    _ => None,
                }
                .map(|state| self.made(exit, state, Some(Path::Direct)));
            }
            "exit" => {
                if let Some(active) = &mut self.active {
                    active.exit = value.into();
                    active.error = (active.state == ActiveState::Blocked).then(|| error(value));
                }
            }
            "path" => {
                if let Some(active) = &mut self.active {
                    active.path = Some(if value == "relay" {
                        Path::Relay
                    } else {
                        Path::Direct
                    });
                }
            }
            "rules" => match &mut self.active {
                Some(active) => active.killswitch_active = value != "off",
                None => self.off_rules = value == "on",
            },
            "wait" => {
                if let Some(active) = &mut self.active {
                    active.awaiting_recovery = value == "on";
                }
            }
            _ => {}
        }
    }

    fn made(&mut self, exit: String, state: ActiveState, path: Option<Path>) -> Active {
        if state == ActiveState::Connected {
            self.connected_at = Some(Instant::now());
        }
        Active {
            error: (state == ActiveState::Blocked).then(|| error(&exit)),
            exit,
            state,
            path,
            killswitch_active: true,
            awaiting_recovery: false,
            last_checked_unix: None,
            relay_bytes: None,
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if self.starting_until.is_some_and(|until| now >= until) {
            self.starting_until = None;
        }
        if self.connecting_until.is_some_and(|until| now >= until) && self.next != "stay" {
            self.connecting_until = None;
            if let Some(active) = self.active.take() {
                let home = kind(&active.exit) == Kind::Home;
                let (state, path) = match self.next.as_str() {
                    "fail" => (ActiveState::Blocked, None),
                    "relay" if home => (ActiveState::Connected, Some(Path::Relay)),
                    _ => (ActiveState::Connected, Some(Path::Direct)),
                };
                self.active = Some(self.made(active.exit, state, path));
            }
        }
        if let Some(Some(until)) = self.leaving_until {
            if now >= until {
                self.leaving_until = None;
                self.active = None;
            }
        }
    }

    fn reachable(&self) -> bool {
        self.service.is_empty() || self.service == "ok"
    }

    /// 드라이버를 내리지 못한 서비스는 차단을 둔 채 멈춘다.
    fn not_held(&mut self) -> Refused {
        if let Some(active) = &mut self.active {
            active.state = ActiveState::Blocked;
        }
        Refused::NotHeld(
            "WireGuard 드라이버를 안전하게 내릴 수 없음. 차단은 유지됨. PC를 다시 시작한 뒤 해제할 것".into(),
        )
    }

    /// 차단을 확인하지 못한 서비스는 터널을 둔 채 멈춘다. 차단표는 없다.
    fn not_confirmed(&mut self) -> Refused {
        if let Some(active) = &mut self.active {
            active.state = ActiveState::Blocked;
            active.killswitch_active = false;
        }
        Refused::NotConfirmed("차단이 걸려 있는지 확인하지 못해 멈춤".into())
    }

    fn failing(&mut self, command: &str) -> bool {
        if self.fail.as_deref() == Some(command) {
            self.fail = None;
            return true;
        }
        false
    }
}

pub fn take_tray() -> Option<String> {
    with(|fake| fake.tray.take())
}

pub fn status() -> Result<Reply, Unreachable> {
    with(|fake| {
        if !fake.reachable() {
            return Err(Unreachable);
        }
        if let Some(reply) = fake.stale_reply.take() {
            return Ok(reply);
        }
        if fake.leaving_until.is_some() {
            return Ok(Reply::Pending);
        }
        if fake.starting_until.is_some() {
            return Ok(Reply::Starting);
        }
        let unreadable = match fake.config.as_str() {
            "missing" => Some(None),
            "unreadable" => Some(Some("설정 오류: exits.seoul.endpoint".to_string())),
            _ => None,
        };
        if let Some(unreadable) = unreadable {
            return Ok(Reply::Unconfigured {
                unreadable,
                killswitch_active: match &fake.active {
                    Some(active) => active.killswitch_active,
                    None => fake.off_rules,
                },
                connection_process: fake.active.is_some(),
            });
        }
        if fake.config == "unstated" {
            return Ok(Reply::Unstated("차단을 확인하지 못함(가짜)".into()));
        }
        if fake.lost {
            return Ok(Reply::BlockedUnknown {
                killswitch_active: fake.off_rules,
            });
        }
        let Some(mut active) = fake.active.clone() else {
            return Ok(Reply::Off {
                killswitch_active: fake.off_rules,
            });
        };
        if active.state == ActiveState::Connected {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            active.last_checked_unix = Some(seconds);
            if active.path == Some(Path::Relay) {
                let connected = fake.connected_at.map_or(0, |at| at.elapsed().as_secs());
                active.relay_bytes = Some(connected * 1_500_000);
            }
        }
        Ok(Reply::Active(active))
    })
}

pub fn exits() -> Result<Exits, Unreachable> {
    with(|fake| {
        if !fake.reachable() {
            return Err(Unreachable);
        }
        Ok(match fake.config.as_str() {
            "missing" => Exits::Missing,
            "unreadable" => Exits::Unreadable("설정 오류: exits.seoul.endpoint".into()),
            config => Exits::List {
                exits: match config {
                    "empty" => vec![],
                    "onlyhome" => vec!["home"],
                    "twohomes" => vec!["home", "home-2", "seoul"],
                    _ => vec!["home", "seoul"],
                }
                .into_iter()
                .map(|name| Exit {
                    name: name.into(),
                    kind: Some(if name == "home-2" {
                        Kind::Home
                    } else {
                        kind(name)
                    }),
                })
                .collect(),
                connect_timeout_seconds: 15,
            },
        })
    })
}

pub fn connect(exit: &str) -> Result<(), Refused> {
    with(|fake| {
        if !fake.reachable() {
            return Err(Refused::Unreachable);
        }
        if fake.lose.take_if(|lose| lose == "connect").is_some() {
            return Err(Refused::Unknown);
        }
        if fake.failing("held") {
            return Err(fake.not_held());
        }
        if fake.failing("unconfirmed") {
            return Err(fake.not_confirmed());
        }
        if fake.failing("connect") {
            return Err(Refused::NoConfig("설정 오류: exits.seoul.endpoint".into()));
        }
        if fake.leaving_until.is_some() || fake.starting_until.is_some() {
            return Err(Refused::Busy);
        }
        if fake.lost {
            return Err(Refused::Failed("상태 파일을 읽지 못함".into()));
        }
        if fake
            .active
            .as_ref()
            .is_some_and(|active| active.state != ActiveState::Blocked)
        {
            return Err(Refused::Failed("이미 연결돼 있음".into()));
        }
        if fake.next == "stop" {
            fake.starting_until = Some(Instant::now() + STOP_TIME);
            return Ok(());
        }
        fake.off_rules = false;
        fake.lost = false;
        fake.starting_until = None;
        fake.starting_until = Some(Instant::now() + START_TIME);
        fake.active = Some(fake.made(exit.into(), ActiveState::Connecting, None));
        fake.connecting_until = Some(Instant::now() + CONNECT_TIME);
        Ok(())
    })
}

/// 실제 서비스는 해제가 끝난 뒤에 답한다. 가짜는 바로 답하고 해제는 뒤에서 끝난다.
pub fn disconnect(seen: Option<ActiveState>, _wait: Duration) -> Result<(), Refused> {
    with(|fake| {
        if !fake.reachable() {
            return Err(Refused::Unreachable);
        }
        if fake.lose.take_if(|lose| lose == "disconnect").is_some() {
            return Err(Refused::Unknown);
        }
        if fake.failing("held") {
            return Err(fake.not_held());
        }
        if fake.failing("unconfirmed") {
            return Err(fake.not_confirmed());
        }
        if fake.failing("disconnect") {
            return Err(Refused::Failed("차단표 삭제 실패".into()));
        }
        if fake.leaving_until.is_some() {
            return Err(Refused::Busy);
        }
        let state = if fake.lost {
            Some(ActiveState::Blocked)
        } else {
            fake.active.as_ref().map(|active| active.state)
        };
        // 시작하는 동안의 해제는 seen: CONNECTING으로 온다. 실제 서비스는 시작을 마친 뒤 해제한다.
        let starting = fake.starting_until.is_some();
        let expected = if starting {
            Some(ActiveState::Connecting)
        } else {
            state
        };
        // 설정 파일을 읽지 못하면 서비스는 본 상태를 대조하지 않고 푼다.
        let unchecked = matches!(fake.config.as_str(), "missing" | "unreadable" | "unstated");
        if !unchecked && (seen != expected || (seen.is_none() && !fake.off_rules)) {
            return Err(Refused::Stale("상태가 바뀌어 해제하지 않음".into()));
        }
        fake.lost = false;
        fake.starting_until = None;
        let cloud_cancel = state == Some(ActiveState::Connecting)
            && fake
                .active
                .as_ref()
                .is_some_and(|active| kind(&active.exit) == Kind::Cloud);
        if fake.stale {
            fake.stale_reply = fake.active.clone().map(Reply::Active);
        }
        fake.connecting_until = None;
        fake.off_rules = false;
        fake.leaving_until = Some(match (fake.leave.as_str(), cloud_cancel) {
            ("never", _) => None,
            // 조회가 해제하는 중을 한 번도 보지 못한다.
            ("instant", _) => Some(Instant::now()),
            (_, true) => Some(Instant::now() + CLOUD_CANCEL_TIME),
            _ => Some(Instant::now() + LEAVE_TIME),
        });
        Ok(())
    })
}

pub fn health() -> Health {
    with(|fake| match fake.service.as_str() {
        "stopped" => Health::Stopped,
        "missing" => Health::NotInstalled,
        _ => Health::Running,
    })
}

pub fn start() -> Result<(), Refused> {
    with(|fake| {
        if fake.failing("disabled") {
            return Err(Refused::Disabled(
                "서비스를 사용할 수 없도록 설정했습니다. (os error 1058)".into(),
            ));
        }
        if fake.lose.take_if(|lose| lose == "start").is_some() {
            return Err(Refused::Unknown);
        }
        if fake.failing("start") {
            return Err(Refused::Failed("서비스 시작 실패(접근 거부)".into()));
        }
        fake.service = "ok".into();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // 가짜의 상태는 프로세스에 하나라, 시험 하나에서 차례로 본다.
    #[test]
    fn 명령_넷의_흐름() {
        assert_eq!(
            status(),
            Ok(Reply::Off {
                killswitch_active: false
            })
        );
        connect("seoul").unwrap();
        assert_eq!(status(), Ok(Reply::Starting));
        assert_eq!(connect("home"), Err(Refused::Busy));
        with(|fake| fake.starting_until = None);
        let Ok(Reply::Active(active)) = status() else {
            panic!("연결 중이어야 한다");
        };
        assert_eq!(active.state, ActiveState::Connecting);
        assert!(matches!(
            disconnect(Some(ActiveState::Connected), Duration::ZERO),
            Err(Refused::Stale(_))
        ));
        disconnect(Some(ActiveState::Connecting), Duration::ZERO).unwrap();
        assert_eq!(status(), Ok(Reply::Pending));
        // 해제하는 중에는 해제도 연결도 바로 거부한다.
        assert_eq!(
            disconnect(Some(ActiveState::Connecting), Duration::ZERO),
            Err(Refused::Busy)
        );
        assert_eq!(connect("home"), Err(Refused::Busy));
    }
}
