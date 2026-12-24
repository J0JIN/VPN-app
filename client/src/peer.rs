//! 실험용 피어(`homevpn peer`): lab/peer.py와 같은 절차를 Rust 어댑터로 한다. 실험망 네임스페이스에서만 쓴다.
//! 후보 교환은 제어 서버(TLS 기기 인증)로만 한다. 상태 파일의 키는 lab/judge.py와 lab/measure.py가 읽는 것과 같다.
//!
//!   homevpn peer --name N --peer P --server IP --key F --pubkey K --peer-pubkey K --wg-addr A/len --peer-ip IP
//!                --status F --control-cert F --control-key F --control-ca F [--control-port 8443] [--timeout 15] [--controlling]
//!                [--fresh-session] [--full-tunnel]

use crate::config::decode_key;
use crate::control::ControlClient;
use crate::ice::{Ended, IceLink};
use crate::net;
use crate::signals::{self, STATS_REQUESTED, STOP};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wireguard_uapi::set::{AllowedIp, Device, Peer};
use wireguard_uapi::{DeviceInterface, WgSocket};

const INTERFACE: &str = "wg0";
const WIREGUARD_PORT: u16 = 51820;
const STUN_PORT: u16 = 3478;

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// 값을 받는 인자. `pubkey`는 lab.sh가 Python 피어와 같은 인자를 넘겨서 받기만 한다(Rust 피어는 쓰지 않는다).
const VALUE_ARGUMENTS: [&str; 14] = [
    "name",
    "peer",
    "server",
    "key",
    "pubkey",
    "peer-pubkey",
    "wg-addr",
    "peer-ip",
    "status",
    "timeout",
    "control-port",
    "control-cert",
    "control-key",
    "control-ca",
];

/// 값 없는 인자. fresh-session과 full-tunnel은 Home Agent 실험(lab/agent.sh)의 클라이언트 쪽이 쓴다.
const FLAG_ARGUMENTS: [&str; 3] = ["controlling", "fresh-session", "full-tunnel"];

/// `--이름 값` 쌍과 값 없는 인자(FLAG_ARGUMENTS)를 읽는다.
fn parse_arguments(
    arguments: &[&str],
) -> Result<(HashMap<String, String>, HashSet<String>), String> {
    let mut values = HashMap::new();
    let mut flags = HashSet::new();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let name = argument
            .strip_prefix("--")
            .ok_or_else(|| format!("알 수 없는 인자: {argument}"))?;
        if FLAG_ARGUMENTS.contains(&name) {
            flags.insert(name.to_string());
            continue;
        }
        if !VALUE_ARGUMENTS.contains(&name) {
            return Err(format!("알 수 없는 인자: {argument}"));
        }
        let value = rest.next().ok_or_else(|| format!("--{name}의 값이 없음"))?;
        values.insert(name.to_string(), value.to_string());
    }
    Ok((values, flags))
}

struct Status {
    path: String,
    value: Value,
    started: f64,
}

impl Status {
    fn write(&mut self) {
        self.value["updated"] = json!(unix_now());
        let temporary = format!("{}.tmp", self.path);
        // lab.sh가 `"state": "CONNECTED"` 형태로 찾으므로 Python json.dump와 같은 구분자로 쓴다.
        let text = serde_json::to_string_pretty(&self.value).expect("상태는 항상 JSON으로 바뀜");
        if fs::write(&temporary, text)
            .and_then(|()| fs::rename(&temporary, &self.path))
            .is_err()
        {
            eprintln!("homevpn peer: 상태 파일 쓰기 실패");
        }
    }

    fn set(&mut self, key: &str, value: Value) {
        self.value[key] = value;
    }

    fn step(&mut self, name: &str) {
        self.set("step", json!(name));
        self.write();
    }

    fn to(&mut self, state: &str, reason: Option<&str>) {
        self.set("state", json!(state));
        self.set("reason", json!(reason));
        if let Some(history) = self.value["history"].as_array_mut() {
            history.push(json!(state));
        }
        self.write();
    }

    fn elapsed(&self) -> f64 {
        round3(unix_now() - self.started)
    }
}

