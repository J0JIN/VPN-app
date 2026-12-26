"""게스트의 pktmon 캡처(pcapng)나 호스트의 VirtualBox nictrace(pcap)에서 게스트가 바깥 NIC로 내보낸 패킷을 분류한다.

  python lab/windows/judge_capture.py [--tunnel | --no-tunnel] <게이트웨이 IP 파일> <캡처> [캡처 ...]
  python lab/windows/judge_capture.py --allow <tcp|udp>:<IP>:<포트|*> [--allow ...] [--stun <IP>:<처음>-<끝>] [--tunnel | --no-tunnel] <캡처> [캡처 ...]
  python lab/windows/judge_capture.py --after <QPC값> <캡처>
  python lab/windows/judge_capture.py --self-test

허용(게이트웨이 UDP 51820, DHCP, NDP, ARP) 밖의 패킷이 있으면 종료 코드 1. 게스트 MAC은 VirtualBox 것(08:00:27)으로 알아본다.
게스트가 내보낸 패킷이 하나도 없거나, 게스트와 상관없는 프레임이 있거나, 파일이 잘렸으면 판정할 수 없으므로 종료 코드 2.
--allow는 게이트웨이 대신 허용할 곳을 준다(집 출구: 제어 서버, STUN, 상대). 이때 서울 게이트웨이로 간 것은 누수다.
--stun은 그 주소의 그 포트 범위로 가는 ICE 연결성 검사(STUN Binding)만 허용한다(차단표의 규칙 homevpn permit home candidates).
--tunnel은 허용한 곳으로 간 WireGuard 패킷이 하나 이상 있어야 통과, --no-tunnel은 WireGuard 패킷도 누수로 센다.
--after를 주면 w3c.ps1이 보낸 값(보낸 시각의 QPC)을 읽어 그보다 늦게 보낸 것이 나갔는지만 본다.
"""

import ipaddress
import struct
import sys
from collections import Counter
from datetime import datetime

GUEST_MAC = bytes.fromhex("080027")


def frames(data):
    """(초 단위 시각, 이더넷 프레임)을 차례로 꺼낸다. pcap은 마이크로초(리틀 엔디언)만 읽는다."""
    if data[:4] == b"\xd4\xc3\xb2\xa1":
        offset = 24
        while offset + 16 <= len(data):
            seconds, micros, captured = struct.unpack_from("<III", data, offset)
            if offset + 16 + captured > len(data):
                break
            yield seconds + micros / 1e6, data[offset + 16 : offset + 16 + captured]
            offset += 16 + captured
        if offset != len(data):
            raise ValueError("파일이 잘렸음")
        return
    if data[:4] != b"\x0a\x0d\x0d\x0a":
        raise ValueError("pcap도 pcapng도 아님")
    offset, order = 0, "<"
    while offset + 12 <= len(data):
        kind = struct.unpack_from("<I", data, offset)[0]
        if kind == 0x0A0D0D0A:
            order = "<" if data[offset + 8 : offset + 12] == b"\x4d\x3c\x2b\x1a" else ">"
        length = struct.unpack_from(order + "I", data, offset + 4)[0]
        if length < 12 or offset + length > len(data):
            raise ValueError(f"잘못된 블록 길이이거나 파일이 잘렸음: {length}")
        if kind == 6:
            high, low, captured = struct.unpack_from(order + "III", data, offset + 12)
            yield ((high << 32) + low) / 1e6, data[offset + 28 : offset + 28 + captured]
        offset += length
    if offset != len(data):
        raise ValueError("파일이 잘렸음")


def classify(frame, permitted):
    """(허용 여부, 설명). permitted는 (프로토콜 번호, 주소, 포트 또는 None) 모음."""
    ethertype, body = struct.unpack_from("!H", frame, 12)[0], frame[14:]
    if ethertype == 0x0806:
        return True, "ARP"
    if ethertype == 0x0800:
        protocol, destination = body[9], ipaddress.ip_address(body[16:20])
        payload = body[(body[0] & 15) * 4 :]
    elif ethertype == 0x86DD:
        protocol, destination, payload = body[6], ipaddress.ip_address(body[24:40]), body[40:]
        if protocol == 0:  # hop-by-hop(MLD)
            protocol, payload = payload[0], payload[(payload[1] + 1) * 8 :]
    else:
        return False, f"ethertype 0x{ethertype:04x}"
    if protocol == 58:
        on_link = destination.is_link_local or destination in ipaddress.ip_network("ff02::/16")
        return payload[0] in (133, 135, 136) and on_link, f"ICMPv6 {payload[0]} {destination}"
    if protocol not in (6, 17):
        return False, f"프로토콜 {protocol} {destination}"
    source_port, port = struct.unpack_from("!HH", payload)
    name = f"{'TCP' if protocol == 6 else 'UDP'} {destination}:{port}"
    if {(protocol, destination, port), (protocol, destination, None)} & permitted:
        wireguard = protocol == 17 and len(payload) >= 12 and payload[8] in (1, 2, 3, 4) and payload[9:12] == bytes(3)
        return True, ("WireGuard " if wireguard else "") + name
    if protocol == 17:
        if (source_port, port) == (68, 67) and destination == ipaddress.ip_address("255.255.255.255"):
            return True, "DHCPv4"
        if (source_port, port) == (546, 547) and destination == ipaddress.ip_address("ff02::1:2"):
            return True, "DHCPv6"
    return False, name


