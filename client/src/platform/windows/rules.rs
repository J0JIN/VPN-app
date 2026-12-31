//! WFP 차단표의 규칙 목록. OS를 부르지 않고 만들어 단위 시험한다.
//! 차단표가 있는지 확인하는 차단 규칙은 앞에 두어 필터 키 번호(0..BLOCK_RULES)를 고정한다. 나가는 TCP 패킷의 차단 둘은 확인하지 않고, 부팅용으로도 넣는 규칙 뒤에 둔다.

use crate::plan::Destination;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4};
use std::ops::Range;

/// 지울 때 시도하는 필터 키 수. 규칙이 이보다 많아지면 키가 남으므로 함께 올린다(복구 스크립트도).
pub const MAX_FILTERS: usize = 64;
pub const BLOCK_RULES: usize = 8;
/// 앞의 이만큼(차단과 루프백 허용)은 부팅용 필터로도 넣는다. BFE가 뜨기 전에는 DHCP도 막는다.
pub const BOOT_RULES: usize = 12;
/// 부팅용 필터의 키 번호 시작 두 벌. 다시 걸 때마다 번갈아 쓴다. 같은 키를 한 트랜잭션에서 지우고 다시 넣으면
/// 조회는 되는데 BFE에 저장된 부팅용 필터는 사라진다(가상 머신에서 확인). 지우는 범위(MAX_FILTERS) 안이고 다른 키와 겹치지 않아야 한다.
pub const BOOT_KEY_STARTS: [usize; 2] = [32, 32 + BOOT_RULES];
/// 집 출구의 단계별 허용이 쓰는 키 번호. 한 단계에 목적지가 최대 넷이다(plan::check_destinations).
/// TCP 목적지는 계층마다 하나씩 둘을 쓴다.
pub const HOME_KEYS: Range<usize> = 57..62;
/// 터널 허용의 키 번호.
pub const TUNNEL_KEYS: Range<usize> = 62..64;

const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMPV6: u8 = 58;
const PERMIT_WEIGHT: u8 = 10;
const BLOCK_WEIGHT: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    ConnectV4,
    ConnectV6,
    AcceptV4,
    AcceptV6,
    /// 스택이 스스로 보내는 ICMP 오류
    IcmpErrorV4,
    IcmpErrorV6,
    /// 전송 계층이 버린 받은 패킷. 여기서 막으면 스택이 RST로 답하지 않는다.
    DiscardV4,
    DiscardV6,
    /// 나가는 전송 계층 패킷. ALE와 달리 연결이 아니라 패킷마다 본다. 프로그램 조건은 쓸 수 없다.
    TransportV4,
    TransportV6,
}

/// 같은 종류의 조건이 여럿이면 WFP는 그중 하나만 맞아도 통과시킨다(OR). 종류가 다르면 모두 맞아야 한다(AND).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Loopback,
    NotLoopback,
    Protocol(u8),
    /// ICMP 규칙에서는 ICMP 유형이 이 칸에 들어간다(WFP의 FWPM_CONDITION_ICMP_TYPE가 같은 칸이다).
    LocalPort(u16),
    RemotePort(u16),
    RemoteAddress(Ipv4Addr),
    /// IPv6 원격 주소 대역(주소, 접두사 길이)
    RemoteNetworkV6(Ipv6Addr, u8),
    /// 나가는 인터페이스(LUID)
    LocalInterface(u64),
    /// 이 실행 파일이 연 소켓. WireGuardNT의 소켓도 어댑터를 올린 이 프로세스의 것으로 본다(가상 머신에서 확인).
    OwnApplication,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub name: &'static str,
    pub layer: Layer,
    pub permit: bool,
    pub weight: u8,
    pub conditions: Vec<Condition>,
}

fn permit(name: &'static str, layer: Layer, conditions: Vec<Condition>) -> Rule {
    Rule {
        name,
        layer,
        permit: true,
        weight: PERMIT_WEIGHT,
        conditions,
    }
}

const LINK_LOCAL: Condition =
    Condition::RemoteNetworkV6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10);
const LINK_MULTICAST: Condition =
    Condition::RemoteNetworkV6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0), 16);
