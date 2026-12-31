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
    #[serde(default)]
    homes: BTreeMap<String, RawHome>,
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
    #[serde(default)]
    reach_check: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHome {
    peer: String,
    public_key: String,
    tunnel_address: String,
    tunnel_check_ip: String,
    diagnostic_port: u16,
    dns: Vec<String>,
    reach_check: String,
    control_server: String,
    control_certificate: PathBuf,
    control_key: PathBuf,
    control_ca: PathBuf,
    stun_server: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub private_key_file: PathBuf,
    pub state_dir: PathBuf,
    pub connect_timeout_seconds: u64,
    pub exits: BTreeMap<String, Exit>,
    pub homes: BTreeMap<String, Home>,
}

impl Config {
    /// connect와 서비스가 부른다. 해석할 때 거부하면 옛 설정으로 disconnect를 할 수 없다.
    pub fn check_names(&self) -> Result<(), String> {
        if self.exits.contains_key("") || self.homes.contains_key("") {
            return Err("출구 이름은 비울 수 없음".into());
        }
        Ok(())
    }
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
    /// 터널을 거쳐 TCP 연결만 맺어 볼 출구 밖의 대상. 출구의 전달(ip_forward, forward 규칙, NAT)이 동작하는지 본다.
    /// 응답 내용은 보지 않는다. connect에는 필수다. 없는 옛 설정으로도 disconnect와 status는 돼야 하므로 해석할 때는 거부하지 않는다.
    pub reach_check: Option<SocketAddrV4>,
}

impl Exit {
    pub fn required_reach_check(&self, name: &str) -> Result<SocketAddrV4, String> {
        let target = self.reach_check.ok_or_else(|| {
            format!(
                "exits.{name}.reach_check가 없어 연결하지 않음(지금의 연결과 차단은 그대로). \
                 출구가 트래픽을 실제로 내보내는지 확인할 대상이 필요하다. 설정의 {name}에 \
                 \"reach_check\": \"<늘 켜져 있는 바깥 서버의 IPv4>:443\"을 넣고 다시 연결할 것(게이트웨이 자신의 주소는 안 됨)"
            )
        })?;
        // 게이트웨이나 이 기기가 직접 답하는 주소는 전달이 고장 나도 닿으므로 확인이 되지 않는다.
        let address = *target.ip();
        if address.is_loopback()
            || [
                *self.endpoint.ip(),
                self.tunnel_check_ip,
                self.tunnel_address,
            ]
            .contains(&address)
        {
            return Err(format!(
                "exits.{name}.reach_check({target})가 게이트웨이나 이 기기의 주소라 연결하지 않음(지금의 연결과 차단은 그대로). \
                 게이트웨이가 전달해야 닿는 바깥 서버의 주소로 바꿀 것"
            ));
        }
        Ok(target)
    }
}

