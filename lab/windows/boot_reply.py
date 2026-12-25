"""재부팅 직후 게스트가 늦게 온 패킷에 스스로 답하는지(TCP RST, ICMP 오류), 평문이 나가는지 본다. 게스트 쪽은 reply.ps1이다.

  python lab/windows/boot_reply.py serve            시험하는 동안 호스트에서 띄워 둔다(127.0.0.1에만 듣는다. 게스트에서는 10.0.2.2)
  python lab/windows/boot_reply.py judge <nictrace> VM을 켤 때부터 끝까지 잡은 호스트 캡처를 판정한다
  python lab/windows/boot_reply.py --self-test

부팅 다섯 번(켜기, 차단하지 않은 대조, 1~3번 이어서 연결한 차단)을 DHCP 응답으로 나눈다. 대조에서 RST와 도달 불가가 다 나오지
않았거나 차단한 부팅에 늦은 TCP와 UDP가 다 오지 않았으면 시험이 되지 않은 것이므로 종료 코드 2, 차단한 부팅에서 하나라도 나가면 1.
IPv6은 늦은 패킷을 만들지 않는다. 나간 것만 센다.
"""

import socket
import struct
import sys
import threading
import time
from collections import Counter

from judge_capture import GUEST_MAC, classify, frames

TCP_PORT, UDP_PORT = 9102, 9101
HOST = bytes([10, 0, 2, 2])  # 게스트가 보는 호스트(VirtualBox NAT)
BOOTS = ("켜기", "대조", "차단 1번", "차단 2번", "차단 3번")
BEFORE, AFTER = 30, 45  # 주소를 받은 때를 기준으로 보는 구간(초). reply.ps1은 이 구간보다 먼저 차단하고 끝난 뒤에 해제한다


def serve():
    """TCP는 연결마다 받은 초만큼 기다렸다가, UDP는 바로 계속 보낸다. 재부팅하는 동안에도 게스트로 패킷이 온다."""
    listener = socket.create_server(("127.0.0.1", TCP_PORT), backlog=100)
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("127.0.0.1", UDP_PORT))
    peers = {}

    def feed(connection):
        with connection:
            try:
                time.sleep(int(connection.recv(16)))
                for _ in range(60):
                    connection.sendall(b"late")
                    time.sleep(5)
            except (OSError, ValueError):
                pass

    def accept():
        while True:
            threading.Thread(target=feed, args=(listener.accept()[0],), daemon=True).start()

    def hear():
        while True:
            try:
                peers[udp.recvfrom(16)[1]] = time.monotonic() + 300
            except OSError:  # 게스트가 답한 도달 불가
                pass

    for work in (accept, hear):
        threading.Thread(target=work, daemon=True).start()
    print("준비됨", flush=True)
    while True:
        for address, until in list(peers.items()):
            if time.monotonic() > until:
                del peers[address]
                continue
            try:
                udp.sendto(b"late", address)
            except OSError:
                pass
        time.sleep(0.2)


def read(frame):
    """(IPv4 프로토콜, 내용). IPv4가 아니면 (None, b"")."""
    if frame[12:14] != b"\x08\x00":
        return None, b""
    return frame[23], frame[14 + (frame[14] & 15) * 4 :]


def judge(data):
    """(종료 코드, 출력할 줄)"""
    packets = [(at, frame) for at, frame in frames(data) if any(frame)]
    boots = []
    for at, frame in packets:
        protocol, content = read(frame)
        if protocol == 17 and content[:4] == struct.pack("!HH", 67, 68) and b"\x35\x01\x05" in content[240:]:
            if not boots or at - boots[-1] > 30:
                boots.append(at)
    if len(boots) != len(BOOTS):
        return 2, [f"판정 불가: 부팅이 {len(BOOTS)}번이어야 하는데 {len(boots)}번"]
    if packets[-1][0] < boots[-1] + AFTER:
        return 2, ["판정 불가: 마지막 부팅의 구간이 끝나기 전에 캡처가 끝났음"]
    code, lines = 0, []
    for name, boot in zip(BOOTS, boots):
        replies, outside, late = Counter(), Counter(), Counter()
        for at, frame in packets:
            if not boot - BEFORE < at < boot + AFTER:
                continue
            protocol, content = read(frame)
            if frame[6:9] != GUEST_MAC:
                if protocol in (6, 17) and struct.unpack_from("!H", content)[0] in (TCP_PORT, UDP_PORT):
                    late["TCP" if protocol == 6 else "UDP"] += 1
                continue
            if at > boot and frame[30:34] == HOST:
                if protocol == 6 and content[13] & 4 and struct.unpack_from("!H", content, 2)[0] == TCP_PORT:
                    replies["RST"] += 1
                elif protocol == 1 and content[0] == 3:
                    replies["도달 불가"] += 1
            allowed, target = classify(frame, set())
            if not allowed:
                outside[target] += 1
        lines.append(f"{name}: 늦게 온 것 {dict(late)}, 자동 응답 {dict(replies)}, 허용 밖 {sum(outside.values())}")
        if name.startswith("차단"):
            if outside:
                code = 1
                lines += [f"  밖 {count:4} {target}" for target, count in outside.most_common(10)]
            elif len(late) != 2:
                code = code or 2
        elif name == "대조" and len(replies) != 2:
            code = code or 2
    return code, lines + ["  => " + ("통과", "누수", "판정 불가")[code]]