fn wireguard_info() -> Value {
    let device = WgSocket::connect()
        .map_err(|error| error.to_string())
        .and_then(|mut socket| {
            socket
                .get_device(DeviceInterface::from_name(INTERFACE))
                .map_err(|error| error.to_string())
        });
    match device {
        Ok(device) => match device.peers.first() {
            Some(peer) => json!({
                "last_handshake": peer.last_handshake_time.as_secs(),
                "rx_bytes": peer.rx_bytes,
                "tx_bytes": peer.tx_bytes,
            }),
            None => json!({}),
        },
        Err(error) => json!({ "error": error }),
    }
}

fn tunnel_interface_up() -> Value {
    match std::process::Command::new("ip")
        .args(["-o", "link", "show", INTERFACE])
        .output()
    {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            let flags = text
                .split('<')
                .nth(1)
                .and_then(|rest| rest.split('>').next());
            json!(flags.is_some_and(|flags| flags.split(',').any(|flag| flag == "UP")))
        }
        _ => Value::Null,
    }
}

fn bring_tunnel_down() {
    let _ = std::process::Command::new("ip")
        .args(["link", "set", INTERFACE, "down"])
        .status();
}

fn configure_wireguard(
    private_key: &[u8; 32],
    peer_public_key: &[u8; 32],
    adapter: SocketAddr,
    allowed: (Ipv4Addr, u8),
    tunnel_address: &str,
) -> Result<(), String> {
    let peer_address = IpAddr::V4(allowed.0);
    let device = Device::from_ifname(INTERFACE)
        .private_key(private_key)
        .listen_port(WIREGUARD_PORT)
        .peers(vec![Peer::from_public_key(peer_public_key)
            .endpoint(&adapter)
            .allowed_ips(vec![AllowedIp {
                ipaddr: &peer_address,
                cidr_mask: Some(allowed.1),
            }])]);
    WgSocket::connect()
        .map_err(|error| format!("WireGuard netlink 연결 실패: {error}"))?
        .set_device(device)
        .map_err(|error| format!("WireGuard 설정 실패: {error}"))?;
    for arguments in [
        vec!["addr", "add", tunnel_address, "dev", INTERFACE],
        vec!["link", "set", INTERFACE, "up"],
    ] {
        let status = std::process::Command::new("ip")
            .args(&arguments)
            .status()
            .map_err(|error| format!("ip 실행 실패: {error}"))?;
        if !status.success() {
            return Err(format!("ip {} 실패", arguments.join(" ")));
        }
    }
    Ok(())
}

fn handshake_done() -> bool {
    wireguard_info()["last_handshake"]
        .as_u64()
        .is_some_and(|seconds| seconds > 0)
}

