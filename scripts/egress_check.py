"""송신 IP 확인 엔드포인트: 터널 안 클라이언트에게 게이트웨이의 송신 공인 IPv4를 돌려준다. 표준 라이브러리만 쓴다.

  egress_check.py <터널 주소[/접두사]> <포트> [메타데이터 주소]

공인 IP는 인스턴스 메타데이터(IMDSv2)에서 읽는다. 하이퍼바이저가 주는 링크 로컬 값이라 인터넷을 거치지 않는다.
읽은 값은 CACHE_SECONDS 동안 쓴다. 다시 읽다가 실패하면 503으로 답한다(옛 값으로 답하지 않는다). 클라이언트는 BLOCKED가 된다.
응답 형식은 lab/exit_servers.py의 확인 서버와 같다(HTTP/1.0 200, 본문 "IPv4\\n"). 요청자 정보는 싣지 않는다.
"""
import http.client
import ipaddress
import sys
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

METADATA = "http://169.254.169.254"
CACHE_SECONDS = 60
TIMEOUT = 2  # 수신 한 번마다의 제한. 느린 연결은 자기 스레드만 붙잡는다
# 클라이언트는 시도마다 최대 2초를 기다린다. 메타데이터가 늦으면 그 안에 503을 줘야 원인이 보인다.
METADATA_TIMEOUT = 0.5


def read_public_ipv4(metadata):
    token_request = urllib.request.Request(f"{metadata}/latest/api/token", method="PUT",
                                           headers={"X-aws-ec2-metadata-token-ttl-seconds": "60"})
    # 메타데이터 응답을 프록시 환경 변수로 돌리지 않는다.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(token_request, timeout=METADATA_TIMEOUT) as response:
        token = response.read().decode()
    address_request = urllib.request.Request(f"{metadata}/latest/meta-data/public-ipv4",
                                             headers={"X-aws-ec2-metadata-token": token})
    with opener.open(address_request, timeout=METADATA_TIMEOUT) as response:
        return str(ipaddress.IPv4Address(response.read(64).decode().strip()))


class PublicAddress:
    def __init__(self, metadata):
        self.metadata, self.value, self.read_at, self.lock = metadata, None, 0.0, threading.Lock()

    def get(self):
        with self.lock:
            if self.value is None or time.monotonic() - self.read_at >= CACHE_SECONDS:
                try:
                    self.value, self.read_at = read_public_ipv4(self.metadata), time.monotonic()
                except (OSError, ValueError, http.client.HTTPException) as error:
                    self.value = None
                    log(f"메타데이터 조회 실패: {type(error).__name__}")
            return self.value


def log(message):
    print(message, file=sys.stderr, flush=True)


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        # 기본 동작은 요청자 주소와 traceback을 남긴다. 예외 종류만 남긴다.
        log(f"요청 처리 실패: {sys.exc_info()[0].__name__}")


def serve(listen, port, metadata=METADATA):
    public_address = PublicAddress(metadata)

    class Handler(BaseHTTPRequestHandler):
        timeout = TIMEOUT
        server_version, sys_version = "homevpn", ""  # 응답 헤더에 파이썬 버전을 싣지 않는다

        def do_GET(self):
            address = public_address.get()
            body = (address + "\n").encode() if address else b"unknown\n"
            self.send_response(200 if address else 503)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):  # 요청자 주소를 남기지 않는다
            pass

    return Server((listen.split("/")[0], int(port)), Handler)


if __name__ == "__main__":
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    serve(*sys.argv[1:]).serve_forever()
