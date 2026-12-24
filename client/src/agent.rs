//! Home Agent(`homevpn agent`): 집 PC에서 승인된 클라이언트 하나의 터널을 받아 인터넷으로만 전달한다.
//!
//! 설정은 HOMEVPN_AGENT_CONFIG(기본 /etc/homevpn/agent.json)에서 읽는다. 상태는 status_file에 JSON으로 쓴다.
//!
//! - 연결: 클라이언트가 연결 시도마다 새 세션을 연다. Agent는 `GET /peers/<클라이언트>`를 주기적으로 불러
//!   처음 보는 활성 세션이 생기면 후보를 교환하고 ICE와 어댑터로 터널을 잇는다. Agent는 세션을 만들지 않는다.
//! - 세션 만료(제어 서버의 TTL)는 후보 교환의 유효 기간일 뿐 터널 수명이 아니다. 터널은 같은 조회가
//!   승인을 확인하는 동안 유지된다. 거부(폐기, 쌍 해제)를 받으면 바로, 제어 서버에 닿지 않는 시간이
//!   유예를 넘으면 터널을 끊는다(피어를 지운다).
//! - 접근 제한: 터널에서 들어온 것은 막힌 대역(집 LAN 등) 밖의 인터넷으로만 전달하고 NAT한다.
//!   Agent 자신으로는 ping과 진단 포트(송신 IP 조회)만 받는다. 규칙은 scripts/gateway.sh와 같은 구조다.

use crate::config::decode_key;
use crate::control::{self, ControlClient, ControlError};
use crate::ice::{Ended, IceLink};
use crate::net;
use crate::plan::PathMode;
use crate::signals::{self, STATS_REQUESTED};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const NFT_TABLE: &str = "homevpn_agent";
/// 다른 프로그램(nftables.service의 다시 읽기, `nft flush ruleset`)이 표를 지웠는지.
/// 표 없이 전달을 켜 두면 터널에서 집 LAN과 호스트로 열리므로, 알아차리면 정리하고 실패로 끝낸다.
static TABLE_LOST: AtomicBool = AtomicBool::new(false);
/// 지금 연결 시도에서 STUN으로 얻은 집의 공인 주소. 진단 포트가 돌려준다. 시도가 끝나면 비운다.
static HOME_ADDRESS: Mutex<Option<Ipv4Addr>> = Mutex::new(None);
const LOOP_WAIT: Duration = Duration::from_millis(200);
const DIAGNOSTIC_IO_TIMEOUT: Duration = Duration::from_secs(2);
/// 거부된 동안의 조회 간격. 2초마다 물으면 서버에 거부 로그가 하루 4만 줄 넘게 쌓인다.
const REJECTED_CHECK_INTERVAL: Duration = Duration::from_secs(30);
/// 설정과 무관하게 늘 막는 대역: 사설망, 링크 로컬(클라우드 메타데이터 포함), CGNAT, 멀티캐스트.
const ALWAYS_BLOCKED: [&str; 6] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "100.64.0.0/10",
    "224.0.0.0/4",
];

/// IPv4 대역(주소/길이). 주소의 호스트 부분은 버린다.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Prefix {
    network: Ipv4Addr,
    length: u8,
}

impl Prefix {
    fn mask(length: u8) -> u32 {
        u32::MAX.checked_shl(32 - u32::from(length)).unwrap_or(0)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let (address, length) = text.split_once('/').unwrap_or((text, "32"));
        let address: Ipv4Addr = address
            .parse()
            .map_err(|_| format!("IPv4 대역이 아님: {text}"))?;
        let length: u8 = length
            .parse()
            .ok()
            .filter(|length| *length <= 32)
            .ok_or_else(|| format!("대역 길이가 0~32가 아님: {text}"))?;
        Ok(Self {
            network: Ipv4Addr::from(u32::from(address) & Self::mask(length)),
            length,
        })
    }

    fn contains(&self, address: Ipv4Addr) -> bool {
        u32::from(address) & Self::mask(self.length) == u32::from(self.network)
    }
}

impl std::fmt::Display for Prefix {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}", self.network, self.length)
    }
}