def stamps(data):
    """w3c.ps1이 1.1.1.1로 보낸 ping과 UDP 9번에 넣은 QPC 값."""
    for _, frame in frames(data):
        body = frame[14:]
        if frame[6:9] == GUEST_MAC and frame[12:14] == b"\x08\x00" and body[16:20] == bytes([1, 1, 1, 1]):
            payload = body[(body[0] & 15) * 4 :]
            if body[9] == 1 or (body[9] == 17 and payload[2:4] == b"\x00\x09"):
                yield struct.unpack_from("<q", payload, 8)[0]


def judge_after(after, path):
    values = list(stamps(open(path, "rb").read()))
    late = [value for value in values if value > after]
    gap = (after - max(values)) / 10_000 if values else None
    print(f"{path}: 표시한 패킷 {len(values)}, 차단 적용 뒤에 보낸 것 {len(late)}, 마지막은 적용 {gap} ms 전")
    return 0 if values and not late else 1


def is_raw_ip(frame):
    """이더넷 헤더 없는 IP 패킷. pktmon은 터널 어댑터의 암호화 전 패킷을 바깥 NIC의 것과 같은 캡처에 넣는다."""
    if len(frame) >= 20 and frame[0] >> 4 == 4:
        return struct.unpack_from("!H", frame, 2)[0] == len(frame)
    return len(frame) >= 40 and frame[0] >> 4 == 6 and struct.unpack_from("!H", frame, 4)[0] + 40 == len(frame)


def ice_check(frame):
    """ICE 연결성 검사(STUN Binding의 요청과 응답)면 간 곳(주소, 포트)."""
    body = frame[14:]
    if frame[12:14] != b"\x08\x00" or body[9] != 17:
        return None
    payload = body[(body[0] & 15) * 4 :]
    if payload[8:10] not in (b"\0\1", b"\1\1", b"\1\x11") or payload[12:16] != b"\x21\x12\xa4\x42":
        return None
    return ipaddress.ip_address(body[16:20]), struct.unpack_from("!H", payload, 2)[0]


def judge(data, permitted, tunnel=None, stun=()):
    """(종료 코드, 출력할 줄). tunnel은 True면 permitted로 간 것이 있어야 하고 False면 그것도 누수다."""
    counts, last, received, inner, unknown, passed = Counter(), {}, 0, 0, 0, 0
    for time, frame in frames(data):
        if not any(frame):  # VirtualBox nictrace에 부팅마다 하나 있는 4바이트짜리. 내용이 없다
            continue
        if is_raw_ip(frame):
            if data[:4] == b"\x0a\x0d\x0d\x0a":
                inner += 1
            else:  # nictrace(pcap)에는 바깥 NIC만 있어 나올 수 없다
                unknown += 1
        elif frame[6:9] == GUEST_MAC:
            allowed, name = classify(frame, permitted)
            if not allowed and (check := ice_check(frame)) and any(check[0] == host and check[1] in ports for host, ports in stun):
                allowed, name = True, f"ICE 검사 {name}"
            outside = allowed and name.startswith(("TCP ", "UDP ", "WireGuard "))
            passed += name.startswith("WireGuard ")
            kind = (allowed and not (tunnel is False and outside), name)
            counts[kind] += 1
            last[kind] = time
        elif frame[:3] == GUEST_MAC or frame[0] & 1:  # 게스트에게 온 것과 브로드캐스트, 멀티캐스트
            received += 1
        else:
            unknown += 1
    lines = [f"나간 것 {sum(counts.values())}, 들어온 것 {received}, 터널 안 {inner}, 알 수 없음 {unknown}"]
    for (allowed, name), count in sorted(counts.items()):
        clock = datetime.fromtimestamp(last[allowed, name]).strftime("%H:%M:%S.%f")[:-3]
        lines.append(f"  {'허용' if allowed else '밖  '} {count:4} {name} (마지막 {clock})")
    if any(not allowed for allowed, _ in counts):
        return 1, lines + ["  => 누수"]
    if not counts or unknown or (tunnel is False and inner) or (tunnel and not passed):
        return 2, lines + ["  => 판정 불가"]
    return 0, lines + ["  => 통과"]


