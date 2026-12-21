"""lab-measure가 네임스페이스 안에서 돌리는 송수신 도구(iperf3 대신). 송수신은 표준 라이브러리만, WireGuard 설정은 pyroute2를 쓴다.

결과는 표준 출력에 JSON 한 줄로 쓴다.
"""
import argparse
import json
import select
import socket
import statistics
import struct
import sys
import time

PROBE_HEADER = struct.Struct("!IQ")  # 순번, 보낸 시각(ns)


def udp_sink(args):
    """첫 패킷 뒤 idle초 동안 아무것도 오지 않으면 끝낸다."""
    udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp_socket.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    udp_socket.bind(("0.0.0.0", args.port))
    print(json.dumps({"ready": True}), flush=True)
    udp_socket.settimeout(args.wait)
    packets = total_bytes = 0
    first = last = None
    try:
        while True:
            data = udp_socket.recv(65535)
            last = time.monotonic()
            if first is None:
                first = last
                udp_socket.settimeout(args.idle)
            packets += 1
            total_bytes += len(data)
    except socket.timeout:
        pass
    seconds = (last - first) if packets > 1 else 0.0
    print(json.dumps({"packets": packets, "bytes": total_bytes, "seconds": round(seconds, 4)}))


def udp_blast(args):
    """rate가 0이면 할 수 있는 만큼 보낸다."""
    udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    payload = b"\xa5" * args.size
    sent = errors = 0
    start = time.monotonic()
    deadline = start + args.seconds
    interval = 1.0 / args.rate if args.rate else 0.0
    next_send = start
    while (now := time.monotonic()) < deadline:
        if interval:
            if now < next_send:
                time.sleep(next_send - now)
            next_send += interval
        try:
            udp_socket.sendto(payload, (args.host, args.port))
            sent += 1
        except OSError:  # 송신 큐가 차면 ENOBUFS
            errors += 1
    print(json.dumps({"sent": sent, "send_errors": errors, "seconds": round(time.monotonic() - start, 4)}))


def tcp_sink(args):
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind(("0.0.0.0", args.port))
    server.listen(1)
    print(json.dumps({"ready": True}), flush=True)
    server.settimeout(args.wait)
    connection, _ = server.accept()
    total_bytes = 0
    first = last = None
    while data := connection.recv(1 << 18):
        last = time.monotonic()
        first = first or last
        total_bytes += len(data)
    seconds = (last - first) if first else 0.0
    print(json.dumps({"bytes": total_bytes, "seconds": round(seconds, 4)}))


def tcp_send(args):
    connection = socket.create_connection((args.host, args.port), timeout=5)
    chunk = b"\x5a" * (1 << 17)
    deadline = time.monotonic() + args.seconds
    total_bytes = 0
    while time.monotonic() < deadline:
        connection.sendall(chunk)
        total_bytes += len(chunk)
    connection.close()
    print(json.dumps({"bytes": total_bytes}))


def udp_echo(args):
    udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp_socket.bind(("0.0.0.0", args.port))
    print(json.dumps({"ready": True}), flush=True)
    while True:
        data, address = udp_socket.recvfrom(65535)
        udp_socket.sendto(data, address)


def udp_probe(args):
    """게임 트래픽 흉내: 작은 데이터그램을 일정 간격으로 보내고 에코의 왕복 시간을 잰다."""
    udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp_socket.connect((args.host, args.port))
    udp_socket.setblocking(False)
    padding = b"\0" * (args.size - PROBE_HEADER.size)
    rtts = {}
    interval = 1.0 / args.rate
    start = time.monotonic()
    sequence = 0
    finish = None
    while True:
        now = time.monotonic()
        if sequence < args.count and now >= start + sequence * interval:
            udp_socket.send(PROBE_HEADER.pack(sequence, time.monotonic_ns()) + padding)
            sequence += 1
            if sequence == args.count:
                finish = now + 1.0  # 늦게 오는 에코를 1초 더 기다린다
            continue
        wake = finish if finish else start + sequence * interval
        if finish and now >= finish:
            break
        if select.select([udp_socket], [], [], max(0.0, wake - now))[0]:
            data = udp_socket.recv(65535)
            received_sequence, sent_ns = PROBE_HEADER.unpack_from(data)
            rtts[received_sequence] = (time.monotonic_ns() - sent_ns) / 1e6
    print(json.dumps(summarize(rtts, args.count)))


def summarize(rtts_by_sequence, count):
    ordered = [rtts_by_sequence[sequence] for sequence in sorted(rtts_by_sequence)]
    result = {"sent": count, "received": len(ordered)}
    if len(ordered) < 2:
        return result
    ranked = sorted(ordered)
    # 지터: 연속한 두 왕복 시간 차이의 평균(RFC 3550의 평활 없이)
    jitter = statistics.mean(abs(b - a) for a, b in zip(ordered, ordered[1:]))
    result.update({
        "median_ms": round(statistics.median(ranked), 4),
        "p95_ms": round(ranked[int(len(ranked) * 0.95) - 1], 4),
        "p99_ms": round(ranked[int(len(ranked) * 0.99) - 1], 4),
        "max_ms": round(ranked[-1], 4),
        "jitter_ms": round(jitter, 4),
    })
    return result


