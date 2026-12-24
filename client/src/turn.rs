//! 집 중계 서버(relay.rs)에 할당을 만들고, ICE 소켓 하나로 중계를 거쳐 주고받는다. TURN 규약은 rtc-turn에 맡긴다.
//! 중계 서버는 같은 세션의 상대 할당으로만 넘기므로, 권한도 중계 서버의 공인 주소 하나에만 청한다.

use crate::control::RelayCredentials;
use crate::net;
use bytes::BytesMut;
use rtc_shared::{TransportContext, TransportMessage, TransportProtocol};
use rtc_turn::client::{Client, ClientConfig, Event};
use sansio::Protocol;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// 할당과 권한까지 기다리는 시간. 제어 서버가 자격 증명을 목록에 쓰고 중계 서버가 읽기까지 최대 1.5초가 든다.
const ALLOCATE_TIMEOUT: Duration = Duration::from_secs(3);
/// 목록에 아직 없으면 401로 거부된다. 중계 서버의 출발지별 인증 전 응답 제한(초당 5개, 시도마다 2개) 안에서 다시 청한다.
const RETRY_INTERVAL: Duration = Duration::from_millis(400);
const POLL_CAP: Duration = Duration::from_millis(100);
/// 중계 서버의 한도 집계와 같게 IP와 UDP 헤더를 더한다.
const HEADERS: u64 = 28;

pub struct Turn {
    client: Client,
    server: SocketAddr,
    /// 중계 서버가 준 주소. 상대는 이 주소로 보낸다.
    pub relayed: SocketAddr,
    /// 중계 서버와 주고받은 바이트(헤더 포함)
    pub bytes: u64,
}

impl Turn {
    pub fn allocate(
        socket: &UdpSocket,
        credentials: &RelayCredentials,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + ALLOCATE_TIMEOUT;
        let mut last_error = "응답 없음".to_string();
        while Instant::now() < deadline && !cancelled() {
            let mut turn = Self::new(socket, credentials)?;
            let started = Instant::now();
            match turn.establish(socket, deadline, cancelled) {
                Ok(()) => return Ok(turn),
                Err(error) => {
                    last_error = error;
                    // 할당은 됐는데 권한에서 실패했을 수 있다. 남겨 두면 같은 소켓의 다음 시도가 거부된다.
                    turn.release(socket);
                }
            }
            std::thread::sleep(RETRY_INTERVAL.saturating_sub(started.elapsed()));
        }
        Err(format!("중계 할당 실패: {last_error}"))
    }

    fn new(socket: &UdpSocket, credentials: &RelayCredentials) -> Result<Self, String> {
        let provider = rtc_ice::crypto::default_provider()
            .map_err(|error| format!("TURN 암호 공급자 생성 실패: {error}"))?;
        let local = socket
            .local_addr()
            .map_err(|error| format!("중계 소켓 주소 확인 실패: {error}"))?;
        let client = Client::new(
            ClientConfig {
                turn_serv_addr: credentials.server.to_string(),
                local_addr: local,
                transport_protocol: TransportProtocol::UDP,
                username: credentials.username.clone(),
                password: credentials.password.clone(),
                ..Default::default()
            },
            provider,
        )
        .map_err(|error| format!("TURN 클라이언트 생성 실패: {error}"))?;
        Ok(Self {
            client,
            server: credentials.server.into(),
            relayed: credentials.server.into(),
            bytes: 0,
        })
    }

    fn establish(
        &mut self,
        socket: &UdpSocket,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        self.client
            .allocate(Instant::now())
            .map_err(|error| error.to_string())?;
        let mut buffer = vec![0u8; 1500];
        loop {
            self.flush(socket);
            while let Some(event) = self.client.poll_event() {
                match event {
                    Event::AllocateResponse(_, relayed) => {
                        self.relayed = relayed;
                        // 권한은 IP 단위다. 상대 할당의 주소는 아직 모르지만 IP는 같다.
                        self.client
                            .relay(relayed)
                            .and_then(|mut relay| relay.create_permission(Instant::now(), relayed))
                            .map_err(|error| error.to_string())?;
                    }
                    Event::CreatePermissionResponse(..) => return Ok(()),
                    Event::AllocateError(_, error) | Event::CreatePermissionError(_, error) => {
                        return Err(error.to_string())
                    }
                    Event::TransactionTimeout(_) => return Err("응답 없음".into()),
                    _ => {}
                }
            }
            self.flush(socket);
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|_| !cancelled())
                .ok_or("응답 없음")?;
            let wait = self.wait_time().unwrap_or(POLL_CAP).min(POLL_CAP).min(left);
            if net::readable(&[net::raw_socket(socket)], wait)?[0] {
                if let Ok((length, from)) = socket.recv_from(&mut buffer) {
                    if self.is_server(from) {
                        self.receive(&buffer[..length]);
                    }
                }
            }
            self.handle_timeout();
        }
    }

    pub fn is_server(&self, address: SocketAddr) -> bool {
        address == self.server
    }

    /// 중계 서버가 보낸 데이터그램. 상대의 데이터가 들어 있으면 (상대 주소, 내용)을 돌려준다.
    pub fn read(&mut self, data: &[u8]) -> Option<(SocketAddr, BytesMut)> {
        self.receive(data);
        let mut received = None;
        // 갱신 실패는 라이브러리가 다시 시도한다. 끝내 안 되면 ICE가 경로 단절로 안다.
        while let Some(event) = self.client.poll_event() {
            if let Event::DataIndicationOrChannelData(_, peer, data) = event {
                received = Some((peer, data));
            }
        }
        received
    }

    fn receive(&mut self, data: &[u8]) {
        self.bytes += data.len() as u64 + HEADERS;
        let _ = self.client.handle_read(TransportMessage {
            now: Instant::now(),
            transport: TransportContext {
                local_addr: self.relayed,
                peer_addr: self.server,
                transport_protocol: TransportProtocol::UDP,
                ecn: None,
            },
            message: BytesMut::from(data),
        });
    }

    /// 권한이 없는 곳(중계 서버의 공인 주소가 아닌 상대)으로는 라이브러리가 보내지 않는다.
    pub fn send(&mut self, socket: &UdpSocket, data: &[u8], peer: SocketAddr) -> bool {
        let sent = self
            .client
            .relay(self.relayed)
            .and_then(|mut relay| relay.send_to(Instant::now(), data, peer))
            .is_ok();
        self.flush(socket);
        sent
    }

    pub fn flush(&mut self, socket: &UdpSocket) {
        while let Some(transmit) = self.client.poll_write() {
            if socket.send_to(&transmit.message, self.server).is_ok() {
                self.bytes += transmit.message.len() as u64 + HEADERS;
            }
        }
    }

    pub fn wait_time(&mut self) -> Option<Duration> {
        self.client
            .poll_timeout()
            .map(|due| due.saturating_duration_since(Instant::now()))
    }

    pub fn handle_timeout(&mut self) {
        let _ = self.client.handle_timeout(Instant::now());
    }

    /// 할당을 반납한다. 답은 기다리지 않는다. 잃으면 중계 서버가 새 세션이나 만료(10분) 때 닫는다.
    pub fn release(&mut self, socket: &UdpSocket) {
        if let Ok(mut relay) = self.client.relay(self.relayed) {
            let _ = relay.close(Instant::now());
        }
        self.flush(socket);
    }
}
