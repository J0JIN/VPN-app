//! 화면과 주고받는 요청의 형식과 판단. OS를 부르지 않는다.
//! 요청과 응답은 줄바꿈으로 끝나는 JSON 한 줄이다. 아래 넷 말고는 받지 않는다.

use crate::plan::State;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// 연결을 시작한 뒤 차단표를 기다리는 시간. 이만큼 지나도 없으면 보호되지 않는 그대로 알린다.
pub const KILLSWITCH_GRACE: Duration = Duration::from_secs(2);

/// 집 터널이 응답하지 않는 것을 처음 본 뒤 연결 프로세스가 스스로 복구를 시작하기를 기다리는 시간.
/// 끊김에서 RECOVERING까지 지금까지 4.7~9.8초였다. 이 뒤에는 응답 없는 프로세스로 보고 바꿀 수 있게 한다.
pub const RECOVERY_GRACE: Duration = Duration::from_secs(15);

/// 응답 없음을 이보다 오래 다시 보지 않았으면 그 사이 회복했을 수 있으므로 새 끊김으로 센다. 화면은 5초 안에 다시 묻는다.
pub const RECOVERY_FORGET: Duration = Duration::from_secs(60);

/// 응답 없음을 처음 본 때와 마지막으로 본 때.
#[derive(Debug, Clone, Copy)]
pub struct Unresponsive {
    first: Instant,
    last: Instant,
}

/// 복구를 기다리는 중인지. 응답 없음을 계속 보는 동안에는 끝나는 때가 늦춰지지 않는다.
pub fn awaiting_recovery(
    seen: &mut Option<Unresponsive>,
    unresponsive: bool,
    now: Instant,
) -> bool {
    if !unresponsive {
        *seen = None;
        return false;
    }
    let first = seen
        .filter(|seen| now.duration_since(seen.last) < RECOVERY_FORGET)
        .map_or(now, |seen| seen.first);
    *seen = Some(Unresponsive { first, last: now });
    now.duration_since(first) < RECOVERY_GRACE
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "command", rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    Status {},
    Exits {},
    Connect {
        exit: String,
    },
    /// seen은 사용자가 보고 누른 상태다. 그 사이 바뀌었으면 해제하지 않는다.
    Disconnect {
        seen: State,
    },
}

/// 화면이 문장을 해석하지 않고 갈라야 하는 실패. 나머지는 kind 없이 문장만 준다.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 설정 파일이 없다.
    NoConfig,
    /// 설정 파일이 있지만 읽거나 해석하지 못했거나, 관리자가 아닌 계정이 바꿀 수 있어 믿지 않는다.
    BadConfig,
    /// 다른 연결이나 해제를 처리하고 있다.
    Busy,
    /// 화면이 본 상태가 아니라 해제하지 않았다.
    StateChanged,
    /// 드라이버를 쥐지 못해 터널을 지우지 않았다. 차단은 유지된다. 스스로 풀리지 않으면 Windows를 다시 시작해야 한다.
    DriverNotHeld,
    /// 차단이 없거나 확인하지 못해 터널을 지우지 않았거나 앞 연결을 끝내지 않았다. 지금 일부가 보호되지 않을 수 있다.
    BlockNotConfirmed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub kind: Option<Kind>,
    pub error: String,
}

impl Failure {
    pub fn new(kind: Kind, error: impl Into<String>) -> Self {
        Failure {
            kind: Some(kind),
            error: error.into(),
        }
    }
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Failure { kind: None, error }
    }
}

pub fn parse(line: &[u8]) -> Result<Request, String> {
    serde_json::from_slice(line).map_err(|error| format!("요청 형식 오류: {error}"))
}

/// `homevpn status --json`에서 서비스가 판단에 쓰는 값. 나머지는 그대로 화면에 넘긴다.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Observed {
    pub state: State,
    pub exit: Option<String>,
    pub killswitch_active: bool,
    /// 서비스가 채운다.
    #[serde(default)]
    pub awaiting_recovery: bool,
    /// 서비스가 채운다. 띄운 연결 프로세스가 아직 상태를 쓰지 못했다.
    #[serde(default)]
    pub starting: bool,
}

/// 살아 있는 연결 프로세스가 아직 상태를 쓰지 못했으면 읽은 상태는 앞 연결의 것이다. 시작하는 중으로 바꾸고 true.
pub fn mark_starting(observed: &mut Observed, exit: &str, holder_missing: bool) -> bool {
    observed.starting = holder_missing || observed.state == State::Disconnected;
    if observed.starting {
        observed.state = State::Connecting;
        observed.exit = Some(exit.into());
    }
    observed.starting
}

#[derive(Debug, PartialEq)]
pub enum ConnectPlan {
    Start,
    /// 응답 없는 연결 프로세스를 끝내고 같은 출구로 다시 연결한다. 차단표는 남는다.
    Replace,
}