/// 후보 수집부터 ICE 연결까지. 실패하면 이유를 돌려준다.
fn establish(
    arguments: &HashMap<String, String>,
    flags: &HashSet<String>,
    status: &mut Status,
    deadline: Instant,
) -> Result<IceLink, String> {
    let get = |key: &str| {
        arguments
            .get(key)
            .map(String::as_str)
            .ok_or_else(|| format!("--{key}가 필요함"))
    };
    let server: Ipv4Addr = get("server")?
        .parse()
        .map_err(|_| "--server는 IPv4 주소".to_string())?;
    let control_port: u16 = arguments
        .get("control-port")
        .map_or(Ok(8443), |port| port.parse())
        .map_err(|_| "--control-port가 포트 번호가 아님".to_string())?;
    let control = ControlClient::new(
        SocketAddrV4::new(server, control_port),
        get("control-cert")?.as_ref(),
        get("control-key")?.as_ref(),
        get("control-ca")?.as_ref(),
    )?;
    let controlling = flags.contains("controlling");
    status.step("후보 수집");
    let mut link = IceLink::gather(
        SocketAddrV4::new(server, STUN_PORT),
        &[INTERFACE],
        controlling,
        false,
        crate::plan::PathMode::Direct,
        &|| false,
    )?;
    status.step("후보 교환");
    let session = control
        .open_session(get("peer")?, flags.contains("fresh-session"))
        .map_err(|error| error.to_string())?;
    // 신뢰할 공개키는 미리 등록한 값(--peer-pubkey)이다. 서버가 다른 값을 주면 연결하지 않는다.
    if session.peer_wg_pubkey != get("peer-pubkey")? {
        return Err("제어 서버가 준 상대 공개키가 등록값과 다름".into());
    }
    status.set(
        "control_session",
        json!(session.session.chars().take(8).collect::<String>()),
    );
    control
        .put_offer(&session.session, &link.local_offer())
        .map_err(|error| error.to_string())?;
    let offer = loop {
        match control.get_offer(&session.session) {
            Ok(Some(offer)) => break offer,
            Ok(None) => {}
            Err(error) => return Err(error.to_string()),
        }
        if Instant::now() >= deadline || STOP.load(Ordering::Relaxed) {
            return Err("timeout".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    status.step("ICE 연결성 검사");
    link.start(&offer, controlling, &|_| true)?;
    link.connect(deadline, &|| STOP.load(Ordering::Relaxed))
        .map_err(|error| {
            if Instant::now() >= deadline {
                "timeout".into()
            } else {
                error
            }
        })?;
    let pair = link.pair().expect("연결되면 선택된 쌍이 있음");
    let describe = |(kind, address): &(String, SocketAddr)| {
        json!([kind, address.ip().to_string(), address.port()])
    };
    status.set("ice", json!(true));
    status.set("ice_seconds", json!(status.elapsed()));
    status.set(
        "pair",
        json!({ "local": describe(&pair[0]), "remote": describe(&pair[1]) }),
    );
    status.write();
    Ok(link)
}

pub fn run(arguments: &[&str]) -> Result<std::process::ExitCode, String> {
    let (arguments, flags) = parse_arguments(arguments)?;
    let controlling = flags.contains("controlling");
    let get = |key: &str| {
        arguments
            .get(key)
            .cloned()
            .ok_or_else(|| format!("--{key}가 필요함"))
    };
    let timeout = arguments
        .get("timeout")
        .map_or(Ok(15.0), |text| text.parse::<f64>())
        .ok()
        .filter(|seconds| *seconds > 0.0)
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .ok_or("--timeout은 양의 초 단위 숫자")?;
    let private_key = decode_key(
        &fs::read_to_string(get("key")?).map_err(|error| format!("키 파일 읽기 실패: {error}"))?,
    )?;
    let peer_public_key = decode_key(&get("peer-pubkey")?)?;
    let peer_ip: Ipv4Addr = get("peer-ip")?
        .parse()
        .map_err(|_| "--peer-ip는 IPv4 주소".to_string())?;
    let tunnel_address = get("wg-addr")?;
    signals::install();

    let started = unix_now();
    let mut status = Status {
        path: get("status")?,
        value: json!({
            "name": get("name")?, "ice": false, "tunnel": false, "pair": null, "started": started,
            "state": "DISCONNECTED", "reason": null, "history": ["DISCONNECTED"],
        }),
        started,
    };
    status.to("CONNECTING", None);
    let deadline = Instant::now() + timeout;

    let mut result = establish(&arguments, &flags, &mut status, deadline);
    // 어댑터 소켓을 WireGuard 설정보다 먼저 연다. 커널이 고른 포트라 다른 프로세스가 미리 잡을 수 없다.
    let loopback = result.as_ref().ok().map(|_| UdpSocket::bind("127.0.0.1:0"));
    let adapter = match loopback {
        Some(Ok(socket)) => match socket.local_addr() {
            Ok(address) => Some((socket, address)),
            Err(error) => {
                result = Err(format!("어댑터 주소 확인 실패: {error}"));
                None
            }
        },
        Some(Err(error)) => {
            result = Err(format!("어댑터 바인드 실패: {error}"));
            None
        }
        None => None,
    };
    if let (Ok(_), Some((_, address))) = (&result, &adapter) {
        // 실험망이 어댑터 소켓의 출처 검사를 시험할 수 있게 포트를 남긴다.
        status.set("adapter_port", json!(address.port()));
        status.step("WireGuard 설정");
        if let Err(error) = configure_wireguard(
            &private_key,
            &peer_public_key,
            *address,
            // full-tunnel이면 상대(Home Agent)를 거쳐 인터넷으로 나갈 수 있게 모든 주소를 허용한다. 경로는 실험이 정한다.
            if flags.contains("full-tunnel") {
                (Ipv4Addr::UNSPECIFIED, 0)
            } else {
                (peer_ip, 32)
            },
            &tunnel_address,
        ) {
            result = Err(error);
        }
    }
    let wireguard = SocketAddr::from((Ipv4Addr::LOCALHOST, WIREGUARD_PORT));

    let mut ended = None;
    match (result, adapter) {
        (Ok(mut link), Some((loopback, _))) => {
            status.step("터널 응답 확인");
            // 어댑터가 도는 동안 다른 스레드에서 터널을 확인한다. 확인은 어댑터를 거쳐야 하므로 같은 스레드에서 할 수 없다.
            // 핸드셰이크는 controlling 쪽만 시작한다. 양쪽이 동시에 시작하면 5초 늦어진다(M0에서 관측).
            let verified = Arc::new(AtomicBool::new(false));
            let verifier = {
                let verified = verified.clone();
                std::thread::spawn(move || {
                    while Instant::now() < deadline && !STOP.load(Ordering::Relaxed) {
                        if (controlling || handshake_done()) && net::ping(peer_ip) {
                            verified.store(true, Ordering::Relaxed);
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                })
            };
            let stop_attempt = AtomicBool::new(false);
            let mut connected = false;
            let mut tick = |link: &IceLink| {
                if !connected && verified.load(Ordering::Relaxed) {
                    connected = true;
                    status.set("tunnel", json!(true));
                    status.set("connect_seconds", json!(status.elapsed()));
                    status.to("CONNECTED", None);
                }
                if !connected && Instant::now() >= deadline {
                    stop_attempt.store(true, Ordering::Relaxed);
                }
                if STOP.load(Ordering::Relaxed) {
                    stop_attempt.store(true, Ordering::Relaxed);
                }
                if STATS_REQUESTED.swap(false, Ordering::Relaxed) {
                    status.set("adapter", json!(link.stats));
                    status.write();
                }
            };
            let outcome = link.forward(&loopback, wireguard, &stop_attempt, &mut tick);
            let _ = verifier.join();
            let connected = status.value["state"] == "CONNECTED";
            match outcome {
                Ok(Ended::Stopped) if connected => {}
                Ok(Ended::Stopped) => {
                    status.set("connect_seconds", json!(status.elapsed()));
                    status.to(
                        "BLOCKED",
                        Some(if STOP.load(Ordering::Relaxed) {
                            "중단됨"
                        } else {
                            "timeout"
                        }),
                    );
                    bring_tunnel_down();
                }
                Ok(Ended::PathFailed) => {
                    if !connected {
                        status.set("connect_seconds", json!(status.elapsed()));
                    }
                    status.to("BLOCKED", Some("경로 단절"));
                    bring_tunnel_down();
                }
                Err(error) => {
                    status.to("BLOCKED", Some(&error));
                    bring_tunnel_down();
                }
            }
            ended = Some(link.stats.clone());
        }
        (result, _) => {
            status.set("connect_seconds", json!(status.elapsed()));
            let reason = result.err().unwrap_or_else(|| "어댑터 없음".into());
            status.to("BLOCKED", Some(&reason));
            bring_tunnel_down();
        }
    }
    // 판정은 종료 신호를 받은 뒤의 상태로 한다(lab.sh가 터널 시험을 마치고 SIGTERM을 보낸다).
    while !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let reached = status.value["state"].clone();
    let reached_reason = status.value["reason"].clone();
    status.set("reached", reached);
    status.set("reached_reason", reached_reason);
    status.set("wg", wireguard_info());
    status.set("adapter", json!(ended.unwrap_or_default()));
    status.set("tunnel_interface_up", tunnel_interface_up());
    status.to("DISCONNECTED", None);
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flag_and_value_arguments() {
        let (values, flags) =
            parse_arguments(&["--name", "cli", "--controlling", "--timeout", "15"]).unwrap();
        assert!(flags.contains("controlling") && !flags.contains("full-tunnel"));
        assert_eq!(values["name"], "cli");
        assert_eq!(values["timeout"], "15");
        assert!(parse_arguments(&["--name"]).is_err());
        assert!(parse_arguments(&["name"]).is_err());
        assert!(parse_arguments(&["--timout", "15"]).is_err());
    }
}
