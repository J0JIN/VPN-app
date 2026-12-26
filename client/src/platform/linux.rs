//! Linux에서 시스템에 실제로 적용하는 부분: nft, ip, WireGuard netlink, resolv.conf, 상태 파일 권한, 터널 검증.

use crate::config::Exit;
use crate::plan::{
    self, Destination, FWMARK, INTERFACE, NFT_TABLE, RULE_PRIORITY_GATEWAY, RULE_PRIORITY_SUPPRESS,
    RULE_PRIORITY_TUNNEL, RULE_PROTOCOL,
};
use std::fs;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use wireguard_uapi::set::{AllowedIp, Device, Peer, WgDeviceF};
use wireguard_uapi::{DeviceInterface, WgSocket};

pub const RESOLV_CONF: &str = "/etc/resolv.conf";

/// 임시 파일에 쓰고 디스크에 내린 뒤 이름을 바꾼다. 도중에 죽거나 전원이 나가도 이전 내용이나 새 내용 중 하나가 남는다.
/// 디렉터리는 0700, 파일은 0600으로 만든다.
pub fn write_private_durable(directory: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    write_durable(directory, path, text, 0o600)
}

pub fn write_durable(directory: &Path, path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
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

fn apply_killswitch_rules(ruleset: &str) -> Result<(), String> {
    run("nft", &["-f", "-"], Some(ruleset)).map(drop)
}

/// 표시를 단 소켓이 destinations로만 나가는 차단표로 바꾼다.
pub fn apply_home_killswitch(destinations: &[Destination]) -> Result<(), String> {
    let conditions: Vec<String> = destinations.iter().flat_map(nft_conditions).collect();
    apply_killswitch_rules(&plan::killswitch_ruleset_marked(&conditions))
}

fn nft_conditions(destination: &Destination) -> Vec<String> {
    match destination {
        Destination::Tcp(address) => vec![format!(
            "ip daddr {} tcp dport {}",
            address.ip(),
            address.port()
        )],
        Destination::Udp(address) => vec![format!(
            "ip daddr {} udp dport {}",
            address.ip(),
            address.port()
        )],
        Destination::UdpHosts(addresses) => addresses
            .iter()
            .map(|address| format!("ip daddr {address} meta l4proto udp"))
            .collect(),
    }
}

/// 재부팅이나 외부의 `nft flush ruleset`으로 표가 사라졌을 수 있어 보고 전에 실제로 확인한다.
pub fn killswitch_present() -> bool {
    run("nft", &["list", "table", "inet", NFT_TABLE], None).is_ok()
}

/// nft의 실패로는 없는 것과 확인하지 못한 것을 가르지 못한다. 확인하지 못해도 없는 것으로 본다.
pub fn killswitch_state() -> Result<bool, String> {
    Ok(killswitch_present())
}

/// 차단표는 테이블 하나라 일부만 남지 않는다.
pub fn killswitch_leftover() -> Result<bool, String> {
    killswitch_state()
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
    set_peer(exit, private_key)?;
    let address = format!("{}/{}", exit.tunnel_address, exit.tunnel_prefix);
    run("ip", &["-4", "addr", "flush", "dev", INTERFACE], None)?;
    run(
        "ip",
        &["-4", "addr", "add", &address, "dev", INTERFACE],
        None,
    )?;
    run("ip", &["link", "set", INTERFACE, "up"], None).map(drop)
}

/// 피어를 지우고 다시 넣는다. 같은 피어라도 이전 핸드셰이크와 키가 사라져 새 핸드셰이크를 하게 된다.
/// 인터페이스 주소와 경로는 건드리지 않는다(주소를 지우면 커널이 터널 경로표의 기본 경로도 지운다).
pub fn set_peer(exit: &Exit, private_key: &[u8; 32]) -> Result<(), String> {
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
        .map_err(|error| format!("WireGuard 설정 실패: {error}"))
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
    // 게이트웨이 주소로 가는 UDP는 main을 본다. 표시 없는 UDP 평문은 차단표가 막는다.
    // TCP까지 넣으면 중계 서버와 같은 주소로 하는 전달 확인이 터널 밖으로 나가 막힌다.
    // 포트로 더 좁히지 않는다: 나뉜 IP 조각에는 포트가 없어 역경로 검사에서 버려진다.
    if let Some(gateway) = gateway {
        rules.push(format!(
            "pref {RULE_PRIORITY_GATEWAY} to {gateway} ipproto udp table main"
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
/// 우선순위만이 아니라 목적지와 표까지 같은 규칙만 지운다. 다른 프로그램의 규칙은 건드리지 않는다.
/// 게이트웨이 주소가 없으면(집 출구, 상태 파일 없음) 그 규칙은 건너뛴다.
/// 게이트웨이 규칙은 프로토콜을 빼고 지정한다. 커널은 빠진 조건을 비교하지 않아 옛 판이 만든(프로토콜 없는) 규칙도 지워진다.
pub fn remove_routing(gateway: Option<Ipv4Addr>) {
    for rule in tunnel_rules(gateway) {
        let rule = rule.replace(" ipproto udp", "");
        while ip_rule("del", &rule).is_ok() {}
    }
    let _ = flush_reply_rules();
}

fn flush_reply_rules() -> Result<(), String> {
    ip_rule(
        "flush",
        &format!("pref {RULE_PRIORITY_GATEWAY} table main protocol {RULE_PROTOCOL}"),
    )
    .map(drop)
}

/// 터널이 떠 있어도 이 기기의 바깥 주소로 온 응답(제어 서버, STUN, 중계, 집)이 역경로 검사(rp_filter)에서 버려지지 않게 한다.
/// 역경로 검사는 응답의 도착지를 출발지로 놓고 경로를 찾으므로 출발지로 지정한다. 일반 프로그램의 연결은 경로를 정할 때
/// 출발지가 비어 있어 이 규칙에 맞지 않고 터널로 간다. 바깥 주소에 직접 묶은 소켓은 맞지만 표시가 없어 차단표가 막는다.
pub fn allow_replies(addresses: &[Ipv4Addr]) -> Result<(), String> {
    flush_reply_rules()?;
    // 같은 주소가 두 인터페이스에 있을 수 있다. 같은 규칙을 두 번 넣으면 커널이 거부한다.
    for address in addresses.iter().collect::<std::collections::BTreeSet<_>>() {
        ip_rule(
            "add",
            &format!(
                "pref {RULE_PRIORITY_GATEWAY} from {address} table main protocol {RULE_PROTOCOL}"
            ),
        )?;
    }
    Ok(())
}

pub fn setup_routing(gateway: Option<Ipv4Addr>) -> Result<(), String> {
    remove_routing(gateway);
    let table = FWMARK.to_string();
    run(
        "ip",
        &[
            "-4", "route", "replace", "default", "dev", INTERFACE, "table", &table,
        ],
        None,
    )?;
    for rule in tunnel_rules(gateway) {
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

/// ICE host 후보로 쓸 이 기기의 IPv4 주소.
pub fn host_addresses(excluded_interfaces: &[&str]) -> Result<Vec<Ipv4Addr>, String> {
    let output = run("ip", &["-o", "-4", "addr", "show", "up"], None)?;
    Ok(parse_host_addresses(&output, excluded_interfaces))
}

/// `ip -o -4 addr show up`에서 ICE host 후보로 쓸 주소를 고른다.
/// 루프백, 호스트 범위 주소, 터널 인터페이스(제외 목록)는 뺀다. 터널 주소가 후보로 올라가면 안 된다(M0에서 관측).
fn parse_host_addresses(ip_output: &str, excluded_interfaces: &[&str]) -> Vec<Ipv4Addr> {
    ip_output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let interface = fields.get(1)?.split('@').next()?;
            let address = fields.get(3)?.split('/').next()?.parse::<Ipv4Addr>().ok()?;
            let scope_host = fields
                .windows(2)
                .any(|pair| pair[0] == "scope" && pair[1] == "host");
            let excluded = interface == "lo" || excluded_interfaces.contains(&interface);
            (fields.get(2) == Some(&"inet") && !scope_host && !excluded && !address.is_loopback())
                .then_some(address)
        })
        .collect()
}

pub fn ping(address: Ipv4Addr) -> bool {
    run(
        "ping",
        &["-n", "-q", "-c", "1", "-W", "1", &address.to_string()],
        None,
    )
    .is_ok()
}

/// 소켓에 표시(FWMARK)를 단다. 표시된 소켓은 터널 경로표를 거치지 않고 차단표의 허용 목록으로만 나간다.
fn set_socket_mark(fd: RawFd) -> Result<(), String> {
    // SAFETY: fd는 호출자가 가진 열린 소켓이고, 값은 길이를 맞춘 u32다.
    let result = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_MARK,
            (&FWMARK as *const u32).cast(),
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

/// ICE 소켓을 터널 밖으로만 내보낸다. 주소는 이미 바인드돼 있어 쓰지 않는다(Windows는 주소로 NIC를 고른다).
pub fn keep_outside_tunnel(socket: &UdpSocket, _address: Ipv4Addr) -> Result<(), String> {
    set_socket_mark(socket.as_raw_fd())
}

pub fn bind_udp(address: Ipv4Addr) -> std::io::Result<UdpSocket> {
    UdpSocket::bind((address, 0))
}

pub type RawSocket = RawFd;

pub fn raw_socket(socket: &UdpSocket) -> RawSocket {
    socket.as_raw_fd()
}

/// 소켓마다 읽을 것이 있는지. 신호에 깨면 모두 false다.
pub fn readable(fds: &[RawSocket], timeout: Duration) -> Result<Vec<bool>, String> {
    let mut poll_fds: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let milliseconds = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: poll_fds는 길이가 맞는 유효한 배열이고 호출 동안 살아 있다.
    let result = unsafe {
        libc::poll(
            poll_fds.as_mut_ptr(),
            poll_fds.len() as libc::nfds_t,
            milliseconds,
        )
    };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::Interrupted {
            return Ok(vec![false; fds.len()]);
        }
        return Err(format!("poll 실패: {error}"));
    }
    Ok(poll_fds
        .iter()
        .map(|poll_fd| poll_fd.revents != 0)
        .collect())
}

/// 연결 전에 표시를 단 TCP 연결. std는 연결 전 소켓 옵션을 줄 수 없어 소켓을 직접 만든다.
pub fn tcp_connect_outside_tunnel(
    address: SocketAddrV4,
    _local: Option<Ipv4Addr>,
    timeout: Duration,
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
    set_socket_mark(fd).map_err(std::io::Error::other)?;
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
            // 응답 없는 회선에서도 disconnect가 바로 듣게 나눠 기다린다.
            if crate::signals::stopping() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let milliseconds = left.as_millis().min(200) as i32;
            // SAFETY: poll_fd 하나짜리 배열이고 호출 동안 살아 있다.
            match unsafe { libc::poll(&mut poll_fd, 1, milliseconds) } {
                0 if left.is_zero() => return Err(std::io::ErrorKind::TimedOut.into()),
                0 => {}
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
    fn rules_are_fully_specified_for_deletion() {
        let rules = tunnel_rules(Some("203.0.113.10".parse().unwrap()));
        assert_eq!(
            rules,
            [
                "pref 31999 to 203.0.113.10 ipproto udp table main".to_string(),
                "pref 32000 table main suppress_prefixlength 0".into(),
                format!("pref 32001 not fwmark {FWMARK} table {FWMARK}"),
            ]
        );
        assert_eq!(tunnel_rules(None), rules[1..]);
    }

    #[test]
    fn host_addresses_skip_loopback_and_tunnel() {
        let output = "\
1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever
2: eth0@if5    inet 10.1.0.2/24 brd 10.1.0.255 scope global eth0\\       valid_lft forever preferred_lft forever
3: wg0    inet 10.99.0.1/24 scope global wg0\\       valid_lft forever preferred_lft forever
4: hv0    inet 10.66.0.2/32 scope global hv0\\       valid_lft forever preferred_lft forever
5: dummy0    inet 192.0.2.7/32 scope host dummy0\\       valid_lft forever preferred_lft forever
6: eth1    inet 198.51.100.2/24 scope global eth1\\       valid_lft forever preferred_lft forever
";
        assert_eq!(
            parse_host_addresses(output, &["wg0", "hv0"]),
            vec![Ipv4Addr::new(10, 1, 0, 2), Ipv4Addr::new(198, 51, 100, 2)]
        );
        assert_eq!(parse_host_addresses(output, &[]).len(), 4);
        assert!(parse_host_addresses("garbage\n", &[]).is_empty());
    }

    #[test]
    fn home_destinations_become_nft_conditions() {
        let address = "203.0.113.10:8443".parse().unwrap();
        assert_eq!(
            nft_conditions(&Destination::Tcp(address)),
            ["ip daddr 203.0.113.10 tcp dport 8443"]
        );
        assert_eq!(
            nft_conditions(&Destination::Udp(address)),
            ["ip daddr 203.0.113.10 udp dport 8443"]
        );
        let hosts = ["10.2.0.2".parse().unwrap(), "203.0.113.20".parse().unwrap()];
        assert_eq!(
            nft_conditions(&Destination::UdpHosts(hosts.to_vec())),
            [
                "ip daddr 10.2.0.2 meta l4proto udp",
                "ip daddr 203.0.113.20 meta l4proto udp"
            ]
        );
        assert!(nft_conditions(&Destination::UdpHosts(Vec::new())).is_empty());
    }
}