/// DHCPv6 서버와 중계기 멀티캐스트(ff02::1:2)
const DHCPV6_SERVERS: Condition =
    Condition::RemoteNetworkV6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2), 128);

/// 나가는 연결과 들어오는 연결을 모두 막고, 루프백, DHCP, NDP만 허용한다. 집 출구는 이것만 영구로 둔다.
/// 닫힌 포트로 온 패킷에 스택이 스스로 답하는 RST와 ICMP 오류는 연결 계층(ALE)을 거치지 않아 따로 막는다.
/// DHCP와 NDP는 원격 주소를 링크 안(브로드캐스트, 링크 로컬, 링크 멀티캐스트)으로 묶어 인터넷으로 나가지 못하게 한다.
pub fn base_rules() -> Vec<Rule> {
    use Condition::*;
    use Layer::*;
    let mut rules: Vec<Rule> = [ConnectV4, ConnectV6, AcceptV4, AcceptV6]
        .into_iter()
        .map(|layer| Rule {
            name: "homevpn block all",
            layer,
            permit: false,
            weight: BLOCK_WEIGHT,
            conditions: Vec::new(),
        })
        .collect();
    // 루프백은 빼야 이 기기 안의 닫힌 포트가 기다리지 않고 바로 실패한다.
    for layer in [IcmpErrorV4, IcmpErrorV6, DiscardV4, DiscardV6] {
        rules.push(Rule {
            name: "homevpn block automatic reply",
            layer,
            permit: false,
            weight: BLOCK_WEIGHT,
            conditions: vec![NotLoopback],
        });
    }
    for layer in [ConnectV4, ConnectV6, AcceptV4, AcceptV6] {
        rules.push(permit("homevpn permit loopback", layer, vec![Loopback]));
    }
    // ALE는 이미 닫힌 연결에 스택이 답하는 것을 보지 않는다. 재부팅하면 앞 연결이 없으므로 부팅용(앞의 BOOT_RULES)에는 넣지 않는다.
    for layer in [TransportV4, TransportV6] {
        rules.push(Rule {
            name: "homevpn block TCP packets",
            layer,
            permit: false,
            weight: BLOCK_WEIGHT,
            conditions: vec![Protocol(TCP), NotLoopback],
        });
    }
    // DHCP가 막히면 주소 임대가 끝나 바깥 연결이 끊긴다(Linux M1에서 남긴 문제).
    // 나가는 쪽은 브로드캐스트만 허용한다. 서버로 직접 보내는 갱신이 막히면 Windows는 브로드캐스트로 다시 받는다.
    rules.push(permit(
        "homevpn permit DHCPv4 out",
        ConnectV4,
        vec![
            Protocol(UDP),
            LocalPort(68),
            RemotePort(67),
            RemoteAddress(Ipv4Addr::BROADCAST),
        ],
    ));
    rules.push(permit(
        "homevpn permit DHCPv4 in",
        AcceptV4,
        vec![Protocol(UDP), LocalPort(68), RemotePort(67)],
    ));
    rules.push(permit(
        "homevpn permit DHCPv6 out",
        ConnectV6,
        vec![
            Protocol(UDP),
            LocalPort(546),
            RemotePort(547),
            DHCPV6_SERVERS,
        ],
    ));
    rules.push(permit(
        "homevpn permit DHCPv6 in",
        AcceptV6,
        vec![Protocol(UDP), LocalPort(546), RemotePort(547), LINK_LOCAL],
    ));
    // 라우터 요청, 이웃 요청·광고는 나가고 라우터 광고, 이웃 요청·광고, 리디렉트는 들어온다.
    rules.push(permit(
        "homevpn permit NDP out",
        ConnectV6,
        vec![
            Protocol(ICMPV6),
            LocalPort(133),
            LocalPort(135),
            LocalPort(136),
            LINK_MULTICAST,
            LINK_LOCAL,
        ],
    ));
    rules.push(permit(
        "homevpn permit NDP in",
        AcceptV6,
        vec![
            Protocol(ICMPV6),
            LocalPort(134),
            LocalPort(135),
            LocalPort(136),
            LocalPort(137),
            LINK_LOCAL,
        ],
    ));
    rules
}

