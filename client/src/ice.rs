//! ICE 경로와 어댑터. ICE 판단(연결성 검사, 선택된 쌍, 동의 확인)은 rtc-ice에 맡기고, 소켓은 여기서 갖는다.
//!
//! 어댑터: WireGuard는 루프백의 어댑터 소켓을 피어 주소로 쓰고, 어댑터는 ICE가 검증한 바로 그 소켓으로
//! 이미 암호화된 데이터그램을 옮긴다. 암호화와 패킷 인증은 WireGuard가 한다.
//! WireGuard에는 모든 패킷이 루프백에서 온 것으로 보여 출발지별 방어가 듣지 않으므로 출처는 여기서 거른다.

use crate::control::{Offer, RelayCredentials};
use crate::net;
use crate::plan::PathMode;
use crate::turn::Turn;
use bytes::BytesMut;
use rtc_ice::candidate::candidate_host::CandidateHostConfig;
use rtc_ice::candidate::candidate_relay::CandidateRelayConfig;
use rtc_ice::candidate::candidate_server_reflexive::CandidateServerReflexiveConfig;
use rtc_ice::candidate::{unmarshal_candidate, Candidate, CandidateConfig, CandidateType};
use rtc_ice::mdns::MulticastDnsMode;
use rtc_ice::state::ConnectionState;
use rtc_ice::{Agent, AgentConfig, Event};
use rtc_shared::{TransportContext, TransportMessage, TransportProtocol};
use rtc_stun::message::{is_stun_message, Getter, Message, BINDING_REQUEST, BINDING_SUCCESS};
use rtc_stun::xoraddr::XorMappedAddress;
use sansio::Protocol;
use serde::Serialize;
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 한 번에 읽는 데이터그램 크기. WireGuard는 터널 MTU 9000에서도 9,032바이트를 넘지 않는다(M1 측정).
const DATAGRAM_MAX: usize = 65535;
/// 어댑터가 WireGuard를 올리기 전에 상대에게서 받은 데이터그램을 이만큼만 보관한다.
const EARLY_DATA_LIMIT: usize = 64;
/// 루프를 이보다 오래 막지 않는다. 멈춤 신호와 통계 요청을 이 간격 안에 본다.
const POLL_CAP: Duration = Duration::from_millis(200);
/// 소켓 하나에서 한 번에 읽는 최대 개수. 한 방향 유입이 반대 방향 전달과 ICE 타이머(동의 확인)를 굶기지 않게 한다.
const READ_BURST: usize = 64;
/// auto에서 직접 경로를 이만큼 기다린 뒤에야 중계를 고른다.
const DIRECT_WAIT: Duration = Duration::from_secs(5);
/// 중계를 함께 볼 때 후보 쌍마다 확인을 되풀이하는 횟수(200ms 간격, 약 15초). 기본값 7은 약 1.6초라 직접 경로를 일찍 포기한다.
const BINDING_REQUESTS: u16 = 75;
/// 클라이언트는 동의 확인(2초 간격)의 응답이 이만큼 없으면 경로 단절로 본다(RFC 7675처럼 내 요청에 대한 응답만 센다).
/// rtc-ice의 판정을 쓰지 않는 이유: 상대가 보낸 요청도 살아 있는 것으로 세어, 나가는 쪽만 끊기면 상대가 포기할 때까지 모른다.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);
const PATH_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const STUN_ATTEMPTS: u32 = 3;
const STUN_WAIT: Duration = Duration::from_millis(500);

#[derive(Debug, Default, Clone, Serialize)]
pub struct AdapterStats {
    pub to_peer_packets: u64,
    pub to_peer_bytes: u64,
    pub from_peer_packets: u64,
    pub from_peer_bytes: u64,
    pub dropped_foreign_packets: u64,
    /// 어댑터 소켓에 로컬 WireGuard가 아닌 곳에서 온 데이터그램
    pub dropped_local_packets: u64,
}

