//! 제어 서버 클라이언트: TLS 1.3 상호 인증(기기 인증서) 위의 HTTP/1.0 JSON 요청.
//! 서버 인증서는 사설 CA와 IP 주소(SAN)로 확인한다. 요청마다 연결을 새로 연다(서버가 요청마다 닫는다).

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: usize = 64 * 1024;

#[derive(Debug, PartialEq)]
pub enum ControlError {
    /// 서버가 응답한 거부(상태 코드와 사유). 폐기·미승인 판정에 쓴다.
    Rejected { status: u16, reason: String },
    /// 연결, TLS, 응답 형식 문제. 서버에 닿지 못한 것으로 본다.
    Unreachable(String),
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlError::Rejected { status, reason } => {
                write!(formatter, "제어 서버 거부 {status} {reason}")
            }
            ControlError::Unreachable(error) => write!(formatter, "제어 서버 통신 실패: {error}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Session {
    pub session: String,
    pub peer: String,
    /// 관리자가 등록한 상대 공개키. 호출하는 쪽이 자기 설정의 등록값과 같은지 확인한다.
    pub peer_wg_pubkey: String,
}

/// `GET /peers/<이름>`: 쌍이 승인돼 있을 때의 응답. 세션을 만들지 않는다.
/// Home Agent만 쓴다.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PeerStatus {
    pub peer_wg_pubkey: String,
    /// 활성 세션. 상대가 새 연결 시도를 시작하면 바뀐다.
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub ufrag: String,
    pub pwd: String,
    pub candidates: Vec<String>,
}

/// 이 세션에서만 쓰는 중계(TURN) 자격 증명. 비밀번호가 로그에 섞이지 않게 Debug를 만들지 않는다.
#[derive(Deserialize)]
pub struct RelayCredentials {
    pub server: SocketAddrV4,
    pub username: String,
    pub password: String,
    /// 이번 달 중계 한도의 사용률. 많이 썼을 때만 온다.
    pub used_percent: Option<u64>,
}

/// 중계를 쓸 수 없는 이유. 중계를 모르는 옛 제어 서버는 404 not_found로 답한다.
pub fn relay_refusal(error: &ControlError) -> String {
    match error {
        ControlError::Rejected { reason, .. } if reason == "relay_quota_exhausted" => {
            RELAY_QUOTA_EXHAUSTED.into()
        }
        ControlError::Rejected { reason, .. }
            if reason == "relay_unavailable" || reason == "not_found" =>
        {
            "제어 서버에 중계가 없음".into()
        }
        other => other.to_string(),
    }
}

pub const RELAY_QUOTA_EXHAUSTED: &str = "이번 달 중계 한도를 다 씀";

pub struct ControlClient {
    address: SocketAddrV4,
    config: Arc<ClientConfig>,
    /// 클라이언트의 차단표 아래에서는 터널 밖으로 보내는 소켓만 제어 서버에 닿는다.
    outside_tunnel: bool,
    /// 처음 이어진 연결의 내 주소. Windows에서 다음 요청이 같은 NIC를 쓴다. 연결을 다시 시도할 때는 새로 만든다.
    local: OnceLock<Ipv4Addr>,
}

fn unreachable(context: &str) -> impl Fn(std::io::Error) -> ControlError + '_ {
    move |error| ControlError::Unreachable(format!("{context}: {error}"))
}

