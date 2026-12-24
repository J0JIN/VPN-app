//! 집 중계 서버(`homevpn relay`). 직접 연결이 안 되는 클라이언트와 Home Agent가 각각 할당(TURN)하고, 같은 세션의
//! 두 할당 사이에서만 프로세스 안에서 데이터를 넘긴다. 프로토콜과 인증은 rtc-turn이 맡는다.
//!
//!   homevpn relay --public IPv4:포트 --grants F --usage F [--listen IPv4:포트] [--limit-bytes N] [--rate-mbit N]
//!   homevpn relay init F
//!
//! - 중계 주소는 "공인 주소:가상 포트"다. 실제로 열지 않으므로 서버 밖이나 서버의 다른 포트로 나가는 길이 없다.
//! - 권한은 제어 서버가 쓰는 목록(control/relay.py)뿐이다. 목록에서 빠지면 맺은 할당도 닫는다.
//! - 내용은 WireGuard로 암호화돼 있다. WireGuard 형식과 STUN(ICE 확인)이 아닌 것은 넘기지 않는다.

use crate::ice::is_wireguard;
use crate::log;
use crate::quota::{self, Quota};
use crate::signals::{self, STATS_REQUESTED};
use rtc_shared::{TransportContext, TransportProtocol};
use rtc_stun::error_code::{CODE_FORBIDDEN, CODE_INSUFFICIENT_CAPACITY};
use rtc_stun::message::is_stun_message;
use rtc_turn::server::{AllocationId, Authenticator, Event, Server, ServerConfig};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const REALM: &str = "homevpn";
const LIMIT_BYTES: u64 = 100_000_000_000;
const RATE_MBIT: u64 = 50;
/// 권한 목록을 읽고 달과 만료를 확인하는 간격.
const TICK: Duration = Duration::from_millis(500);
/// 목록이 이보다 오래 갱신되지 않으면 제어 서버가 멈춘 것으로 보고 모두 닫는다. Agent의 유예와 같다.
const GRANTS_MAX_AGE: Duration = Duration::from_secs(60);
/// 받을 것이 없어도 이 간격으로 깨어 TICK이 됐는지 본다.
const WAKE: Duration = Duration::from_millis(100);
/// 한도에 넣지 않는 양을 볼 수 있게 통계를 남기는 간격.
const REPORT_INTERVAL: Duration = Duration::from_secs(24 * 3600);
/// 청할 받는 버퍼. 권한이 없으면 커널이 net.core.rmem_max까지만 준다.
const RECEIVE_BUFFER: libc::c_int = 1 << 22;
const QUOTA_RETRY: Duration = Duration::from_secs(10);
const LIFETIME: Duration = Duration::from_secs(600);
const MAX_ALLOCATIONS: usize = 64;
const FIRST_VIRTUAL_PORT: u16 = 49152;
/// IPv4와 UDP 헤더. 회선이 세는 양에 맞춘다.
const HEADER_BYTES: u64 = 28;
/// 인증 전 응답의 상한. 출발지를 속인 반사에서 피해자 한 곳이 받는 양과, 밖에서 쓰게 할 수 있는 전체 양을 묶는다.
/// 정상 기기는 연결할 때 이런 응답을 하나(401), 그 뒤 약 10분에 하나(438) 받는다.
const REPLIES_PER_SOURCE: f64 = 5.0;
const REPLY_BURST_PER_SOURCE: f64 = 10.0;
const REPLIES_TOTAL: f64 = 50.0;

#[derive(Deserialize)]
struct Document {
    written_at: f64,
    realm: String,
    grants: Vec<Grant>,
}

#[derive(Deserialize)]
struct Grant {
    expires_at: f64,
    members: Vec<GrantMember>,
}

#[derive(Deserialize)]
struct GrantMember {
    device: String,
    username: String,
    key: String,
}