/// WireGuard 메시지는 첫 바이트가 유형(1~4)이고 다음 세 바이트가 0이다. STUN의 첫 두 바이트(메시지 유형)와 겹치지 않는다.
/// 매직 쿠키 자리(4~7번째 바이트)는 WireGuard 세션 인덱스라, 매직 쿠키만 보면 한 세션 전체를 STUN으로 잘못 볼 수 있다.
pub fn is_wireguard(data: &[u8]) -> bool {
    data.len() >= 4 && (1..=4).contains(&data[0]) && data[1..4] == [0, 0, 0]
}

enum Received {
    /// 읽을 것이 없음
    Nothing,
    /// rtc-ice에 넘긴 STUN
    Stun,
    /// 출처가 허용되지 않아 버림
    Dropped,
    /// 상대의 데이터(길이)
    Data(usize),
}

pub enum Ended {
    /// 멈춤 신호(SIGTERM, 폐기 등)를 받았다.
    Stopped,
    /// 경로가 끊겼다: ICE 동의 확인 실패, 또는 클라이언트에서 응답이 오래 없거나 쓰던 주소가 사라짐.
    PathFailed,
}

pub struct IceLink {
    agent: Agent,
    /// ICE 소켓과 그 주소. 주소는 패킷마다 묻지 않도록 처음에 한 번 읽는다.
    sockets: Vec<(UdpSocket, SocketAddr)>,
    /// (보내는 소켓의 주소, 상대 주소). 선택된 쌍이 바뀌면 rtc-ice가 알려 준다.
    selected: Option<(SocketAddr, SocketAddr)>,
    selected_types: Option<(CandidateType, CandidateType)>,
    early_data: VecDeque<Vec<u8>>,
    failed: bool,
    /// 끊긴 것을 빨리 알아야 하는 쪽(복구하는 클라이언트)인지. Agent는 새 세션을 보고 떠나므로 기본값(30초)을 쓴다.
    /// Windows는 아직 복구하지 않으므로 짧은 끊김에 연결을 끝내지 않게 기본값을 쓴다.
    recovers: bool,
    /// 지금까지 받은 응답 수와 그 수가 마지막으로 바뀐 때
    answered: (u64, Instant),
    mode: PathMode,
    /// 중계에 쓸 소켓. STUN 응답을 받은(바깥으로 나가는) 첫 소켓이다.
    outward: usize,
    relay: Option<Turn>,
    pub stats: AdapterStats,
}

fn ice_error(context: &str) -> impl Fn(rtc_shared::error::Error) -> String + '_ {
    move |error| format!("{context}: {error}")
}

/// 같은 소켓으로 STUN Binding을 보내 NAT가 붙인 바깥 주소(srflx)를 얻는다. 답이 없으면 None.
fn reflexive_address(
    socket: &UdpSocket,
    stun_server: SocketAddrV4,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<SocketAddr>, String> {
    let mut request = Message::new();
    request
        .build(&[
            Box::new(rtc_stun::message::TransactionId::new()),
            Box::new(BINDING_REQUEST),
        ])
        .map_err(|error| format!("STUN 요청 생성 실패: {error}"))?;
    let mut buffer = vec![0u8; 1500];
    for _ in 0..STUN_ATTEMPTS {
        if cancelled() {
            return Err("중단됨".into());
        }
        // 경로가 없는 주소의 소켓은 srflx 없이 host 후보만 쓴다.
        if socket.send_to(&request.raw, stun_server).is_err() {
            return Ok(None);
        }
        let deadline = Instant::now() + STUN_WAIT;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if !net::readable(&[net::raw_socket(socket)], left)?[0] {
                break;
            }
            let (length, from) = match socket.recv_from(&mut buffer) {
                Ok(received) => received,
                // 읽을 것이 없거나, Windows가 돌아온 ICMP를 수신 오류로 알린 경우. 답이 없는 것과 같게 마감까지 기다린다.
                Err(_) => continue,
            };
            let mut response = Message::new();
            if from != SocketAddr::V4(stun_server)
                || response.unmarshal_binary(&buffer[..length]).is_err()
                || response.typ != BINDING_SUCCESS
                || response.transaction_id != request.transaction_id
            {
                continue;
            }
            let mut mapped = XorMappedAddress::default();
            if mapped.get_from(&response).is_ok() {
                return Ok(Some(SocketAddr::new(mapped.ip, mapped.port)));
            }
        }
    }
    Ok(None)
}