fn default_connect_timeout() -> u64 {
    15
}
fn default_check_interval() -> u64 {
    2
}
fn default_unreachable_grace() -> u64 {
    60
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    peer: String,
    peer_public_key: String,
    peer_tunnel_address: String,
    private_key_file: PathBuf,
    interface: String,
    tunnel_address: String,
    listen_port: u16,
    wan_interface: String,
    blocked_destinations: Vec<String>,
    control_server: String,
    control_certificate: PathBuf,
    control_key: PathBuf,
    control_ca: PathBuf,
    stun_server: String,
    diagnostic_port: u16,
    status_file: PathBuf,
    #[serde(default = "default_connect_timeout")]
    connect_timeout_seconds: u64,
    /// 폐기 확인 간격. 기본 2초(사용자 결정, 2026-12-22)
    #[serde(default = "default_check_interval")]
    revocation_check_seconds: u64,
    /// 제어 서버에 닿지 않아도 터널을 유지하는 시간. 기본 60초(사용자 결정, 2026-12-22)
    #[serde(default = "default_unreachable_grace")]
    control_unreachable_grace_seconds: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct Config {
    /// 제어 서버에 등록된 클라이언트 기기 이름
    peer: String,
    /// 관리자가 확인해 둔 클라이언트의 WireGuard 공개키. 제어 서버가 다른 값을 주면 연결하지 않는다.
    peer_public_key: [u8; 32],
    peer_tunnel_address: Ipv4Addr,
    private_key_file: PathBuf,
    interface: String,
    tunnel_address: Ipv4Addr,
    tunnel_prefix: Prefix,
    listen_port: u16,
    /// 인터넷 방향 인터페이스. 터널에서 온 것은 이쪽으로만 나간다.
    wan_interface: String,
    /// 터널에서 가면 안 되는 대역. ALWAYS_BLOCKED에 설정의 것을 더한다. ICE 후보 필터에도 쓴다.
    blocked_destinations: Vec<Prefix>,
    control_server: SocketAddrV4,
    control_certificate: PathBuf,
    control_key: PathBuf,
    control_ca: PathBuf,
    stun_server: SocketAddrV4,
    diagnostic_port: u16,
    status_file: PathBuf,
    connect_timeout: Duration,
    check_interval: Duration,
    unreachable_grace: Duration,
}

/// nft 규칙과 URL에 그대로 들어가므로 글자를 제한한다.
fn checked_name(field: &str, text: &str, max_length: usize) -> Result<String, String> {
    let valid = !text.is_empty()
        && text.len() <= max_length
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_.-".contains(character));
    valid
        .then(|| text.to_string())
        .ok_or_else(|| format!("{field}: 영문, 숫자, _.- 로 된 {max_length}자 이하가 아님"))
}

fn socket_address(field: &str, text: &str) -> Result<SocketAddrV4, String> {
    text.parse()
        .map_err(|_| format!("{field}: IPv4 주소:포트가 아님: {text}"))
}

fn parse_config(text: &str) -> Result<Config, String> {
    let raw: RawConfig =
        serde_json::from_str(text).map_err(|error| format!("설정 해석 실패: {error}"))?;
    let (tunnel_address, _) = raw
        .tunnel_address
        .split_once('/')
        .ok_or("tunnel_address: 주소/길이 형식이 아님")?;
    let tunnel_address: Ipv4Addr = tunnel_address
        .parse()
        .map_err(|_| "tunnel_address: IPv4 주소가 아님")?;
    let tunnel_prefix =
        Prefix::parse(&raw.tunnel_address).map_err(|error| format!("tunnel_address: {error}"))?;
    let peer_tunnel_address: Ipv4Addr = raw
        .peer_tunnel_address
        .parse()
        .map_err(|_| "peer_tunnel_address: IPv4 주소가 아님")?;
    if !tunnel_prefix.contains(peer_tunnel_address) || peer_tunnel_address == tunnel_address {
        return Err("peer_tunnel_address는 tunnel_address 대역 안의 다른 주소여야 함".into());
    }
    let seconds = |field: &str, value: u64| {
        (value > 0)
            .then(|| Duration::from_secs(value))
            .ok_or_else(|| format!("{field}는 1 이상이어야 함"))
    };
    Ok(Config {
        peer: checked_name("peer", &raw.peer, 64)?,
        peer_public_key: decode_key(&raw.peer_public_key)
            .map_err(|error| format!("peer_public_key: {error}"))?,
        peer_tunnel_address,
        private_key_file: raw.private_key_file,
        // 리눅스 인터페이스 이름은 15자까지다.
        interface: checked_name("interface", &raw.interface, 15)?,
        tunnel_address,
        tunnel_prefix,
        listen_port: raw.listen_port,
        wan_interface: checked_name("wan_interface", &raw.wan_interface, 15)?,
        blocked_destinations: ALWAYS_BLOCKED
            .iter()
            .map(|text| text.to_string())
            .chain(raw.blocked_destinations)
            .map(|text| {
                Prefix::parse(&text).map_err(|error| format!("blocked_destinations: {error}"))
            })
            .collect::<Result<_, _>>()?,
        control_server: socket_address("control_server", &raw.control_server)?,
        control_certificate: raw.control_certificate,
        control_key: raw.control_key,
        control_ca: raw.control_ca,
        stun_server: socket_address("stun_server", &raw.stun_server)?,
        diagnostic_port: raw.diagnostic_port,
        status_file: raw.status_file,
        connect_timeout: seconds("connect_timeout_seconds", raw.connect_timeout_seconds)?,
        check_interval: seconds("revocation_check_seconds", raw.revocation_check_seconds)?,
        unreachable_grace: seconds(
            "control_unreachable_grace_seconds",
            raw.control_unreachable_grace_seconds,
        )?,
    })
}

/// Agent가 거는 nft 표. 같은 이름의 표를 한 트랜잭션 안에서 지우고 다시 만든다.
fn ruleset(config: &Config) -> String {
    let wireguard = &config.interface;
    let wan = &config.wan_interface;
    let peer = config.peer_tunnel_address;
    let agent = config.tunnel_address;
    let blocked = config
        .blocked_destinations
        .iter()
        .map(Prefix::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"add table inet {NFT_TABLE}
delete table inet {NFT_TABLE}
table inet {NFT_TABLE} {{
  set blocked_destinations {{ type ipv4_addr; flags interval; auto-merge; elements = {{ {blocked} }} }}
  chain input {{
    type filter hook input priority 0; policy accept;
    # WireGuard 포트는 어댑터(루프백)로만 받는다. 바깥에서 바로 오면 어댑터의 출처 검사를 건너뛴다.
    iifname != "lo" udp dport {port} counter drop
    # 터널에서 Agent 자신으로는 승인된 피어의 ping과 진단 포트만 받는다(SSH 등 관리 포트 차단).
    iifname "{wireguard}" ip saddr {peer} icmp type echo-request accept
    iifname "{wireguard}" ip saddr {peer} ip daddr {agent} tcp dport {diagnostic} accept
    iifname "{wireguard}" counter drop
  }}
  chain forward {{
    type filter hook forward priority 0; policy accept;
    iifname "{wireguard}" meta nfproto ipv6 drop
    iifname "{wireguard}" ip saddr != {peer} drop
    # 막힌 시도가 있었는지 운영 중에 볼 수 있게 센다(nft list table inet {NFT_TABLE}).
    iifname "{wireguard}" ip daddr @blocked_destinations counter drop
    iifname "{wireguard}" oifname "{wan}" accept
    iifname "{wireguard}" drop
    oifname "{wireguard}" ct state established,related accept
    oifname "{wireguard}" drop
  }}
  chain postrouting {{
    type nat hook postrouting priority 100;
    iifname "{wireguard}" oifname "{wan}" masquerade
  }}
}}
"#,
        port = config.listen_port,
        diagnostic = config.diagnostic_port,
    )
}

/// 상대 후보 중 STUN을 보내도 되는 주소. 막힌 대역, 터널 대역, 링크 로컬은 뺀다.
fn candidate_allowed(config: &Config, address: Ipv4Addr) -> bool {
    !(address.is_link_local()
        || config.tunnel_prefix.contains(address)
        || config
            .blocked_destinations
            .iter()
            .any(|prefix| prefix.contains(address)))
}

/// 내 후보 중 srflx(NAT가 붙인 바깥 주소)의 주소들.
fn public_addresses(candidates: &[String]) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = candidates
        .iter()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.get(7) == Some(&"srflx"))
                .then(|| fields.get(4)?.parse().ok())
                .flatten()
        })
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