/// 집 출구(Home Agent). 후보 교환은 제어 서버로, 경로는 ICE로 정한다.
#[derive(Debug, Clone, PartialEq)]
pub struct Home {
    /// 제어 서버에 등록된 Home Agent의 기기 이름
    pub peer: String,
    /// 관리자가 확인한 Home Agent의 WireGuard 공개키. 제어 서버가 다른 값을 주면 연결하지 않는다.
    pub public_key: [u8; 32],
    pub tunnel_address: Ipv4Addr,
    pub tunnel_prefix: u8,
    /// Home Agent의 터널 주소. 터널 응답 확인과 진단 포트에 쓴다.
    pub tunnel_check_ip: Ipv4Addr,
    pub diagnostic_port: u16,
    pub dns: Vec<Ipv4Addr>,
    /// 집 출구는 전달 확인이 필수다. 진단 포트는 Agent 자신이 답해 전달 고장을 잡지 못한다.
    pub reach_check: SocketAddrV4,
    pub control_server: SocketAddrV4,
    pub control_certificate: PathBuf,
    pub control_key: PathBuf,
    pub control_ca: PathBuf,
    pub stun_server: SocketAddrV4,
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

fn tunnel_address(field: &str, text: &str) -> Result<(Ipv4Addr, u8), String> {
    let (address, prefix) = text
        .split_once('/')
        .ok_or_else(|| format!("{field}: 주소/길이 형식이 아님"))?;
    let prefix: u8 = prefix
        .parse()
        .ok()
        .filter(|length| *length <= 32)
        .ok_or_else(|| format!("{field}: 길이가 0~32가 아님"))?;
    Ok((ipv4(field, address)?, prefix))
}

fn dns_servers(field: &str, servers: &[String]) -> Result<Vec<Ipv4Addr>, String> {
    if servers.is_empty() {
        return Err(format!("{field}: 비어 있음"));
    }
    servers.iter().map(|server| ipv4(field, server)).collect()
}

fn parse_exit(name: &str, raw: RawExit) -> Result<Exit, String> {
    let field = |key: &str| format!("exits.{name}.{key}");
    let (tunnel_address, tunnel_prefix) =
        tunnel_address(&field("tunnel_address"), &raw.tunnel_address)?;
    Ok(Exit {
        endpoint: ipv4_socket(&field("endpoint"), &raw.endpoint)?,
        public_key: decode_key(&raw.public_key)
            .map_err(|error| format!("{}: {error}", field("public_key")))?,
        tunnel_address,
        tunnel_prefix,
        tunnel_check_ip: ipv4(&field("tunnel_check_ip"), &raw.tunnel_check_ip)?,
        dns: dns_servers(&field("dns"), &raw.dns)?,
        egress_check: ipv4_socket(&field("egress_check"), &raw.egress_check)?,
        expected_egress_ip: ipv4(&field("expected_egress_ip"), &raw.expected_egress_ip)?,
        reach_check: raw
            .reach_check
            .map(|text| ipv4_socket(&field("reach_check"), &text))
            .transpose()?,
    })
}

fn parse_home(name: &str, raw: RawHome) -> Result<Home, String> {
    let field = |key: &str| format!("homes.{name}.{key}");
    let (tunnel_address, tunnel_prefix) =
        tunnel_address(&field("tunnel_address"), &raw.tunnel_address)?;
    // 제어 서버 경로(/peers/<이름>)에 들어가므로 서버가 받는 글자만 허용한다.
    let peer_name_ok = !raw.peer.is_empty()
        && raw.peer.len() <= 64
        && raw
            .peer
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    if !peer_name_ok {
        return Err(format!("{}: 영문, 숫자, _.- 1~64자", field("peer")));
    }
    Ok(Home {
        peer: raw.peer,
        public_key: decode_key(&raw.public_key)
            .map_err(|error| format!("{}: {error}", field("public_key")))?,
        tunnel_address,
        tunnel_prefix,
        tunnel_check_ip: ipv4(&field("tunnel_check_ip"), &raw.tunnel_check_ip)?,
        diagnostic_port: raw.diagnostic_port,
        dns: dns_servers(&field("dns"), &raw.dns)?,
        reach_check: ipv4_socket(&field("reach_check"), &raw.reach_check)?,
        control_server: ipv4_socket(&field("control_server"), &raw.control_server)?,
        control_certificate: raw.control_certificate,
        control_key: raw.control_key,
        control_ca: raw.control_ca,
        stun_server: ipv4_socket(&field("stun_server"), &raw.stun_server)?,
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
    let mut homes = BTreeMap::new();
    for (name, raw_home) in raw.homes {
        if exits.contains_key(&name) {
            return Err(format!("출구 이름 {name}이 exits와 homes에 모두 있음"));
        }
        let home = parse_home(&name, raw_home)?;
        homes.insert(name, home);
    }
    if exits.is_empty() && homes.is_empty() {
        return Err("exits와 homes가 모두 비어 있음".into());
    }
    Ok(Config {
        private_key_file: raw.private_key_file,
        state_dir: raw.state_dir,
        connect_timeout_seconds: raw.connect_timeout_seconds,
        exits,
        homes,
    })
}

#[cfg(test)]
pub mod tests {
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
    fn empty_exit_name_is_an_error() {
        // 해석은 되어야 옛 설정으로도 disconnect를 할 수 있다.
        let config = parse(&sample("").replace("\"seoul\"", "\"\"")).unwrap();
        assert!(config.check_names().unwrap_err().contains("출구 이름"));
        assert!(parse(&sample("")).unwrap().check_names().is_ok());
    }

    #[test]
    fn parses_exit_by_configured_name() {
        let config = parse(&sample("")).unwrap();
        let exit = &config.exits["seoul"];
        assert_eq!(exit.endpoint, "203.0.113.10:51820".parse().unwrap());
        assert_eq!(exit.public_key[31], 31);
        assert_eq!(exit.tunnel_prefix, 32);
        assert_eq!(exit.dns, vec![Ipv4Addr::new(10, 66, 0, 1)]);
        let error = exit.required_reach_check("seoul").unwrap_err();
        assert!(error.contains("exits.seoul.reach_check"));
        assert!(config.homes.is_empty());
        let with_reach = parse(&sample(r#", "reach_check": "192.0.2.20:443""#)).unwrap();
        assert_eq!(
            with_reach.exits["seoul"].required_reach_check("seoul"),
            Ok("192.0.2.20:443".parse().unwrap())
        );
        assert!(parse(&sample(r#", "reach_check": "example.com:443""#)).is_err());
        // 송신 IP 확인 서비스가 바깥에 있으면 같은 서버를 써도 된다.
        let mut shared = parse(&sample(r#", "reach_check": "192.0.2.10:80""#)).unwrap();
        let exit = shared.exits.get_mut("seoul").unwrap();
        exit.egress_check = "192.0.2.10:8080".parse().unwrap();
        assert!(exit.required_reach_check("seoul").is_ok());
        for own in [
            "203.0.113.10:22",
            "10.66.0.1:8080",
            "10.66.0.2:80",
            "127.0.0.1:80",
        ] {
            let config = parse(&sample(&format!(r#", "reach_check": "{own}""#))).unwrap();
            let error = config.exits["seoul"].required_reach_check("seoul");
            assert!(error.unwrap_err().contains(own));
        }
    }

    pub fn with_home(home_override: &str) -> String {
        sample("").replacen(
            r#""exits""#,
            &format!(
                r#""homes": {{"home": {{"peer": "home-pc", "public_key": "{KEY}",
                  "tunnel_address": "10.99.0.1/32", "tunnel_check_ip": "10.99.0.2", "diagnostic_port": 8080,
                  "dns": ["1.1.1.1"], "reach_check": "192.0.2.20:443", "control_server": "192.0.2.1:8443",
                  "control_certificate": "/etc/homevpn/device.pem", "control_key": "/etc/homevpn/device.key",
                  "control_ca": "/etc/homevpn/ca.pem", "stun_server": "192.0.2.1:3478" {home_override}}}}},
                "exits""#
            ),
            1,
        )
    }

    #[test]
    fn parses_home() {
        let config = parse(&with_home("")).unwrap();
        let home = &config.homes["home"];
        assert_eq!(home.peer, "home-pc");
        assert_eq!(home.tunnel_check_ip, Ipv4Addr::new(10, 99, 0, 2));
        assert_eq!(home.reach_check, "192.0.2.20:443".parse().unwrap());
        assert!(parse(&with_home(r#", "typo": 1"#)).is_err());
        assert!(parse(&with_home("").replace("home-pc", "../admin")).is_err());
        assert!(parse(&with_home("").replace(r#""reach_check": "192.0.2.20:443", "#, "")).is_err());
        assert!(
            parse(&with_home("").replace(r#""homes": {"home""#, r#""homes": {"seoul""#)).is_err()
        );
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
