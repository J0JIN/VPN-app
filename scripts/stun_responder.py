"""서울 서버의 최소 STUN 응답기: RFC 5389 Binding 요청에 요청자의 바깥 주소(XOR-MAPPED-ADDRESS)만 돌려준다. 표준 라이브러리만 쓴다.

  stun_responder.py [--listen 0.0.0.0:3478] [--per-second 200]

반사 공격에 쓰이지 않게:
- 응답은 XOR-MAPPED-ADDRESS 하나뿐인 32바이트다. 가장 작은 요청(20바이트)의 1.6배를 넘지 않는다.
- 매직 쿠키, 길이 필드, 4바이트 정렬이 맞는 Binding 요청에만 답한다. 옛 RFC 3489 형식, 응답, 지시, 그 밖의 UDP는 버린다.
- 응답은 요청이 온 주소로만 보낸다(CHANGE-REQUEST 등 속성은 읽지 않는다).
- 응답기 전체의 초당 응답 수에 상한을 둔다. 출발지별 제한은 nft(scripts/stun-firewall.nft)가 한다.
"""
import argparse
import socket
import struct
import time

MAGIC_COOKIE = 0x2112A442
BINDING_REQUEST, BINDING_SUCCESS = 0x0001, 0x0101
XOR_MAPPED_ADDRESS = 0x0020
HEADER = struct.Struct("!HHI12s")
MAX_DATAGRAM = 548
# 1바이트 더 받는다: 더 긴 요청은 549바이트로 잘려 길이가 4의 배수가 아니게 되므로 버려진다


def response(request, address):
    """올바른 Binding 요청이면 응답 바이트, 아니면 None."""
    if len(request) < HEADER.size:
        return None
    message_type, length, cookie, transaction = HEADER.unpack_from(request)
    if message_type != BINDING_REQUEST or cookie != MAGIC_COOKIE or length != len(request) - HEADER.size or length % 4:
        return None
    host, port = address
    attribute = struct.pack("!HHBBHI", XOR_MAPPED_ADDRESS, 8, 0, 1, port ^ (MAGIC_COOKIE >> 16),
                            struct.unpack("!I", socket.inet_aton(host))[0] ^ MAGIC_COOKIE)
    return HEADER.pack(BINDING_SUCCESS, len(attribute), MAGIC_COOKIE, transaction) + attribute


class Budget:
    """1초 창마다 응답 수를 센다."""

    def __init__(self, per_second, clock=time.monotonic):
        self.per_second, self.clock = per_second, clock
        self.window_start, self.count = clock(), 0

    def allow(self):
        now = self.clock()
        if now - self.window_start >= 1:
            self.window_start, self.count = now, 0
        if self.count >= self.per_second:
            return False
        self.count += 1
        return True


def serve(sock, budget):
    while True:
        try:
            request, address = sock.recvfrom(MAX_DATAGRAM + 1)
            answer = response(request, address)
            if answer and budget.allow():
                sock.sendto(answer, address)
        except OSError:  # ICMP로 돌아온 오류 등. 한 요청의 실패로 응답기를 멈추지 않는다
            continue


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--listen", default="0.0.0.0:3478")
    parser.add_argument("--per-second", type=int, default=200)
    args = parser.parse_args()
    host, port = args.listen.rsplit(":", 1)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((host, int(port)))
    serve(sock, Budget(args.per_second))


if __name__ == "__main__":
    main()