pub fn plan_connect(
    observed: &Observed,
    exit: &str,
    holder_alive: bool,
) -> Result<ConnectPlan, Failure> {
    if observed.starting {
        return Err(Failure::new(Kind::Busy, "앞의 연결이 아직 시작하는 중"));
    }
    if let Some(current) = observed.exit.as_deref().filter(|current| *current != exit) {
        return Err(format!("출구 {current}의 연결 상태가 남아 있음. 먼저 해제해야 함").into());
    }
    // 어느 출구의 연결인지 모르면 그 프로세스를 끝내지 않는다. connect도 이 상태에서는 시작하지 못한다.
    if observed.state == State::Blocked && observed.exit.is_none() {
        return Err("상태 파일을 읽지 못해 연결하지 않음. 먼저 해제해야 함"
            .to_string()
            .into());
    }
    match (holder_alive, observed.state) {
        (false, _) => Ok(ConnectPlan::Start),
        (true, State::Blocked) if observed.awaiting_recovery => Err(Failure::new(
            Kind::Busy,
            "끊긴 연결이 스스로 복구하기를 기다리는 중",
        )),
        (true, State::Blocked) => Ok(ConnectPlan::Replace),
        (true, _) => Err("이미 연결돼 있거나 다른 homevpn이 연결 중"
            .to_string()
            .into()),
    }
}

/// 해제해도 되는지. 상태를 알 수 있으면 반드시 대조하고 true, 설정이나 상태를 읽지 못했으면(None) 대조 없이 false.
pub fn check_disconnect(observed: Option<&Observed>, seen: State) -> Result<bool, Failure> {
    let Some(observed) = observed else {
        return Ok(false);
    };
    if observed.state == seen {
        return Ok(true);
    }
    Err(Failure::new(
        Kind::StateChanged,
        format!(
            "상태가 {seen:?}에서 {:?}(으)로 바뀌어 해제하지 않음",
            observed.state
        ),
    ))
}

