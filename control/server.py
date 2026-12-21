"""제어 서버: TLS 1.3 상호 인증 위의 HTTP JSON API. 관리 명령은 없다(control.admin).

  POST /sessions               {"peer": 이름[, "fresh": true]}  세션 발급 또는 활성 세션 반환. fresh면 늘 새로 발급
  GET  /peers/<이름>           쌍 승인 확인과 활성 세션 ID. 세션을 만들지 않는다
  PUT  /sessions/<id>/offer    {"ufrag", "pwd", "candidates"}
  GET  /sessions/<id>/offer    상대 후보, 없으면 null
  GET  /stats                  발급·만료·거부 수

로그에는 기기 이름, 동작, 세션 ID 앞 8자, 상태 코드, 후보 개수만 남긴다.
Home Agent가 2초마다 부르는 peer_status는 거부될 때만 남긴다(성공을 다 남기면 하루 4만 줄이 넘는다).
"""
import argparse
import hashlib
import json
import re
import socket
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from control.store import Rejected, RateLimiter, Store

MAX_BODY = 16 * 1024
IO_TIMEOUT = 5.0  # 수신 한 번마다의 유휴 제한
CONNECTION_DEADLINE = 10.0  # 핸드셰이크부터 응답까지 연결 하나의 전체 마감
MAX_CONNECTIONS = 64
OFFER_PATH = re.compile(r"^/sessions/([A-Za-z0-9_-]{1,64})/offer$")
PEER_PATH = re.compile(r"^/peers/([A-Za-z0-9_.-]{1,64})$")


