//! 소켓 없이 가상 시계로 돌린다. 기기 쪽은 rtc-turn의 클라이언트다. 따로 만든 클라이언트와의 시험은 lab/relay.sh가 한다.

use super::*;
use bytes::BytesMut;
use rtc_shared::TransportMessage;
use rtc_turn::client::{Client, ClientConfig, Event as ClientEvent};
use sansio::Protocol;
use serde_json::json;

const START: f64 = 1_798_000_000.0;
/// 이름과 비밀번호가 같을 때의 MD5(이름:homevpn:비밀번호). control/relay.py의 turn_key로 만들었다.
const KEYS: [(&str, &str); 4] = [
    ("cli", "a3008ade5fcb0fe90b7ea8e9cac18da0"),
    ("home", "66e01b9ec9c9a3a98a6087558d2b2e3d"),
    ("other", "d33b51cf8f9ea54a8d44d11ce016910b"),
    ("otherhome", "a29cc122dd94a2e161b497d8e85b67e4"),
];
const WIREGUARD: [u8; 100] = {
    let mut data = [7; 100];
    data[0] = 4;
    data[1] = 0;
    data[2] = 0;
    data[3] = 0;
    data
};
const WIRE_SIZE: u64 = 100 + 4 + HEADER_BYTES; // ChannelData 머리 4바이트

struct Device {
    client: Client,
    address: SocketAddr,
    relayed: Option<SocketAddr>,
    received: Vec<Vec<u8>>,
    errors: Vec<String>,
}

struct World {
    now: Instant,
    unix: f64,
    directory: PathBuf,
    relay: Relay,
    devices: Vec<Device>,
    /// 중계 서버가 보낸 바이트(머리 포함)
    sent: u64,
}

fn grant(expires_at: f64, names: &[&str]) -> serde_json::Value {
    let members: Vec<_> = names
        .iter()
        .map(|name| {
            let key = KEYS.iter().find(|(other, _)| other == name).unwrap().1;
            json!({"device": name, "username": name, "key": key})
        })
        .collect();
    json!({"expires_at": expires_at, "members": members})
}