struct Member {
    device: String,
    key: Vec<u8>,
    expires_at: f64,
    /// 목록에서의 순서. 같은 값끼리만 중계한다. 목록을 읽을 때마다 새로 매긴다.
    grant: usize,
}

fn decode_turn_key(text: &str) -> Option<Vec<u8>> {
    if text.len() != 32 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..32)
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}

/// 목록 전체가 맞을 때만 받는다. 오류에는 내용(키)을 넣지 않는다.
fn parse_grants(text: &[u8]) -> Result<(f64, HashMap<String, Member>), String> {
    let document: Document =
        serde_json::from_slice(text).map_err(|error| format!("{:?} 오류", error.classify()))?;
    if document.realm != REALM {
        return Err("realm이 다름".into());
    }
    let mut members = HashMap::new();
    for (grant, entry) in document.grants.into_iter().enumerate() {
        if entry.members.len() > 2 {
            return Err("구성원이 셋 이상인 세션".into());
        }
        for member in entry.members {
            let key = decode_turn_key(&member.key).ok_or("키 형식 오류")?;
            let value = Member {
                device: member.device,
                key,
                expires_at: entry.expires_at,
                grant,
            };
            if members.insert(member.username, value).is_some() {
                return Err("같은 이름이 두 번 나옴".into());
            }
        }
    }
    Ok((document.written_at, members))
}

struct Allocation {
    client: SocketAddr,
    username: String,
    port: u16,
}

/// 라이브러리가 되묻는 권한 판단. 라이브러리 호출 중에 불리므로 이 잠금을 쥔 채 서버를 부르지 않는다.
struct Policy {
    public: Ipv4Addr,
    state: Mutex<PolicyState>,
}

#[derive(Default)]
struct PolicyState {
    members: HashMap<String, Member>,
    /// 가상 포트의 주인
    owners: HashMap<u16, String>,
    /// 지금 처리하는 요청이 댄 이름. 할당 이벤트에는 이름이 없어 여기서 얻는다.
    asked: Option<String>,
}

impl Policy {
    fn state(&self) -> MutexGuard<'_, PolicyState> {
        self.state.lock().expect("잠금을 쥔 채 패닉하지 않음")
    }
}

impl Authenticator for Policy {
    fn credential_key(&self, username: &str, _realm: &str) -> Option<Vec<u8>> {
        let mut state = self.state();
        state.asked = Some(username.into());
        state.members.get(username).map(|member| member.key.clone())
    }

    fn allow_peer(&self, username: &str, peer: SocketAddr) -> bool {
        if peer.ip() != IpAddr::V4(self.public) {
            return false;
        }
        // CreatePermission은 포트 없이(1로) 묻는다. 실제 포트는 데이터와 채널마다 다시 묻는다.
        if peer.port() == 1 {
            return true;
        }
        let state = self.state();
        let Some(other) = state.owners.get(&peer.port()) else {
            return false;
        };
        match (state.members.get(username), state.members.get(other)) {
            (Some(member), Some(other_member)) => {
                username != other && member.grant == other_member.grant
            }
            _ => false,
        }
    }
}

struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    updated: Instant,
}

impl TokenBucket {
    fn new(rate: f64, burst: f64, now: Instant) -> Self {
        Self {
            rate,
            burst,
            tokens: burst,
            updated: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        self.updated = now;
    }

    fn take(&mut self, amount: f64, now: Instant) -> bool {
        self.refill(now);
        if self.tokens < amount {
            return false;
        }
        self.tokens -= amount;
        true
    }
}

/// 인증 전 응답의 제한. 출발지 표는 전체 상한을 통과한 만큼만 늘고 찬 것은 지우므로 크기가 묶인다.
struct ReplyLimiter {
    total: TokenBucket,
    sources: HashMap<IpAddr, TokenBucket>,
}

impl ReplyLimiter {
    fn new(now: Instant) -> Self {
        Self {
            total: TokenBucket::new(REPLIES_TOTAL, REPLIES_TOTAL, now),
            sources: HashMap::new(),
        }
    }

