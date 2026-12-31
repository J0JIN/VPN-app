//! 부작용 없는 로직: 상태 전이, 저장 상태, 상태 출력, 차단표(Linux)와 resolv.conf 내용.

use crate::config::Exit;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::fmt::Write;
use std::net::{Ipv4Addr, SocketAddrV4};

#[cfg(target_os = "linux")]
pub const INTERFACE: &str = "hv0";
#[cfg(windows)]
pub const INTERFACE: &str = "HomeVPN";
/// WireGuard 소켓에 붙이는 표시이자 터널 경로표 번호. wg-quick 기본값(51820)과 겹치지 않게 고른다.
#[cfg(target_os = "linux")]
pub const FWMARK: u32 = 18518;
#[cfg(target_os = "linux")]
pub const NFT_TABLE: &str = "homevpn";
#[cfg(target_os = "linux")]
pub const RULE_PRIORITY_GATEWAY: u32 = 31999;
/// 앱이 만든 응답 규칙(linux.rs의 allow_replies)의 표시. 주소를 몰라도 우선순위, 경로표, 이 표시가 모두 맞는 것을 모아 지운다.
#[cfg(target_os = "linux")]
pub const RULE_PROTOCOL: &str = "86";
#[cfg(target_os = "linux")]
pub const RULE_PRIORITY_SUPPRESS: u32 = 32000;
#[cfg(target_os = "linux")]
pub const RULE_PRIORITY_TUNNEL: u32 = 32001;

/// 집 출구의 연결 프로세스가 터널 밖으로 보낼 수 있는 곳.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Tcp(SocketAddrV4),
    Udp(SocketAddrV4),
    /// 이 주소들의 모든 UDP 포트
    UdpHosts(Vec<Ipv4Addr>),
}

/// 집 연결의 연결성 검사 동안 나갈 수 있는 곳. 단계별 허용 중 가장 많다.
pub fn check_destinations(
    control_server: SocketAddrV4,
    stun_server: SocketAddrV4,
    candidates: Vec<Ipv4Addr>,
    relay: Option<SocketAddrV4>,
    mode: PathMode,
) -> Vec<Destination> {
    let mut destinations = vec![Destination::Tcp(control_server)];
    if mode != PathMode::Relay {
        destinations.push(Destination::UdpHosts(candidates));
        destinations.push(Destination::Udp(stun_server));
    }
    destinations.extend(relay.map(Destination::Udp));
    destinations
}

/// `--path`. Auto는 직접을 먼저 시도하고 안 되면 중계한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathMode {
    Auto,
    Direct,
    Relay,
}

impl PathMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "direct" => Some(Self::Direct),
            "relay" => Some(Self::Relay),
            _ => None,
        }
    }

    #[cfg(any(target_os = "linux", test))]
    /// 이미 이어진 경로가 요청과 맞는지. 다르면 같은 출구라도 연결된 것으로 답하지 않는다.
    pub fn accepts(self, path: Option<LinkPath>) -> bool {
        match self {
            Self::Auto => true,
            // 경로를 적지 않던 판이 남긴 상태는 직접 연결뿐이다.
            Self::Direct => path != Some(LinkPath::Relay),
            Self::Relay => path == Some(LinkPath::Relay),
        }
    }
}

/// 실제로 이어진 경로.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkPath {
    Direct,
    Relay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum State {
    Disconnected,
    Connecting,
    Connected,
    /// 이어졌던 집 경로가 끊겨 같은 집으로 다시 잇는 중. 차단표와 터널 경로는 그대로다.
    Recovering,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    ConnectRequested,
    Verified,
    VerificationFailed,
    CheckFailed,
    PathLost,
}

/// CONNECTING에서 다시 연결 요청을 받는 경우는 connect가 중간에 죽은 뒤의 재시도다.
/// 해제는 상태 파일을 지우는 것이므로(파일 없음 = DISCONNECTED) 전이로 다루지 않는다.
pub fn transition(from: State, event: Event) -> Result<State, String> {
    use Event::*;
    use State::*;
    match (from, event) {
        (_, ConnectRequested) => Ok(Connecting),
        (Connecting, Verified) => Ok(Connected),
        (Connecting, VerificationFailed) => Ok(Blocked),
        (Connected, CheckFailed) => Ok(Blocked),
        (Connected, PathLost) => Ok(Recovering),
        (Recovering, Verified) => Ok(Connected),
        (Recovering, VerificationFailed) => Ok(Blocked),
        _ => Err(format!("허용되지 않은 상태 전이: {from:?} -> {event:?}")),
    }
}

