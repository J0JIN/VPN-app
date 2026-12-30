//! 집 직접 연결이 쓰는 소켓: NIC 주소 목록, 터널 밖으로 묶기, 읽기 기다리기.

use super::{last_error, os_error};
use crate::plan::INTERFACE;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket};
use std::os::windows::io::{AsRawSocket, FromRawSocket};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceLuidToAlias, FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_TABLE,
};
use windows_sys::Win32::NetworkManagement::Ndis::IF_MAX_STRING_SIZE;
use windows_sys::Win32::Networking::WinSock::{
    bind, connect, setsockopt, socket, IpDadStatePreferred, WSAIoctl, WSAPoll, AF_INET,
    INVALID_SOCKET, IN_ADDR, IN_ADDR_0, IPPROTO_IP, IPPROTO_TCP, IP_UNICAST_IF, POLLIN, POLLOUT,
    SIO_UDP_CONNRESET, SOCKADDR, SOCKADDR_IN, SOCKET, SOCK_STREAM, WSAEFAULT, WSAEWOULDBLOCK,
    WSAPOLLFD,
};

struct Address {
    address: Ipv4Addr,
    interface_index: u32,
    alias: String,
}

/// 지금 쓸 수 있는(중복 검사를 마친) IPv4 주소와 그 어댑터.
fn addresses() -> Result<Vec<Address>, String> {
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = null_mut();
    let code = unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) };
    if code != 0 {
        let error = std::io::Error::from_raw_os_error(code as i32);
        return Err(os_error("GetUnicastIpAddressTable", error));
    }
    let rows = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
    };
    let addresses = rows
        .iter()
        .filter(|row| row.DadState == IpDadStatePreferred)
        .map(|row| {
            let mut alias = [0u16; IF_MAX_STRING_SIZE as usize + 1];
            unsafe {
                ConvertInterfaceLuidToAlias(&row.InterfaceLuid, alias.as_mut_ptr(), alias.len())
            };
            let length = alias.iter().position(|unit| *unit == 0).unwrap_or(0);
            Address {
                address: Ipv4Addr::from(
                    unsafe { row.Address.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes(),
                ),
                interface_index: row.InterfaceIndex,
                alias: String::from_utf16_lossy(&alias[..length]),
            }
        })
        .collect();
    unsafe { FreeMibTable(table.cast()) };
    Ok(addresses)
}

/// ICE host 후보로 쓸 이 기기의 IPv4 주소. 터널 주소가 후보로 올라가면 안 된다.
/// 169.254.0.0/16은 주소를 받지 못한 어댑터에 Windows가 붙인 것이라 뺀다.
pub fn host_addresses(excluded_interfaces: &[&str]) -> Result<Vec<Ipv4Addr>, String> {
    Ok(addresses()?
        .into_iter()
        .filter(|item| {
            !item.address.is_loopback()
                && !item.address.is_link_local()
                && !excluded_interfaces.contains(&item.alias.as_str())
        })
        .map(|item| item.address)
        .collect())
}

/// 이 주소가 있는 NIC로만 내보낸다. 주소에 바인드한 것만으로도 그 NIC로 나가지만, 약한 호스트 송신이 켜져 있으면
/// 터널 경로를 따라갈 수 있다. NIC가 사라지면 다른 길로 나가지 않고 송신이 실패한다.
pub fn keep_outside_tunnel(socket: &impl AsRawSocket, address: Ipv4Addr) -> Result<(), String> {
    let index = addresses()?
        .into_iter()
        .find(|item| item.address == address)
        .ok_or_else(|| format!("{address}의 어댑터를 찾지 못함"))?
        .interface_index
        .to_be();
    let result = unsafe {
        setsockopt(
            socket.as_raw_socket() as SOCKET,
            IPPROTO_IP,
            IP_UNICAST_IF,
            (&index as *const u32).cast(),
            size_of::<u32>() as i32,
        )
    };
    if result != 0 {
        return Err(os_error("IP_UNICAST_IF 설정", last_error()));
    }
    Ok(())
}

fn socket_address(address: SocketAddrV4) -> SOCKADDR_IN {
    SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: address.port().to_be(),
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(address.ip().octets()),
            },
        },
        sin_zero: [0; 8],
    }
}

const FAULT_ATTEMPTS: usize = 5;

/// 소켓을 가로채는 보안 프로그램이 있는 PC에서 TCP의 bind와 connect가 가끔 10014로 실패하고, 같은 소켓으로 바로 다시 하면 된다(실제 PC에서 확인).
/// 요청을 보내기 전이라 다시 해도 요청이 두 번 가지 않는다. 다른 오류는 다시 하지 않는다.
fn retry_fault(mut call: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 1..FAULT_ATTEMPTS {
        match call() {
            Err(error) if error.raw_os_error() == Some(WSAEFAULT) => {}
            result => return result,
        }
    }
    call()
}