/// 클라우드 출구의 차단표. 기본 규칙에 게이트웨이로 가는 WireGuard UDP만 더한다.
pub fn killswitch_rules(gateway: SocketAddrV4) -> Vec<Rule> {
    let mut rules = base_rules();
    rules.push(own_application_to(
        "homevpn permit WireGuard to gateway",
        UDP,
        gateway,
    ));
    rules
}

fn own_application_to(name: &'static str, protocol: u8, address: SocketAddrV4) -> Rule {
    permit(
        name,
        Layer::ConnectV4,
        vec![
            Condition::OwnApplication,
            Condition::Protocol(protocol),
            Condition::RemoteAddress(*address.ip()),
            Condition::RemotePort(address.port()),
        ],
    )
}

/// 집 출구의 단계별 허용. 연결 프로세스와 함께 사라지게 dynamic 세션에만 넣는다.
/// TCP는 두 계층이 모두 허용해야 나간다. 다른 프로그램의 새 연결은 ALE가 막는다.
pub fn home_rules(destinations: &[Destination]) -> Vec<Rule> {
    destinations
        .iter()
        .flat_map(|destination| match destination {
            Destination::Tcp(address) => vec![
                own_application_to("homevpn permit home TCP", TCP, *address),
                permit(
                    "homevpn permit home TCP packets",
                    Layer::TransportV4,
                    vec![
                        Condition::Protocol(TCP),
                        Condition::RemoteAddress(*address.ip()),
                        Condition::RemotePort(address.port()),
                    ],
                ),
            ],
            Destination::Udp(address) => {
                vec![own_application_to("homevpn permit home UDP", UDP, *address)]
            }
            // 주소 조건이 하나도 없으면 모든 주소를 허용하는 필터가 된다.
            Destination::UdpHosts(addresses) if addresses.is_empty() => Vec::new(),
            Destination::UdpHosts(addresses) => vec![permit(
                "homevpn permit home candidates",
                Layer::ConnectV4,
                [Condition::OwnApplication, Condition::Protocol(UDP)]
                    .into_iter()
                    .chain(addresses.iter().copied().map(Condition::RemoteAddress))
                    .collect(),
            )],
        })
        .collect()
}