/// 디스크(state_dir)에 남기는 상태. 키는 넣지 않는다. 파일이 없으면 DISCONNECTED다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub exit: String,
    /// 해제할 때 게이트웨이 규칙을 정확히 지정해 지우려고 남긴다. 설정이 바뀌어도 지울 수 있다.
    pub gateway: Ipv4Addr,
    pub state: State,
    pub last_checked_unix: Option<u64>,
    pub error: Option<String>,
    /// 집 출구에서 이어진(끊긴 뒤에는 마지막으로 이어졌던) 경로. 아직 없으면 None.
    #[serde(default)]
    pub path: Option<LinkPath>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Status {
    pub exit: Option<String>,
    pub path: Option<LinkPath>,
    pub endpoint: Option<String>,
    pub state: State,
    /// 앱의 차단표가 지금 실제로 있는지. 없으면 상태와 무관하게 트래픽이 보호되지 않는다.
    pub killswitch_active: bool,
    pub last_checked: Option<String>,
    pub error: Option<String>,
    pub rtt_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub loss_percent: Option<f64>,
    pub relay_bytes: Option<u64>,
}

#[cfg(windows)]
pub const UNPROTECTED: &str =
    "차단표가 없어 트래픽이 보호되지 않음(다른 프로그램이 지웠거나 차단표 적용 실패). homevpn disconnect 뒤 다시 연결할 것";
#[cfg(not(windows))]
pub const UNPROTECTED: &str =
    "차단표가 없어 트래픽이 보호되지 않음(Linux의 재부팅, 외부의 방화벽 초기화, 또는 차단표 적용 실패). homevpn disconnect 뒤 다시 연결할 것";

/// 측정하지 않은 품질 값(RTT, 지터, 손실률)은 빈 값으로 둔다. 중계 사용량은 집 출구일 때 부르는 쪽이 채운다.
pub fn status(saved: Option<&Saved>, exit: Option<&Exit>, killswitch_active: bool) -> Status {
    let empty = Status {
        exit: None,
        path: None,
        endpoint: None,
        state: State::Disconnected,
        killswitch_active,
        last_checked: None,
        error: None,
        rtt_ms: None,
        jitter_ms: None,
        loss_percent: None,
        relay_bytes: None,
    };
    match saved {
        // 상태 파일만 지워지고 차단이 남은 경우. 꺼진 것으로만 보이면 막힌 이유를 알 수 없다.
        None => Status {
            error: killswitch_active
                .then(|| "차단만 남아 인터넷이 막혀 있음. disconnect하면 풀림".into()),
            ..empty
        },
        Some(saved) => Status {
            exit: Some(saved.exit.clone()),
            // 클라우드 출구(exit가 있음)는 중계 없이 게이트웨이에 바로 붙는다.
            // 연결됐는데 경로 기록이 없으면 직접만 되던 옛 판이 남긴 상태다.
            path: match exit {
                Some(_) => Some(LinkPath::Direct),
                None if saved.state == State::Connected => saved.path.or(Some(LinkPath::Direct)),
                None => saved.path,
            },
            endpoint: exit.map(|exit| exit.endpoint.to_string()),
            state: saved.state,
            last_checked: saved.last_checked_unix.map(format_utc),
            error: if killswitch_active {
                saved.error.clone()
            } else {
                Some(UNPROTECTED.into())
            },
            ..empty
        },
    }
}

/// 상태 파일을 읽지 못할 때의 보고. 꺼진 것으로 보이면 막힌 이유를 알 수 없으므로 막는 쪽으로 알린다.
pub fn unreadable(error: String, killswitch_active: bool) -> Status {
    Status {
        state: State::Blocked,
        error: Some(if killswitch_active {
            error
        } else {
            format!("{UNPROTECTED}; {error}")
        }),
        ..status(None, None, killswitch_active)
    }
}

pub fn format_utc(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86400) as i64;
    let seconds_of_day = unix_seconds % 86400;
    // Howard Hinnant의 civil_from_days
    let shifted = days + 719468;
    let era = shifted.div_euclid(146097);
    let day_of_era = shifted - era * 146097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds_of_day / 3600,
        seconds_of_day / 60 % 60,
        seconds_of_day % 60
    )
}

/// 출력 방향 차단표. 루프백, 터널의 IPv4, WireGuard 소켓이 게이트웨이로 보내는 UDP만 허용한다.
/// 같은 이름의 표가 있으면 한 트랜잭션 안에서 지우고 다시 만들어, 반복 적용해도 규칙이 겹치지 않는다.
#[cfg(target_os = "linux")]
pub fn killswitch_ruleset(exit: &Exit) -> String {
    killswitch_ruleset_marked(&[format!(
        "ip daddr {} udp dport {}",
        exit.endpoint.ip(),
        exit.endpoint.port()
    )])
}