def log(**fields):
    print(time.strftime("%Y-%m-%dT%H:%M:%S"), " ".join(f"{key}={value}" for key, value in fields.items()),
          file=sys.stderr, flush=True)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"  # 요청마다 연결을 닫는다. 인증서 검사도 연결마다 다시 한다.

    def log_message(self, format, *args):  # 기본 로그는 요청 줄 전체(세션 ID)를 남기므로 쓰지 않는다
        pass

    def send_json(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def read_body(self):
        """본문을 인증보다 먼저 읽는다. 읽지 않은 채 거부 응답 뒤 닫으면 TCP RST로 응답이 사라진다."""
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            raise Rejected("bad_request", 400) from None
        if not 0 <= length <= MAX_BODY:
            raise Rejected("bad_request", 413)
        return self.rfile.read(length).decode("utf-8", "replace")

    @staticmethod
    def parse_json(raw):
        try:
            return json.loads(raw)
        except (ValueError, RecursionError):  # RecursionError: 깊게 중첩된 JSON
            raise Rejected("bad_request", 400) from None

    def handle_request(self, method):
        store, limiter = self.server.store, self.server.limiter
        device, operation, session_id, fields = "-", f"{method} ?", None, {}
        try:
            raw = self.read_body()
            cert = self.connection.getpeercert(binary_form=True)
            device = store.authenticate(hashlib.sha256(cert).hexdigest())
            limiter.check(device)
            match = OFFER_PATH.match(self.path)
            peer_match = PEER_PATH.match(self.path)
            if method == "POST" and self.path == "/sessions":
                operation = "open_session"
                body = self.parse_json(raw)
                if (not isinstance(body, dict) or not isinstance(body.get("peer"), str)
                        or not isinstance(body.get("fresh", False), bool)):
                    raise Rejected("bad_request", 400)
                result = store.open_session(device, body["peer"], fresh=body.get("fresh", False))
                session_id = result["session"]
            elif peer_match and method == "GET":
                operation = "peer_status"
                result = store.peer_status(device, peer_match.group(1))
            elif match and method == "PUT":
                operation, session_id = "put_offer", match.group(1)
                offer = self.parse_json(raw)
                store.put_offer(device, session_id, raw, offer)
                fields["candidates"] = len(offer["candidates"])
                result = {"ok": True}
            elif match and method == "GET":
                operation, session_id = "get_offer", match.group(1)
                offer = store.get_offer(device, session_id)
                result = {"offer": offer and json.loads(offer)}
                fields["found"] = offer is not None
            elif method == "GET" and self.path == "/stats":
                operation = "stats"
                result = store.stats()
            else:
                raise Rejected("not_found", 404)
            status = 200
        except Rejected as rejected:
            store.reject(rejected.reason)
            status, result = rejected.status, {"error": rejected.reason}
            fields["reason"] = rejected.reason
        except Exception as error:  # 예상하지 못한 오류(DB 오류 등)도 응답하고, 종류만 남긴다
            status, result = 500, {"error": "internal_error"}
            fields["error"] = type(error).__name__
        if not (operation == "peer_status" and status == 200):
            log(device=device, op=operation, session=(session_id or "-")[:8], status=status, **fields)
        self.send_json(status, result)

    def do_GET(self):
        self.handle_request("GET")

    def do_POST(self):
        self.handle_request("POST")

    def do_PUT(self):
        self.handle_request("PUT")


class ControlServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, address, store, context, limiter=None, max_connections=MAX_CONNECTIONS):
        super().__init__(address, Handler)
        self.store, self.context = store, context
        self.limiter = limiter or RateLimiter()
        # 인증 전 연결은 빈도 제한이 듣지 않으므로 동시 연결 수로 스레드 수를 묶는다
        self.connection_slots = threading.BoundedSemaphore(max_connections)

    def process_request(self, request, client_address):
        if not self.connection_slots.acquire(blocking=False):
            self.store.reject("too_many_connections")
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, client_address)
        except BaseException:
            self.connection_slots.release()
            raise

    def process_request_thread(self, request, client_address):
        try:
            super().process_request_thread(request, client_address)
        finally:
            self.connection_slots.release()

    def finish_request(self, request, client_address):
        # settimeout은 수신 한 번마다의 유휴 제한이라, 조금씩 보내는 연결은 연결 전체 마감으로 끊는다
        request.settimeout(IO_TIMEOUT)
        # wrap_socket은 원래 소켓을 분리하므로, 핸드셰이크 전에 감싸 두고 마감은 TLS 소켓을 닫는다
        tls = self.context.wrap_socket(request, server_side=True, do_handshake_on_connect=False)

        def shut_down():
            try:
                tls.shutdown(socket.SHUT_RDWR)
            except OSError:  # 이미 닫힘
                pass
        deadline = threading.Timer(CONNECTION_DEADLINE, shut_down)
        deadline.start()
        try:
            # TLS 핸드셰이크를 accept 스레드가 아니라 요청 스레드에서 한다. 느린 클라이언트가 accept를 막지 못한다.
            tls.do_handshake()
        except (ssl.SSLError, OSError) as error:
            # TLS 없는 접속, CA가 서명하지 않은 인증서, 인증서 없음이 여기서 끝난다
            deadline.cancel()
            tls.close()
            self.store.reject("tls_handshake_failed")
            log(device="-", op="tls", status="rejected", error=type(error).__name__)
            return
        try:
            super().finish_request(tls, client_address)
        except OSError:  # 요청 중 시간 초과, 마감, 연결 끊김
            pass
        finally:
            deadline.cancel()
            tls.close()

    def handle_error(self, request, client_address):
        # 기본 동작은 접속 주소와 traceback을 남긴다. 로그 정책에 맞게 예외 종류만 남긴다.
        log(device="-", op="error", error=sys.exc_info()[0].__name__)


def tls_context(cert, key, ca):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.verify_mode = ssl.CERT_REQUIRED
    context.load_cert_chain(cert, key)
    context.load_verify_locations(ca)
    return context


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", required=True, help="control.admin init이 만든 디렉터리")
    parser.add_argument("--listen", default="0.0.0.0")
    parser.add_argument("--port", type=int, default=8443)
    parser.add_argument("--session-ttl", type=float, default=600.0)
    args = parser.parse_args()
    store = Store(f"{args.dir}/control.db", session_ttl=args.session_ttl)
    context = tls_context(f"{args.dir}/server.pem", f"{args.dir}/server.key", f"{args.dir}/ca.pem")
    server = ControlServer((args.listen, args.port), store, context)
    log(op="listen", port=args.port)
    server.serve_forever()


if __name__ == "__main__":
    main()