/// 터널 어댑터로 나가는 IPv4를 모두 허용한다. DNS도 터널로만 나간다. LUID는 어댑터가 지워진 뒤 다른 어댑터가 받을 수 있으므로
/// 영구 규칙(killswitch_rules)에 넣지 않는다.
pub fn tunnel_rules(luid: u64) -> [Rule; 2] {
    let tunnel = Condition::LocalInterface(luid);
    [
        permit(
            "homevpn permit tunnel TCP packets",
            Layer::TransportV4,
            vec![Condition::Protocol(TCP), tunnel],
        ),
        permit("homevpn permit tunnel", Layer::ConnectV4, vec![tunnel]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{check_destinations, PathMode};

    fn rules() -> Vec<Rule> {
        killswitch_rules("203.0.113.10:51820".parse().unwrap())
    }

    /// 영구 규칙에 들어가면 연결이 끝난 뒤에도 남는다.
    #[test]
    fn tunnel_permit_is_ipv4_out_and_not_in_killswitch() {
        assert!(!rules()
            .iter()
            .flat_map(|rule| &rule.conditions)
            .any(|condition| matches!(condition, Condition::LocalInterface(_))));
        let rules = tunnel_rules(77);
        assert_eq!(rules.len(), TUNNEL_KEYS.len());
        for rule in &rules {
            assert!(rule.permit);
            assert_eq!(rule.weight, PERMIT_WEIGHT);
            assert!(rule.conditions.contains(&Condition::LocalInterface(77)));
        }
        assert_eq!(rules[0].layer, Layer::TransportV4);
        assert_eq!(rules[0].conditions[0], Condition::Protocol(TCP));
        assert_eq!(rules[1].layer, Layer::ConnectV4);
        assert_eq!(rules[1].conditions.len(), 1);
    }

    #[test]
    fn blocks_come_first_and_cover_every_layer() {
        let rules = rules();
        assert!(rules.len() <= MAX_FILTERS);
        let blocks: Vec<_> = rules.iter().filter(|rule| !rule.permit).collect();
        // 앞의 BLOCK_RULES개로 차단이 있는지 본다. TCP 패킷 차단 둘은 부팅용 필터 바로 뒤에 온다.
        let packets = BOOT_RULES..BOOT_RULES + 2;
        assert_eq!(blocks.len(), BLOCK_RULES + packets.len());
        for (index, rule) in rules.iter().enumerate() {
            let block = index < BLOCK_RULES || packets.contains(&index);
            assert_eq!(!rule.permit, block, "{index}");
        }
        for (rule, layer) in rules[packets]
            .iter()
            .zip([Layer::TransportV4, Layer::TransportV6])
        {
            assert_eq!(rule.layer, layer);
            assert_eq!(rule.weight, BLOCK_WEIGHT);
            assert_eq!(
                rule.conditions,
                [Condition::Protocol(TCP), Condition::NotLoopback]
            );
        }
        for layer in [
            Layer::ConnectV4,
            Layer::ConnectV6,
            Layer::AcceptV4,
            Layer::AcceptV6,
        ] {
            assert!(blocks
                .iter()
                .any(|rule| rule.layer == layer && rule.conditions.is_empty()));
        }
        for layer in [
            Layer::IcmpErrorV4,
            Layer::IcmpErrorV6,
            Layer::DiscardV4,
            Layer::DiscardV6,
        ] {
            assert!(blocks
                .iter()
                .any(|rule| rule.layer == layer && rule.conditions == [Condition::NotLoopback]));
        }
    }

    #[test]
    fn boot_rules_are_blocks_and_loopback_only() {
        let rules = rules();
        assert!(rules.len() <= BOOT_KEY_STARTS[0]);
        const { assert!(BOOT_KEY_STARTS[0] + BOOT_RULES <= BOOT_KEY_STARTS[1]) };
        const { assert!(BOOT_KEY_STARTS[1] + BOOT_RULES <= HOME_KEYS.start) };
        const { assert!(HOME_KEYS.end <= TUNNEL_KEYS.start) };
        const { assert!(TUNNEL_KEYS.end <= MAX_FILTERS) };
        for rule in &rules[BLOCK_RULES..BOOT_RULES] {
            assert_eq!(rule.conditions, vec![Condition::Loopback]);
        }
        assert!(!rules[BOOT_RULES].conditions.contains(&Condition::Loopback));
    }

    #[test]
    fn every_permit_is_narrow_and_outweighs_block() {
        for rule in rules().iter().filter(|rule| rule.permit) {
            assert!(!rule.conditions.is_empty(), "{}", rule.name);
            assert!(rule.weight > BLOCK_WEIGHT, "{}", rule.name);
        }
    }

    #[test]
    fn gateway_permit_is_own_udp_to_endpoint_only() {
        let rules = rules();
        let gateway: Vec<_> = rules
            .iter()
            .filter(|rule| rule.conditions.contains(&Condition::OwnApplication))
            .collect();
        assert_eq!(gateway.len(), 1);
        assert_eq!(gateway[0].layer, Layer::ConnectV4);
        assert_eq!(
            gateway[0].conditions,
            vec![
                Condition::OwnApplication,
                Condition::Protocol(UDP),
                Condition::RemoteAddress("203.0.113.10".parse().unwrap()),
                Condition::RemotePort(51820),
            ]
        );
        // 게이트웨이 주소로 가는 다른 허용은 없다.
        let to_gateway = rules.iter().filter(|rule| {
            rule.conditions
                .contains(&Condition::RemoteAddress("203.0.113.10".parse().unwrap()))
        });
        assert_eq!(to_gateway.count(), 1);
    }

    /// 집 출구의 영구 규칙에는 바깥으로 나가는 허용이 없어야 한다. 프로세스가 끝난 뒤에도 남기 때문이다.
    #[test]
    fn base_rules_have_no_outside_permit() {
        let base = base_rules();
        assert_eq!(base[..], rules()[..base.len()]);
        assert_eq!(rules().len(), base.len() + 1);
        for rule in &base {
            assert!(!rule.conditions.contains(&Condition::OwnApplication));
            assert!(!rule.conditions.iter().any(|condition| matches!(
                condition,
                Condition::RemoteAddress(address) if *address != Ipv4Addr::BROADCAST
            )));
        }
    }

    #[test]
    fn home_rules_go_only_to_known_addresses() {
        let address: SocketAddrV4 = "203.0.113.10:8443".parse().unwrap();
        let hosts: Vec<Ipv4Addr> = (1..=32).map(|host| Ipv4Addr::new(10, 2, 0, host)).collect();
        let mut rules = home_rules(&[
            Destination::Tcp(address),
            Destination::UdpHosts(hosts.clone()),
            Destination::Udp(address),
        ]);
        assert!(rules.iter().all(|rule| rule.permit));
        // 패킷 계층의 허용은 프로그램을 가리지 못하므로 제어 서버의 주소와 포트로 묶는다.
        let packets = rules.remove(1);
        assert_eq!(packets.layer, Layer::TransportV4);
        assert_eq!(
            packets.conditions,
            [
                Condition::Protocol(TCP),
                Condition::RemoteAddress(*address.ip()),
                Condition::RemotePort(8443),
            ]
        );
        for rule in &rules {
            assert_eq!(rule.layer, Layer::ConnectV4);
            assert_eq!(rule.conditions[0], Condition::OwnApplication);
        }
        assert_eq!(rules[0].conditions[1], Condition::Protocol(TCP));
        assert_eq!(rules[1].conditions[1], Condition::Protocol(UDP));
        assert_eq!(rules[1].conditions.len(), 2 + hosts.len());
        assert_eq!(rules[2].conditions[3], Condition::RemotePort(8443));
        // 쓸 수 있는 후보가 없으면 모든 주소로 열리는 대신 허용이 없다.
        assert!(home_rules(&[Destination::UdpHosts(Vec::new())]).is_empty());
    }

    /// 자리보다 많으면 연결이 늘 BLOCKED가 된다. 실제로 쓰는 함수의 결과로 본다.
    #[test]
    fn every_path_mode_fits_in_the_home_keys() {
        let address: SocketAddrV4 = "203.0.113.10:8443".parse().unwrap();
        let count = |mode, relay| {
            let hosts = vec![Ipv4Addr::new(10, 2, 0, 1)];
            home_rules(&check_destinations(address, address, hosts, relay, mode)).len()
        };
        let most = [PathMode::Auto, PathMode::Direct, PathMode::Relay]
            .into_iter()
            .flat_map(|mode| [count(mode, None), count(mode, Some(address))])
            .max();
        assert_eq!(most, Some(HOME_KEYS.len()));
    }

    #[test]
    fn dhcp_and_ndp_stay_on_the_link() {
        let rules = rules();
        let find = |suffix: &str| {
            rules
                .iter()
                .find(|rule| rule.name.ends_with(suffix))
                .unwrap()
        };
        let dhcp4_out = find("DHCPv4 out");
        assert_eq!(dhcp4_out.layer, Layer::ConnectV4);
        for condition in [
            Condition::LocalPort(68),
            Condition::RemotePort(67),
            Condition::RemoteAddress(Ipv4Addr::BROADCAST),
        ] {
            assert!(dhcp4_out.conditions.contains(&condition));
        }
        assert!(find("DHCPv6 out").conditions.contains(&DHCPV6_SERVERS));
        let ndp_out = find("NDP out");
        assert_eq!(ndp_out.layer, Layer::ConnectV6);
        assert!(ndp_out.conditions.contains(&Condition::Protocol(ICMPV6)));
        assert!(!ndp_out.conditions.contains(&Condition::LocalPort(128)));
        // 나가는 IPv6 허용은 모두 링크 안 주소로 묶여 있다.
        for rule in rules
            .iter()
            .filter(|rule| rule.permit && rule.layer == Layer::ConnectV6)
            .filter(|rule| !rule.conditions.contains(&Condition::Loopback))
        {
            let networks: Vec<u16> = rule
                .conditions
                .iter()
                .filter_map(|condition| match condition {
                    Condition::RemoteNetworkV6(address, _) => Some(address.segments()[0]),
                    _ => None,
                })
                .collect();
            assert!(!networks.is_empty(), "{}", rule.name);
            assert!(
                networks
                    .iter()
                    .all(|first| *first == 0xfe80 || *first == 0xff02),
                "{}",
                rule.name
            );
        }
    }
}