/// 주소를 받는 Winsock 함수(bind, connect)를 부른다.
fn call_with_address(
    function: unsafe extern "system" fn(SOCKET, *const SOCKADDR, i32) -> i32,
    raw: SOCKET,
    address: SocketAddrV4,
) -> std::io::Result<()> {
    let address = socket_address(address);
    let size = size_of::<SOCKADDR_IN>() as i32;
    retry_fault(
        || match unsafe { function(raw, (&address as *const SOCKADDR_IN).cast(), size) } {
            0 => Ok(()),
            _ => Err(last_error()),
        },
    )
}

/// local이 있는 NIC로만 나가는 연결을 시작한다. std는 연결 전 소켓 옵션을 줄 수 없어 소켓을 직접 만든다.
fn start_connect(local: Ipv4Addr, address: SocketAddrV4) -> std::io::Result<TcpStream> {
    let raw = unsafe { socket(AF_INET as i32, SOCK_STREAM, IPPROTO_TCP) };
    if raw == INVALID_SOCKET {
        return Err(last_error());
    }
    let stream = unsafe { TcpStream::from_raw_socket(raw as u64) };
    keep_outside_tunnel(&stream, local).map_err(std::io::Error::other)?;
    stream.set_nonblocking(true)?;
    call_with_address(bind, raw, SocketAddrV4::new(local, 0))?;
    match call_with_address(connect, raw, address) {
        Err(error) if error.raw_os_error() != Some(WSAEWOULDBLOCK) => return Err(error),
        _ => {}
    }
    Ok(stream)
}

/// 터널이 떠 있어도 바깥 NIC로 연결한다. 어느 NIC에 길이 있는지 모르므로 모두 함께 시작해 먼저 된 것을 쓴다.
/// 이미 이어진 적이 있는 주소(local)를 알면 그것만 쓴다. 요청마다 모든 NIC로 보내면 제어 서버의 연결 제한에 닿는다.
pub fn tcp_connect_outside_tunnel(
    address: SocketAddrV4,
    local: Option<Ipv4Addr>,
    timeout: Duration,
) -> std::io::Result<TcpStream> {
    let locals = match local {
        Some(local) => vec![local],
        None => host_addresses(&[INTERFACE]).map_err(std::io::Error::other)?,
    };
    connect_from_any(&locals, address, timeout)
}