impl World {
    fn new(name: &str, limit_bytes: u64) -> Self {
        let directory =
            std::env::temp_dir().join(format!("homevpn-relay-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir(&directory).unwrap();
        let settings = Settings {
            public: "203.0.113.1:3479".parse().unwrap(),
            grants: directory.join("grants.json"),
            usage: directory.join("usage.json"),
            limit_bytes,
            rate_mbit: RATE_MBIT,
        };
        quota::create(&settings.usage, START as u64).unwrap();
        let now = Instant::now();
        fs::write(&settings.grants, Self::document(START, &Self::pairs())).unwrap();
        let relay = Relay::new(settings, now, START).unwrap();
        Self {
            now,
            unix: START,
            directory,
            relay,
            devices: Vec::new(),
            sent: 0,
        }
    }

    fn pairs() -> Vec<serde_json::Value> {
        vec![
            grant(START + 600.0, &["cli", "home"]),
            grant(START + 600.0, &["other", "otherhome"]),
        ]
    }

    fn document(written_at: f64, grants: &[serde_json::Value]) -> String {
        json!({"written_at": written_at, "realm": "homevpn", "grants": grants}).to_string()
    }

    fn publish(&self, grants: &[serde_json::Value]) {
        fs::write(
            self.directory.join("grants.json"),
            Self::document(self.unix, grants),
        )
        .unwrap();
    }

    fn used(&self) -> u64 {
        let text = fs::read_to_string(self.directory.join("usage.json")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value["used"].as_u64().unwrap()
    }

    fn add(&mut self, name: &str) -> usize {
        self.add_with_password(name, name)
    }

    fn add_with_password(&mut self, name: &str, password: &str) -> usize {
        let address: SocketAddr = format!("198.51.100.{}:40000", self.devices.len() + 1)
            .parse()
            .unwrap();
        let config = ClientConfig {
            turn_serv_addr: "203.0.113.1:3479".into(),
            local_addr: address,
            transport_protocol: TransportProtocol::UDP,
            username: name.into(),
            password: password.into(),
            realm: REALM.into(),
            ..Default::default()
        };
        let crypto = rtc_ice::crypto::default_provider().unwrap();
        let mut client = Client::new(config, crypto).unwrap();
        client.allocate(self.now).unwrap();
        self.devices.push(Device {
            client,
            address,
            relayed: None,
            received: Vec::new(),
            errors: Vec::new(),
        });
        self.pump();
        self.devices.len() - 1
    }

    fn deliver(&mut self, outgoing: Outgoing) {
        for (to, data) in outgoing {
            self.sent += data.len() as u64 + HEADER_BYTES;
            let Some(device) = self.devices.iter_mut().find(|device| device.address == to) else {
                continue;
            };
            let _ = device.client.handle_read(TransportMessage {
                now: self.now,
                transport: TransportContext {
                    local_addr: to,
                    peer_addr: "203.0.113.1:3479".parse().unwrap(),
                    transport_protocol: TransportProtocol::UDP,
                    ecn: None,
                },
                message: BytesMut::from(&data[..]),
            });
        }
    }

    fn pump(&mut self) {
        loop {
            let mut busy = false;
            for index in 0..self.devices.len() {
                while let Some(transmit) = self.devices[index].client.poll_write() {
                    busy = true;
                    let from = self.devices[index].address;
                    let outgoing = self
                        .relay
                        .receive(self.now, self.unix, from, &transmit.message);
                    self.deliver(outgoing);
                }
                let device = &mut self.devices[index];
                while let Some(event) = device.client.poll_event() {
                    busy = true;
                    match event {
                        ClientEvent::AllocateResponse(_, relayed) => device.relayed = Some(relayed),
                        ClientEvent::AllocateError(_, error)
                        | ClientEvent::CreatePermissionError(_, error) => {
                            device.errors.push(error.to_string())
                        }
                        ClientEvent::DataIndicationOrChannelData(_, _, data) => {
                            device.received.push(data.to_vec())
                        }
                        _ => {}
                    }
                }
            }
            if !busy {
                return;
            }
        }
    }

    /// 제어 서버가 살아 있는 것처럼 목록을 계속 다시 쓰며(grants가 있으면) 0.5초씩 시간을 보낸다.
    fn advance(&mut self, seconds: f64, grants: Option<&[serde_json::Value]>) {
        for _ in 0..(seconds * 2.0) as u32 {
            self.now += TICK;
            self.unix += TICK.as_secs_f64();
            if let Some(grants) = grants {
                self.publish(grants);
            }
            let outgoing = self.relay.tick(self.now, self.unix);
            self.deliver(outgoing);
            for device in &mut self.devices {
                let _ = device.client.handle_timeout(self.now);
            }
            self.pump();
        }
    }

    fn relayed(&self, index: usize) -> SocketAddr {
        self.devices[index].relayed.expect("할당됨")
    }

    fn permit(&mut self, index: usize, peer: SocketAddr) {
        let relayed = self.relayed(index);
        let mut relay = self.devices[index].client.relay(relayed).unwrap();
        relay.create_permission(self.now, peer).unwrap();
        self.pump();
    }

    fn send(&mut self, from: usize, to: SocketAddr, data: &[u8]) {
        let relayed = self.relayed(from);
        if let Ok(mut relay) = self.devices[from].client.relay(relayed) {
            let _ = relay.send_to(self.now, data, to);
        }
        self.pump();
    }

    /// 0번과 1번이 서로 한 번씩 보내고 도착한 수를 센다.
    fn exchange(&mut self) -> usize {
        let count = |world: &Self| -> usize {
            world.devices[..2]
                .iter()
                .map(|device| device.received.len())
                .sum()
        };
        let before = count(self);
        let (first, second) = (self.relayed(0), self.relayed(1));
        self.send(0, second, &WIREGUARD);
        self.send(1, first, &WIREGUARD);
        count(self) - before
    }

    fn connected(name: &str, limit_bytes: u64) -> Self {
        let mut world = Self::new(name, limit_bytes);
        world.add("cli");
        world.add("home");
        let (first, second) = (world.relayed(0), world.relayed(1));
        world.permit(0, second);
        world.permit(1, first);
        assert_eq!(world.exchange(), 2);
        world
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn bare_allocate(transaction: u32) -> Vec<u8> {
    let mut request = vec![0x00, 0x03, 0x00, 0x08, 0x21, 0x12, 0xa4, 0x42];
    request.extend([0; 8]);
    request.extend(transaction.to_be_bytes());
    request.extend([0x00, 0x19, 0x00, 0x04, 17, 0, 0, 0]);
    request
}

#[test]
fn established_relay_outlives_session_but_new_allocation_is_refused() {
    let mut world = World::connected("outlive", LIMIT_BYTES);
    // 만료됐지만 목록에 남은 세션. 권한 갱신과 할당 갱신을 여러 번 거친다.
    world.advance(3000.0, Some(&World::pairs()));
    assert_eq!(world.exchange(), 2);
    let late = world.add("other");
    assert!(world.devices[late].relayed.is_none());
    assert!(
        world.devices[late].errors[0].contains("403"),
        "{:?}",
        world.devices[late].errors
    );
}

#[test]
fn other_sessions_and_addresses_are_unreachable() {
    let mut world = World::connected("isolation", LIMIT_BYTES);
    let stranger = world.add("other");
    let (cli, home) = (world.relayed(0), world.relayed(1));
    let before = world.relay.counters.relayed_packets;
    for target in [cli, home] {
        world.permit(stranger, target);
        world.send(stranger, target, &WIREGUARD);
        world.send(0, world.relayed(stranger), &WIREGUARD);
    }
    for port in [22, 3478, 3479, 8443, 65535, cli.port()] {
        world.send(0, SocketAddr::from(([203, 0, 113, 1], port)), &WIREGUARD);
    }
    for peer in [
        "127.0.0.1:8443",
        "10.66.0.1:80",
        "169.254.169.254:80",
        "198.51.100.9:53",
    ] {
        world.devices[0].errors.clear();
        world.permit(0, peer.parse().unwrap());
        assert!(world.devices[0].errors[0].contains("403"), "{peer}");
    }
    assert_eq!(world.relay.counters.relayed_packets, before);
    assert!(world.devices[stranger].received.is_empty());
    assert_eq!(world.exchange(), 2);
}

#[test]
fn only_wireguard_and_stun_are_forwarded() {
    let mut world = World::connected("kinds", LIMIT_BYTES);
    let home = world.relayed(1);
    let before = world.devices[1].received.len();
    for data in [
        &b"GET / HTTP/1.1\r\n\r\n"[..],
        &[0x16, 3, 1, 0, 5],
        &[],
        &[4, 0, 0],
    ] {
        world.send(0, home, data);
    }
    assert_eq!(world.devices[1].received.len(), before);
    world.send(0, home, &bare_allocate(1));
    assert_eq!(world.devices[1].received.len(), before + 1);
}

#[test]
fn removed_grant_closes_only_that_session() {
    let mut world = World::connected("revoke", LIMIT_BYTES);
    world.add("other");
    let others = [grant(START + 600.0, &["other", "otherhome"])];
    world.advance(0.5, Some(&others));
    assert_eq!(world.exchange(), 0);
    assert_eq!(world.relay.allocations.len(), 1);
    // 끊긴 쪽이 계속 갱신을 시도해도 돌아오지 않는다.
    world.advance(700.0, Some(&others));
    assert_eq!(world.exchange(), 0);
    let retry = world.add("cli");
    assert!(world.devices[retry].relayed.is_none());
}

#[test]
fn wrong_password_gets_no_allocation() {
    let mut world = World::new("password", LIMIT_BYTES);
    world.add_with_password("cli", "wrong");
    world.add_with_password("nobody", "cli");
    assert!(world.devices.iter().all(|device| device.relayed.is_none()));
    assert!(world.relay.allocations.is_empty());
}

#[test]
fn stale_or_missing_grants_close_after_grace_and_recover() {
    for missing in [false, true] {
        let mut world = World::connected("stale", LIMIT_BYTES);
        if missing {
            fs::remove_file(world.directory.join("grants.json")).unwrap();
        }
        world.advance(59.0, None);
        assert_eq!(world.exchange(), 2, "유예 안");
        world.advance(2.0, None);
        assert_eq!(world.exchange(), 0);
        assert!(world.relay.allocations.is_empty());
        world.advance(0.5, Some(&World::pairs()));
        let again = world.add("cli");
        assert!(world.devices[again].relayed.is_some());
    }
}

#[test]
fn stopped_writer_is_noticed_even_if_wall_clock_stands_still() {
    let mut world = World::connected("clock", LIMIT_BYTES);
    world.now += Duration::from_secs(61);
    let unix = world.unix;
    world.relay.tick(world.now, unix);
    assert!(world.relay.allocations.is_empty());
}

#[test]
fn unreadable_grants_block_at_once() {
    let twice = [
        grant(START + 600.0, &["cli", "home"]),
        grant(START + 600.0, &["cli"]),
    ];
    let good = World::document(START, &World::pairs());
    let mut texts: Vec<Vec<u8>> = [
        String::new(),
        "{}".into(),
        good[..good.len() - 5].into(),
        good.replace("homevpn", "other"),
        good.replacen("\"key\":\"", "\"key\":\"zz", 1),
        World::document(START, &twice),
        World::document(START, &[grant(START, &["cli", "home", "other"])]),
    ]
    .map(String::into_bytes)
    .into();
    texts.push(vec![0xff, 0xfe, 0]); // UTF-8이 아님
    for text in texts {
        let mut world = World::connected("corrupt", LIMIT_BYTES);
        fs::write(world.directory.join("grants.json"), &text).unwrap();
        world.advance(0.5, None);
        assert_eq!(world.exchange(), 0, "{}", text.len());
        let error = world.relay.grants_error.clone().unwrap();
        assert!(KEYS.iter().all(|(_, key)| !error.contains(key)), "{error}");
    }
}

#[test]
fn limit_stops_relay_without_exceeding_it() {
    let limit = 100_000;
    let mut world = World::connected("limit", limit);
    let mut rounds = 0;
    while world.exchange() == 2 {
        rounds += 1;
        assert!(rounds < 1000, "한도가 듣지 않음");
    }
    assert!(
        rounds as u64 * 4 * WIRE_SIZE > limit * 9 / 10,
        "너무 일찍 막음: {rounds}"
    );
    assert!(world.relay.allocations.is_empty());
    let sent = world.sent;
    let replies = world.relay.counters.unsigned_reply_bytes;
    assert!(world.used() >= limit);
    world.exchange();
    world.advance(30.0, Some(&World::pairs()));
    // 소진 뒤에 나가는 것은 인증 전 응답뿐이다.
    let late_replies = world.relay.counters.unsigned_reply_bytes - replies;
    assert_eq!(world.sent - sent, late_replies);
    let refused = world.add("other");
    assert!(world.devices[refused].relayed.is_none());

    // 달이 바뀌면 다시 된다.
    world.unix = 1_798_761_600.0;
    let pairs = [grant(world.unix + 600.0, &["other", "otherhome"])];
    world.advance(0.5, Some(&pairs));
    let next_month = world.add("other");
    assert!(world.devices[next_month].relayed.is_some());
}

#[test]
fn unknown_usage_blocks_and_recovers_when_fixed() {
    let mut world = World::connected("usage", 1_000_000);
    let usage = world.directory.join("usage.json");
    // 임시 파일 자리를 디렉터리로 막아 쓰기를 실패시킨다.
    fs::create_dir(usage.with_extension("tmp")).unwrap();
    for _ in 0..100 {
        world.exchange();
    }
    assert!(world.relay.allocations.is_empty() && world.relay.quota.is_none());
    let error = world.relay.quota_error.clone();
    world.add("other");
    assert!(world.devices[2].relayed.is_none());
    assert_eq!(
        world.relay.quota_error, error,
        "패킷이 와도 오류 표시가 남음"
    );
    fs::remove_dir(usage.with_extension("tmp")).unwrap();
    world.advance(11.0, Some(&World::pairs()));
    let again = world.add("other");
    assert!(world.devices[again].relayed.is_some());
}

#[test]
fn flood_of_unsigned_requests_is_bounded_and_does_not_touch_relay_or_quota() {
    let mut world = World::connected("flood", LIMIT_BYTES);
    let used = world.relay.quota.as_ref().unwrap().used();
    let victim: SocketAddr = "192.0.2.7:9".parse().unwrap();
    let (mut to_victim, mut total, mut relayed) = (0, 0, 0);
    let mut transaction = 0;
    for tenth in 0..100 {
        // 0.1초마다: 한 피해자를 속인 100개와 저마다 다른 출발지 100개
        for index in 0..100u32 {
            transaction += 1;
            let other = SocketAddr::from(([10, (tenth % 250) as u8, index as u8, 1], 5));
            for from in [victim, other] {
                let replies =
                    world
                        .relay
                        .receive(world.now, world.unix, from, &bare_allocate(transaction));
                total += replies.len();
                to_victim += replies.iter().filter(|(to, _)| *to == victim).count();
            }
        }
        relayed += world.exchange();
        world.now += Duration::from_millis(100);
        world.unix += 0.1;
        world.publish(&World::pairs());
        world.relay.tick(world.now, world.unix);
        assert!(world.relay.replies.sources.len() < 500);
    }
    println!("10초 동안 피해자 {to_victim}, 전체 {total}");
    assert!(to_victim <= 10 + 5 * 10, "{to_victim}");
    assert!(total <= 50 + 50 * 10, "{total}");
    assert_eq!(relayed, 200, "맺은 중계는 영향이 없음");
    let after = world.relay.quota.as_ref().unwrap().used();
    assert_eq!(after - used, 200 * 2 * WIRE_SIZE, "폭주는 한도에 넣지 않음");
}

/// 저마다 다른 출발지의 폭주가 전체 상한을 계속 채워도, 맺은 중계는 nonce가 바뀌는 때(600초마다 438)를 넘겨 갱신된다.
#[test]
fn established_relay_refreshes_while_total_replies_are_used_up() {
    let mut world = World::connected("starved", LIMIT_BYTES);
    let mut transaction = 0u32;
    for second in 0..1300u32 {
        for _ in 0..60 {
            transaction += 1;
            let [_, a, b, c] = transaction.to_be_bytes();
            let from = SocketAddr::from(([10, a, b, c], 5));
            world
                .relay
                .receive(world.now, world.unix, from, &bare_allocate(transaction));
        }
        assert!(world.relay.replies.total.tokens < 11.0, "상한이 차지 않음");
        world.advance(1.0, Some(&World::pairs()));
        if second % 100 == 0 {
            assert_eq!(world.exchange(), 2, "{second}초");
        }
    }
    assert_eq!(world.exchange(), 2);
    assert_eq!(world.relay.allocations.len(), 2);
}

#[test]
fn many_devices_behind_one_address_can_connect_at_once() {
    let mut limiter = ReplyLimiter::new(Instant::now());
    let start = limiter.total.updated;
    let source = "198.51.100.1".parse().unwrap();
    // 처음 보내고 0.2초, 그 뒤 두 배씩 기다려 다시 보내는 기기 20대(rtc-turn 클라이언트의 간격)
    let mut waiting = 20;
    let mut at = 0.0;
    let mut wait = 0.2;
    while waiting > 0 {
        assert!(at < 5.0, "직접 연결 대기(5초) 안에 끝나지 않음");
        let now = start + Duration::from_secs_f64(at);
        waiting -= (0..waiting)
            .filter(|_| limiter.allow(source, false, now))
            .count();
        println!("{at:.1}초: 남은 기기 {waiting}");
        at += wait;
        wait *= 2.0;
    }
}

#[test]
fn allocated_device_gets_replies_while_total_is_used_up() {
    let now = Instant::now();
    let mut limiter = ReplyLimiter::new(now);
    for index in 0..100u8 {
        limiter.allow(IpAddr::from([10, 0, 0, index]), false, now);
    }
    let device = "198.51.100.1".parse().unwrap();
    assert!(!limiter.allow(device, false, now));
    assert!(limiter.allow(device, true, now));
    let allowed = (0..100)
        .filter(|_| limiter.allow(device, true, now))
        .count();
    assert_eq!(allowed, 9, "출발지 제한은 받음");
}

#[test]
fn total_rate_is_limited() {
    let mut world = World::connected("rate", LIMIT_BYTES);
    let home = world.relayed(1);
    let mut data = vec![7; 1400];
    data[..4].copy_from_slice(&[4, 0, 0, 0]);
    let before = world.relay.counters.relayed_bytes;
    for _ in 0..1000 {
        // 1초 동안 약 112Mbit/s로 보낸다.
        for _ in 0..10 {
            world.send(0, home, &data);
        }
        world.now += Duration::from_millis(1);
    }
    let relayed = (world.relay.counters.relayed_bytes - before) as f64 * 8.0 / 1e6;
    println!("1초에 {relayed:.1}Mbit");
    assert!((45.0..56.0).contains(&relayed), "{relayed}");
    assert!(world.relay.counters.dropped_rate > 0);
}

#[test]
fn arguments() {
    let required = [
        "--public",
        "203.0.113.1:3479",
        "--grants",
        "g",
        "--usage",
        "u",
    ];
    let (settings, listen) = parse_arguments(&required).unwrap();
    assert_eq!(listen, "0.0.0.0:3479".parse().unwrap());
    assert_eq!(
        (settings.limit_bytes, settings.rate_mbit),
        (LIMIT_BYTES, 50)
    );
    for extra in [
        &["--limit-bytes", "-1"][..],
        &["--limit-bytes"],
        &["--unknown", "1"],
        &["--public", "0.0.0.0:3479"],
        &["--listen", "example.com:1"],
    ] {
        let arguments = [&required[..], extra].concat();
        assert!(parse_arguments(&arguments).is_err(), "{extra:?}");
    }
    assert!(parse_arguments(&required[..4]).is_err());
}