/// 진단 포트가 알려 줄 집의 공인 주소. srflx가 하나면 그것, 없으면(STUN 무응답, 집 PC가 공인 IP를 직접 가짐)
/// 공인 대역의 host 주소가 하나일 때 그것. 여러 개라 고를 수 없으면 None(클라이언트는 BLOCKED).
/// host는 막힌 대역(늘 막는 대역과 설정의 집 LAN), 터널 대역, 예약 대역을 빼서 LAN 주소를 공인 주소로 알리지 않는다.
fn home_address(config: &Config, candidates: &[String]) -> Option<Ipv4Addr> {
    let only = |addresses: Vec<Ipv4Addr>| (addresses.len() == 1).then(|| addresses[0]);
    let reflexive = public_addresses(candidates);
    if !reflexive.is_empty() {
        return only(reflexive);
    }
    let mut hosts: Vec<Ipv4Addr> = candidates
        .iter()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.get(7) == Some(&"host"))
                .then(|| fields.get(4)?.parse().ok())
                .flatten()
        })
        .filter(|address: &Ipv4Addr| {
            candidate_allowed(config, *address)
                && !address.is_loopback()
                && !["0.0.0.0/8", "192.0.0.0/24", "198.18.0.0/15", "240.0.0.0/4"]
                    .iter()
                    .any(|reserved| {
                        Prefix::parse(reserved).is_ok_and(|prefix| prefix.contains(*address))
                    })
        })
        .collect();
    hosts.sort();
    hosts.dedup();
    only(hosts)
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

fn short(session: &str) -> String {
    session.chars().take(8).collect()
}

/// 제어 서버 조회의 마지막 결과. 감시 스레드가 쓰고 주 루프가 읽는다.
#[derive(Debug, Clone, Default)]
struct Check {
    last_ok: Option<Instant>,
    last_ok_unix: Option<f64>,
    /// 거부 사유(폐기, 쌍 해제, 공개키 불일치). 다시 승인을 확인하면 지운다.
    rejected: Option<String>,
    session: Option<String>,
    error: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    /// 승인 확인됨. 활성 세션(없으면 None)
    Allowed(Option<String>),
    Rejected(String),
    /// 마지막 확인(또는 시작)부터 유예보다 오래 확인하지 못함
    Unreachable(Duration),
}

fn verdict(check: &Check, started: Instant, now: Instant, grace: Duration) -> Verdict {
    if let Some(reason) = &check.rejected {
        return Verdict::Rejected(reason.clone());
    }
    let silent = now.saturating_duration_since(check.last_ok.unwrap_or(started));
    if silent > grace {
        return Verdict::Unreachable(silent);
    }
    Verdict::Allowed(check.session.clone())
}

fn record(
    check: &mut Check,
    result: Result<crate::control::PeerStatus, ControlError>,
    key: &[u8; 32],
) {
    match result {
        Ok(status) if decode_key(&status.peer_wg_pubkey).ok() == Some(*key) => {
            check.last_ok = Some(Instant::now());
            check.last_ok_unix = Some(unix_now());
            check.rejected = None;
            check.session = status.session;
            check.error = None;
        }
        Ok(_) => check.rejected = Some("제어 서버가 준 상대 공개키가 등록값과 다름".into()),
        Err(ControlError::Rejected {
            status: 403,
            reason,
        }) => check.rejected = Some(reason),
        // 빈도 제한(429), 서버 오류, 연결 실패는 닿지 않은 것으로 보고 유예 안에서 기다린다.
        Err(error) => check.error = Some(error.to_string()),
    }
}

fn monitor(control: Arc<ControlClient>, config: Arc<Config>, check: Arc<Mutex<Check>>) {
    while !signals::stopping() {
        let started = Instant::now();
        if !net::nft_table_exists(NFT_TABLE) {
            eprintln!("homevpn agent: nft 표 inet {NFT_TABLE}가 사라짐. 정리하고 멈춘다");
            TABLE_LOST.store(true, Ordering::Relaxed);
            signals::STOP.store(true, Ordering::Relaxed);
            break;
        }
        let result = control.peer_status(&config.peer);
        record(
            &mut check.lock().expect("감시 상태 잠금"),
            result,
            &config.peer_public_key,
        );
        let rejected = check.lock().expect("감시 상태 잠금").rejected.is_some();
        let next = started
            + if rejected {
                REJECTED_CHECK_INTERVAL.max(config.check_interval)
            } else {
                config.check_interval
            };
        while Instant::now() < next && !signals::stopping() {
            std::thread::sleep(LOOP_WAIT.min(next.saturating_duration_since(Instant::now())));
        }
    }
}

