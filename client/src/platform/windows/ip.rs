//! 터널 어댑터의 IPv4 주소, MTU, 경로, DNS. 모두 이 어댑터에만 붙으므로 어댑터가 지워지면 함께 사라진다.
//! 다른 어댑터의 설정은 바꾸지 않는다.

use std::mem::zeroed;
use std::net::Ipv4Addr;
use windows_sys::core::GUID;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceLuidToGuid, CreateIpForwardEntry2, CreateUnicastIpAddressEntry,
    GetIpInterfaceEntry, InitializeIpForwardEntry, InitializeIpInterfaceEntry,
    InitializeUnicastIpAddressEntry, SetInterfaceDnsSettings, SetIpInterfaceEntry,
    DNS_INTERFACE_SETTINGS, DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_NAMESERVER,
    MIB_IPFORWARD_ROW2, MIB_IPINTERFACE_ROW, MIB_UNICASTIPADDRESS_ROW,
};
use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows_sys::Win32::Networking::WinSock::{
    IpDadStatePreferred, AF_INET, IN_ADDR, IN_ADDR_0, MIB_IPPROTO_NETMGMT, SOCKADDR_IN,
    SOCKADDR_INET,
};

/// 게이트웨이(서울 서버)의 터널 MTU와 같다.
pub const TUNNEL_MTU: u32 = 1420;
/// 다른 어댑터보다 먼저 쓰이도록 낮게 둔다. 경로는 /1 두 개라 지표와 무관하게 기본 경로보다 앞선다.
const TUNNEL_METRIC: u32 = 5;

fn check(call: &str, code: u32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!(
            "{call} 실패: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ))
    }
}

fn sockaddr(address: Ipv4Addr) -> SOCKADDR_INET {
    SOCKADDR_INET {
        Ipv4: SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: 0,
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(address.octets()),
                },
            },
            sin_zero: [0; 8],
        },
    }
}

/// 전체 IPv4를 둘로 나눈 경로. 기본 경로(/0)를 지우지 않고도 그보다 구체적이라 먼저 쓰인다.
pub fn full_tunnel_prefixes() -> [(Ipv4Addr, u8); 2] {
    [
        (Ipv4Addr::new(0, 0, 0, 0), 1),
        (Ipv4Addr::new(128, 0, 0, 0), 1),
    ]
}

/// DNS 서버 목록 문자열. SetInterfaceDnsSettings는 쉼표나 공백으로 나눈 목록을 받는다.
pub fn name_servers(dns: &[Ipv4Addr]) -> String {
    dns.iter()
        .map(Ipv4Addr::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub fn set_address(luid: u64, address: Ipv4Addr, prefix: u8) -> Result<(), String> {
    let mut row: MIB_UNICASTIPADDRESS_ROW = unsafe { zeroed() };
    unsafe { InitializeUnicastIpAddressEntry(&mut row) };
    row.InterfaceLuid = NET_LUID_LH { Value: luid };
    row.Address = sockaddr(address);
    row.OnLinkPrefixLength = prefix;
    row.DadState = IpDadStatePreferred;
    check("CreateUnicastIpAddressEntry", unsafe {
        CreateUnicastIpAddressEntry(&row)
    })
}

pub fn set_mtu_and_metric(luid: u64) -> Result<(), String> {
    let mut row: MIB_IPINTERFACE_ROW = unsafe { zeroed() };
    unsafe { InitializeIpInterfaceEntry(&mut row) };
    row.Family = AF_INET;
    row.InterfaceLuid = NET_LUID_LH { Value: luid };
    check("GetIpInterfaceEntry", unsafe {
        GetIpInterfaceEntry(&mut row)
    })?;
    row.NlMtu = TUNNEL_MTU;
    row.UseAutomaticMetric = 0;
    row.Metric = TUNNEL_METRIC;
    // IPv4 행을 되돌려 쓸 때 이 값이 0이 아니면 SetIpInterfaceEntry가 거부한다.
    row.SitePrefixLength = 0;
    check("SetIpInterfaceEntry", unsafe {
        SetIpInterfaceEntry(&mut row)
    })
}

pub fn add_full_tunnel_routes(luid: u64) -> Result<(), String> {
    for (prefix, length) in full_tunnel_prefixes() {
        let mut row: MIB_IPFORWARD_ROW2 = unsafe { zeroed() };
        unsafe { InitializeIpForwardEntry(&mut row) };
        row.InterfaceLuid = NET_LUID_LH { Value: luid };
        row.DestinationPrefix.Prefix = sockaddr(prefix);
        row.DestinationPrefix.PrefixLength = length;
        // 다음 홉이 0.0.0.0이면 링크 위로 바로 보낸다(점대점 터널).
        row.NextHop = sockaddr(Ipv4Addr::UNSPECIFIED);
        row.Metric = 0;
        row.Protocol = MIB_IPPROTO_NETMGMT;
        check("CreateIpForwardEntry2", unsafe {
            CreateIpForwardEntry2(&row)
        })?;
    }
    Ok(())
}

pub fn set_dns(luid: u64, dns: &[Ipv4Addr]) -> Result<(), String> {
    let luid = NET_LUID_LH { Value: luid };
    let mut interface = GUID::from_u128(0);
    check("ConvertInterfaceLuidToGuid", unsafe {
        ConvertInterfaceLuidToGuid(&luid, &mut interface)
    })?;
    let mut servers: Vec<u16> = name_servers(dns).encode_utf16().chain([0]).collect();
    let mut settings: DNS_INTERFACE_SETTINGS = unsafe { zeroed() };
    settings.Version = DNS_INTERFACE_SETTINGS_VERSION1;
    settings.Flags = u64::from(DNS_SETTING_NAMESERVER);
    settings.NameServer = servers.as_mut_ptr();
    check("SetInterfaceDnsSettings", unsafe {
        SetInterfaceDnsSettings(interface, &settings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_tunnel_covers_all_ipv4_without_default_route() {
        let prefixes = full_tunnel_prefixes();
        assert!(prefixes.iter().all(|(_, length)| *length == 1));
        assert_eq!(prefixes[0].0, Ipv4Addr::new(0, 0, 0, 0));
        assert_eq!(prefixes[1].0, Ipv4Addr::new(128, 0, 0, 0));
    }

    #[test]
    fn name_servers_are_comma_separated() {
        let dns = ["10.66.0.1".parse().unwrap(), "1.1.1.1".parse().unwrap()];
        assert_eq!(name_servers(&dns), "10.66.0.1,1.1.1.1");
    }

    #[test]
    fn sockaddr_is_network_order() {
        let address = sockaddr(Ipv4Addr::new(203, 0, 113, 10));
        let ipv4 = unsafe { address.Ipv4 };
        assert_eq!(ipv4.sin_family, AF_INET);
        assert_eq!(
            unsafe { ipv4.sin_addr.S_un.S_addr }.to_ne_bytes(),
            [203, 0, 113, 10]
        );
    }
}
