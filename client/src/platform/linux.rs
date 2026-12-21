//! Linux에서 시스템에 실제로 적용하는 부분: nft, ip, WireGuard netlink, resolv.conf, 상태 파일 권한, 터널 검증.

use crate::config::Exit;
use crate::plan::{
    self, FWMARK, INTERFACE, NFT_TABLE, RULE_PRIORITY_GATEWAY, RULE_PRIORITY_SUPPRESS,
    RULE_PRIORITY_TUNNEL,
};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use wireguard_uapi::set::{AllowedIp, Device, Peer, WgDeviceF};
use wireguard_uapi::{DeviceInterface, WgSocket};

pub const RESOLV_CONF: &str = "/etc/resolv.conf";

/// 이 플랫폼에서 명령을 쓸 수 없을 때의 이유. Linux는 모두 지원한다.
pub const UNSUPPORTED: Option<&str> = None;

/// 임시 파일에 쓰고 디스크에 내린 뒤 이름을 바꾼다. 도중에 죽거나 전원이 나가도 이전 내용이나 새 내용 중 하나가 남는다.
/// 디렉터리는 0700, 파일은 0600으로 만든다.
pub fn write_private_durable(directory: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    fs::File::open(directory)?.sync_all()
}

fn run(program: &str, arguments: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program} 실행 실패: {error}"))?;
    if let Some(text) = input {
        child
            .stdin
            .take()
            .expect("stdin을 piped로 열었음")
            .write_all(text.as_bytes())
            .map_err(|error| format!("{program} 입력 실패: {error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("{program} 대기 실패: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{program} {} 실패: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub fn apply_killswitch(exit: &Exit) -> Result<(), String> {
    apply_killswitch_rules(&plan::killswitch_ruleset(exit))
}

pub fn apply_killswitch_rules(ruleset: &str) -> Result<(), String> {
    run("nft", &["-f", "-"], Some(ruleset)).map(drop)
}

/// 재부팅이나 외부의 `nft flush ruleset`으로 표가 사라졌을 수 있어 보고 전에 실제로 확인한다.
pub fn killswitch_present() -> bool {
    run("nft", &["list", "table", "inet", NFT_TABLE], None).is_ok()
}

/// 표가 없어도 성공한다. 앱이 만든 표 하나만 지운다.
pub fn remove_killswitch() -> Result<(), String> {
    let text = format!("add table inet {NFT_TABLE}\ndelete table inet {NFT_TABLE}\n");
    run("nft", &["-f", "-"], Some(&text)).map(drop)
}

/// 인터페이스가 없으면 None, 있으면 WireGuard인지.
fn is_wireguard() -> Option<bool> {
    let text = run("ip", &["-d", "-o", "link", "show", "dev", INTERFACE], None).ok()?;
    Some(text.contains(" wireguard "))
}

pub fn setup_tunnel(exit: &Exit, private_key: &[u8; 32]) -> Result<(), String> {
    match is_wireguard() {
        None => run("ip", &["link", "add", INTERFACE, "type", "wireguard"], None).map(drop)?,
        Some(true) => {}
        Some(false) => {
            return Err(format!(
                "{INTERFACE}가 WireGuard가 아닌 인터페이스로 이미 있음"
            ))
        }
    }
    let endpoint = (*exit.endpoint.ip(), exit.endpoint.port()).into();
    let everything = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    let device = Device::from_ifname(INTERFACE)
        .flags(vec![WgDeviceF::ReplacePeers])
        .private_key(private_key)
        .fwmark(FWMARK)
        .peers(vec![Peer::from_public_key(&exit.public_key)
            .endpoint(&endpoint)
            .persistent_keepalive_interval(25)
            .allowed_ips(vec![AllowedIp {
                ipaddr: &everything,
                cidr_mask: Some(0),
            }])]);
    WgSocket::connect()
        .map_err(|error| format!("WireGuard netlink 연결 실패: {error}"))?
        .set_device(device)
        .map_err(|error| format!("WireGuard 설정 실패: {error}"))?;
    let address = format!("{}/{}", exit.tunnel_address, exit.tunnel_prefix);
    run("ip", &["-4", "addr", "flush", "dev", INTERFACE], None)?;
    run(
        "ip",
        &["-4", "addr", "add", &address, "dev", INTERFACE],
        None,
    )?;
    run("ip", &["link", "set", INTERFACE, "up"], None).map(drop)
}

/// 같은 이름이라도 WireGuard가 아닌 인터페이스는 지우지 않는다. 인터페이스를 지우면 터널 경로표의 경로도 사라진다.
pub fn remove_tunnel() -> Result<(), String> {
    if is_wireguard() == Some(true) {
        run("ip", &["link", "del", INTERFACE], None)?;
    }
    Ok(())
}

fn tunnel_rules(gateway: Option<Ipv4Addr>) -> Vec<String> {
    let mut rules = Vec::new();
    // 게이트웨이에서 오는 WireGuard UDP의 역경로 검사(rp_filter)가 터널 경로표로 계산돼 버려지지 않게
    // 게이트웨이 주소는 main을 본다. 이 주소로 가는 WireGuard 외 평문은 차단표가 막는다.
    if let Some(gateway) = gateway {
        rules.push(format!(
            "pref {RULE_PRIORITY_GATEWAY} to {gateway} table main"
        ));
    }
    // 터널 경로표의 기본 경로보다 main의 구체적인 경로(연결된 대역 등)를 먼저 본다.
    // 그 경로로 나가는 평문은 차단표가 막는다.
    rules.push(format!(
        "pref {RULE_PRIORITY_SUPPRESS} table main suppress_prefixlength 0"
    ));
    // WireGuard 소켓(표시 있음)은 main을 따라 바깥으로, 나머지는 터널 경로표로 간다.
    rules.push(format!(
        "pref {RULE_PRIORITY_TUNNEL} not fwmark {FWMARK} table {FWMARK}"
    ));
    rules
}

fn ip_rule(action: &str, rule: &str) -> Result<String, String> {
    let mut arguments = vec!["-4", "rule", action];
    arguments.extend(rule.split_whitespace());
    run("ip", &arguments, None)
}

/// 규칙은 같은 내용으로 여러 번 추가될 수 있어 남은 것이 없을 때까지 지운다.
/// 우선순위만이 아니라 내용 전체로 지정하므로 다른 프로그램의 규칙은 지우지 않는다.
/// 게이트웨이 주소를 모르면(상태 파일 없음) 그 규칙은 건너뛴다.
pub fn remove_routing(gateway: Option<Ipv4Addr>) {
    for rule in tunnel_rules(gateway) {
        while ip_rule("del", &rule).is_ok() {}
    }
}

pub fn setup_routing(gateway: Ipv4Addr) -> Result<(), String> {
    remove_routing(Some(gateway));
    let table = FWMARK.to_string();
    run(
        "ip",
        &[
            "-4", "route", "replace", "default", "dev", INTERFACE, "table", &table,
        ],
        None,
    )?;
    for rule in tunnel_rules(Some(gateway)) {
        ip_rule("add", &rule)?;
    }
    Ok(())
}

pub fn read_resolv_conf() -> Result<String, String> {
    // 심볼릭 링크면 systemd-resolved 같은 관리자가 있다는 뜻이다. 그 연동은 아직 없으므로 건드리지 않는다.
    let metadata = fs::symlink_metadata(RESOLV_CONF)
        .map_err(|error| format!("{RESOLV_CONF} 확인 실패: {error}"))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "{RESOLV_CONF}가 심볼릭 링크라 DNS를 바꾸지 않음(DNS 관리자 연동 미구현)"
        ));
    }
    fs::read_to_string(RESOLV_CONF).map_err(|error| format!("{RESOLV_CONF} 읽기 실패: {error}"))
}