/// 진단 포트: 승인된 피어의 터널 주소에서 온 요청에만, 이번 연결 시도에서 STUN으로 얻은 집의 공인 주소를 돌려준다.
/// 응답 형식은 송신 IP 확인 서버와 같다(본문이 IP 한 줄). 다른 일은 하지 않는다.
fn serve_diagnostic(listener: TcpListener, peer: Ipv4Addr) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        // nft가 먼저 거르지만 규칙이 빠졌을 때도 피어 주소만 받는다.
        if stream.peer_addr().map(|address| address.ip()).ok() != Some(IpAddr::V4(peer)) {
            continue;
        }
        let _ = answer_diagnostic(&mut stream);
    }
}

fn answer_diagnostic(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(DIAGNOSTIC_IO_TIMEOUT))?;
    stream.set_write_timeout(Some(DIAGNOSTIC_IO_TIMEOUT))?;
    // 요청 머리를 끝까지 읽되(최대 2KiB) 내용은 보지 않는다.
    let mut request = Vec::new();
    let mut buffer = [0u8; 512];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") && request.len() < 2048 {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..count]);
    }
    let address = *HOME_ADDRESS.lock().expect("집 주소 잠금");
    let response = match address {
        Some(address) => {
            let body = format!("{address}\n");
            format!(
                "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        }
        None => "HTTP/1.0 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n".into(),
    };
    stream.write_all(response.as_bytes())
}

/// status_file에 쓰는 상태. 내용이 바뀔 때만 쓴다. 키와 패킷 내용은 넣지 않는다.
struct Report {
    path: PathBuf,
    value: Value,
    written: String,
}

impl Report {
    fn set(&mut self, key: &str, value: Value) {
        self.value[key] = value;
    }

    fn state(&mut self, state: &str, reason: Option<&str>) {
        if self.value["state"] != state || self.value["reason"] != json!(reason) {
            self.set("since_unix", json!(unix_now()));
        }
        self.set("state", json!(state));
        self.set("reason", json!(reason));
    }

    fn check(&mut self, check: &Check) {
        self.set("last_check_unix", json!(check.last_ok_unix));
        self.set("last_check_error", json!(check.error));
    }

    fn write(&mut self) {
        let text = serde_json::to_string_pretty(&self.value).expect("상태는 항상 JSON으로 바뀜");
        if text == self.written {
            return;
        }
        let temporary = self.path.with_extension("tmp");
        if fs::write(&temporary, &text)
            .and_then(|()| fs::rename(&temporary, &self.path))
            .is_err()
        {
            eprintln!("homevpn agent: 상태 파일 쓰기 실패");
        }
        self.written = text;
    }
}

struct Attempt<'a> {
    config: &'a Config,
    control: &'a ControlClient,
    check: &'a Mutex<Check>,
    started: Instant,
    session: &'a str,
}