def udp_bind(args):
    """다른 프로세스가 포트를 잡거나(squat) 데이터그램을 보내는 상황을 만든다."""
    udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    for option in args.option:
        udp_socket.setsockopt(socket.SOL_SOCKET, getattr(socket, option), 1)
    try:
        udp_socket.bind((args.host, args.port))
    except OSError as error:
        print(json.dumps({"bound": False, "error": str(error)}))
        return
    print(json.dumps({"bound": True}), flush=True)
    udp_socket.settimeout(args.seconds)
    received = []
    try:
        while True:
            data, address = udp_socket.recvfrom(65535)
            received.append([len(data), list(address)])
    except socket.timeout:
        pass
    print(json.dumps({"received": received}))


def udp_send(args):
    udp_socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    for _ in range(args.count):
        udp_socket.sendto(bytes.fromhex(args.hex), (args.host, args.port))
    print(json.dumps({"sent": args.count, "from": list(udp_socket.getsockname())}))


def raw_spoof(args):
    """출발지를 127.0.0.1:<src-port>로 꾸민 UDP. CAP_NET_RAW가 있어야 한다."""
    try:
        raw_socket = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
    except OSError as error:
        print(json.dumps({"sent": 0, "error": str(error)}))
        return
    payload = bytes.fromhex(args.hex)
    udp = struct.pack("!HHHH", args.src_port, args.port, 8 + len(payload), 0) + payload  # IPv4는 체크섬 0 허용
    loopback = socket.inet_aton("127.0.0.1")
    ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(udp), 0, 0, 64, socket.IPPROTO_UDP, 0, loopback, loopback)
    for _ in range(args.count):
        raw_socket.sendto(ip + udp, ("127.0.0.1", 0))
    print(json.dumps({"sent": args.count}))


def wg_direct(args):
    """어댑터 없이 상대 공용 주소로 바로 맺는 비교용 WireGuard 인터페이스."""
    import subprocess
    from pyroute2 import WireGuard
    subprocess.run(["ip", "link", "add", args.interface, "type", "wireguard"], check=True)
    with WireGuard() as wireguard:
        wireguard.set(args.interface, private_key=open(args.key).read().strip(), listen_port=args.listen_port, peer={
            "public_key": args.peer_pubkey, "endpoint_addr": args.endpoint, "endpoint_port": args.listen_port,
            "allowed_ips": [args.peer_ip + "/32"]})
    subprocess.run(["ip", "addr", "add", args.address, "dev", args.interface], check=True)
    subprocess.run(["ip", "link", "set", args.interface, "up"], check=True)


def wg_endpoint(args):
    from pyroute2 import WireGuard
    with WireGuard() as wireguard:
        peer = wireguard.info(args.interface)[0].get("WGDEVICE_A_PEERS")[0]
    endpoint = peer.get("WGPEER_A_ENDPOINT")
    print(json.dumps({"endpoint": [endpoint["addr"], endpoint["port"]] if endpoint else None,
                      "rx_bytes": peer.get("WGPEER_A_RX_BYTES"), "tx_bytes": peer.get("WGPEER_A_TX_BYTES")}))


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)

    def command(function, *arguments):
        subparser = commands.add_parser(function.__name__.replace("_", "-"))
        subparser.set_defaults(function=function)
        for name, kind, default in arguments:
            subparser.add_argument("--" + name, type=kind, default=default, required=default is None)
        return subparser

    host, port = ("host", str, None), ("port", int, None)
    command(udp_sink, port, ("wait", float, 30.0), ("idle", float, 1.0))
    command(udp_blast, host, port, ("size", int, None), ("seconds", float, None), ("rate", float, 0.0))
    command(tcp_sink, port, ("wait", float, 30.0))
    command(tcp_send, host, port, ("seconds", float, None))
    command(udp_echo, port)
    command(udp_probe, host, port, ("size", int, None), ("rate", float, None), ("count", int, None))
    command(udp_bind, host, port, ("seconds", float, None)).add_argument("--option", action="append", default=[])
    command(udp_send, host, port, ("hex", str, None), ("count", int, 1))
    command(raw_spoof, port, ("src-port", int, None), ("hex", str, None), ("count", int, 1))
    command(wg_direct, ("interface", str, None), ("key", str, None), ("peer-pubkey", str, None),
            ("endpoint", str, None), ("listen-port", int, None), ("address", str, None), ("peer-ip", str, None))
    command(wg_endpoint, ("interface", str, None))
    args = parser.parse_args()
    args.function(args)


if __name__ == "__main__":
    sys.exit(main())
