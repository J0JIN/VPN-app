//! 집 직접 연결이 쓰는 소켓: NIC 주소 목록, 터널 밖으로 묶기, 읽기 기다리기.

use super::{last_error, os_error};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket};
use std::os::windows::io::AsRawSocket;
use std::ptr::null_mut;
use std::time::Duration;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceLuidToAlias, FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_TABLE,
};
use windows_sys::Win32::NetworkManagement::Ndis::IF_MAX_STRING_SIZE;
use windows_sys::Win32::Networking::WinSock::{
    setsockopt, IpDadStatePreferred, WSAIoctl, WSAPoll, AF_INET, IPPROTO_IP, IP_UNICAST_IF, POLLIN,
    SIO_UDP_CONNRESET, SOCKET, WSAPOLLFD,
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
pub fn keep_outside_tunnel(socket: &UdpSocket, address: Ipv4Addr) -> Result<(), String> {
    let index = addresses()?
        .into_iter()
        .find(|item| item.address == address)
        .ok_or_else(|| format!("{address}의 어댑터를 찾지 못함"))?
        .interface_index
        .to_be();
    let result = unsafe {
        setsockopt(
            raw_socket(socket),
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

/// 터널을 만들기 전에만 닿는다. 연결 뒤에는 차단표가 제어 서버를 막아 따로 묶지 않는다.
pub fn tcp_connect_outside_tunnel(
    address: SocketAddrV4,
    timeout: Duration,
) -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&address.into(), timeout)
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
    let mut poll_sockets: Vec<WSAPOLLFD> = sockets
        .iter()
        .map(|&fd| WSAPOLLFD {
            fd,
            events: POLLIN,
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
        assert!(keep_outside_tunnel(&bind_udp(Ipv4Addr::LOCALHOST).unwrap(), unknown).is_err());
    }
}