    /// allocated: 할당을 가진 상대. 다른 곳의 폭주가 전체 상한을 채워도 갱신을 이어 가도록 출발지 제한만 받는다.
    fn allow(&mut self, source: IpAddr, allocated: bool, now: Instant) -> bool {
        self.total.refill(now);
        if !allocated && self.total.tokens < 1.0 {
            return false;
        }
        let bucket = self
            .sources
            .entry(source)
            .or_insert_with(|| TokenBucket::new(REPLIES_PER_SOURCE, REPLY_BURST_PER_SOURCE, now));
        bucket.take(1.0, now) && (allocated || self.total.take(1.0, now))
    }

    fn forget_idle(&mut self, now: Instant) {
        self.sources.retain(|_, bucket| {
            bucket.refill(now);
            bucket.tokens < bucket.burst
        });
    }
}

/// 서명(MESSAGE-INTEGRITY)이 없는 STUN 응답. 누구인지 모르는 상대에게 하는 답이다(401, 438, Binding 등).
fn is_unsigned_response(data: &[u8]) -> bool {
    if data.len() < 20 || data[0] & 0xc0 != 0 || data[0] & 1 == 0 {
        return false;
    }
    let mut rest = &data[20..];
    while rest.len() >= 4 {
        if rest[..2] == [0x00, 0x08] {
            return false;
        }
        let length = usize::from(u16::from_be_bytes([rest[2], rest[3]])).next_multiple_of(4);
        rest = rest.get(4 + length..).unwrap_or_default();
    }
    true
}

#[derive(Default, Debug)]
struct Counters {
    /// 상대 할당에 건넨 데이터그램과 그 내용의 바이트. 상대가 아직 권한을 주지 않아 라이브러리가 버린 것도 들어 있다.
    relayed_packets: u64,
    relayed_bytes: u64,
    /// 전체 속도 제한으로 버림
    dropped_rate: u64,
    /// WireGuard도 STUN도 아니거나 상대 할당이 없어 버림
    dropped_data: u64,
    /// 할당이 없는 곳에서 받은 것과 인증 전 응답의 바이트. 한도에는 넣지 않는다. 넣으면 아무나 한도를 소모시킬 수 있다.
    /// 할당을 가진 기기의 IP와 포트를 속여 보낸 것은 구별하지 못해 한도에 들어간다.
    outside_received_bytes: u64,
    unsigned_reply_bytes: u64,
    dropped_replies: u64,
}

struct Settings {
    public: SocketAddrV4,
    grants: PathBuf,
    usage: PathBuf,
    limit_bytes: u64,
    rate_mbit: u64,
}

struct Relay {
    settings: Settings,
    server: Server,
    policy: Arc<Policy>,
    allocations: HashMap<AllocationId, Allocation>,
    next_port: u16,
    /// None이면 사용량을 모르는 상태라 중계하지 않는다.
    quota: Option<Quota>,
    quota_retry: Instant,
    /// 마지막으로 읽은 목록의 작성 시각과, 그 값이 바뀐 것을 본 시각
    written_at: Option<f64>,
    refreshed: Instant,
    /// 목록과 사용량의 마지막 오류. 바뀔 때만 로그를 남긴다.
    grants_error: Option<String>,
    quota_error: Option<String>,
    rate: TokenBucket,
    replies: ReplyLimiter,
    counters: Counters,
}

type Outgoing = Vec<(SocketAddr, Vec<u8>)>;

/// 오류가 바뀌었을 때만 로그를 남긴다.
fn note(slot: &mut Option<String>, what: &str, error: Option<String>) {
    if *slot != error {
        match &error {
            Some(error) => log(&format!("relay: {what}: {error}. 중계를 막음")),
            None => log(&format!("relay: {what}: 정상")),
        }
        *slot = error;
    }
}

impl Relay {
    fn new(settings: Settings, now: Instant, unix: f64) -> Result<Self, String> {
        let policy = Arc::new(Policy {
            public: *settings.public.ip(),
            state: Mutex::default(),
        });
        let config = ServerConfig {
            realm: REALM.into(),
            default_lifetime: LIFETIME,
            max_lifetime: LIFETIME,
            max_allocations: MAX_ALLOCATIONS,
            max_allocations_per_user: 1,
            max_permissions: 4,
            max_channels: 4,
            ..Default::default()
        };
        let crypto = rtc_ice::crypto::default_provider().map_err(|error| error.to_string())?;
        let server = Server::new(config, policy.clone(), crypto, now)
            .map_err(|error| format!("TURN 서버 만들기 실패: {error}"))?;
        let bytes_per_second = settings.rate_mbit as f64 * 1e6 / 8.0;
        let mut relay = Self {
            server,
            policy,
            allocations: HashMap::new(),
            next_port: FIRST_VIRTUAL_PORT,
            quota: None,
            quota_retry: now,
            written_at: None,
            refreshed: now,
            grants_error: None,
            quota_error: None,
            // ponytail: 넘치면 버린다(대기열 없음). 0.1초 몫까지는 한꺼번에 보낼 수 있다.
            rate: TokenBucket::new(bytes_per_second, bytes_per_second / 10.0, now),
            replies: ReplyLimiter::new(now),
            counters: Counters::default(),
            settings,
        };
        relay.tick(now, unix);
        Ok(relay)
    }

