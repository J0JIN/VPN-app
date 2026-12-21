//! 설정 파일(JSON) 해석과 검증. 출구 이름은 코드에 두지 않고 여기서 읽는다.

use base64::Engine;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    private_key_file: PathBuf,
    state_dir: PathBuf,
    connect_timeout_seconds: u64,
    exits: BTreeMap<String, RawExit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExit {
    endpoint: String,
    public_key: String,
    tunnel_address: String,
    tunnel_check_ip: String,
    dns: Vec<String>,
    egress_check: String,
    expected_egress_ip: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub private_key_file: PathBuf,
    pub state_dir: PathBuf,
    pub connect_timeout_seconds: u64,
    pub exits: BTreeMap<String, Exit>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Exit {
    /// 게이트웨이의 WireGuard 주소. 터널을 올리기 전에 DNS를 쓰지 않도록 IP로만 받는다.
    pub endpoint: SocketAddrV4,
    pub public_key: [u8; 32],
    pub tunnel_address: Ipv4Addr,
    pub tunnel_prefix: u8,
    /// 터널 내부 응답을 확인할 주소(게이트웨이의 터널 주소)
    pub tunnel_check_ip: Ipv4Addr,
    pub dns: Vec<Ipv4Addr>,
    /// 접속자의 출발지 IP를 본문으로 돌려주는 HTTP 서버
    pub egress_check: SocketAddrV4,
    pub expected_egress_ip: Ipv4Addr,
}

pub fn decode_key(text: &str) -> Result<[u8; 32], String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|_| "키가 base64가 아님".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "키 길이가 32바이트가 아님".to_string())
}

fn ipv4(field: &str, text: &str) -> Result<Ipv4Addr, String> {
    text.parse()
        .map_err(|_| format!("{field}: IPv4 주소가 아님: {text}"))
}

fn ipv4_socket(field: &str, text: &str) -> Result<SocketAddrV4, String> {
    match text.parse::<SocketAddr>() {
        Ok(SocketAddr::V4(address)) => Ok(address),
        _ => Err(format!("{field}: IPv4 주소:포트가 아님: {text}")),
    }
}

fn parse_exit(name: &str, raw: RawExit) -> Result<Exit, String> {
    let field = |key: &str| format!("exits.{name}.{key}");
    let (address, prefix) = raw
        .tunnel_address
        .split_once('/')
        .ok_or_else(|| format!("{}: 주소/길이 형식이 아님", field("tunnel_address")))?;
    let tunnel_prefix: u8 = prefix
        .parse()
        .ok()
        .filter(|length| *length <= 32)
        .ok_or_else(|| format!("{}: 길이가 0~32가 아님", field("tunnel_address")))?;
    if raw.dns.is_empty() {
        return Err(format!("{}: 비어 있음", field("dns")));
    }
    Ok(Exit {
        endpoint: ipv4_socket(&field("endpoint"), &raw.endpoint)?,
        public_key: decode_key(&raw.public_key)
            .map_err(|error| format!("{}: {error}", field("public_key")))?,
        tunnel_address: ipv4(&field("tunnel_address"), address)?,
        tunnel_prefix,
        tunnel_check_ip: ipv4(&field("tunnel_check_ip"), &raw.tunnel_check_ip)?,
        dns: raw
            .dns
            .iter()
            .map(|server| ipv4(&field("dns"), server))
            .collect::<Result<_, _>>()?,
        egress_check: ipv4_socket(&field("egress_check"), &raw.egress_check)?,
        expected_egress_ip: ipv4(&field("expected_egress_ip"), &raw.expected_egress_ip)?,
    })
}

pub fn parse(text: &str) -> Result<Config, String> {
    let raw: RawConfig =
        serde_json::from_str(text).map_err(|error| format!("설정 해석 실패: {error}"))?;
    if raw.connect_timeout_seconds == 0 {
        return Err("connect_timeout_seconds는 1 이상이어야 함".into());
    }
    let mut exits = BTreeMap::new();
    for (name, raw_exit) in raw.exits {
        let exit = parse_exit(&name, raw_exit)?;
        exits.insert(name, exit);
    }
    if exits.is_empty() {
        return Err("exits가 비어 있음".into());
    }
    Ok(Config {
        private_key_file: raw.private_key_file,
        state_dir: raw.state_dir,
        connect_timeout_seconds: raw.connect_timeout_seconds,
        exits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    fn sample(exit_override: &str) -> String {
        format!(
            r#"{{
  "private_key_file": "/run/client.key",
  "state_dir": "/var/lib/homevpn",
  "connect_timeout_seconds": 5,
  "exits": {{
    "seoul": {{
      "endpoint": "203.0.113.10:51820",
      "public_key": "{KEY}",
      "tunnel_address": "10.66.0.2/32",
      "tunnel_check_ip": "10.66.0.1",
      "dns": ["10.66.0.1"],
      "egress_check": "192.0.2.10:80",
      "expected_egress_ip": "203.0.113.10"
      {exit_override}
    }}
  }}
}}"#
        )
    }

    #[test]
    fn parses_exit_by_configured_name() {
        let config = parse(&sample("")).unwrap();
        let exit = &config.exits["seoul"];
        assert_eq!(exit.endpoint, "203.0.113.10:51820".parse().unwrap());
        assert_eq!(exit.public_key[31], 31);
        assert_eq!(exit.tunnel_prefix, 32);
        assert_eq!(exit.dns, vec![Ipv4Addr::new(10, 66, 0, 1)]);
    }

    #[test]
    fn rejects_bad_values() {
        let broken = sample("").replace("203.0.113.10:51820", "[2001:db8::1]:51820");
        assert!(parse(&broken).unwrap_err().contains("endpoint"));
        let broken = sample("").replace("10.66.0.2/32", "10.66.0.2/33");
        assert!(parse(&broken).unwrap_err().contains("tunnel_address"));
        let broken = sample("").replace(KEY, "AAEC");
        assert!(parse(&broken).unwrap_err().contains("public_key"));
        let broken = sample("").replace(r#"["10.66.0.1"]"#, "[]");
        assert!(parse(&broken).unwrap_err().contains("dns"));
        assert!(parse(&sample(r#", "typo": 1"#)).is_err());
        assert!(parse(&sample("").replace(
            r#""connect_timeout_seconds": 5"#,
            r#""connect_timeout_seconds": 0"#
        ))
        .is_err());
    }

    #[test]
    fn key_error_does_not_echo_key() {
        let error = decode_key("c2VjcmV0LXNlY3JldA==").unwrap_err();
        assert!(!error.contains("c2VjcmV0"));
    }
}