/// 제자리에 덮어쓴다. 이름 바꾸기로 교체하면 바인드 마운트된 파일(실험망)에서 실패하기 때문이다.
pub fn write_resolv_conf(text: &str) -> Result<(), String> {
    fs::write(RESOLV_CONF, text).map_err(|error| format!("{RESOLV_CONF} 쓰기 실패: {error}"))
}

pub fn handshake_done(exit: &Exit) -> Result<bool, String> {
    let device = WgSocket::connect()
        .map_err(|error| format!("WireGuard netlink 연결 실패: {error}"))?
        .get_device(DeviceInterface::from_name(INTERFACE))
        .map_err(|error| format!("WireGuard 상태 조회 실패: {error}"))?;
    Ok(device
        .peers
        .iter()
        .any(|peer| peer.public_key == exit.public_key && !peer.last_handshake_time.is_zero()))
}

/// ICE host 후보를 고를 때 쓰는 IPv4 주소 목록(`ip -o -4 addr show up`).
pub fn ip_addresses() -> Result<String, String> {
    run("ip", &["-o", "-4", "addr", "show", "up"], None)
}

pub fn ping(address: Ipv4Addr) -> bool {
    run(
        "ping",
        &["-n", "-q", "-c", "1", "-W", "1", &address.to_string()],
        None,
    )
    .is_ok()
}