impl Attempt<'_> {
    fn verdict(&self) -> (Check, Verdict) {
        let check = self.check.lock().expect("감시 상태 잠금").clone();
        let verdict = verdict(
            &check,
            self.started,
            Instant::now(),
            self.config.unreachable_grace,
        );
        (check, verdict)
    }

    /// 이 시도를 그만둘 이유. 거부, 유예 초과, 상대의 새 연결 시도, 종료 신호.
    fn leave_reason(&self, verdict: &Verdict) -> Option<String> {
        if signals::stopping() {
            return Some("Home Agent 종료".into());
        }
        match verdict {
            Verdict::Rejected(reason) => Some(format!("제어 서버 거부: {reason}")),
            Verdict::Unreachable(silent) => {
                Some(format!("제어 서버 확인 실패 {}초", silent.as_secs()))
            }
            Verdict::Allowed(Some(session)) if session != self.session => {
                Some("상대의 새 연결 시도".into())
            }
            Verdict::Allowed(_) => None,
        }
    }

    /// 제어 서버 요청을 마감까지 다시 한다. 거부(403)와 이 시도를 그만둘 이유가 생기면 멈춘다.
    fn retry<T>(
        &self,
        deadline: Instant,
        call: impl Fn() -> Result<T, ControlError>,
    ) -> Result<T, String> {
        loop {
            match call() {
                Ok(value) => return Ok(value),
                Err(ControlError::Rejected {
                    status: 403,
                    reason,
                }) => return Err(format!("제어 서버 거부: {reason}")),
                Err(error) if Instant::now() >= deadline => return Err(error.to_string()),
                Err(_) => {}
            }
            if let Some(reason) = self.leave_reason(&self.verdict().1) {
                return Err(reason);
            }
            std::thread::sleep(LOOP_WAIT);
        }
    }

    /// 터널을 잇고 끊길 때까지 전달한다. 끊긴 이유(연결 전 실패 포함)와 연결 여부를 돌려준다.
    fn run(&self, report: &mut Report) -> (String, bool) {
        let config = self.config;
        let deadline = Instant::now() + config.connect_timeout;
        let mut link = match IceLink::gather(
            config.stun_server,
            &[&config.interface],
            false,
            false,
            PathMode::Auto,
            &|| false,
        ) {
            Ok(link) => link,
            Err(error) => return (error, false),
        };
        let local_offer = link.local_offer();
        // 터널에서 집의 공인 주소로 가면 공유기에 LAN 쪽 접속으로 닿는다(관리 화면, 포트포워딩). 그 주소도 막는다.
        let public_addresses = public_addresses(&local_offer.candidates);
        if let Err(error) = net::nft_add_blocked(NFT_TABLE, &public_addresses) {
            return (error, false);
        }
        report.set("blocked_public_addresses", json!(public_addresses));
        let address = home_address(config, &local_offer.candidates);
        // 집의 공인 주소를 모르면 그 주소를 막을 수 없다(공유기 관리 화면, 포트포워딩). 터널을 열지 않는다.
        if address.is_none() && public_addresses.is_empty() {
            return (
                "집 공인 주소를 확인하지 못함(STUN 무응답 또는 직접 가진 공인 주소가 여러 개)"
                    .into(),
                false,
            );
        }
        *HOME_ADDRESS.lock().expect("집 주소 잠금") = address;
        report.set("home_address", json!(address));
        // 중계 후보를 더하기 전의 후보로 집의 공인 주소를 정했다. 중계 주소는 집 주소가 아니다.
        // 중계를 못 써도(옛 제어 서버, 한도 소진, 중계 서버 불통) 직접 연결은 그대로 한다.
        let relay = self
            .control
            .relay_credentials(self.session)
            .map_err(|error| control::relay_refusal(&error))
            .and_then(|credentials| {
                link.add_relay(&credentials, &|| {
                    self.leave_reason(&self.verdict().1).is_some()
                })
            });
        report.set("relay_error", json!(relay.err()));
        let local_offer = link.local_offer();
        if let Err(error) = self.retry(deadline, || {
            self.control.put_offer(self.session, &local_offer)
        }) {
            return (error, false);
        }
        let offer = loop {
            match self.retry(deadline, || self.control.get_offer(self.session)) {
                Ok(Some(offer)) => break offer,
                Ok(None) => {}
                Err(error) => return (error, false),
            }
            if let Some(reason) = self.leave_reason(&self.verdict().1) {
                return (reason, false);
            }
            if Instant::now() >= deadline {
                return ("timeout: 상대 후보가 오지 않음".into(), false);
            }
            std::thread::sleep(LOOP_WAIT);
        };
        match link.start(&offer, false, &|address| candidate_allowed(config, address)) {
            Ok(refused) => report.set("refused_candidates", json!(refused)),
            Err(error) => return (error, false),
        }
        report.write();
        // 상대가 이미 떠난 세션이면 검사는 마감까지 끝나지 않는다. 그 사이 온 새 세션을 놓치지 않게 그만둘 이유를 함께 본다.
        let leaving = || self.leave_reason(&self.verdict().1);
        if let Err(error) = link.connect(deadline, &|| leaving().is_some()) {
            let reason = leaving().unwrap_or(if Instant::now() >= deadline {
                "timeout: ICE 연결성 검사".into()
            } else {
                error
            });
            return (reason, false);
        }
        let describe = |(kind, address): &(String, SocketAddr)| {
            json!([kind, address.ip().to_string(), address.port()])
        };
        if let Some(pair) = link.pair() {
            report.set(
                "pair",
                json!({ "local": describe(&pair[0]), "remote": describe(&pair[1]) }),
            );
        }
        // 어댑터 소켓을 피어 설정보다 먼저 연다. 커널이 고른 포트라 다른 프로세스가 미리 잡을 수 없다.
        let (loopback, adapter) = match UdpSocket::bind("127.0.0.1:0")
            .and_then(|socket| socket.local_addr().map(|address| (socket, address)))
        {
            Ok(bound) => bound,
            Err(error) => return (format!("어댑터 바인드 실패: {error}"), false),
        };
        if let Err(error) = net::wireguard_set_peer(
            &config.interface,
            &config.peer_public_key,
            adapter,
            config.peer_tunnel_address,
        ) {
            return (error, false);
        }
        let wireguard = SocketAddr::from((Ipv4Addr::LOCALHOST, config.listen_port));
        let stop = AtomicBool::new(false);
        let mut connected = false;
        let mut reason = None;
        let mut tick = |link: &IceLink| {
            let (check, verdict) = self.verdict();
            report.check(&check);
            if let Some(leave) = self.leave_reason(&verdict) {
                reason = Some(leave);
            } else if !connected {
                // 클라이언트(controlling)가 핸드셰이크를 시작한다. 핸드셰이크가 되면 피어 인증이 끝난 것이다.
                if net::wireguard_handshake_with(&config.interface, &config.peer_public_key) {
                    connected = true;
                    report.set("connected_at_unix", json!(unix_now()));
                    report.state("CONNECTED", None);
                } else if Instant::now() >= deadline {
                    reason = Some("timeout: 핸드셰이크 없음".into());
                }
            }
            if reason.is_some() {
                stop.store(true, Ordering::Relaxed);
            }
            if STATS_REQUESTED.swap(false, Ordering::Relaxed) {
                report.set("adapter", json!(link.stats));
            }
            report.write();
        };
        let outcome = link.forward(&loopback, wireguard, &stop, &mut tick);
        report.set("adapter", json!(link.stats));
        let reason = match outcome {
            Ok(Ended::Stopped) => reason.unwrap_or_else(|| "중단됨".into()),
            Ok(Ended::PathFailed) => "경로 단절(ICE 동의 확인 실패)".into(),
            Err(error) => error,
        };
        (reason, connected)
    }
}

fn read_private_key(path: &Path) -> Result<[u8; 32], String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("개인키 파일 {} 읽기 실패: {error}", path.display()))?;
    decode_key(&text).map_err(|error| format!("개인키 파일 {}: {error}", path.display()))
}

/// ip_forward의 원래 값은 처음 올릴 때만 남긴다. 죽었다 다시 올릴 때 덮으면 켠 값을 원래 값으로 착각한다.
fn forward_original_path(config: &Config) -> PathBuf {
    config.status_file.with_file_name("ip_forward.original")
}

/// Agent가 터널 인터페이스를 만들었다는 표시. 이미 있던 인터페이스(다른 VPN일 수 있다)는 쓰지도 지우지도 않는다.
/// 표시 파일에는 만든 인터페이스의 이름을 적는다. 설정의 interface가 바뀌어도 만든 것만 지운다.
fn interface_marker_path(config: &Config) -> PathBuf {
    config.status_file.with_file_name("interface.created")
}