fn connect_from_any(
    locals: &[Ipv4Addr],
    address: SocketAddrV4,
    timeout: Duration,
) -> std::io::Result<TcpStream> {
    // std가 Winsock을 초기화하게 한다.
    drop(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
    let mut error = std::io::Error::from(std::io::ErrorKind::NetworkUnreachable);
    let mut pending = Vec::new();
    for local in locals {
        match start_connect(*local, address) {
            Ok(stream) => pending.push(stream),
            Err(failure) => error = failure,
        }
    }
    let deadline = Instant::now() + timeout;
    while !pending.is_empty() {
        // 응답 없는 회선에서도 disconnect가 바로 듣게 나눠 기다린다.
        if crate::signals::stopping() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let sockets: Vec<SOCKET> = pending
            .iter()
            .map(|stream| stream.as_raw_socket() as SOCKET)
            .collect();
        let ready = poll(&sockets, POLLOUT, left.min(Duration::from_millis(200)))
            .map_err(std::io::Error::other)?;
        let mut waiting = Vec::new();
        for (stream, ready) in pending.into_iter().zip(ready) {
            if !ready {
                waiting.push(stream);
                continue;
            }
            let connected = stream
                .take_error()
                .and_then(|failure| failure.map_or(Ok(()), Err))
                .and_then(|()| stream.set_nonblocking(false));
            match connected {
                Ok(()) => return Ok(stream),
                Err(failure) => error = failure,
            }
        }
        pending = waiting;
    }
    Err(error)
}

/// 보낸 UDP에 돌아온 ICMP 도달 불가를 수신 오류로 받지 않는 소켓. 닿지 않는 후보 하나가 다른 수신을 방해하지 않게 한다.
pub fn bind_udp(address: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((address, 0))?;
    let enabled: i32 = 0;
    let mut returned = 0;
    let result = unsafe {
        WSAIoctl(
            raw_socket(&socket),
            SIO_UDP_CONNRESET,
            (&enabled as *const i32).cast(),
            size_of::<i32>() as u32,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
            None,
        )
    };
    if result != 0 {
        return Err(last_error());
    }
    Ok(socket)
}

pub type RawSocket = SOCKET;

pub fn raw_socket(socket: &UdpSocket) -> RawSocket {
    socket.as_raw_socket() as RawSocket
}

/// 소켓마다 읽을 것이 있는지.
pub fn readable(sockets: &[RawSocket], timeout: Duration) -> Result<Vec<bool>, String> {
    poll(sockets, POLLIN, timeout)
}

fn poll(sockets: &[RawSocket], events: i16, timeout: Duration) -> Result<Vec<bool>, String> {
    let mut poll_sockets: Vec<WSAPOLLFD> = sockets
        .iter()
        .map(|&fd| WSAPOLLFD {
            fd,
            events,
            revents: 0,
        })
        .collect();
    let milliseconds = timeout.as_millis().min(i32::MAX as u128) as i32;
    let result = unsafe {
        WSAPoll(
            poll_sockets.as_mut_ptr(),
            poll_sockets.len() as u32,
            milliseconds,
        )
    };
    if result < 0 {
        return Err(os_error("WSAPoll", last_error()));
    }
    Ok(poll_sockets.iter().map(|item| item.revents != 0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;
    use windows_sys::Win32::Networking::WinSock::WSASetLastError;

    /// 길이 없는 NIC가 섞여 있어도 되는 쪽으로 잇고, 모두 안 되면 기다리지 않고 실패한다.
    #[test]
    fn tcp_uses_whichever_address_connects() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let unknown = Ipv4Addr::new(203, 0, 113, 1);
        let wait = Duration::from_secs(5);
        let stream = connect_from_any(&[unknown, Ipv4Addr::LOCALHOST], address, wait).unwrap();
        assert_eq!(stream.local_addr().unwrap().ip(), Ipv4Addr::LOCALHOST);
        assert!(connect_from_any(&[unknown], address, wait).is_err());
        assert!(connect_from_any(&[], address, wait).is_err());
        drop(listener);
        assert!(connect_from_any(&[Ipv4Addr::LOCALHOST], address, wait).is_err());
    }

    #[test]
    fn retries_only_the_fault() {
        let count = |errors: &[i32]| {
            let mut calls = 0;
            let result = retry_fault(|| {
                calls += 1;
                match errors.get(calls - 1) {
                    Some(code) => Err(std::io::Error::from_raw_os_error(*code)),
                    None => Ok(()),
                }
            });
            (calls, result.err().and_then(|error| error.raw_os_error()))
        };
        assert_eq!(count(&[]), (1, None));
        assert_eq!(count(&[WSAEFAULT, WSAEFAULT]), (3, None));
        assert_eq!(count(&[WSAEFAULT; 9]), (FAULT_ATTEMPTS, Some(WSAEFAULT)));
        assert_eq!(count(&[WSAEFAULT, 10061]), (2, Some(10061)));
    }

    /// bind와 connect는 모두 이 함수로만 부른다.
    #[test]
    fn calls_again_with_the_same_socket_and_address_after_the_fault() {
        static CALLS: std::sync::Mutex<Vec<(SOCKET, u16)>> = std::sync::Mutex::new(Vec::new());
        unsafe extern "system" fn faults_once(
            raw: SOCKET,
            address: *const SOCKADDR,
            _: i32,
        ) -> i32 {
            let port = u16::from_be((*address.cast::<SOCKADDR_IN>()).sin_port);
            let mut calls = CALLS.lock().unwrap();
            calls.push((raw, port));
            if calls.len() > 1 {
                return 0;
            }
            WSASetLastError(WSAEFAULT);
            -1
        }
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 443);
        assert!(call_with_address(faults_once, 7, address).is_ok());
        assert_eq!(*CALLS.lock().unwrap(), [(7, 443), (7, 443)]);
    }

    /// 이 옵션이 없으면 닫힌 포트로 보낸 뒤의 수신이 ConnectionReset으로 실패한다.
    #[test]
    fn closed_port_does_not_break_receiving() {
        let closed = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let wait = Duration::from_millis(300);
        let mut buffer = [0u8; 16];
        let plain = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        plain.set_nonblocking(true).unwrap();
        plain.send_to(b"x", closed).unwrap();
        assert_eq!(readable(&[raw_socket(&plain)], wait), Ok(vec![true]));
        assert_eq!(
            plain.recv_from(&mut buffer).unwrap_err().kind(),
            ErrorKind::ConnectionReset
        );

        let socket = bind_udp(Ipv4Addr::LOCALHOST).unwrap();
        socket.set_nonblocking(true).unwrap();
        socket.send_to(b"x", closed).unwrap();
        assert_eq!(readable(&[raw_socket(&socket)], wait), Ok(vec![false]));
        plain.send_to(b"y", socket.local_addr().unwrap()).unwrap();
        assert_eq!(readable(&[raw_socket(&socket)], wait), Ok(vec![true]));
        assert_eq!(socket.recv_from(&mut buffer).unwrap().0, 1);
    }

    #[test]
    fn host_addresses_can_be_pinned_and_exclude_loopback() {
        let hosts = host_addresses(&[]).unwrap();
        assert!(!hosts.contains(&Ipv4Addr::LOCALHOST));
        for address in &hosts {
            keep_outside_tunnel(&bind_udp(*address).unwrap(), *address).unwrap();
        }
        let aliases: Vec<String> = addresses()
            .unwrap()
            .into_iter()
            .map(|item| item.alias)
            .collect();
        let aliases: Vec<&str> = aliases.iter().map(String::as_str).collect();
        assert!(host_addresses(&aliases).unwrap().is_empty());
        let unknown = Ipv4Addr::new(203, 0, 113, 1);
        // ice.rs가 주소가 사라진 것을 이 종류로 알아본다.
        assert_eq!(
            UdpSocket::bind((unknown, 0)).unwrap_err().kind(),
            ErrorKind::AddrNotAvailable
        );
        assert!(keep_outside_tunnel(&bind_udp(Ipv4Addr::LOCALHOST).unwrap(), unknown).is_err());
    }
}