impl ControlClient {
    pub fn new(
        address: SocketAddrV4,
        certificate: &Path,
        key: &Path,
        ca: &Path,
    ) -> Result<Self, String> {
        let read_error = |path: &Path| {
            let shown = path.display().to_string();
            move |error| format!("{shown} 읽기 실패: {error}")
        };
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_file_iter(ca).map_err(read_error(ca))? {
            roots
                .add(certificate.map_err(read_error(ca))?)
                .map_err(|error| format!("CA 인증서 등록 실패: {error}"))?;
        }
        let chain = CertificateDer::pem_file_iter(certificate)
            .map_err(read_error(certificate))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(read_error(certificate))?;
        let private_key = PrivateKeyDer::from_pem_file(key).map_err(read_error(key))?;
        // ring 공급자는 양자 내성 키 교환이 없어 0.23.48부터 deprecated다. 승인된 공급자가 ring이라 그대로 쓴다.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|error| format!("TLS 설정 실패: {error}"))?
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, private_key)
            .map_err(|error| format!("기기 인증서와 키가 맞지 않음: {error}"))?;
        Ok(Self {
            address,
            config: Arc::new(config),
            outside_tunnel: false,
            local: OnceLock::new(),
        })
    }

    pub fn outside_tunnel(self) -> Self {
        Self {
            outside_tunnel: true,
            ..self
        }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ControlError> {
        let server_name = ServerName::IpAddress((*self.address.ip()).into());
        let connection = ClientConnection::new(self.config.clone(), server_name)
            .map_err(|error| ControlError::Unreachable(format!("TLS 시작 실패: {error}")))?;
        let socket = if self.outside_tunnel {
            crate::net::tcp_connect_outside_tunnel(self.address, self.local.get().copied(), TIMEOUT)
                .inspect(|stream| {
                    if let Ok(SocketAddr::V4(local)) = stream.local_addr() {
                        let _ = self.local.set(*local.ip());
                    }
                })
        } else {
            TcpStream::connect_timeout(&self.address.into(), TIMEOUT)
        }
        .map_err(unreachable("연결 실패"))?;
        socket
            .set_read_timeout(Some(TIMEOUT))
            .and_then(|()| socket.set_write_timeout(Some(TIMEOUT)))
            .map_err(unreachable("시간 제한 설정 실패"))?;
        let mut stream = StreamOwned::new(connection, socket);
        let body = body.map(Value::to_string).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.0\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.address.ip(),
            body.len()
        );
        stream
            .write_all(request.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(unreachable("요청 실패"))?;
        let (status, body) = read_response(&mut stream)?;
        let value: Value = serde_json::from_slice(&body)
            .map_err(|_| ControlError::Unreachable("응답 본문이 JSON이 아님".into()))?;
        if status == 200 {
            return Ok(value);
        }
        Err(ControlError::Rejected {
            status,
            reason: value["error"].as_str().unwrap_or("-").to_string(),
        })
    }

    /// fresh면 활성 세션을 버리고 새 세션을 받는다(연결 시도마다 새 세션을 쓰는 쪽).
    pub fn open_session(&self, peer: &str, fresh: bool) -> Result<Session, ControlError> {
        let value = self.request(
            "POST",
            "/sessions",
            Some(&serde_json::json!({ "peer": peer, "fresh": fresh })),
        )?;
        serde_json::from_value(value)
            .map_err(|_| ControlError::Unreachable("세션 응답 형식이 다름".into()))
    }

    #[cfg(target_os = "linux")]
    pub fn peer_status(&self, peer: &str) -> Result<PeerStatus, ControlError> {
        let value = self.request("GET", &format!("/peers/{peer}"), None)?;
        serde_json::from_value(value)
            .map_err(|_| ControlError::Unreachable("상대 조회 응답 형식이 다름".into()))
    }

    pub fn relay_credentials(&self, session: &str) -> Result<RelayCredentials, ControlError> {
        let value = self.request("GET", &format!("/sessions/{session}/relay"), None)?;
        serde_json::from_value(value)
            .map_err(|_| ControlError::Unreachable("중계 응답 형식이 다름".into()))
    }

    pub fn put_offer(&self, session: &str, offer: &Offer) -> Result<(), ControlError> {
        let body = serde_json::to_value(offer).expect("후보는 항상 JSON으로 바뀜");
        self.request("PUT", &format!("/sessions/{session}/offer"), Some(&body))
            .map(drop)
    }

    pub fn get_offer(&self, session: &str) -> Result<Option<Offer>, ControlError> {
        let mut value = self.request("GET", &format!("/sessions/{session}/offer"), None)?;
        serde_json::from_value(value["offer"].take())
            .map_err(|_| ControlError::Unreachable("후보 응답 형식이 다름".into()))
    }
}

/// 서버(Python ssl)는 close_notify 없이 닫으므로 끝까지 읽지 않고 Content-Length만큼 읽는다.
fn read_response(stream: &mut impl Read) -> Result<(u16, Vec<u8>), ControlError> {
    let mut received = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        if let Some(parsed) = parse_response(&received)? {
            return Ok(parsed);
        }
        if received.len() > MAX_RESPONSE {
            return Err(ControlError::Unreachable("응답이 너무 큼".into()));
        }
        let count = stream
            .read(&mut buffer)
            .map_err(unreachable("응답 읽기 실패"))?;
        if count == 0 {
            return Err(ControlError::Unreachable("응답 도중 연결이 닫힘".into()));
        }
        received.extend_from_slice(&buffer[..count]);
    }
}

/// 응답이 다 오면 (상태 코드, 본문), 아직 덜 왔으면 None.
fn parse_response(received: &[u8]) -> Result<Option<(u16, Vec<u8>)>, ControlError> {
    let malformed = || ControlError::Unreachable("HTTP 응답 형식이 아님".into());
    let Some(header_end) = received.windows(4).position(|window| window == b"\r\n\r\n") else {
        return Ok(None);
    };
    let head = std::str::from_utf8(&received[..header_end]).map_err(|_| malformed())?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(malformed)?;
    let length: usize = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .ok_or_else(malformed)?;
    let body = &received[header_end + 4..];
    if body.len() < length {
        return Ok(None);
    }
    Ok(Some((status, body[..length].to_vec())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_refusals_are_told_apart() {
        let refusal = |status, reason: &str| {
            relay_refusal(&ControlError::Rejected {
                status,
                reason: reason.into(),
            })
        };
        assert_eq!(refusal(503, "relay_quota_exhausted"), RELAY_QUOTA_EXHAUSTED);
        // 옛 제어 서버(경로를 모름)와 중계를 켜지 않은 새 제어 서버
        assert_eq!(refusal(404, "not_found"), "제어 서버에 중계가 없음");
        assert_eq!(refusal(503, "relay_unavailable"), "제어 서버에 중계가 없음");
        assert_eq!(
            refusal(403, "not_approved"),
            "제어 서버 거부 403 not_approved"
        );
    }

    #[test]
    fn parses_complete_response_only() {
        let full =
            b"HTTP/1.0 403 Forbidden\r\ncontent-length: 27\r\n\r\n{\"error\": \"revoked_device\"}";
        let (status, body) = parse_response(full).unwrap().unwrap();
        assert_eq!(status, 403);
        assert_eq!(body, b"{\"error\": \"revoked_device\"}");
        assert_eq!(parse_response(&full[..full.len() - 1]), Ok(None));
        assert_eq!(parse_response(b"HTTP/1.0 200 OK\r\n"), Ok(None));
        assert!(parse_response(b"HTTP/1.0 200 OK\r\n\r\n{}").is_err());
        assert!(parse_response(b"garbage\r\n\r\n").is_err());
    }
}