/// Agent가 만들어 둔 인터페이스의 이름(표시 파일이 없으면 None).
fn created_interface(config: &Config) -> Result<Option<String>, String> {
    let marker = interface_marker_path(config);
    match fs::read_to_string(&marker) {
        Ok(name) => Ok(Some(name.trim().to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{} 읽기 실패: {error}", marker.display())),
    }
}

/// 설정의 interface를 Agent가 써도 되는지. 이미 있던 인터페이스(다른 VPN이나 랜카드일 수 있다)는 거부한다.
/// 만들어 둔 이름과 설정이 다르면, 이전 것을 먼저 정리하게 한다(이전 설정으로 `agent cleanup`).
fn interface_usable(config: &Config) -> Result<(), String> {
    match created_interface(config)? {
        Some(name) if name == config.interface => Ok(()),
        Some(name) => Err(format!(
            "Agent가 만든 인터페이스 {name}가 남아 있는데 설정은 {}. systemctl stop homevpn-agent(돌고 있지 않으면 homevpn agent cleanup) 뒤 다시",
            config.interface
        )),
        None if net::interface_exists(&config.interface) => Err(format!(
            "인터페이스 {}가 이미 있어 쓰지 않음(다른 VPN이나 랜카드일 수 있음). 설정의 interface를 없는 이름으로",
            config.interface
        )),
        None => Ok(()),
    }
}

/// 필터와 NAT를 먼저, 전달은 맨 마지막에 켠다. 중간에 실패해도 필터 없는 전달이 남지 않는다.
fn setup(config: &Config, private_key: &[u8; 32]) -> Result<(), String> {
    if let Some(directory) = config.status_file.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .map_err(|error| format!("상태 디렉터리 만들기 실패: {error}"))?;
    }
    let original = forward_original_path(config);
    if !original.exists() {
        fs::write(&original, net::ip_forward()?)
            .map_err(|error| format!("{} 저장 실패: {error}", original.display()))?;
    }
    net::nft_apply(&ruleset(config))?;
    interface_usable(config)?;
    let marker = interface_marker_path(config);
    fs::write(&marker, &config.interface)
        .map_err(|error| format!("{} 저장 실패: {error}", marker.display()))?;
    let address = format!("{}/{}", config.tunnel_address, config.tunnel_prefix.length);
    net::wireguard_interface_up(&config.interface, private_key, config.listen_port, &address)?;
    net::set_ip_forward("1")
}

/// 종료할 때 Agent가 만든 것만 되돌린다. 하나가 실패해도 나머지는 계속한다.
/// ip_forward는 시작 때 값으로 되돌린다. 그 사이 다른 프로그램이 켰다면 그것까지 끈다(알려진 한계).
fn teardown(config: &Config) -> Result<(), String> {
    let original = forward_original_path(config);
    let mut errors = Vec::new();
    match fs::read_to_string(&original) {
        Ok(value) => match net::set_ip_forward(value.trim()) {
            Ok(()) => {
                let _ = fs::remove_file(&original);
            }
            Err(error) => errors.push(error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => errors.push(format!("{} 읽기 실패: {error}", original.display())),
    }
    match created_interface(config) {
        Ok(Some(name)) => match net::wireguard_delete(&name) {
            Ok(()) => {
                let _ = fs::remove_file(interface_marker_path(config));
            }
            Err(error) => errors.push(error),
        },
        Ok(None) => {}
        Err(error) => errors.push(error),
    }
    if let Err(error) = net::nft_delete_table(NFT_TABLE) {
        errors.push(error);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn serve(config: Arc<Config>, control: Arc<ControlClient>) -> Result<(), String> {
    let listener = TcpListener::bind((config.tunnel_address, config.diagnostic_port))
        .map_err(|error| format!("진단 포트 바인드 실패: {error}"))?;
    let started = Instant::now();
    let check = Arc::new(Mutex::new(Check::default()));
    {
        let (control, config, check) = (control.clone(), config.clone(), check.clone());
        std::thread::spawn(move || monitor(control, config, check));
    }
    {
        let peer = config.peer_tunnel_address;
        std::thread::spawn(move || serve_diagnostic(listener, peer));
    }
    let mut report = Report {
        path: config.status_file.clone(),
        value: json!({ "peer": config.peer, "attempts": 0, "last_cut": null }),
        written: String::new(),
    };
    let mut last_served: Option<String> = None;
    while !signals::stopping() {
        let snapshot = check.lock().expect("감시 상태 잠금").clone();
        report.check(&snapshot);
        match verdict(&snapshot, started, Instant::now(), config.unreachable_grace) {
            Verdict::Rejected(reason) => report.state("BLOCKED", Some(&reason)),
            Verdict::Unreachable(silent) => report.state(
                "BLOCKED",
                Some(&format!("제어 서버 확인 실패 {}초", silent.as_secs())),
            ),
            Verdict::Allowed(Some(session)) if last_served.as_ref() != Some(&session) => {
                // 같은 세션에는 다시 붙지 않는다. 클라이언트는 다시 연결할 때 새 세션을 연다.
                last_served = Some(session.clone());
                let attempts = report.value["attempts"].as_u64().unwrap_or(0) + 1;
                report.set("attempts", json!(attempts));
                report.set("session", json!(short(&session)));
                for key in [
                    "pair",
                    "connected_at_unix",
                    "refused_candidates",
                    "adapter",
                    "home_address",
                    "relay_error",
                ] {
                    report.set(key, Value::Null);
                }
                report.state("CONNECTING", None);
                report.write();
                eprintln!("homevpn agent: 세션 {} 연결 시도", short(&session));
                let attempt = Attempt {
                    config: &config,
                    control: &control,
                    check: &check,
                    started,
                    session: &session,
                };
                let (reason, connected) = attempt.run(&mut report);
                *HOME_ADDRESS.lock().expect("집 주소 잠금") = None;
                // 피어를 지우면 터널 키가 사라진다. 그 뒤 클라이언트의 데이터그램은 복호화되지 않는다.
                if let Err(error) = net::wireguard_clear_peers(&config.interface) {
                    eprintln!("homevpn agent: {error}");
                }
                eprintln!("homevpn agent: 세션 {} 끝남: {reason}", short(&session));
                report.set(
                    "last_cut",
                    json!({ "reason": reason, "unix": unix_now(), "session": short(&session), "connected": connected }),
                );
                report.state("WAITING", None);
                report.write();
                continue;
            }
            Verdict::Allowed(_) => report.state("WAITING", None),
        }
        report.write();
        std::thread::sleep(LOOP_WAIT);
    }
    report.state("STOPPED", None);
    report.write();
    Ok(())
}

/// 주 스레드가 panic해도 전달과 nft 표, 인터페이스를 남기지 않는다.
struct TeardownOnPanic<'a> {
    config: &'a Config,
    armed: bool,
}

impl Drop for TeardownOnPanic<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Err(error) = teardown(self.config) {
                eprintln!("homevpn agent: 정리 실패: {error}");
            }
        }
    }
}

fn load_config() -> Result<Config, String> {
    let path =
        std::env::var("HOMEVPN_AGENT_CONFIG").unwrap_or_else(|_| "/etc/homevpn/agent.json".into());
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("설정 파일 {path} 읽기 실패: {error}"))?;
    parse_config(&text)
}

