"""송신 IP 확인 엔드포인트(scripts/egress_check.py)를 가짜 메타데이터 서버로 시험한다."""
import importlib.util
import pathlib
import threading
import time
import unittest
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

spec = importlib.util.spec_from_file_location(
    "egress_check", pathlib.Path(__file__).parent.parent / "scripts" / "egress_check.py")
egress_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(egress_check)


class FakeMetadata(BaseHTTPRequestHandler):
    answer = "203.0.113.10"  # None이면 503(조회 실패)

    def do_PUT(self):
        self.reply(200, "token" if self.path == "/latest/api/token" else None)

    def do_GET(self):
        self.reply(200, FakeMetadata.answer if self.headers.get("X-aws-ec2-metadata-token") == "token" else None)

    def reply(self, status, body):
        data = (body or "").encode()
        self.send_response(status if body is not None else 503)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def start(server):
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class EgressCheckTest(unittest.TestCase):
    def setUp(self):
        FakeMetadata.answer = "203.0.113.10"
        self.metadata = start(HTTPServer(("127.0.0.1", 0), FakeMetadata))
        # 느린 메타데이터 시험에서는 엔드포인트가 먼저 끊으므로 가짜 서버의 쓰기 실패(BrokenPipe)를 찍지 않는다.
        self.metadata.handle_error = lambda *args: None
        self.endpoint = start(egress_check.serve(
            "127.0.0.1/24", 0, f"http://127.0.0.1:{self.metadata.server_port}"))
        self.url = f"http://127.0.0.1:{self.endpoint.server_port}/"

    def tearDown(self):
        for server in (self.endpoint, self.metadata):
            server.shutdown()
            server.server_close()

    def fetch(self):
        try:
            with urllib.request.urlopen(self.url, timeout=5) as response:
                return response.status, response.read().decode(), response.version
        except urllib.error.HTTPError as error:
            return error.code, error.read().decode(), None

    def test_answers_public_address_like_lab_check_server(self):
        status, body, version = self.fetch()
        # 클라이언트(net.rs)는 HTTP/1.0 또는 1.1의 200과 IPv4만 담은 본문을 받는다
        self.assertEqual((status, body, version), (200, "203.0.113.10\n", 10))

    def test_unknown_address_is_503(self):
        FakeMetadata.answer = None
        self.assertEqual(self.fetch()[0], 503)

    def test_non_ipv4_metadata_is_503(self):
        FakeMetadata.answer = "<html>"
        self.assertEqual(self.fetch()[0], 503)

    def test_slow_metadata_answers_503_within_client_attempt(self):
        FakeMetadata.answer = "203.0.113.10"
        egress_check.METADATA_TIMEOUT, saved = 0.2, egress_check.METADATA_TIMEOUT
        original = FakeMetadata.do_PUT
        FakeMetadata.do_PUT = lambda handler: time.sleep(1) or original(handler)
        try:
            started = time.monotonic()
            self.assertEqual(self.fetch()[0], 503)
            self.assertLess(time.monotonic() - started, 1)
        finally:
            FakeMetadata.do_PUT = original
            egress_check.METADATA_TIMEOUT = saved

    def test_cached_value_does_not_query_metadata_again(self):
        self.assertEqual(self.fetch()[0], 200)
        FakeMetadata.answer = None
        self.assertEqual(self.fetch(), (200, "203.0.113.10\n", 10))

    def test_failure_after_success_does_not_keep_old_value(self):
        self.assertEqual(self.fetch()[0], 200)
        FakeMetadata.answer = None
        egress_check.CACHE_SECONDS, saved = 0, egress_check.CACHE_SECONDS
        try:
            self.assertEqual(self.fetch()[0], 503)
        finally:
            egress_check.CACHE_SECONDS = saved


if __name__ == "__main__":
    unittest.main()