    /// 데이터그램 하나를 처리하고 보낼 것을 돌려준다.
    fn receive(&mut self, now: Instant, unix: f64, from: SocketAddr, data: &[u8]) -> Outgoing {
        let size = data.len() as u64 + HEADER_BYTES;
        if self.allocated(from) {
            if let Some(quota) = &mut self.quota {
                let result = quota.received(size);
                self.check_quota(now, result);
            }
        } else {
            self.counters.outside_received_bytes += size;
        }
        self.policy.state().asked = None;
        let transport = TransportContext {
            local_addr: self.settings.public.into(),
            peer_addr: from,
            transport_protocol: TransportProtocol::UDP,
            ecn: None,
        };
        // 잘못된 패킷은 오류로 돌아온다. 누구나 보낼 수 있으므로 로그를 남기지 않는다.
        let _ = self.server.handle_datagram(now, transport, data);
        self.drain(now, unix)
    }

    /// 주기적으로 부른다. 권한 목록과 사용량, 만료를 반영한다.
    fn tick(&mut self, now: Instant, unix: f64) -> Outgoing {
        self.reload_grants(now, unix);
        self.refresh_quota(now, unix);
        self.replies.forget_idle(now);
        let _ = self.server.handle_timeout(now);
        self.drain(now, unix)
    }

    fn allocated(&self, client: SocketAddr) -> bool {
        self.allocations
            .values()
            .any(|allocation| allocation.client == client)
    }

    fn reload_grants(&mut self, now: Instant, unix: f64) {
        let mut error = None;
        match fs::read(&self.settings.grants) {
            Ok(text) => match parse_grants(&text) {
                Ok((written_at, members)) => {
                    if self.written_at != Some(written_at) {
                        self.written_at = Some(written_at);
                        self.refreshed = now;
                    }
                    self.policy.state().members = members;
                }
                Err(reason) => {
                    // 바꿔 치워진 파일이므로 쓰는 도중을 본 것이 아니다. 유예 없이 막는다.
                    self.policy.state().members.clear();
                    error = Some(format!("해석 실패({reason})"));
                }
            },
            // 제어 서버가 다시 시작하는 중일 수 있다. 마지막 목록을 유예 시간까지 쓴다.
            Err(reason) if self.written_at.is_none() => error = Some(reason.kind().to_string()),
            Err(_) => {}
        }
        // 벽시계가 바뀌어도 멈춘 목록을 알아보도록 단조 시계로도 본다.
        let grace = GRANTS_MAX_AGE.as_secs_f64();
        let stale = self
            .written_at
            .is_some_and(|written_at| (unix - written_at).abs() > grace)
            || now.saturating_duration_since(self.refreshed) > GRANTS_MAX_AGE;
        if error.is_none() && stale {
            self.policy.state().members.clear();
            error = Some("갱신이 멈춤(제어 서버 확인)".into());
        }
        note(&mut self.grants_error, "권한 목록", error);
        let revoked: Vec<AllocationId> = {
            let state = self.policy.state();
            self.allocations
                .iter()
                .filter(|(_, allocation)| !state.members.contains_key(&allocation.username))
                .map(|(id, _)| *id)
                .collect()
        };
        for id in revoked {
            self.server.close_allocation(id);
        }
    }