impl IceLink {
    /// host 주소마다 소켓을 하나씩 열고 host와 srflx 후보를 모은다. 후보를 상대에게 알리기 전이다.
    /// outside_tunnel이면 소켓마다 터널을 거치지 않게 묶는다(클라이언트. 뒤에 전체 경로가 터널로 바뀐다).
    pub fn gather(
        stun_server: SocketAddrV4,
        excluded_interfaces: &[&str],
        controlling: bool,
        outside_tunnel: bool,
        mode: PathMode,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, String> {
        let addresses = net::host_addresses(excluded_interfaces)?;
        if addresses.is_empty() {
            return Err("ICE 후보로 쓸 주소가 없음".into());
        }
        let config = AgentConfig {
            candidate_types: vec![
                CandidateType::Host,
                CandidateType::ServerReflexive,
                CandidateType::Relay,
            ],
            max_binding_requests: (mode != PathMode::Direct).then_some(BINDING_REQUESTS),
            relay_acceptance_min_wait: Some(if mode == PathMode::Relay {
                Duration::ZERO
            } else {
                DIRECT_WAIT
            }),
            multicast_dns_mode: MulticastDnsMode::Disabled,
            is_controlling: controlling,
            ..Default::default()
        };
        let provider = rtc_ice::crypto::default_provider()
            .map_err(|error| format!("ICE 암호 공급자 생성 실패: {error}"))?;
        let mut agent = Agent::new(Instant::now(), Arc::new(config), provider)
            .map_err(ice_error("ICE 에이전트 생성 실패"))?;
        let mut sockets = Vec::new();
        let mut outward = None;
        for address in addresses {
            let socket = net::bind_udp(address)
                .map_err(|error| format!("ICE 소켓 바인드 실패({address}): {error}"))?;
            socket
                .set_nonblocking(true)
                .map_err(|error| format!("ICE 소켓 설정 실패: {error}"))?;
            if outside_tunnel {
                net::keep_outside_tunnel(&socket, address)?;
            }
            let local = socket
                .local_addr()
                .map_err(|error| format!("ICE 소켓 주소 확인 실패: {error}"))?;
            let mapped = reflexive_address(&socket, stun_server, cancelled)?;
            if mapped.is_some() && outward.is_none() {
                outward = Some(sockets.len());
            }
            sockets.push((socket, local));
            // 중계만 쓸 때는 직접 후보를 만들지도 알리지도 않는다.
            if mode == PathMode::Relay {
                continue;
            }
            let host = CandidateHostConfig {
                base_config: CandidateConfig {
                    network: "udp".into(),
                    address: local.ip().to_string(),
                    port: local.port(),
                    component: 1,
                    ..Default::default()
                },
                ..Default::default()
            }
            .new_candidate_host()
            .map_err(ice_error("host 후보 생성 실패"))?;
            agent
                .add_local_candidate(host)
                .map_err(ice_error("host 후보 추가 실패"))?;
            if let Some(mapped) = mapped.filter(|mapped| *mapped != local) {
                let reflexive = CandidateServerReflexiveConfig {
                    base_config: CandidateConfig {
                        network: "udp".into(),
                        address: mapped.ip().to_string(),
                        port: mapped.port(),
                        component: 1,
                        ..Default::default()
                    },
                    rel_addr: local.ip().to_string(),
                    rel_port: local.port(),
                    url: None,
                }
                .new_candidate_server_reflexive()
                .map_err(ice_error("srflx 후보 생성 실패"))?;
                agent
                    .add_local_candidate(reflexive)
                    .map_err(ice_error("srflx 후보 추가 실패"))?;
            }
        }
        let mut link = Self {
            agent,
            sockets,
            selected: None,
            selected_types: None,
            early_data: VecDeque::new(),
            failed: false,
            recovers: outside_tunnel && cfg!(target_os = "linux"),
            answered: (0, Instant::now()),
            mode,
            outward: outward.unwrap_or(0),
            relay: None,
            stats: AdapterStats::default(),
        };
        // 후보를 알리기 전에 온 데이터는 상대가 보낸 것일 수 없다. 남은 것을 버린다.
        let mut buffer = vec![0u8; DATAGRAM_MAX];
        for index in 0..link.sockets.len() {
            loop {
                match link.receive_one(index, &mut buffer) {
                    Received::Nothing => break,
                    Received::Data(_) => link.stats.dropped_foreign_packets += 1,
                    Received::Stun | Received::Dropped => {}
                }
            }
        }
        Ok(link)
    }

    /// 중계 서버에 할당하고 중계 후보를 더한다. 후보를 상대에게 알리기 전에 부른다.
    pub fn add_relay(
        &mut self,
        credentials: &RelayCredentials,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let turn = Turn::allocate(&self.sockets[self.outward].0, credentials, cancelled)?;
        let candidate = CandidateRelayConfig {
            base_config: CandidateConfig {
                network: "udp".into(),
                address: turn.relayed.ip().to_string(),
                port: turn.relayed.port(),
                component: 1,
                ..Default::default()
            },
            // 실제 소켓 주소를 적으면 rtc-ice가 그 소켓으로 바로 온 패킷도 중계 후보의 것으로 본다.
            rel_addr: Ipv4Addr::UNSPECIFIED.to_string(),
            rel_port: 0,
            url: None,
        }
        .new_candidate_relay()
        .map_err(ice_error("중계 후보 생성 실패"))?;
        self.relay = Some(turn);
        self.agent
            .add_local_candidate(candidate)
            .map(drop)
            .map_err(ice_error("중계 후보 추가 실패"))
    }

    /// 고른 경로가 중계인지. 중계는 두 기기의 할당 사이로만 이어지므로 내 쪽만 봐도 된다.
    pub fn relayed(&self) -> bool {
        matches!((&self.relay, self.selected), (Some(turn), Some((local, _))) if local == turn.relayed)
    }

    /// 중계 서버와 주고받은 바이트. 직접 경로면 0이다.
    pub fn relay_bytes(&self) -> u64 {
        self.relay
            .as_ref()
            .filter(|_| self.relayed())
            .map_or(0, |turn| turn.bytes)
    }

    fn release_relay(&mut self) {
        if let Some(mut turn) = self.relay.take() {
            turn.release(&self.sockets[self.outward].0);
        }
    }

    pub fn local_offer(&self) -> Offer {
        let credentials = self.agent.get_local_credentials();
        Offer {
            ufrag: credentials.ufrag.clone(),
            pwd: credentials.pwd.clone(),
            candidates: self
                .agent
                .get_local_candidates()
                .iter()
                .map(Candidate::marshal)
                .collect(),
        }
    }

    /// 상대 후보로 연결성 검사를 시작한다. 거른 후보 수를 돌려준다.
    /// allowed가 거부한 주소, IPv4가 아니거나 루프백·미지정·멀티캐스트·브로드캐스트인 주소로는 STUN을 보내지 않는다.
    /// 상대가 후보를 마음대로 적을 수 있어, 거르지 않으면 이쪽이 집 LAN 같은 곳으로 패킷을 보내게 만들 수 있다.
    pub fn start(
        &mut self,
        remote: &Offer,
        controlling: bool,
        allowed: &dyn Fn(Ipv4Addr) -> bool,
    ) -> Result<usize, String> {
        let mut refused = 0;
        for line in &remote.candidates {
            // 해석할 수 없는 후보(형식 오류)도 거른 것으로 센다. 남은 것으로 검사한다.
            let usable =
                unmarshal_candidate(line)
                    .ok()
                    .filter(|candidate| match candidate.addr().ip() {
                        std::net::IpAddr::V4(address) => {
                            !(address.is_loopback()
                                || address.is_unspecified()
                                || address.is_multicast()
                                || address.is_broadcast())
                                && allowed(address)
                                && (self.mode != PathMode::Relay
                                    || candidate.candidate_type() == CandidateType::Relay)
                        }
                        std::net::IpAddr::V6(_) => false,
                    });
            match usable {
                Some(candidate) => {
                    let _ = self.agent.add_remote_candidate(candidate);
                }
                None => refused += 1,
            }
        }
        self.agent
            .start_connectivity_checks(
                Instant::now(),
                controlling,
                remote.ufrag.clone(),
                remote.pwd.clone(),
            )
            .map_err(ice_error("연결성 검사 시작 실패"))?;
        self.flush();
        Ok(refused)
    }

    /// (내 후보 종류, 주소, 포트), (상대 후보 종류, 주소, 포트). 상태 보고용.
    pub fn pair(&self) -> Option<[(String, SocketAddr); 2]> {
        let (local, remote) = self.selected?;
        let (local_type, remote_type) = self.selected_types?;
        Some([
            (local_type.to_string(), local),
            (remote_type.to_string(), remote),
        ])
    }

    fn raw_sockets(&self) -> Vec<net::RawSocket> {
        self.sockets
            .iter()
            .map(|(socket, _)| net::raw_socket(socket))
            .collect()
    }

    /// rtc-ice가 내놓은 송신과 이벤트를 처리한다.
    fn flush(&mut self) {
        while let Some(transmit) = self.agent.poll_write() {
            let local = transmit.transport.local_addr;
            // 송신 버퍼가 차서 못 보낸 STUN은 rtc-ice가 다시 보낸다.
            self.send_from(local, &transmit.message, transmit.transport.peer_addr);
        }
        while let Some(tagged) = self.agent.poll_event() {
            match tagged.event {
                Event::ConnectionStateChange(ConnectionState::Failed) => self.failed = true,
                Event::SelectedCandidatePairChange(local, remote) => {
                    self.selected = Some((local.base_addr(), remote.addr()));
                    self.selected_types = Some((local.candidate_type(), remote.candidate_type()));
                }
                _ => {}
            }
        }
    }

    fn handle_timeout(&mut self) -> Result<(), String> {
        let now = Instant::now();
        if self.agent.poll_timeout().is_some_and(|due| due <= now) {
            self.agent
                .handle_timeout(now)
                .map_err(ice_error("ICE 타이머 처리 실패"))?;
        }
        self.flush();
        if let Some(turn) = &mut self.relay {
            turn.handle_timeout();
            turn.flush(&self.sockets[self.outward].0);
        }
        Ok(())
    }

    fn wait_time(&mut self) -> Duration {
        let ice = self
            .agent
            .poll_timeout()
            .map(|due| due.saturating_duration_since(Instant::now()));
        let turn = self.relay.as_mut().and_then(Turn::wait_time);
        ice.into_iter()
            .chain(turn)
            .fold(POLL_CAP, |shortest, wait| shortest.min(wait))
    }

    /// local(소켓 주소나 중계 주소)에서 상대에게 보낸다.
    fn send_from(&mut self, local: SocketAddr, data: &[u8], peer: SocketAddr) -> bool {
        if let Some(turn) = self.relay.as_mut().filter(|turn| turn.relayed == local) {
            return turn.send(&self.sockets[self.outward].0, data, peer);
        }
        self.sockets
            .iter()
            .find(|(_, address)| *address == local)
            .is_some_and(|(socket, _)| socket.send_to(data, peer).is_ok())
    }

    /// 소켓 하나에서 데이터그램 하나를 읽는다. STUN이면 rtc-ice에 넣고, 상대의 데이터면 길이를 돌려준다.
    fn receive_one(&mut self, index: usize, buffer: &mut [u8]) -> Received {
        let (socket, local) = &self.sockets[index];
        let mut local = *local;
        let (mut length, mut from) = match socket.recv_from(buffer) {
            Ok(received) => received,
            Err(_) => return Received::Nothing,
        };
        let relayed = self.relayed();
        match &mut self.relay {
            // 중계를 거친 것은 중계 주소로 받은 것으로 바꿔 아래의 같은 판정을 거친다.
            Some(turn) if turn.is_server(from) => {
                let Some((peer, data)) = turn.read(&buffer[..length]) else {
                    return Received::Stun;
                };
                (local, from, length) = (turn.relayed, peer, data.len());
                buffer[..length].copy_from_slice(&data);
            }
            // 중계만 쓰거나 중계를 골랐으면 바로 온 것은 받지 않는다.
            _ if self.mode == PathMode::Relay || relayed => {
                self.stats.dropped_foreign_packets += 1;
                return Received::Dropped;
            }
            _ => {}
        }
        let data = &buffer[..length];
        if !is_wireguard(data) && is_stun_message(data) {
            // 무결성 검사에 실패한 STUN과 모르는 상대의 요청은 rtc-ice가 거른다.
            let _ = self.agent.handle_read(TransportMessage {
                now: Instant::now(),
                transport: TransportContext {
                    local_addr: local,
                    peer_addr: from,
                    transport_protocol: TransportProtocol::UDP,
                    ecn: None,
                },
                message: BytesMut::from(data),
            });
            return Received::Stun;
        }
        // 선택 뒤에는 선택된 상대만, 선택 전에는 STUN 인증을 마친 상대만 받는다.
        let allowed = match self.selected {
            Some((_, remote)) => remote == from,
            None => self.agent.is_authenticated_remote(from),
        };
        if allowed {
            Received::Data(length)
        } else {
            self.stats.dropped_foreign_packets += 1;
            Received::Dropped
        }
    }

    /// 선택된 쌍이 생길 때까지 연결성 검사를 돌린다. cancelled가 참이 되면 마감 전에 멈춘다. 그 사이 상대가 먼저 보낸 데이터(WireGuard 핸드셰이크)는 보관한다.
    pub fn connect(
        &mut self,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let mut buffer = vec![0u8; DATAGRAM_MAX];
        loop {
            if self.failed {
                return Err("ICE 연결성 검사 실패".into());
            }
            if self.selected.is_some()
                && matches!(
                    self.agent.state(),
                    ConnectionState::Connected | ConnectionState::Completed
                )
            {
                // 직접 경로를 골랐으면 할당을 바로 반납한다.
                if !self.relayed() {
                    self.release_relay();
                }
                return Ok(());
            }
            if cancelled() {
                return Err("중단됨".into());
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or("ICE 연결성 검사 시간 초과")?;
            let wait = self.wait_time().min(left);
            let ready = net::readable(&self.raw_sockets(), wait)?;
            for (index, _) in ready.into_iter().enumerate().filter(|(_, ready)| *ready) {
                for _ in 0..READ_BURST {
                    match self.receive_one(index, &mut buffer) {
                        Received::Nothing => break,
                        Received::Data(length) if self.early_data.len() < EARLY_DATA_LIMIT => {
                            self.early_data.push_back(buffer[..length].to_vec())
                        }
                        _ => {}
                    }
                }
            }
            self.handle_timeout()?;
        }
    }

    /// 고른 경로를 더 쓸 수 없는지: 상대가 오래 답하지 않거나, 내보내던 이 기기의 주소가 사라졌다.
    fn path_lost(&mut self) -> bool {
        let now = Instant::now();
        let pairs = self.agent.get_candidate_pairs_stats(now);
        let responses = pairs.iter().map(|pair| pair.responses_received).sum();
        if responses != self.answered.0 {
            self.answered = (responses, now);
        }
        now.duration_since(self.answered.1) >= SILENCE_LIMIT || !self.local_address_exists()
    }

    fn local_address_exists(&self) -> bool {
        let local = match self.selected {
            Some((local, _)) if !self.relayed() => local,
            _ => self.sockets[self.outward].1,
        };
        // 없는 주소에는 묶을 수 없다. 프로세스를 띄우지 않아 패킷 처리를 막지 않는다.
        !matches!(UdpSocket::bind((local.ip(), 0)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable)
    }

    /// 어댑터: 루프백의 WireGuard와 선택된 상대 사이에서 데이터그램을 옮긴다. 멈춤 신호나 경로 실패까지 돈다.
    /// on_tick은 루프를 돌 때마다(최대 POLL_CAP 간격) 불린다.
    pub fn forward(
        &mut self,
        loopback: &UdpSocket,
        wireguard: SocketAddr,
        stop: &AtomicBool,
        on_tick: &mut dyn FnMut(&Self),
    ) -> Result<Ended, String> {
        loopback
            .set_nonblocking(true)
            .map_err(|error| format!("어댑터 소켓 설정 실패: {error}"))?;
        while let Some(data) = self.early_data.pop_front() {
            self.deliver(loopback, wireguard, &data);
        }
        let mut buffer = vec![0u8; DATAGRAM_MAX];
        let mut sockets = self.raw_sockets();
        sockets.push(net::raw_socket(loopback));
        self.answered.1 = Instant::now();
        let mut next_path_check = Instant::now();
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(Ended::Stopped);
            }
            if self.failed {
                return Ok(Ended::PathFailed);
            }
            if self.recovers && Instant::now() >= next_path_check {
                next_path_check = Instant::now() + PATH_CHECK_INTERVAL;
                if self.path_lost() {
                    return Ok(Ended::PathFailed);
                }
            }
            on_tick(self);
            let ready = net::readable(&sockets, self.wait_time())?;
            let (ice_ready, loopback_ready) = ready.split_at(self.sockets.len());
            for (index, _) in ice_ready.iter().enumerate().filter(|(_, ready)| **ready) {
                for _ in 0..READ_BURST {
                    match self.receive_one(index, &mut buffer) {
                        Received::Nothing => break,
                        Received::Data(length) => {
                            self.deliver(loopback, wireguard, &buffer[..length])
                        }
                        Received::Stun | Received::Dropped => {}
                    }
                }
            }
            if loopback_ready[0] {
                for _ in 0..READ_BURST {
                    let Ok((length, from)) = loopback.recv_from(&mut buffer) else {
                        break;
                    };
                    // 로컬 WireGuard가 보낸 것만 상대에게 보낸다.
                    if from == wireguard {
                        self.send_to_peer(&buffer[..length]);
                    } else {
                        self.stats.dropped_local_packets += 1;
                    }
                }
            }
            self.handle_timeout()?;
        }
    }

    fn deliver(&mut self, loopback: &UdpSocket, wireguard: SocketAddr, data: &[u8]) {
        if loopback.send_to(data, wireguard).is_ok() {
            self.stats.from_peer_packets += 1;
            self.stats.from_peer_bytes += data.len() as u64;
        }
    }

    fn send_to_peer(&mut self, data: &[u8]) {
        let Some((local, remote)) = self.selected else {
            return;
        };
        if self.send_from(local, data, remote) {
            self.stats.to_peer_packets += 1;
            self.stats.to_peer_bytes += data.len() as u64;
        }
    }
}

impl Drop for IceLink {
    fn drop(&mut self) {
        self.release_relay();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireguard_messages_are_never_stun() {
        // 세션 인덱스가 매직 쿠키와 같은 WireGuard 데이터 메시지
        let mut transport = vec![4, 0, 0, 0, 0x21, 0x12, 0xA4, 0x42];
        transport.extend([0u8; 24]);
        assert!(is_stun_message(&transport));
        assert!(is_wireguard(&transport));
        let mut binding_request = vec![0, 1, 0, 0, 0x21, 0x12, 0xA4, 0x42];
        binding_request.extend([0u8; 12]);
        assert!(!is_wireguard(&binding_request));
        let mut binding_success = binding_request.clone();
        binding_success[0] = 1;
        binding_success[1] = 1;
        assert!(!is_wireguard(&binding_success));
    }
}
