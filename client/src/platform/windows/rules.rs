//! WFP 차단표의 규칙 목록. OS를 부르지 않고 만들어 단위 시험한다.
//! 차단 규칙은 앞에 두어 필터 키 번호(0..BLOCK_RULES)를 고정한다. 차단표가 있는지는 그 키로 확인한다.

use std::net::{Ipv4Addr, SocketAddrV4};

/// 지울 때 시도하는 필터 키 수. 규칙이 이보다 많아지면 키가 남으므로 함께 올린다(복구 스크립트도).
pub const MAX_FILTERS: usize = 64;
pub const BLOCK_RULES: usize = 4;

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
}

/// 같은 종류의 조건이 여럿이면 WFP는 그중 하나만 맞아도 통과시킨다(OR). 종류가 다르면 모두 맞아야 한다(AND).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Loopback,
    Protocol(u8),
    /// ICMP 규칙에서는 ICMP 유형이 이 칸에 들어간다(WFP의 FWPM_CONDITION_ICMP_TYPE가 같은 칸이다).
    LocalPort(u16),
    RemotePort(u16),
    RemoteAddress(Ipv4Addr),
    /// 이 실행 파일이 연 소켓. WireGuardNT의 소켓은 어댑터를 올린 프로세스의 것이다.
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

/// 나가는 연결과 들어오는 연결을 모두 막고, 루프백, DHCP, NDP, 게이트웨이로 가는 WireGuard UDP만 허용한다.
/// 터널 인터페이스와 터널 DNS 허용은 터널을 올리는 단계에서 더한다.
pub fn killswitch_rules(gateway: SocketAddrV4) -> Vec<Rule> {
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
    for layer in [ConnectV4, ConnectV6, AcceptV4, AcceptV6] {
        rules.push(permit("homevpn permit loopback", layer, vec![Loopback]));
    }
    // DHCP가 막히면 주소 임대가 끝나 바깥 연결이 끊긴다(Linux M1에서 남긴 문제).
    for layer in [ConnectV4, AcceptV4] {
        rules.push(permit(
            "homevpn permit DHCPv4",
            layer,
            vec![Protocol(UDP), LocalPort(68), RemotePort(67)],
        ));
    }
    for layer in [ConnectV6, AcceptV6] {
        rules.push(permit(
            "homevpn permit DHCPv6",
            layer,
            vec![Protocol(UDP), LocalPort(546), RemotePort(547)],
        ));
    }
    // 라우터 요청, 이웃 요청·광고는 나가고 라우터 광고, 이웃 요청·광고, 리디렉트는 들어온다.
    rules.push(permit(
        "homevpn permit NDP out",
        ConnectV6,
        vec![
            Protocol(ICMPV6),
            LocalPort(133),
            LocalPort(135),
            LocalPort(136),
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
        ],
    ));
    rules.push(permit(
        "homevpn permit WireGuard to gateway",
        ConnectV4,
        vec![
            OwnApplication,
            Protocol(UDP),
            RemoteAddress(*gateway.ip()),
            RemotePort(gateway.port()),
        ],
    ));
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Vec<Rule> {
        killswitch_rules("203.0.113.10:51820".parse().unwrap())
    }

    #[test]
    fn blocks_come_first_and_cover_every_layer() {
        let rules = rules();
        assert!(rules.len() <= MAX_FILTERS);
        let blocks: Vec<_> = rules.iter().filter(|rule| !rule.permit).collect();
        assert_eq!(blocks.len(), BLOCK_RULES);
        for (index, rule) in rules.iter().enumerate() {
            assert_eq!(!rule.permit, index < BLOCK_RULES, "{index}");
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
                .iter()
                .any(|condition| matches!(condition, Condition::RemoteAddress(_)))
        });
        assert_eq!(to_gateway.count(), 1);
    }

    #[test]
    fn dhcp_and_ndp_are_port_or_type_limited() {
        let rules = rules();
        let dhcp4: Vec<_> = rules
            .iter()
            .filter(|rule| rule.name.ends_with("DHCPv4"))
            .collect();
        assert_eq!(dhcp4.len(), 2);
        for rule in dhcp4 {
            assert!(rule.conditions.contains(&Condition::LocalPort(68)));
            assert!(rule.conditions.contains(&Condition::RemotePort(67)));
        }
        let ndp_out = rules
            .iter()
            .find(|rule| rule.name.ends_with("NDP out"))
            .unwrap();
        assert_eq!(ndp_out.layer, Layer::ConnectV6);
        assert!(ndp_out.conditions.contains(&Condition::Protocol(ICMPV6)));
        assert!(!ndp_out.conditions.contains(&Condition::LocalPort(128)));
    }
}