    fn refresh_quota(&mut self, now: Instant, unix: f64) {
        let result = match &mut self.quota {
            Some(quota) => quota.start_month(unix as u64).map(|_| ()),
            None if now < self.quota_retry => return,
            None => Quota::open(&self.settings.usage, self.settings.limit_bytes, unix as u64)
                .map(|quota| self.quota = Some(quota)),
        };
        self.check_quota(now, result);
    }

    /// 한도를 다 썼거나 셀 수 없게 됐으면 모든 할당을 닫는다.
    fn check_quota(&mut self, now: Instant, result: Result<(), String>) {
        if result.is_err() {
            self.quota = None;
            self.quota_retry = now + QUOTA_RETRY;
        }
        note(&mut self.quota_error, "사용량", result.err());
        if !self.quota_open() {
            for id in self.allocations.keys() {
                self.server.close_allocation(*id);
            }
        }
    }

    fn quota_open(&self) -> bool {
        self.quota.as_ref().is_some_and(|quota| !quota.exhausted())
    }

    fn drain(&mut self, now: Instant, unix: f64) -> Outgoing {
        let mut outgoing = Vec::new();
        while let Some(event) = self.server.poll_event() {
            match event {
                Event::AllocateRelay {
                    allocation_id,
                    client,
                    ..
                } => self.allocate(now, unix, allocation_id, client.peer_addr),
                Event::ReleaseRelay { allocation_id } => {
                    if let Some(allocation) = self.allocations.remove(&allocation_id) {
                        self.policy.state().owners.remove(&allocation.port);
                        log(&format!(
                            "relay: 할당 해제(남은 {})",
                            self.allocations.len()
                        ));
                    }
                }
                Event::SendToPeer {
                    allocation_id,
                    peer,
                    data,
                } => self.forward(now, allocation_id, peer, &data),
                Event::SendToClient { transport, data } => {
                    let allowed = self.may_send(now, transport.peer_addr, &data);
                    if allowed {
                        outgoing.push((transport.peer_addr, data.to_vec()));
                    }
                }
                _ => {}
            }
        }
        outgoing
    }

    fn allocate(&mut self, now: Instant, unix: f64, id: AllocationId, client: SocketAddr) {
        let member = {
            let state = self.policy.state();
            let username = state.asked.clone().unwrap_or_default();
            let member = state.members.get(&username);
            member.map(|member| (username, member.device.clone(), member.expires_at))
        };
        let result = match member {
            // 만료된 세션으로는 새로 할당하지 않는다. 맺은 할당은 목록에 있는 동안 유지한다.
            Some((username, device, expires_at)) if unix < expires_at => {
                if self.quota_open() {
                    Ok((username, device))
                } else {
                    // 한도 밖이라 이 답도 나가지 않는다(may_send). 기기는 제어 서버에서 이유를 안다.
                    Err(CODE_INSUFFICIENT_CAPACITY)
                }
            }
            _ => Err(CODE_FORBIDDEN),
        };
        let relay = result.map(|(username, device)| {
            let port = self.free_port();
            self.policy.state().owners.insert(port, username.clone());
            let allocation = Allocation {
                client,
                username,
                port,
            };
            self.allocations.insert(id, allocation);
            log(&format!(
                "relay: {device} 할당({}개)",
                self.allocations.len()
            ));
            SocketAddr::from((*self.settings.public.ip(), port))
        });
        if self.server.complete_allocate(now, id, relay).is_err() {
            if let Some(allocation) = self.allocations.remove(&id) {
                self.policy.state().owners.remove(&allocation.port);
            }
        }
    }