/// 확인 서버가 본문으로 돌려주는 출발지 IP. 터널이 기본 경로이므로 터널 안으로 나간다.
/// 연결과 읽기에 각각 timeout까지 쓴다. 응답이 조금씩 오면 읽기 호출마다 다시 기다리므로 합계가 조금 넘을 수 있다.
pub fn egress_ip(exit: &Exit, timeout: Duration) -> Result<Ipv4Addr, String> {
    egress_ip_at(exit.egress_check, timeout)
}

/// 확인 서버(check)가 본 이 기기의 출발지 IP. 경로는 라우팅이 정한다.
pub fn egress_ip_at(check: SocketAddrV4, timeout: Duration) -> Result<Ipv4Addr, String> {
    let mut stream = TcpStream::connect_timeout(&check.into(), timeout)
        .map_err(|error| format!("확인 서버 연결 실패: {error}"))?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|error| format!("확인 서버 시간 제한 설정 실패: {error}"))?;
    let request = format!("GET / HTTP/1.0\r\nHost: {}\r\n\r\n", check.ip());
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("확인 서버 요청 실패: {error}"))?;
    let mut response = Vec::new();
    stream
        .take(4096)
        .read_to_end(&mut response)
        .map_err(|error| format!("확인 서버 응답 읽기 실패: {error}"))?;
    parse_egress_response(&String::from_utf8_lossy(&response))
}

fn parse_egress_response(response: &str) -> Result<Ipv4Addr, String> {
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or("확인 서버 응답 형식이 HTTP가 아님")?;
    if !head.starts_with("HTTP/1.0 200") && !head.starts_with("HTTP/1.1 200") {
        return Err(format!(
            "확인 서버 응답 코드가 200이 아님: {}",
            head.lines().next().unwrap_or("")
        ));
    }
    body.trim()
        .parse()
        .map_err(|_| "확인 서버 본문이 IPv4 주소가 아님".to_string())
}

/// 소켓에 표시(FWMARK)를 단다. 표시된 소켓은 터널 경로표를 거치지 않고 차단표의 허용 목록으로만 나간다.
pub fn set_socket_mark(fd: std::os::fd::RawFd, mark: u32) -> Result<(), String> {
    // SAFETY: fd는 호출자가 가진 열린 소켓이고, 값은 길이를 맞춘 u32다.
    let result = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_MARK,
            (&mark as *const u32).cast(),
            std::mem::size_of::<u32>() as libc::socklen_t,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(format!(
            "소켓 표시 실패: {}",
            std::io::Error::last_os_error()
        ))
    }
}