/// `homevpn agent cleanup`: Agent가 정리 없이 죽은 뒤(SIGKILL, 전원) 남은 것을 되돌린다.
/// systemd 유닛의 ExecStopPost가 부른다. 돌고 있는 Agent가 없을 때만 쓴다. 반복해도 안전하다.
pub fn cleanup() -> Result<ExitCode, String> {
    teardown(&load_config()?)?;
    Ok(ExitCode::SUCCESS)
}

/// `homevpn agent check`: 설정, 개인키, 제어 서버 인증서를 읽어 보기만 한다. 시스템은 바꾸지 않는다.
/// 설치 스크립트가 서비스를 켜기 전에 부른다(잘못된 설정으로 재시작을 반복하지 않게).
pub fn check() -> Result<ExitCode, String> {
    let config = load_config()?;
    read_private_key(&config.private_key_file)?;
    ControlClient::new(
        config.control_server,
        &config.control_certificate,
        &config.control_key,
        &config.control_ca,
    )?;
    // setup과 같은 규칙. 설치 스크립트가 이 이름을 firewalld의 trusted 영역에 넣으므로 그 전에 거른다.
    interface_usable(&config)?;
    eprintln!("설정 확인: 이상 없음");
    // 설치 스크립트가 읽는다.
    println!("{}", config.interface);
    Ok(ExitCode::SUCCESS)
}