/// 표시(FWMARK)를 단 앱 소켓이 바깥으로 보낼 수 있는 곳만 다른 차단표. 각 항목은 nft 조건이다.
/// 표시는 root만 달 수 있다(SO_MARK에 CAP_NET_ADMIN 필요).
#[cfg(target_os = "linux")]
pub fn killswitch_ruleset_marked(destinations: &[String]) -> String {
    let mut text = String::new();
    writeln!(text, "add table inet {NFT_TABLE}").unwrap();
    writeln!(text, "delete table inet {NFT_TABLE}").unwrap();
    writeln!(text, "table inet {NFT_TABLE} {{").unwrap();
    writeln!(text, "\tchain output {{").unwrap();
    writeln!(text, "\t\ttype filter hook output priority 0; policy drop;").unwrap();
    writeln!(text, "\t\toifname \"lo\" accept").unwrap();
    writeln!(text, "\t\toifname \"{INTERFACE}\" meta nfproto ipv4 accept").unwrap();
    for destination in destinations {
        writeln!(text, "\t\tmeta mark {FWMARK} {destination} accept").unwrap();
    }
    writeln!(text, "\t}}").unwrap();
    // 컨테이너·VM처럼 이 기기가 전달하는 트래픽은 output 훅을 지나지 않는다. 터널로 나가는 IPv4와 그 응답만 허용한다.
    writeln!(text, "\tchain forward {{").unwrap();
    writeln!(
        text,
        "\t\ttype filter hook forward priority 0; policy drop;"
    )
    .unwrap();
    writeln!(text, "\t\toifname \"{INTERFACE}\" meta nfproto ipv4 accept").unwrap();
    writeln!(
        text,
        "\t\tiifname \"{INTERFACE}\" ct state established,related accept"
    )
    .unwrap();
    writeln!(text, "\t}}").unwrap();
    writeln!(text, "}}").unwrap();
    text
}

/// 앱이 쓴 resolv.conf의 첫 줄. 상태 파일이 없어도 앱이 쓴 내용인지 알아볼 수 있다.
#[cfg(target_os = "linux")]
pub const RESOLV_MARKER: &str =
    "# homevpn이 만든 파일. homevpn disconnect가 원래 내용으로 되돌린다.\n";

/// 지금의 resolv.conf를 해제할 때 되돌릴 원본으로 저장할지. 앱이 바꾼 내용이나 쓰다 만 빈 파일로 저장된 원본을 덮으면
/// 되돌릴 수 없다. 그 밖에는 다른 프로그램이 다시 쓴 것이므로 새 원본이다.
#[cfg(target_os = "linux")]
pub fn is_new_original(current: &str, original_saved: bool) -> bool {
    !original_saved || !(current.starts_with(RESOLV_MARKER) || current.trim().is_empty())
}

#[cfg(target_os = "linux")]
pub fn resolv_conf(exit: &Exit) -> String {
    let mut text = String::from(RESOLV_MARKER);
    for server in &exit.dns {
        writeln!(text, "nameserver {server}").unwrap();
    }
    text
}

#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
pub enum DnsRestore {
    WriteOriginal,
    AlreadyOriginal,
    /// 앱이 쓴 뒤 다른 프로그램이 바꿨다. 그 내용을 덮어쓰지 않는다.
    ChangedByOther,
}

