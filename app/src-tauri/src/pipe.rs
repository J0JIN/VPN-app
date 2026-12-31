//! 서비스의 파이프에서 오가는 줄(규격: 서비스 파이프 규격 PR 1). 요청도 응답도 JSON 한 줄이다.
//! 여기서는 줄을 만들고 읽기만 한다. 모르는 필드는 무시하고, 뜻을 알 수 없는 응답은 "확인 불가"로 돌려준다
//! (꺼짐이나 보호 중으로 짐작하지 않는다).

use serde_json::{json, Value};

use crate::service::{Active, ActiveState, Exit, Exits, Kind, Path, Refused, Reply, Unreachable};

pub fn status_request() -> String {
    json!({ "command": "status" }).to_string()
}

pub fn exits_request() -> String {
    json!({ "command": "exits" }).to_string()
}

pub fn connect_request(exit: &str) -> String {
    json!({ "command": "connect", "exit": exit }).to_string()
}

/// `seen`은 화면이 보고 있던 상태다. None은 꺼짐인데 차단이 남은 때(막힌 꺼짐)의 해제다.
pub fn disconnect_request(seen: Option<ActiveState>) -> String {
    let seen = match seen {
        None => "DISCONNECTED",
        Some(ActiveState::Connecting) => "CONNECTING",
        Some(ActiveState::Connected) => "CONNECTED",
        Some(ActiveState::Recovering) => "RECOVERING",
        Some(ActiveState::Blocked) => "BLOCKED",
    };
    json!({ "command": "disconnect", "seen": seen }).to_string()
}

fn object(line: &str) -> Option<Value> {
    serde_json::from_str::<Value>(line)
        .ok()
        .filter(Value::is_object)
}

fn text(value: &Value, name: &str) -> Option<String> {
    value[name].as_str().map(str::to_owned)
}

/// "2026-12-26T06:35:00Z" → 유닉스 초. 규격: UTC, 초 단위, 늘 Z로 끝난다.
fn unix_seconds(stamp: &str) -> Option<u64> {
    let bytes = stamp.as_bytes();
    let shaped = bytes.len() == 20
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let number = |from: usize, to: usize| stamp[from..to].parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    // 달마다의 날 수는 보지 않는다(2월 31일은 3월 3일로 읽힌다). 서비스가 만든 값이다.
    let clock = hour > 23 || minute > 59 || second > 59;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || clock {
        return None;
    }
    // Howard Hinnant의 days_from_civil(client/src/plan.rs의 format_utc를 거꾸로).
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146097 + day_of_era - 719468;
    u64::try_from(days * 86400 + hour * 3600 + minute * 60 + second).ok()
}