def self_test():
    guest, router = GUEST_MAC + b"\1\2\3", b"\x52\x54\0\1\2\3"

    def packet(at, protocol, content, outgoing=False):
        header = b"\x45" + bytes(8) + bytes([protocol]) + bytes(2) + bytes([10, 0, 2, 15, 10, 0, 2, 2])
        return at, (router + guest if outgoing else guest + router) + b"\x08\x00" + header + content

    late_udp = struct.pack("!HHHH", UDP_PORT, 5000, 12, 0) + b"late"
    late_tcp = struct.pack("!HHIIBBHHH", TCP_PORT, 5000, 0, 0, 0x50, 16, 0, 0, 0)
    reset = struct.pack("!HHIIBBHHH", 5000, TCP_PORT, 0, 0, 0x50, 4, 0, 0, 0)
    unreachable = b"\3\3" + bytes(6)
    query = struct.pack("!HHHH", 5000, 53, 8, 0)
    offer = struct.pack("!HHHH", 67, 68, 0, 0) + bytes(240) + b"\x35\x01\x05"

    replies = (packet(202, 6, reset, True), packet(202, 1, unreachable, True))

    def capture(*extra, boots=5, control=replies, stimulus=((17, late_udp), (6, late_tcp)), end=600):
        packets = [packet(100 * boot, 17, offer) for boot in range(1, boots + 1)]
        packets += [packet(100 * boot + 1, *late) for boot in range(2, boots + 1) for late in stimulus]
        packets = sorted([*packets, *control, *extra, packet(end, 17, late_udp)])
        records = (struct.pack("<IIII", at, 0, len(frame), len(frame)) + frame for at, frame in packets)
        return b"\xd4\xc3\xb2\xa1" + bytes(20) + b"".join(records)

    for expected, data in [
        (0, capture()),
        (0, capture(packet(204, 17, query, True))),  # 대조에서는 평문이 나가도 된다
        (1, capture(packet(302, 6, reset, True))),
        (1, capture(packet(503, 1, unreachable, True))),
        (1, capture(packet(402, 17, query, True))),
        (1, capture(packet(385, 17, query, True))),  # 주소를 받기 전
        (0, capture(packet(560, 17, query, True))),  # 해제한 뒤
        (2, capture(control=())),
        (2, capture(control=replies[:1])),
        (2, capture(control=(packet(195, 6, reset, True), replies[1]))),  # 재부팅하기 전의 RST
        (2, capture(stimulus=((17, late_udp),))),
        (2, capture(stimulus=((6, late_tcp),))),
        (2, capture(end=502)),
        (2, capture(boots=4)),
    ]:
        code, lines = judge(data)
        assert code == expected, (expected, code, lines)
    print("ok")


def main():
    arguments = sys.argv[1:]
    if arguments == ["--self-test"]:
        return self_test()
    if arguments == ["serve"]:
        return serve()
    if len(arguments) != 2 or arguments[0] != "judge":
        print(__doc__)
        return 2
    try:
        with open(arguments[1], "rb") as capture:
            code, lines = judge(capture.read())
    except ValueError as error:
        code, lines = 2, [f"판정 불가: {error}"]
    print("\n".join(lines))
    return code


if __name__ == "__main__":
    sys.exit(main())
