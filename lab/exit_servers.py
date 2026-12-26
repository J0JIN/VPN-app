"""M1 실험망의 보조 서버. 표준 라이브러리만 쓴다.

  http <포트> <로그 파일>             접속자의 출발지 IP를 본문으로 돌려준다(IPv4, IPv6 모두)
  fixed <주소> <포트> <IPv4>            늘 같은 IP를 본문으로 돌려준다. 게이트웨이의 터널 안 송신 IP 엔드포인트 역할
  dns <주소> <이름> <IPv4> <로그 파일>   <이름>의 A 질의에만 답한다. 질의마다 출발지를 기록한다
  capture <인터페이스> <출력 파일> <준비 표시 파일>
                                      나가는 패킷의 헤더 요약. tcpdump는 사용자 네임스페이스에서
                                      권한 내려놓기(initgroups)가 막혀 쓸 수 없어 직접 잡는다
"""
import errno
import signal
import socket
import struct
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def serve_http(port, log_path):
    # 요청을 하나씩 처리하면, 경로가 끊겨 닫히지 않은 연결 하나가 서버를 영영 멈춘다.
    class DualStackServer(ThreadingHTTPServer):
        address_family = socket.AF_INET6

        def server_bind(self):
            self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0)
            super().server_bind()

    class EchoSource(BaseHTTPRequestHandler):
        def do_GET(self):
            source = self.client_address[0].removeprefix("::ffff:")
            with open(log_path, "a") as log:
                log.write(source + "\n")
            body = (source + "\n").encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    DualStackServer(("::", int(port)), EchoSource).serve_forever()


def serve_fixed(address, port, answer):
    class Fixed(BaseHTTPRequestHandler):
        def do_GET(self):
            body = (answer + "\n").encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    ThreadingHTTPServer((address, int(port)), Fixed).serve_forever()


def serve_dns(address, name, answer, log_path):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((address, 53))
    wanted = name.lower().rstrip(".")
    while True:
        query, source = sock.recvfrom(512)
        if len(query) < 12:
            continue
        labels, offset = [], 12
        while offset < len(query) and query[offset]:
            length = query[offset]
            labels.append(query[offset + 1:offset + 1 + length].decode(errors="replace"))
            offset += 1 + length
        question_end = offset + 5
        if question_end > len(query):
            continue
        qname = ".".join(labels).lower()
        qtype = struct.unpack("!H", query[offset + 1:offset + 3])[0]
        with open(log_path, "a") as log:
            log.write(f"{source[0]} {qname} {qtype}\n")
        found = qname == wanted and qtype == 1
        flags = 0x8180 if qname == wanted else 0x8183  # NOERROR / NXDOMAIN, 재귀 가능
        header = query[:2] + struct.pack("!HHHHH", flags, 1, 1 if found else 0, 0, 0)
        reply = header + query[12:question_end]
        if found:
            reply += struct.pack("!HHHLH", 0xC00C, 1, 1, 60, 4) + socket.inet_aton(answer)
        sock.sendto(reply, source)


def describe(frame):
    """이더넷 프레임 헤더 요약. 본문은 기록하지 않는다."""
    ethertype = struct.unpack("!H", frame[12:14])[0]
    if ethertype == 0x0806:
        return "arp"
    if ethertype == 0x0800:
        header_length = (frame[14] & 0x0F) * 4
        protocol, source, destination = frame[23], frame[26:30], frame[30:34]
        transport = frame[14 + header_length:]
        family, addresses = "ipv4", (socket.inet_ntop(socket.AF_INET, source), socket.inet_ntop(socket.AF_INET, destination))
    elif ethertype == 0x86DD:
        protocol, transport = frame[20], frame[54:]
        family, addresses = "ipv6", (socket.inet_ntop(socket.AF_INET6, frame[22:38]), socket.inet_ntop(socket.AF_INET6, frame[38:54]))
    else:
        return f"other 0x{ethertype:04x}"
    name = {1: "icmp", 6: "tcp", 17: "udp", 58: "icmp6"}.get(protocol, f"proto{protocol}")
    if name in ("tcp", "udp") and len(transport) >= 4:
        source_port, destination_port = struct.unpack("!HH", transport[:4])
        return f"{family} {name} {addresses[0]} {source_port} {addresses[1]} {destination_port}"
    return f"{family} {name} {addresses[0]} - {addresses[1]} -"


def capture(interface, out_path, ready_path):
    """인터페이스에서 나가는 패킷의 헤더 요약을 한 줄씩 남긴다. SIGTERM이나 SIGINT로 끝낸다."""
    sock = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(0x0003))
    sock.bind((interface, 0))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with open(out_path, "w") as out:
        open(ready_path, "w").close()
        try:
            while True:
                try:
                    frame, address = sock.recvfrom(65535)
                except OSError as error:  # 인터페이스가 내려가면 한 번 난다. 다시 올라오면 커널이 이어서 준다
                    if error.errno != errno.ENETDOWN:
                        raise
                    continue
                if address[2] == socket.PACKET_OUTGOING:
                    out.write(describe(frame) + "\n")
                    out.flush()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    if sys.argv[1] == "http":
        serve_http(*sys.argv[2:4])
    elif sys.argv[1] == "fixed":
        serve_fixed(*sys.argv[2:5])
    elif sys.argv[1] == "dns":
        serve_dns(*sys.argv[2:6])
    elif sys.argv[1] == "capture":
        capture(*sys.argv[2:5])
    else:
        sys.exit(__doc__)