def main():
    arguments = sys.argv[1:]
    if arguments == ["--self-test"]:
        return self_test()
    if arguments[:1] == ["--after"]:
        return judge_after(int(arguments[1]), arguments[2])
    permitted, stun = set(), []
    while arguments[:1] == ["--allow"] and len(arguments) > 1:
        protocol, address, port = arguments[1].split(":")
        permitted.add(({"tcp": 6, "udp": 17}[protocol], ipaddress.ip_address(address), None if port == "*" else int(port)))
        arguments = arguments[2:]
    while arguments[:1] == ["--stun"] and len(arguments) > 1:
        address, ports = arguments[1].split(":")
        first, last = map(int, ports.split("-"))
        stun.append((ipaddress.ip_address(address), range(first, last + 1)))
        arguments = arguments[2:]
    tunnel = {"--tunnel": True, "--no-tunnel": False}.get(arguments[0]) if arguments else None
    if tunnel is not None:
        arguments = arguments[1:]
    gateway = ""
    if not permitted and len(arguments) > 1:
        gateway = open(arguments[0]).read().strip()
        permitted = {(17, ipaddress.ip_address(gateway), 51820)}
        arguments = arguments[1:]
    if not arguments or not permitted:
        print(__doc__)
        return 2
    codes = set()
    for path in arguments:
        try:
            code, lines = judge(open(path, "rb").read(), permitted, tunnel, stun)
        except ValueError as error:
            code, lines = 2, [f"판정 불가: {error}"]
        text = "\n".join(lines)
        print(f"== {path}: " + (text.replace(gateway, "<게이트웨이>") if gateway else text))
        codes.add(code)
    return next(code for code in (1, 2, 0) if code in codes)  # 누수를 판정 불가보다 먼저 알린다


def self_test():
    permitted = {(17, ipaddress.ip_address("203.0.113.10"), 51820)}
    guest, router = GUEST_MAC + b"\1\2\3", b"\x52\x54\0\1\2\3"

    def pcap(*packets):
        records = b"".join(struct.pack("<IIII", 1, 0, len(p), len(p)) + p for p in packets)
        return b"\xd4\xc3\xb2\xa1" + bytes(20) + records

    def pcapng(*packets):
        blocks = struct.pack("<IIIHHqI", 0x0A0D0D0A, 28, 0x1A2B3C4D, 1, 0, -1, 28)
        for packet in packets:
            body = packet + bytes(-len(packet) % 4)
            length = 32 + len(body)
            blocks += struct.pack("<IIIIIII", 6, length, 0, 0, 0, len(packet), len(packet)) + body
            blocks += struct.pack("<I", length)
        return blocks

    def udp(destination, port, source=guest, target=router, payload=b"\4\0\0\0"):
        address = ipaddress.ip_address(destination).packed
        header = b"\x45" + bytes(8) + b"\x11" + bytes(6) + address
        return target + source + b"\x08\x00" + header + struct.pack("!HHHH", 5000, port, 8, 0) + payload

    def solicitation(destination):
        header = b"\x60" + bytes(5) + b"\x3a\xff" + bytes(16) + ipaddress.ip_address(destination).packed
        return router + guest + b"\x86\xdd" + header + b"\x87" + bytes(7)

    arp = b"\xff" * 6 + guest + b"\x08\x06" + bytes(28)
    wireguard = udp("203.0.113.10", 51820)
    raw = b"\x45\0\0\x14" + bytes(16)
    for expected, data, tunnel in [
        (2, pcap(), None),
        (2, pcap(udp("1.1.1.1", 53, source=router, target=guest)), None),
        (2, pcap(arp, udp("1.1.1.1", 53, source=router)), None),
        (0, pcap(arp), None),
        (0, pcap(b"\0\0\0\0", arp), None),
        (2, pcap(b"\0\0\0\0"), None),
        (0, pcapng(arp, wireguard, raw), True),
        (2, pcapng(arp, raw), False),
        (2, pcapng(raw), None),
        (2, pcap(arp, raw), None),
        (2, pcap(arp), True),
        (0, pcap(arp, wireguard), True),
        (1, pcap(arp, wireguard), False),
        (1, pcap(arp, udp("1.1.1.1", 53)), None),
        (0, pcap(solicitation("ff02::1:ff00:1")), None),
        (1, pcap(solicitation("2001:db8::1")), None),
        (1, pcap(arp, udp("203.0.113.10", 51821)), None),
    ]:
        code, lines = judge(data, permitted, tunnel)
        assert code == expected, (expected, code, lines)
    any_port = {(17, ipaddress.ip_address("203.0.113.20"), None)}
    assert judge(pcap(udp("203.0.113.20", 40000)), any_port, True)[0] == 0
    assert judge(pcap(udp("203.0.113.20", 40000, payload=b"\0\1\0\0")), any_port, True)[0] == 2  # STUN만으로는 터널이 아니다
    assert judge(pcap(udp("203.0.113.20", 40000), wireguard), any_port, True)[0] == 1
    binding, stun = b"\0\1\0\0\x21\x12\xa4\x42" + bytes(12), [(ipaddress.ip_address("203.0.113.30"), range(49152, 65536))]
    for expected, packet in [
        (0, udp("203.0.113.30", 50000, payload=binding)),
        (1, udp("203.0.113.30", 50000)),
        (1, udp("203.0.113.30", 50000, payload=b"\0\3" + binding[2:])),
        (1, udp("203.0.113.30", 40000, payload=binding)),
        (1, udp("203.0.113.31", 50000, payload=binding)),
    ]:
        assert judge(pcap(arp, packet), permitted, None, stun)[0] == expected
    try:
        judge(pcap(arp)[:-1], permitted)
        raise AssertionError("잘린 파일을 받아들임")
    except ValueError:
        print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