    /// 방금 쓰던 번호를 곧바로 다시 주지 않도록 차례로 돌린다. 할당 수(64)보다 번호가 훨씬 많아 늘 찾는다.
    fn free_port(&mut self) -> u16 {
        loop {
            let port = self.next_port;
            self.next_port = port.checked_add(1).unwrap_or(FIRST_VIRTUAL_PORT);
            if !self.policy.state().owners.contains_key(&port) {
                return port;
            }
        }
    }

    /// 상대 할당으로 넘긴다. 결과는 SendToClient 이벤트로 나온다. 상대가 맞는지는 라이브러리가 allow_peer로 양쪽에서 확인한다.
    fn forward(&mut self, now: Instant, from: AllocationId, peer: SocketAddr, data: &[u8]) {
        let source = self
            .allocations
            .get(&from)
            .map(|allocation| SocketAddr::from((*self.settings.public.ip(), allocation.port)));
        let target = self
            .allocations
            .iter()
            .find(|(_, allocation)| allocation.port == peer.port())
            .map(|(id, _)| *id);
        let (Some(source), Some(target)) = (source, target) else {
            self.counters.dropped_data += 1;
            return;
        };
        if !(is_wireguard(data) || is_stun_message(data)) {
            self.counters.dropped_data += 1;
            return;
        }
        if !self
            .rate
            .take((data.len() as u64 + HEADER_BYTES) as f64, now)
        {
            self.counters.dropped_rate += 1;
            return;
        }
        if self
            .server
            .handle_peer_data(now, target, source, data)
            .is_ok()
        {
            self.counters.relayed_packets += 1;
            self.counters.relayed_bytes += data.len() as u64;
        }
    }

    fn may_send(&mut self, now: Instant, to: SocketAddr, data: &[u8]) -> bool {
        let size = data.len() as u64 + HEADER_BYTES;
        if is_unsigned_response(data) {
            if !self.replies.allow(to.ip(), self.allocated(to), now) {
                self.counters.dropped_replies += 1;
                return false;
            }
            self.counters.unsigned_reply_bytes += size;
            return true;
        }
        let Some(quota) = &mut self.quota else {
            return false;
        };
        let result = quota.may_send(size);
        let allowed = matches!(result, Ok(true));
        if !self.quota_open() || result.is_err() {
            self.check_quota(now, result.map(|_| ()));
        }
        allowed
    }