/// 시작한 연결의 상태를 화면에 알려도 되는지. connect는 상태를 먼저 쓰고 차단표를 걸므로 그 사이를 기다린다.
pub fn settled(observed: &Observed, unprotected_for: Duration) -> bool {
    !observed.starting
        && matches!(
            observed.state,
            State::Connecting | State::Connected | State::Recovering
        )
        && (observed.killswitch_active || unprotected_for >= KILLSWITCH_GRACE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(state: State, exit: Option<&str>, killswitch_active: bool) -> Observed {
        Observed {
            state,
            exit: exit.map(Into::into),
            killswitch_active,
            awaiting_recovery: false,
            starting: false,
        }
    }

    #[test]
    fn waiting_for_recovery_always_ends() {
        let start = Instant::now();
        let mut since = None;
        assert!(awaiting_recovery(&mut since, true, start));
        // 계속 물어도 끝나는 때가 늦춰지지 않는다.
        for seconds in 1..15 {
            let now = start + Duration::from_secs(seconds);
            assert!(awaiting_recovery(&mut since, true, now));
        }
        assert!(!awaiting_recovery(&mut since, true, start + RECOVERY_GRACE));
        assert!(!awaiting_recovery(
            &mut since,
            true,
            start + RECOVERY_GRACE * 2
        ));
        // 오래 묻지 않은 사이의 회복은 볼 수 없었으므로 새 끊김으로 센다.
        let asked_again = start + RECOVERY_GRACE * 2 + RECOVERY_FORGET;
        assert!(awaiting_recovery(&mut since, true, asked_again));
        let ended = asked_again + RECOVERY_GRACE;
        assert!(!awaiting_recovery(&mut since, true, ended));
        // 한 번 회복했으면 다음 끊김은 처음부터 센다.
        let later = start + RECOVERY_GRACE * 10;
        assert!(!awaiting_recovery(&mut since, false, later));
        assert!(awaiting_recovery(&mut since, true, later));
    }

    #[test]
    fn accepts_only_the_four_commands_without_extra_fields() {
        assert_eq!(parse(br#"{"command":"status"}"#), Ok(Request::Status {}));
        assert_eq!(parse(br#"{"command":"exits"}"#), Ok(Request::Exits {}));
        assert_eq!(
            parse(br#"{"command":"connect","exit":"home"}"#),
            Ok(Request::Connect {
                exit: "home".into()
            })
        );
        assert_eq!(
            parse(br#"{"command":"disconnect","seen":"BLOCKED"}"#),
            Ok(Request::Disconnect {
                seen: State::Blocked
            })
        );
        for refused in [
            r#"{"command":"uninstall"}"#,
            r#"{"command":"status","config":"C:\\x.json"}"#,
            r#"{"command":"connect"}"#,
            r#"{"command":"connect","exit":"home","path":"direct"}"#,
            r#"{"command":"disconnect"}"#,
            r#"{"command":"disconnect","seen":"blocked"}"#,
            r#"{"command":"status"}{"command":"status"}"#,
            "",
            "status",
        ] {
            assert!(parse(refused.as_bytes()).is_err(), "{refused}");
        }
    }

    #[test]
    fn replaces_the_holder_only_when_the_same_exit_is_blocked() {
        let blocked = observed(State::Blocked, Some("home"), true);
        assert_eq!(
            plan_connect(&blocked, "home", true),
            Ok(ConnectPlan::Replace)
        );
        assert_eq!(
            plan_connect(&blocked, "home", false),
            Ok(ConnectPlan::Start)
        );
        let waiting = Observed {
            awaiting_recovery: true,
            ..blocked.clone()
        };
        let refused = plan_connect(&waiting, "home", true).unwrap_err();
        assert_eq!(refused.kind, Some(Kind::Busy));
        // 기다리는 사이 연결 프로세스가 죽었으면 바로 다시 건다.
        assert_eq!(
            plan_connect(&waiting, "home", false),
            Ok(ConnectPlan::Start)
        );
        assert!(plan_connect(&blocked, "seoul", true).is_err());
        assert!(plan_connect(&blocked, "seoul", false).is_err());
        for state in [State::Connecting, State::Connected, State::Recovering] {
            assert!(plan_connect(&observed(state, Some("home"), true), "home", true).is_err());
        }
        let unreadable = observed(State::Blocked, None, true);
        assert!(plan_connect(&unreadable, "home", true).is_err());
        assert!(plan_connect(&unreadable, "home", false).is_err());
        let off = observed(State::Disconnected, None, false);
        assert_eq!(plan_connect(&off, "home", false), Ok(ConnectPlan::Start));
        assert!(plan_connect(&off, "home", true).is_err());
    }

    /// connect는 앞 연결을 풀지 않는다. 연결 프로세스를 끝내는 것은 막힌 같은 출구의 Replace뿐이다.
    #[test]
    fn another_exit_is_refused_before_anything_ends() {
        for state in [
            State::Connecting,
            State::Connected,
            State::Recovering,
            State::Blocked,
        ] {
            for holder_alive in [true, false] {
                let current = observed(state, Some("home"), true);
                let refused = plan_connect(&current, "seoul", holder_alive).unwrap_err();
                assert_eq!(refused.kind, None);
                assert!(refused.error.contains("먼저 해제"));
            }
        }
    }

    #[test]
    fn disconnect_needs_the_state_the_user_saw() {
        let connecting = observed(State::Connecting, Some("home"), true);
        assert_eq!(
            check_disconnect(Some(&connecting), State::Connecting),
            Ok(true)
        );
        assert_eq!(check_disconnect(None, State::Connecting), Ok(false));
        let failure = check_disconnect(Some(&connecting), State::Blocked).unwrap_err();
        assert_eq!(serde_json::to_value(failure.kind).unwrap(), "state_changed");
    }

    #[test]
    fn waits_for_the_killswitch_but_reports_when_it_never_comes() {
        let unprotected = observed(State::Connecting, Some("home"), false);
        assert!(!settled(&unprotected, Duration::ZERO));
        assert!(settled(&unprotected, KILLSWITCH_GRACE));
        let protected = observed(State::Connecting, Some("home"), true);
        assert!(settled(&protected, Duration::ZERO));
        // 앞 연결이 남긴 BLOCKED. 새 연결이 아직 상태를 쓰지 않았다.
        let stale = observed(State::Blocked, Some("home"), true);
        assert!(!settled(&stale, KILLSWITCH_GRACE));
    }

    #[test]
    fn a_connection_that_has_not_written_its_state_is_starting() {
        // 상태 파일이 없으면 소유권 이름이 있어도(이름과 상태 쓰기 사이) 시작하는 중이다.
        for holder_missing in [true, false] {
            let mut off = observed(State::Disconnected, None, false);
            assert!(mark_starting(&mut off, "home", holder_missing));
            assert_eq!(off.exit.as_deref(), Some("home"));
            assert_eq!(check_disconnect(Some(&off), State::Connecting), Ok(true));
            assert!(check_disconnect(Some(&off), State::Disconnected).is_err());
            assert!(!settled(&off, KILLSWITCH_GRACE));
            let refused = plan_connect(&off, "home", false).unwrap_err();
            assert_eq!(refused.kind, Some(Kind::Busy));
        }
        // 막힌 채 다시 연결할 때는 앞 연결의 BLOCKED가 읽힌다. 차단은 읽은 값 그대로 둔다.
        let mut stale = observed(State::Blocked, Some("home"), true);
        assert!(mark_starting(&mut stale, "home", true));
        assert_eq!(stale.state, State::Connecting);
        assert!(stale.killswitch_active);
        // 소유권을 얻고 상태를 쓴 연결은 읽은 그대로다.
        let mut blocked = observed(State::Blocked, Some("home"), true);
        assert!(!mark_starting(&mut blocked, "home", false));
        assert_eq!(blocked.state, State::Blocked);
    }

    #[test]
    fn reads_status_output() {
        let report = crate::plan::status(None, None, false);
        let text = serde_json::to_string(&report).unwrap();
        assert_eq!(
            serde_json::from_str::<Observed>(&text).unwrap(),
            observed(State::Disconnected, None, false)
        );
    }
}