#[cfg(target_os = "linux")]
pub fn dns_restore(current: &str, original: &str) -> DnsRestore {
    if current == original {
        DnsRestore::AlreadyOriginal
    } else if current.starts_with(RESOLV_MARKER) {
        DnsRestore::WriteOriginal
    } else {
        DnsRestore::ChangedByOther
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Exit;

    fn exit() -> Exit {
        Exit {
            endpoint: "203.0.113.10:51820".parse().unwrap(),
            public_key: [7; 32],
            tunnel_address: "10.66.0.2".parse().unwrap(),
            tunnel_prefix: 32,
            tunnel_check_ip: "10.66.0.1".parse().unwrap(),
            dns: vec!["10.66.0.1".parse().unwrap(), "10.66.0.3".parse().unwrap()],
            egress_check: "192.0.2.10:80".parse().unwrap(),
            expected_egress_ip: "203.0.113.10".parse().unwrap(),
            reach_check: None,
        }
    }

    #[test]
    fn connected_only_through_verification() {
        use Event::*;
        use State::*;
        assert_eq!(transition(Disconnected, ConnectRequested), Ok(Connecting));
        assert_eq!(transition(Connecting, Verified), Ok(Connected));
        assert_eq!(transition(Connecting, VerificationFailed), Ok(Blocked));
        assert_eq!(transition(Connected, CheckFailed), Ok(Blocked));
        assert_eq!(transition(Blocked, ConnectRequested), Ok(Connecting));
        assert_eq!(transition(Connecting, ConnectRequested), Ok(Connecting));
        assert_eq!(transition(Connected, PathLost), Ok(Recovering));
        assert_eq!(transition(Recovering, Verified), Ok(Connected));
        assert_eq!(transition(Recovering, VerificationFailed), Ok(Blocked));
        assert!(transition(Blocked, PathLost).is_err());
        assert!(transition(Disconnected, Verified).is_err());
        assert!(transition(Blocked, Verified).is_err());
        assert!(transition(Connected, Verified).is_err());
        assert!(transition(Blocked, CheckFailed).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn killswitch_allows_only_tunnel_and_gateway() {
        let rules = killswitch_ruleset(&exit());
        assert!(rules.starts_with("add table inet homevpn\ndelete table inet homevpn\n"));
        assert!(rules.contains("policy drop;"));
        assert!(rules.contains("oifname \"hv0\" meta nfproto ipv4 accept"));
        assert!(rules.contains("meta mark 18518 ip daddr 203.0.113.10 udp dport 51820 accept"));
        assert!(rules.contains("hook forward priority 0; policy drop;"));
        assert!(rules.contains("iifname \"hv0\" ct state established,related accept"));
        assert_eq!(rules.matches("accept").count(), 5);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resolv_conf_lists_exit_dns() {
        let text = resolv_conf(&exit());
        assert!(text.ends_with("nameserver 10.66.0.1\nnameserver 10.66.0.3\n"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dns_restore_keeps_foreign_changes() {
        let ours = resolv_conf(&exit());
        assert_eq!(dns_restore(&ours, "orig"), DnsRestore::WriteOriginal);
        assert_eq!(dns_restore("orig", "orig"), DnsRestore::AlreadyOriginal);
        assert_eq!(
            dns_restore("nameserver 192.0.2.53\n", "orig"),
            DnsRestore::ChangedByOther
        );
    }

    #[test]
    fn status_leaves_unmeasured_values_empty() {
        let disconnected = serde_json::to_value(status(None, None, false)).unwrap();
        assert_eq!(disconnected["state"], "DISCONNECTED");
        assert!(disconnected["exit"].is_null());

        let saved = Saved {
            exit: "seoul".into(),
            gateway: "203.0.113.10".parse().unwrap(),
            state: State::Connected,
            last_checked_unix: Some(1_798_000_000),
            error: None,
            path: None,
        };
        let value = serde_json::to_value(status(Some(&saved), Some(&exit()), true)).unwrap();
        assert_eq!(value["killswitch_active"], true);
        assert_eq!(value["exit"], "seoul");
        assert_eq!(value["state"], "CONNECTED");
        assert_eq!(value["endpoint"], "203.0.113.10:51820");
        assert_eq!(value["last_checked"], "2026-12-23T04:26:40Z");
        for key in [
            "rtt_ms",
            "jitter_ms",
            "loss_percent",
            "relay_bytes",
            "error",
        ] {
            assert!(value[key].is_null(), "{key}");
        }

        assert_eq!(value["path"], "direct");
        let relayed = Saved {
            path: Some(LinkPath::Relay),
            ..saved.clone()
        };
        let value = serde_json::to_value(status(Some(&relayed), None, true)).unwrap();
        assert_eq!(value["path"], "relay");

        let unprotected = status(Some(&saved), Some(&exit()), false);
        assert_eq!(unprotected.state, State::Connected);
        assert_eq!(unprotected.error.as_deref(), Some(UNPROTECTED));
        assert_eq!(UNPROTECTED.contains("Linux"), cfg!(not(windows)));
    }

    #[test]
    fn saved_state_without_path_still_loads() {
        let old = r#"{"exit": "home", "gateway": "203.0.113.20", "state": "CONNECTED",
            "last_checked_unix": 1798000000, "error": null}"#;
        let saved: Saved = serde_json::from_str(old).unwrap();
        assert_eq!(saved.path, None);
        assert_eq!(
            status(Some(&saved), None, true).path,
            Some(LinkPath::Direct)
        );
        assert!(PathMode::Auto.accepts(saved.path) && PathMode::Direct.accepts(saved.path));
        assert!(!PathMode::Relay.accepts(saved.path));
        assert!(!PathMode::Direct.accepts(Some(LinkPath::Relay)));
        assert!(!PathMode::Relay.accepts(Some(LinkPath::Direct)));
    }

    #[test]
    fn formats_utc() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc(1_798_243_199), "2026-12-25T23:59:59Z");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resolv_original_is_replaced_only_by_another_program() {
        assert!(is_new_original("nameserver 10.1.0.1\n", false));
        assert!(is_new_original("nameserver 10.1.0.1\n", true));
        assert!(!is_new_original("", true));
        assert!(!is_new_original(
            &format!("{RESOLV_MARKER}\nnameserver 1.1.1.1\n"),
            true
        ));
    }
}