    fn report(&self) {
        let used = match &self.quota {
            Some(quota) => quota.used().to_string(),
            None => "모름".into(),
        };
        log(&format!(
            "relay: 할당 {} 이번 달 {used}/{} 바이트 {:?}",
            self.allocations.len(),
            self.settings.limit_bytes,
            self.counters
        ));
    }
}

pub fn init(usage: &str) -> Result<ExitCode, String> {
    quota::create(Path::new(usage), crate::now_unix())?;
    Ok(ExitCode::SUCCESS)
}

fn parse_arguments(arguments: &[&str]) -> Result<(Settings, SocketAddrV4), String> {
    let mut values = HashMap::new();
    for pair in arguments.chunks(2) {
        match pair {
            [name @ ("--public" | "--grants" | "--usage" | "--listen" | "--limit-bytes"
            | "--rate-mbit"), value] => values.insert(*name, *value),
            _ => return Err(format!("relay: 알 수 없거나 값이 없는 인자: {}", pair[0])),
        };
    }
    let required = |name: &str| {
        let value = values.get(name).copied();
        value.ok_or_else(|| format!("relay: {name}이 필요함"))
    };
    let address = |name: &str, text: &str| {
        text.parse::<SocketAddrV4>()
            .map_err(|_| format!("relay: {name}은 IPv4:포트여야 함"))
    };
    let number = |name: &str, default: u64| match values.get(name) {
        Some(text) => text
            .parse::<u64>()
            .map_err(|_| format!("relay: {name}은 0 이상의 정수여야 함")),
        None => Ok(default),
    };
    let public = address("--public", required("--public")?)?;
    if public.ip().is_unspecified() || public.port() == 0 {
        return Err("relay: --public에는 기기가 접속할 주소를 적어야 함".into());
    }
    let listen = match values.get("--listen") {
        Some(text) => address("--listen", text)?,
        None => SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, public.port()),
    };
    let settings = Settings {
        public,
        grants: required("--grants")?.into(),
        usage: required("--usage")?.into(),
        limit_bytes: number("--limit-bytes", LIMIT_BYTES)?,
        rate_mbit: number("--rate-mbit", RATE_MBIT)?,
    };
    Ok((settings, listen))
}

/// 사용량을 기록하는 동안 온 것을 담도록 키우고, 실제로 적용된 크기를 돌려준다. 못 키워도 계속한다.
fn grow_receive_buffer(socket: &UdpSocket) -> libc::c_int {
    let mut size = RECEIVE_BUFFER;
    let mut length = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: 열려 있는 소켓과, 크기를 맞게 적은 정수 하나의 주소만 넘긴다.
    unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            (&raw const size).cast(),
            length,
        );
        size = 0;
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            (&raw mut size).cast(),
            &mut length,
        );
    }
    size
}

pub fn run(arguments: &[&str]) -> Result<ExitCode, String> {
    let (settings, listen) = parse_arguments(arguments)?;
    signals::install();
    let socket = UdpSocket::bind(listen)
        .map_err(|error| format!("relay: UDP {listen} 열기 실패: {error}"))?;
    socket
        .set_read_timeout(Some(WAKE))
        .map_err(|error| format!("relay: 소켓 설정 실패: {error}"))?;
    let unix = || crate::now_unix() as f64;
    let send = |outgoing: Outgoing| {
        for (to, data) in outgoing {
            // 실패한 것은 잃은 패킷과 같다. 이미 센 양은 되돌리지 않는다.
            let _ = socket.send_to(&data, to);
        }
    };
    let mut relay = Relay::new(settings, Instant::now(), unix())?;
    log(&format!(
        "relay: UDP {listen}에서 시작(받는 버퍼 {}바이트)",
        grow_receive_buffer(&socket)
    ));
    let mut next_tick = Instant::now() + TICK;
    let mut next_report = Instant::now() + REPORT_INTERVAL;
    let mut buffer = [0u8; 65535];
    while !signals::stopping() {
        let received = socket.recv_from(&mut buffer);
        // 받은 것을 처리하기 전에 폐기부터 반영한다.
        if Instant::now() >= next_tick {
            send(relay.tick(Instant::now(), unix()));
            next_tick = Instant::now() + TICK;
        }
        match received {
            Ok((length, from)) => {
                send(relay.receive(Instant::now(), unix(), from, &buffer[..length]))
            }
            // 신호, 읽을 것 없음, 앞서 보낸 것의 ICMP 오류
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock
                        | ErrorKind::TimedOut
                        | ErrorKind::Interrupted
                        | ErrorKind::ConnectionRefused
                ) => {}
            Err(error) => {
                log(&format!("relay: 받기 실패: {error}"));
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if STATS_REQUESTED.swap(false, Ordering::Relaxed) || Instant::now() >= next_report {
            relay.report();
            next_report = Instant::now() + REPORT_INTERVAL;
        }
    }
    relay.report();
    if let Some(quota) = relay.quota.take() {
        quota.close()?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