/// `status`의 응답.
pub fn read_status(line: &str) -> Result<Reply, Unreachable> {
    let answer = object(line).ok_or(Unreachable)?;
    if answer["ok"] != json!(true) {
        // 설정 파일을 읽지 못하면 상태 대신 실패와 두 값이 온다.
        let unreadable = match answer["kind"].as_str() {
            Some("no_config") => None,
            Some("bad_config") => Some(text(&answer, "error").unwrap_or_default()),
            // 종류 없는 실패: 서비스가 상태를 확인하지 못했다고 답한 것이다(명세 15.16절).
            // 모르는 종류는 종류 없는 것처럼 다룬다(서비스 규격).
            _ if answer["ok"] == json!(false)
                && (answer["kind"].is_null() || answer["kind"].is_string()) =>
            {
                return Ok(Reply::Unstated(text(&answer, "error").unwrap_or_default()));
            }
            // 그 밖의 실패는 뜻을 모른다.
            _ => return Err(Unreachable),
        };
        return Ok(Reply::Unconfigured {
            unreadable,
            killswitch_active: answer["killswitch_active"].as_bool().ok_or(Unreachable)?,
            connection_process: answer["connection_process"].as_bool().ok_or(Unreachable)?,
        });
    }
    match answer["pending"]["command"].as_str() {
        Some("connect") => return Ok(Reply::Starting),
        Some("disconnect") => return Ok(Reply::Pending),
        // 모르는 일이 진행 중이다. 직전 상태를 계속 보이지 않는다.
        Some(_) => return Err(Unreachable),
        None if !answer["pending"].is_null() => return Err(Unreachable),
        None => {}
    }
    let status = &answer["status"];
    // 값이 없으면 보호 중이라고도 꺼짐이라고도 말하지 않는다.
    let killswitch_active = status["killswitch_active"].as_bool().ok_or(Unreachable)?;
    let state = match status["state"].as_str().ok_or(Unreachable)? {
        "DISCONNECTED" => return Ok(Reply::Off { killswitch_active }),
        "CONNECTING" => ActiveState::Connecting,
        "CONNECTED" => ActiveState::Connected,
        "RECOVERING" => ActiveState::Recovering,
        "BLOCKED" => ActiveState::Blocked,
        _ => return Err(Unreachable),
    };
    let Some(exit) = text(status, "exit") else {
        // 출구 없는 차단됨(상태 파일을 읽지 못함). 그 밖의 상태가 출구 없이 오면 형식 오류다.
        // 이때의 이유 문장은 화면에 내지 않는다(명세 15.13절).
        return if state == ActiveState::Blocked {
            Ok(Reply::BlockedUnknown { killswitch_active })
        } else {
            Err(Unreachable)
        };
    };
    Ok(Reply::Active(Active {
        exit,
        state,
        path: match status["path"].as_str() {
            Some("direct") => Some(Path::Direct),
            Some("relay") => Some(Path::Relay),
            _ => None,
        },
        killswitch_active,
        awaiting_recovery: status["awaiting_recovery"].as_bool().ok_or(Unreachable)?,
        last_checked_unix: status["last_checked"].as_str().and_then(unix_seconds),
        error: text(status, "error"),
        relay_bytes: status["relay_bytes"].as_u64(),
    }))
}

/// `exits`의 응답.
pub fn read_exits(line: &str) -> Result<Exits, Unreachable> {
    let answer = object(line).ok_or(Unreachable)?;
    if answer["ok"] != json!(true) {
        return Ok(match answer["kind"].as_str() {
            Some("no_config") => Exits::Missing,
            Some("bad_config") => Exits::Unreadable(text(&answer, "error").unwrap_or_default()),
            // 뜻을 모르는 실패를 설정 문제로 그리지 않는다.
            _ => return Err(Unreachable),
        });
    }
    let listed = answer["exits"].as_array().ok_or(Unreachable)?;
    // 모르는 종류의 출구도 목록에 둔다(이름만 보인다). 이름이 없는 항목은 형식 오류다.
    let exits = listed
        .iter()
        .map(|exit| {
            Some(Exit {
                name: text(exit, "name")?,
                kind: match exit["kind"].as_str() {
                    Some("home") => Some(Kind::Home),
                    Some("cloud") => Some(Kind::Cloud),
                    _ => None,
                },
            })
        })
        .collect::<Option<Vec<Exit>>>()
        .ok_or(Unreachable)?;
    Ok(Exits::List {
        exits,
        connect_timeout_seconds: answer["connect_timeout_seconds"]
            .as_u64()
            .ok_or(Unreachable)?,
    })
}