/// 연결 전에 표시를 단 TCP 연결. std는 연결 전 소켓 옵션을 줄 수 없어 소켓을 직접 만든다.
pub fn tcp_connect_marked(
    address: SocketAddrV4,
    timeout: Duration,
    mark: u32,
) -> std::io::Result<TcpStream> {
    use std::os::fd::FromRawFd;
    // SAFETY: 반환값을 확인하고, 성공하면 바로 TcpStream이 소유해 닫는다.
    let fd = unsafe {
        libc::socket(
            libc::AF_INET,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd는 방금 만든 소켓이고 다른 곳에서 쓰지 않는다.
    let stream = unsafe { TcpStream::from_raw_fd(fd) };
    set_socket_mark(fd, mark).map_err(std::io::Error::other)?;
    let socket_address = libc::sockaddr_in {
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: address.port().to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from(*address.ip()).to_be(),
        },
        sin_zero: [0; 8],
    };
    // SAFETY: socket_address는 크기를 맞춘 sockaddr_in이고 호출 동안 살아 있다.
    let result = unsafe {
        libc::connect(
            fd,
            (&socket_address as *const libc::sockaddr_in).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if result != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(error);
        }
        let mut poll_fd = libc::pollfd {
            fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let milliseconds = left.as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: poll_fd 하나짜리 배열이고 호출 동안 살아 있다.
            match unsafe { libc::poll(&mut poll_fd, 1, milliseconds) } {
                0 => return Err(std::io::ErrorKind::TimedOut.into()),
                count if count > 0 => break,
                // 신호(SIGUSR1 등)에 깨면 남은 시간으로 다시 기다린다.
                _ => {
                    let error = std::io::Error::last_os_error();
                    if error.kind() != std::io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
            }
        }
        if let Some(error) = stream.take_error()? {
            return Err(error);
        }
    }
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// 터널 인터페이스의 WireGuard가 듣는 UDP 포트. 어댑터가 루프백에서 온 데이터그램의 출처를 확인하는 데 쓴다.
pub fn tunnel_listen_port() -> Result<u16, String> {
    WgSocket::connect()
        .map_err(|error| format!("WireGuard netlink 연결 실패: {error}"))?
        .get_device(DeviceInterface::from_name(INTERFACE))
        .map(|device| device.listen_port)
        .map_err(|error| format!("WireGuard 상태 조회 실패: {error}"))
}

// ---- Home Agent(homevpn agent) ----

pub fn nft_apply(ruleset: &str) -> Result<(), String> {
    run("nft", &["-f", "-"], Some(ruleset)).map(drop)
}

/// 표가 없어도 성공한다.
pub fn nft_delete_table(table: &str) -> Result<(), String> {
    let text = format!("add table inet {table}\ndelete table inet {table}\n");
    run("nft", &["-f", "-"], Some(&text)).map(drop)
}

/// 조회가 실패해도 없는 것으로 본다(멈추는 쪽이 안전하다).
pub fn nft_table_exists(table: &str) -> bool {
    run("nft", &["list", "table", "inet", table], None).is_ok()
}

/// 이미 걸린 표의 blocked_destinations 집합(auto-merge)에 넣는다.
pub fn nft_add_blocked(table: &str, addresses: &[Ipv4Addr]) -> Result<(), String> {
    if addresses.is_empty() {
        return Ok(());
    }
    let elements = addresses
        .iter()
        .map(Ipv4Addr::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let text = format!("add element inet {table} blocked_destinations {{ {elements} }}\n");
    run("nft", &["-f", "-"], Some(&text)).map(drop)
}

pub fn interface_exists(interface: &str) -> bool {
    run("ip", &["-o", "link", "show", "dev", interface], None).is_ok()
}

/// 인터페이스가 없으면 None, 있으면 WireGuard인지.
fn interface_is_wireguard(interface: &str) -> Option<bool> {
    let text = run("ip", &["-d", "-o", "link", "show", "dev", interface], None).ok()?;
    Some(text.contains(" wireguard "))
}

fn wireguard_socket() -> Result<WgSocket, String> {
    WgSocket::connect().map_err(|error| format!("WireGuard netlink 연결 실패: {error}"))
}

/// 인터페이스를 만들거나(있으면 다시 쓴다) 키와 포트를 넣고 피어를 비운 채 올린다.
pub fn wireguard_interface_up(
    interface: &str,
    private_key: &[u8; 32],
    listen_port: u16,
    address: &str,
) -> Result<(), String> {
    match interface_is_wireguard(interface) {
        None => run("ip", &["link", "add", interface, "type", "wireguard"], None).map(drop)?,
        Some(true) => {}
        Some(false) => {
            return Err(format!(
                "{interface}가 WireGuard가 아닌 인터페이스로 이미 있음"
            ))
        }
    }
    let device = Device::from_ifname(interface)
        .flags(vec![WgDeviceF::ReplacePeers])
        .private_key(private_key)
        .listen_port(listen_port);
    wireguard_socket()?
        .set_device(device)
        .map_err(|error| format!("WireGuard 설정 실패: {error}"))?;
    run("ip", &["-4", "addr", "flush", "dev", interface], None)?;
    run(
        "ip",
        &["-4", "addr", "add", address, "dev", interface],
        None,
    )?;
    run("ip", &["link", "set", interface, "mtu", "1420", "up"], None).map(drop)
}

/// 피어를 이 하나로 바꾼다. 허용 주소는 상대의 터널 주소 하나다.
pub fn wireguard_set_peer(
    interface: &str,
    public_key: &[u8; 32],
    endpoint: SocketAddr,
    tunnel_address: Ipv4Addr,
) -> Result<(), String> {
    let allowed = IpAddr::V4(tunnel_address);
    let device = Device::from_ifname(interface)
        .flags(vec![WgDeviceF::ReplacePeers])
        .peers(vec![Peer::from_public_key(public_key)
            .endpoint(&endpoint)
            .allowed_ips(vec![AllowedIp {
                ipaddr: &allowed,
                cidr_mask: Some(32),
            }])]);
    wireguard_socket()?
        .set_device(device)
        .map_err(|error| format!("WireGuard 피어 설정 실패: {error}"))
}

/// 피어를 모두 지운다. 터널 키가 사라지므로 그 뒤의 데이터그램은 복호화되지 않는다.
pub fn wireguard_clear_peers(interface: &str) -> Result<(), String> {
    let device = Device::from_ifname(interface).flags(vec![WgDeviceF::ReplacePeers]);
    wireguard_socket()?
        .set_device(device)
        .map_err(|error| format!("WireGuard 피어 삭제 실패: {error}"))
}

pub fn wireguard_handshake_with(interface: &str, public_key: &[u8; 32]) -> bool {
    wireguard_socket()
        .and_then(|mut socket| {
            socket
                .get_device(DeviceInterface::from_name(interface))
                .map_err(|error| error.to_string())
        })
        .is_ok_and(|device| {
            device
                .peers
                .iter()
                .any(|peer| peer.public_key == *public_key && !peer.last_handshake_time.is_zero())
        })
}

/// 같은 이름이라도 WireGuard가 아닌 인터페이스는 지우지 않는다.
pub fn wireguard_delete(interface: &str) -> Result<(), String> {
    if interface_is_wireguard(interface) == Some(true) {
        run("ip", &["link", "del", interface], None)?;
    }
    Ok(())
}

const IP_FORWARD: &str = "/proc/sys/net/ipv4/ip_forward";

pub fn ip_forward() -> Result<String, String> {
    fs::read_to_string(IP_FORWARD)
        .map(|text| text.trim().to_string())
        .map_err(|error| format!("{IP_FORWARD} 읽기 실패: {error}"))
}

pub fn set_ip_forward(value: &str) -> Result<(), String> {
    fs::write(IP_FORWARD, value).map_err(|error| format!("{IP_FORWARD} 쓰기 실패: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_egress_response() {
        let ok = "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\n203.0.113.10\n";
        assert_eq!(
            parse_egress_response(ok),
            Ok("203.0.113.10".parse().unwrap())
        );
        assert!(parse_egress_response("HTTP/1.0 404 Not Found\r\n\r\n203.0.113.10").is_err());
        assert!(parse_egress_response("HTTP/1.0 200 OK\r\n\r\n<html>").is_err());
        assert!(parse_egress_response("garbage").is_err());
    }

    #[test]
    fn rules_are_fully_specified_for_deletion() {
        let rules = tunnel_rules(Some("203.0.113.10".parse().unwrap()));
        assert_eq!(
            rules,
            [
                "pref 31999 to 203.0.113.10 table main".to_string(),
                "pref 32000 table main suppress_prefixlength 0".into(),
                format!("pref 32001 not fwmark {FWMARK} table {FWMARK}"),
            ]
        );
        assert_eq!(tunnel_rules(None), rules[1..]);
    }
}