pub fn run() -> Result<ExitCode, String> {
    let config = Arc::new(load_config()?);
    let private_key = read_private_key(&config.private_key_file)?;
    let control = Arc::new(ControlClient::new(
        config.control_server,
        &config.control_certificate,
        &config.control_key,
        &config.control_ca,
    )?);
    signals::install();
    let mut guard = TeardownOnPanic {
        config: &config,
        armed: true,
    };
    let result = setup(&config, &private_key).and_then(|()| serve(config.clone(), control));
    guard.armed = false;
    let cleaned = teardown(&config);
    result?;
    cleaned?;
    if TABLE_LOST.load(Ordering::Relaxed) {
        return Err(format!("nft 표 inet {NFT_TABLE}가 사라져 멈춤(정리함)"));
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    fn sample() -> String {
        format!(
            r#"{{
  "peer": "cli", "peer_public_key": "{KEY}", "peer_tunnel_address": "10.99.0.1",
  "private_key_file": "/run/home.key", "interface": "wg0", "tunnel_address": "10.99.0.2/24",
  "listen_port": 51820, "wan_interface": "eth0",
  "blocked_destinations": ["10.0.0.0/8", "192.168.1.77/16", "169.254.169.254"],
  "control_server": "203.0.113.1:8443", "control_certificate": "c", "control_key": "k", "control_ca": "a",
  "stun_server": "203.0.113.1:3478", "diagnostic_port": 8080,
  "status_file": "/run/agent/status.json"
}}"#
        )
    }

    #[test]
    fn parses_config_with_user_defaults() {
        let config = parse_config(&sample()).unwrap();
        assert_eq!(config.check_interval, Duration::from_secs(2));
        assert_eq!(config.unreachable_grace, Duration::from_secs(60));
        assert_eq!(config.blocked_destinations[7].to_string(), "192.168.0.0/16");
        assert_eq!(
            config.blocked_destinations[8].to_string(),
            "169.254.169.254/32"
        );
        assert_eq!(config.tunnel_prefix.to_string(), "10.99.0.0/24");
    }

    #[test]
    fn rejects_unsafe_or_inconsistent_config() {
        let broken = |from: &str, to: &str| parse_config(&sample().replace(from, to));
        assert!(broken(r#""wg0""#, r#""wg0\"; drop""#).is_err());
        assert!(broken(r#""cli""#, r#""../stats""#).is_err());
        assert!(broken(r#""10.99.0.1""#, r#""10.98.0.1""#).is_err());
        let without_extra = broken(r#""10.0.0.0/8", "192.168.1.77/16", "169.254.169.254""#, "");
        assert_eq!(
            without_extra.unwrap().blocked_destinations.len(),
            ALWAYS_BLOCKED.len()
        );
        assert!(broken("10.0.0.0/8", "10.0.0.0/33").is_err());
        assert!(broken(r#""status_file""#, r#""typo": 1, "status_file""#).is_err());
        assert!(broken(
            r#""status_file": "/run/agent/status.json""#,
            r#""status_file": "s", "control_unreachable_grace_seconds": 0"#
        )
        .is_err());
    }

    /// 집 PC는 원격 관리(SSH)로 쓰는 기기다. 표의 규칙은 터널 인터페이스나 WireGuard 포트만 건드려야 한다.
    #[test]
    fn ruleset_leaves_other_host_traffic_alone() {
        let rules = ruleset(&parse_config(&sample()).unwrap());
        let mut chain = false;
        for line in rules.lines().map(str::trim) {
            if line.starts_with("chain ") {
                chain = true;
                continue;
            }
            if !chain || line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line == "}" {
                chain = false;
            } else if line.starts_with("type ") {
                assert!(
                    line.contains("hook postrouting") || line.ends_with("policy accept;"),
                    "{line}"
                );
            } else {
                assert!(
                    line.starts_with(r#"iifname "wg0""#)
                        || line.starts_with(r#"oifname "wg0""#)
                        || line.starts_with(r#"iifname != "lo" udp dport 51820 "#),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn ruleset_limits_tunnel_traffic() {
        let rules = ruleset(&parse_config(&sample()).unwrap());
        for line in [
            r#"iifname != "lo" udp dport 51820 counter drop"#,
            r#"iifname "wg0" ip saddr 10.99.0.1 ip daddr 10.99.0.2 tcp dport 8080 accept"#,
            r#"iifname "wg0" counter drop"#,
            r#"iifname "wg0" ip saddr != 10.99.0.1 drop"#,
            "auto-merge; elements = { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 100.64.0.0/10, 224.0.0.0/4, 10.0.0.0/8, 192.168.0.0/16, 169.254.169.254/32 }",
            r#"iifname "wg0" oifname "eth0" masquerade"#,
        ] {
            assert!(rules.contains(line), "{line}");
        }
    }

    #[test]
    fn home_address_prefers_single_reflexive_then_single_public_host() {
        let host = |address: &str| format!("1 1 udp 2130706431 {address} 40000 typ host");
        let reflexive = |address: &str| {
            format!("2 1 udp 1694498815 {address} 50000 typ srflx raddr 10.2.0.2 rport 40000")
        };
        let config = parse_config(&sample()).unwrap();
        let public = Ipv4Addr::new(203, 0, 113, 20);
        assert_eq!(
            home_address(
                &config,
                &[
                    host("10.2.0.2"),
                    reflexive("203.0.113.20"),
                    reflexive("203.0.113.20")
                ]
            ),
            Some(public)
        );
        assert_eq!(
            home_address(
                &config,
                &[reflexive("203.0.113.20"), reflexive("198.51.100.7")]
            ),
            None
        );
        // STUN 무응답: 공인 IP를 직접 가진 집 PC
        assert_eq!(
            home_address(
                &config,
                &[host("203.0.113.20"), host("10.2.0.2"), host("100.64.0.5")]
            ),
            Some(public)
        );
        assert_eq!(
            home_address(&config, &[host("10.2.0.2"), host("192.168.0.9")]),
            None
        );
        assert_eq!(
            home_address(&config, &[host("203.0.113.20"), host("198.51.100.7")]),
            None
        );
        // 터널 대역, 예약 대역(벤치마크 198.18/15)은 공인 주소로 보지 않는다
        assert_eq!(
            home_address(
                &config,
                &[host("10.99.0.2"), host("198.18.0.1"), host("203.0.113.20")]
            ),
            Some(public)
        );
    }

    #[test]
    fn finds_public_addresses_in_own_candidates() {
        let candidates = [
            "1 1 udp 2130706431 10.2.0.2 40000 typ host".to_string(),
            "2 1 udp 1694498815 203.0.113.20 50000 typ srflx raddr 10.2.0.2 rport 40000".into(),
            "3 1 udp 1694498815 203.0.113.20 50001 typ srflx raddr 10.2.0.3 rport 40001".into(),
        ];
        assert_eq!(
            public_addresses(&candidates),
            vec![Ipv4Addr::new(203, 0, 113, 20)]
        );
    }

    #[test]
    fn candidate_filter_follows_blocked_destinations() {
        let config = parse_config(&sample()).unwrap();
        let allowed = |text: &str| candidate_allowed(&config, text.parse().unwrap());
        assert!(allowed("203.0.113.10"));
        assert!(!allowed("10.2.0.1"));
        assert!(!allowed("192.168.200.1"));
        assert!(!allowed("100.64.0.1"));
        assert!(!allowed("169.254.1.1"));
        assert!(!allowed("10.99.0.1"));
    }

    #[test]
    fn verdict_cuts_on_rejection_and_after_grace() {
        let started = Instant::now();
        let grace = Duration::from_secs(60);
        let mut check = Check::default();
        assert_eq!(
            verdict(&check, started, started, grace),
            Verdict::Allowed(None)
        );
        let later = started + Duration::from_secs(61);
        assert!(matches!(
            verdict(&check, started, later, grace),
            Verdict::Unreachable(_)
        ));
        record(
            &mut check,
            Ok(crate::control::PeerStatus {
                peer_wg_pubkey: KEY.into(),
                session: Some("s1".into()),
            }),
            &decode_key(KEY).unwrap(),
        );
        let ok_at = check.last_ok.unwrap();
        assert_eq!(
            verdict(&check, started, ok_at, grace),
            Verdict::Allowed(Some("s1".into()))
        );
        record(
            &mut check,
            Err(ControlError::Unreachable("x".into())),
            &[0; 32],
        );
        assert_eq!(
            verdict(&check, started, ok_at + grace, grace),
            Verdict::Allowed(Some("s1".into()))
        );
        record(
            &mut check,
            Err(ControlError::Rejected {
                status: 403,
                reason: "revoked_device".into(),
            }),
            &[0; 32],
        );
        assert_eq!(
            verdict(&check, started, ok_at, grace),
            Verdict::Rejected("revoked_device".into())
        );
        record(
            &mut check,
            Ok(crate::control::PeerStatus {
                peer_wg_pubkey: KEY.into(),
                session: None,
            }),
            &[1; 32],
        );
        assert!(matches!(
            verdict(&check, started, ok_at, grace),
            Verdict::Rejected(_)
        ));
    }
}