/// `connect`와 `disconnect`의 응답. 모르는 kind는 그 밖의 실패로 다룬다.
/// 읽을 수 없는 줄은 답을 받지 못한 것이다(명령은 이미 나갔다).
pub fn read_command(line: &str) -> Result<(), Refused> {
    let answer = object(line).ok_or(Refused::Unknown)?;
    if answer["ok"] == json!(true) {
        return Ok(());
    }
    // 실패라고 분명히 말한 것만 실패다. 명령은 이미 나갔다.
    if answer["ok"] != json!(false) {
        return Err(Refused::Unknown);
    }
    let sentence = text(&answer, "error").unwrap_or_default();
    Err(match answer["kind"].as_str() {
        Some("busy") => Refused::Busy,
        Some("state_changed") => Refused::Stale(sentence),
        Some("no_config" | "bad_config") => Refused::NoConfig(sentence),
        Some("driver_not_held") => Refused::NotHeld(sentence),
        Some("block_not_confirmed") => Refused::NotConfirmed(sentence),
        _ => Refused::Failed(sentence),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 요청은_규격의_줄과_같다() {
        assert_eq!(status_request(), r#"{"command":"status"}"#);
        assert_eq!(exits_request(), r#"{"command":"exits"}"#);
        assert_eq!(
            connect_request("home"),
            r#"{"command":"connect","exit":"home"}"#
        );
        assert_eq!(
            disconnect_request(Some(ActiveState::Blocked)),
            r#"{"command":"disconnect","seen":"BLOCKED"}"#
        );
        assert_eq!(
            disconnect_request(None),
            r#"{"command":"disconnect","seen":"DISCONNECTED"}"#
        );
        // 출구 이름의 따옴표가 줄을 깨지 않는다.
        assert!(connect_request("a\"b\n").ends_with(r#""exit":"a\"b\n"}"#));
    }

    #[test]
    fn 상태의_응답을_읽는다() {
        let connected = r#"{"ok": true, "pending": null, "status": {"state": "CONNECTED", "exit": "home", "killswitch_active": true, "path": "relay", "endpoint": null, "last_checked": "2026-12-26T06:35:00Z", "error": null, "awaiting_recovery": false, "rtt_ms": null, "relay_bytes": 1200, "새 필드": 1}, "더": []}"#;
        assert_eq!(
            read_status(connected),
            Ok(Reply::Active(Active {
                exit: "home".into(),
                state: ActiveState::Connected,
                path: Some(Path::Relay),
                killswitch_active: true,
                awaiting_recovery: false,
                last_checked_unix: Some(1_798_266_900),
                error: None,
                relay_bytes: Some(1200),
            }))
        );
        let pending = |command: &str| {
            format!(
                r#"{{"ok": true, "pending": {{"command": "{command}", "exit": "home"}}, "status": null}}"#
            )
        };
        assert_eq!(read_status(&pending("connect")), Ok(Reply::Starting));
        assert_eq!(read_status(&pending("disconnect")), Ok(Reply::Pending));
        assert_eq!(read_status(&pending("새 명령")), Err(Unreachable));

        let status =
            |fields: &str| format!(r#"{{"ok": true, "pending": null, "status": {{{fields}}}}}"#);
        assert_eq!(
            read_status(&status(
                r#""state": "DISCONNECTED", "exit": null, "killswitch_active": true, "error": "차단만 남아 인터넷이 막혀 있음""#
            )),
            Ok(Reply::Off {
                killswitch_active: true
            })
        );
        assert_eq!(
            read_status(&status(
                r#""state": "BLOCKED", "exit": null, "killswitch_active": true, "error": "해석 실패""#
            )),
            Ok(Reply::BlockedUnknown {
                killswitch_active: true
            })
        );
        // 설정 파일을 읽지 못하면 차단표와 연결 프로세스만 온다.
        assert_eq!(
            read_status(
                r#"{"ok": false, "kind": "no_config", "error": "설정 파일 없음", "killswitch_active": true, "connection_process": false}"#
            ),
            Ok(Reply::Unconfigured {
                unreadable: None,
                killswitch_active: true,
                connection_process: false
            })
        );
        assert_eq!(
            read_status(
                r#"{"ok": false, "kind": "bad_config", "error": "해석 실패", "killswitch_active": false, "connection_process": true}"#
            ),
            Ok(Reply::Unconfigured {
                unreadable: Some("해석 실패".into()),
                killswitch_active: false,
                connection_process: true
            })
        );
        let waiting = read_status(&status(
            r#""state": "BLOCKED", "exit": "home", "killswitch_active": true, "awaiting_recovery": true, "path": null"#,
        ));
        assert!(
            matches!(waiting, Ok(Reply::Active(active)) if active.awaiting_recovery && active.path.is_none())
        );

        // 뜻을 알 수 없으면 확인 불가다. 꺼짐이나 보호 중으로 짐작하지 않는다.
        assert_eq!(
            read_status(r#"{"ok": false, "error": "차단을 확인하지 못함", "kind": null}"#),
            Ok(Reply::Unstated("차단을 확인하지 못함".into()))
        );
        assert_eq!(
            read_status(r#"{"ok": false, "error": "새 종류의 실패", "kind": "new_kind"}"#),
            Ok(Reply::Unstated("새 종류의 실패".into()))
        );
        for broken in [
            "",
            "서비스가 아님",
            "[]",
            r#"{"ok": false, "error": "설정 파일이 없음", "kind": "no_config"}"#,
            r#"{"ok": false, "error": "종류가 글이 아님", "kind": 7}"#,
            r#"{"error": "ok가 없음", "kind": null}"#,
            r#"{"ok": true, "pending": null, "status": null}"#,
            &status(r#""state": "CONNECTED", "exit": "home""#),
            &status(r#""state": "CONNECTED", "exit": "home", "killswitch_active": true"#),
            &status(r#""state": "CONNECTED", "exit": null, "killswitch_active": true"#),
            &status(r#""state": "새 상태", "exit": "home", "killswitch_active": true"#),
            &status(r#""state": "DISCONNECTED", "exit": null, "killswitch_active": "false""#),
        ] {
            assert_eq!(read_status(broken), Err(Unreachable), "{broken}");
        }
    }

    #[test]
    fn 확인한_때는_유닉스_초로_바꾼다() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2000-02-29T23:59:59Z"), Some(951_868_799));
        assert_eq!(unix_seconds("2026-12-26T06:35:00Z"), Some(1_798_266_900));
        for broken in [
            "",
            "2026-12-26 06:35:00Z",
            "2026-13-26T06:35:00Z",
            "2026-12-26T06:35:60Z",
            "2026-12-26T06:35:00+09:00",
            "어제",
        ] {
            assert_eq!(unix_seconds(broken), None, "{broken}");
        }
    }

    #[test]
    fn 출구_목록의_응답을_읽는다() {
        let listed = r#"{"ok": true, "exits": [{"name": "home", "kind": "home"}, {"name": "seoul", "kind": "cloud"}, {"name": "x", "kind": "새 종류"}], "connect_timeout_seconds": 15}"#;
        let exit = |name: &str, kind| Exit {
            name: name.into(),
            kind,
        };
        let (home, cloud) = (Some(Kind::Home), Some(Kind::Cloud));
        assert_eq!(
            read_exits(listed),
            Ok(Exits::List {
                exits: vec![exit("home", home), exit("seoul", cloud), exit("x", None)],
                connect_timeout_seconds: 15,
            })
        );
        assert_eq!(
            read_exits(r#"{"ok": false, "error": "설정 파일이 없음", "kind": "no_config"}"#),
            Ok(Exits::Missing)
        );
        assert_eq!(
            read_exits(r#"{"ok": false, "error": "해석 실패", "kind": "bad_config"}"#),
            Ok(Exits::Unreadable("해석 실패".into()))
        );
        assert_eq!(
            read_exits(r#"{"ok": false, "error": "그 밖의 실패", "kind": null}"#),
            Err(Unreachable)
        );
        assert_eq!(read_exits(r#"{"ok": true, "exits": []}"#), Err(Unreachable));
        let nameless =
            r#"{"ok": true, "exits": [{"kind": "home"}], "connect_timeout_seconds": 15}"#;
        assert_eq!(read_exits(nameless), Err(Unreachable));
        assert_eq!(read_exits("{"), Err(Unreachable));
    }

    #[test]
    fn 명령의_응답을_읽는다() {
        let refused = |kind: &str| format!(r#"{{"ok": false, "error": "문장", "kind": {kind}}}"#);
        assert_eq!(read_command(r#"{"ok": true}"#), Ok(()));
        assert_eq!(read_command(&refused(r#""busy""#)), Err(Refused::Busy));
        assert_eq!(
            read_command(&refused(r#""state_changed""#)),
            Err(Refused::Stale("문장".into()))
        );
        assert_eq!(
            read_command(&refused(r#""no_config""#)),
            Err(Refused::NoConfig("문장".into()))
        );
        assert_eq!(
            read_command(&refused(r#""driver_not_held""#)),
            Err(Refused::NotHeld("문장".into()))
        );
        assert_eq!(
            read_command(&refused(r#""block_not_confirmed""#)),
            Err(Refused::NotConfirmed("문장".into()))
        );
        for kind in ["null", r#""새 종류""#] {
            assert_eq!(
                read_command(&refused(kind)),
                Err(Refused::Failed("문장".into()))
            );
        }
        assert_eq!(read_command(""), Err(Refused::Unknown));
        assert_eq!(read_command("{}"), Err(Refused::Unknown));
        assert_eq!(read_command(r#"{"ok": tr"#), Err(Refused::Unknown));
    }
}
