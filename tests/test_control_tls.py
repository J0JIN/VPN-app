"""루프백에서 제어 서버를 띄워 TLS 기기 인증과 거부 경우를 확인한다(수용 시험 A07). openssl 명령이 필요하다."""
import hashlib
import http.client
import io
import json
import os
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

from control.admin import init, public_key_sha256, register, sign, sign_device, DEVICE_EXTENSIONS, openssl
from control.client import ControlClient, ControlRejected
import control.server
from control.server import ControlServer, tls_context
from control.store import RateLimiter, Store

OFFER = {"ufrag": "u", "pwd": "p", "candidates": ["candidate:1 1 UDP 2130706431 10.1.0.2 40000 typ host"]}
FAILED_TLS = (ssl.SSLError, ConnectionError, OSError)


def make_key_and_csr(directory, name, common_name=None):
    key, csr = f"{directory}/{name}.key", f"{directory}/{name}.csr"
    openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc",
            "-keyout", key, "-out", csr, "-subj", f"/CN={common_name or name}")
    return key, csr


def key_sha256(key):
    return hashlib.sha256(openssl("pkey", "-in", key, "-pubout", "-outform", "DER")).hexdigest()


@unittest.skipUnless(shutil.which("openssl"), "openssl 명령 없음")
class ControlTlsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory()
        cls.dir = directory = cls.temporary.name
        init(f"{directory}/server", "127.0.0.1")
        cls.now = [1000.0]
        cls.store = Store(f"{directory}/server/control.db", clock=lambda: cls.now[0], session_ttl=60)
        keys = iter(["A" * 43 + "=", "B" * 43 + "=", "C" * 43 + "=", "D" * 43 + "="])
        for name, role in (("cli", "client"), ("home", "home"), ("other", "client"), ("revoked", "client")):
            key, csr = make_key_and_csr(directory, name)
            fingerprint = sign(f"{directory}/server", csr, name, DEVICE_EXTENSIONS, f"{directory}/{name}.pem")
            cls.store.approve_device(name, role, fingerprint, next(keys))
        cls.store.approve_pair("cli", "home")
        cls.store.approve_pair("revoked", "home")
        cls.store.revoke_device("revoked")
        # CA가 서명했지만 등록하지 않은 인증서: CA 키가 유출돼 만든 인증서와 같은 처지다
        _, csr = make_key_and_csr(directory, "unregistered", common_name="cli")
        sign(f"{directory}/server", csr, "cli", DEVICE_EXTENSIONS, f"{directory}/unregistered.pem")
        # CA와 무관한 자체 서명 인증서
        openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc",
                "-keyout", f"{directory}/selfsigned.key", "-out", f"{directory}/selfsigned.pem", "-subj", "/CN=cli")
        # 다른 CA(가짜 서버 확인용)
        init(f"{directory}/fake", "127.0.0.1")

        context = tls_context(f"{directory}/server/server.pem", f"{directory}/server/server.key",
                              f"{directory}/server/ca.pem")
        cls.server = ControlServer(("127.0.0.1", 0), cls.store, context, RateLimiter(limit=1000))
        cls.port = cls.server.server_address[1]
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        # 동시 연결 한도와 연결 마감 시험용: 연결을 하나만 받는 서버
        cls.small_server = ControlServer(("127.0.0.1", 0), cls.store, context, max_connections=1)
        threading.Thread(target=cls.small_server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.small_server.shutdown()
        cls.small_server.server_close()
        cls.temporary.cleanup()

    def client(self, name, cert=None, key=None, ca=None):
        return ControlClient("127.0.0.1", self.port, cert or f"{self.dir}/{name}.pem", key or f"{self.dir}/{name}.key",
                             ca or f"{self.dir}/server/ca.pem")

    def wait_for_rejections(self, reason, count):
        """거부 집계는 서버 스레드가 클라이언트에 오류가 보인 뒤에 올릴 수 있어 잠시 기다린다."""
        deadline = time.monotonic() + 2
        while self.store.stats()["rejections"].get(reason, 0) < count and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertGreaterEqual(self.store.stats()["rejections"].get(reason, 0), count)

    def assertRejected(self, reason, function, *args):
        with self.assertRaises(ControlRejected) as context:
            function(*args)
        self.assertEqual(context.exception.reason, reason)

    def test_registered_pair_exchanges_offers(self):
        cli, home = self.client("cli"), self.client("home")
        session = cli.open_session("home")
        self.assertEqual(session["session"], home.open_session("cli")["session"])
        self.assertEqual(session["peer_wg_pubkey"], "B" * 43 + "=")
        cli.put_offer(session["session"], OFFER)
        self.assertEqual(home.get_offer(session["session"]), OFFER)
        stats = cli.stats()
        self.assertGreaterEqual(stats["sessions_issued"], 1)

    def test_peer_status_and_fresh_session(self):
        cli, home = self.client("cli"), self.client("home")
        session = cli.open_session("home")["session"]
        status = home.request("GET", "/peers/cli")
        self.assertEqual((status["session"], status["peer_wg_pubkey"]), (session, "A" * 43 + "="))
        fresh = cli.request("POST", "/sessions", {"peer": "home", "fresh": True})["session"]
        self.assertNotEqual(fresh, session)
        self.assertEqual(home.request("GET", "/peers/cli")["session"], fresh)
        self.assertRejected("pair_not_approved", home.request, "GET", "/peers/other")
        self.assertRejected("bad_request", cli.request, "POST", "/sessions", {"peer": "home", "fresh": "yes"})

    def test_unregistered_ca_signed_certificate(self):
        client = self.client("x", f"{self.dir}/unregistered.pem", f"{self.dir}/unregistered.key")
        self.assertRejected("unregistered_device", client.open_session, "home")
        self.assertRejected("unregistered_device", client.stats)

    def test_revoked_device(self):
        self.assertRejected("revoked_device", self.client("revoked").open_session, "home")

    def test_unapproved_pair(self):
        self.assertRejected("pair_not_approved", self.client("other").open_session, "home")

    def test_non_member(self):
        session = self.client("cli").open_session("home")["session"]
        other = self.client("other")
        self.assertRejected("not_session_member", other.get_offer, session)
        self.assertRejected("not_session_member", other.put_offer, session, OFFER)

    def test_relay_unavailable_without_relay(self):
        session = self.client("cli").open_session("home")["session"]
        self.assertRejected("relay_unavailable", self.client("cli").request, "GET", f"/sessions/{session}/relay")

    def test_relay_credentials_over_tls_and_logs_without_secrets(self):
        self.server.relay = "203.0.113.1:3479"
        try:
            session = self.client("cli").open_session("home")["session"]
            path = f"/sessions/{session}/relay"
            with mock.patch("sys.stderr", new_callable=io.StringIO) as log:
                answers = [self.client(name).request("GET", path) for name in ("cli", "home")]
                self.assertRejected("not_session_member", self.client("other").request, "GET", path)
                self.assertRejected("revoked_device", self.client("revoked").request, "GET", path)
            self.assertEqual({(answer["server"], answer["realm"]) for answer in answers},
                             {("203.0.113.1:3479", "homevpn")})
            self.assertEqual(log.getvalue().count("op=relay_credentials"), 3)
            for answer in answers:
                self.assertNotIn(answer["username"], log.getvalue())
                self.assertNotIn(answer["password"], log.getvalue())
        finally:
            self.server.relay = None

    def test_relay_quota_exhausted(self):
        path = f"{self.dir}/usage.json"
        with open(path, "w") as file:
            json.dump({"month": time.strftime("%Y-%m", time.gmtime(self.now[0])), "used": 1, "exhausted": True}, file)
        self.server.relay, self.server.relay_usage = "203.0.113.1:3479", path
        try:
            client = self.client("cli")
            session = client.open_session("home")["session"]
            self.assertRejected("relay_quota_exhausted", client.request, "GET", f"/sessions/{session}/relay")
        finally:
            self.server.relay = self.server.relay_usage = None

    def test_relay_usage_is_reported_from_80_percent(self):
        path = f"{self.dir}/usage-warn.json"
        self.server.relay, self.server.relay_usage = "203.0.113.1:3479", path
        try:
            client = self.client("cli")
            session = client.open_session("home")["session"]
            for used, expected in ((79, None), (80, 80)):
                with open(path, "w") as file:
                    json.dump({"month": time.strftime("%Y-%m", time.gmtime(self.now[0])), "used": used,
                               "exhausted": False, "limit": 100}, file)
                self.assertEqual(client.request("GET", f"/sessions/{session}/relay").get("used_percent"), expected)
        finally:
            self.server.relay = self.server.relay_usage = None

    def test_expired_session(self):
        session = self.client("cli").open_session("home")["session"]
        self.now[0] += 61
        try:
            self.assertRejected("session_expired", self.client("home").get_offer, session)
        finally:
            self.now[0] += 1  # 다른 시험은 새 세션을 받는다

    def test_wrong_certificates(self):
        for cert, key in ((f"{self.dir}/selfsigned.pem", f"{self.dir}/selfsigned.key"),
                          (f"{self.dir}/fake/server.pem", f"{self.dir}/fake/server.key")):
            with self.assertRaises(FAILED_TLS):
                self.client("x", cert, key).open_session("home")

    def test_expired_device_certificate(self):
        """등록돼 있고 폐기되지 않은 기기라도 인증서의 유효기간이 지났으면 TLS에서 끝난다."""
        key, csr = make_key_and_csr(self.dir, "expired")
        with mock.patch("control.admin.CERT_DAYS", "0"):
            fingerprint = sign(f"{self.dir}/server", csr, "expired", DEVICE_EXTENSIONS, f"{self.dir}/expired.pem")
        self.store.approve_device("expired", "client", fingerprint, "E" * 43 + "=")
        time.sleep(1.1)  # openssl x509는 지난 날짜로 서명하지 못한다. 발급한 초에 끝나는 인증서를 만들고 그 초를 넘긴다.
        rejected = self.store.stats()["rejections"].get("tls_handshake_failed", 0)
        with self.assertRaises(FAILED_TLS):
            self.client("expired").stats()
        self.wait_for_rejections("tls_handshake_failed", rejected + 1)
        self.client("cli").stats()  # 유효한 인증서는 같은 서버를 통과한다
        # 대조: 기간 검사만 끈 서버에서는 같은 인증서가 통과한다. 위의 거부는 만료 때문이다.
        context = tls_context(f"{self.dir}/server/server.pem", f"{self.dir}/server/server.key",
                              f"{self.dir}/server/ca.pem")
        context.verify_flags |= 0x200000  # X509_V_FLAG_NO_CHECK_TIME
        server = ControlServer(("127.0.0.1", 0), self.store, context)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            ControlClient("127.0.0.1", server.server_address[1], f"{self.dir}/expired.pem", key,
                          f"{self.dir}/server/ca.pem").stats()
        finally:
            server.shutdown()
            server.server_close()

    def test_no_client_certificate(self):
        context = ssl.create_default_context(cafile=f"{self.dir}/server/ca.pem")
        connection = http.client.HTTPSConnection("127.0.0.1", self.port, context=context, timeout=5)
        try:
            with self.assertRaises(FAILED_TLS):
                connection.request("GET", "/stats")
                connection.getresponse()
        finally:
            connection.close()

    def test_plain_tcp_without_tls(self):
        before = self.store.stats()["rejections"].get("tls_handshake_failed", 0)
        with socket.create_connection(("127.0.0.1", self.port), timeout=5) as connection:
            connection.sendall(b"GET /stats HTTP/1.0\r\n\r\n")
            try:
                self.assertNotIn(b"sessions_issued", connection.recv(4096))
            except ConnectionResetError:  # 서버가 읽지 않은 평문을 남기고 닫으면 RST
                pass
        self.wait_for_rejections("tls_handshake_failed", before + 1)

    def test_client_refuses_server_from_other_ca(self):
        with self.assertRaises(ssl.SSLError):
            self.client("cli", ca=f"{self.dir}/fake/ca.pem").stats()

    def test_oversized_body(self):
        offer = dict(OFFER, pwd="x" * 20000)
        session = self.client("cli").open_session("home")["session"]
        before = self.store.stats()["rejections"].get("bad_request", 0)
        # 한도를 넘는 본문은 읽지 않고 413을 보낸 뒤 닫으므로 클라이언트가 RST를 먼저 볼 수 있다
        with self.assertRaises((ControlRejected, ConnectionError)):
            self.client("cli").put_offer(session, offer)
        self.wait_for_rejections("bad_request", before + 1)
        self.assertNotEqual(self.client("home").get_offer(session), offer)

    def test_deeply_nested_json(self):
        connection = http.client.HTTPSConnection("127.0.0.1", self.port, context=self.client("cli").context, timeout=5)
        try:
            connection.request("POST", "/sessions", body=b"[" * 8000 + b"]" * 8000)  # 한도(16KiB) 안에서 재귀 한도를 넘김
            response = connection.getresponse()
            self.assertEqual((response.status, response.read()), (400, b'{"error": "bad_request"}'))
        finally:
            connection.close()

    def small_server_connection(self):
        connection = socket.create_connection(("127.0.0.1", self.small_server.server_address[1]), timeout=0.2)
        connection.sendall(b"\x16")  # TLS 레코드의 첫 바이트만 보내고 핸드셰이크를 끝내지 않는다
        return connection

    def wait_until_closed(self, connection, limit_seconds):
        """서버가 연결을 닫을 때까지 1바이트씩 계속 보낸다(유휴 제한에 걸리지 않게). 닫힐 때까지 걸린 시간."""
        started = time.monotonic()
        while time.monotonic() - started < limit_seconds:
            try:
                if connection.recv(1) == b"":
                    return time.monotonic() - started
            except socket.timeout:
                pass
            except ConnectionError:
                return time.monotonic() - started
            try:
                connection.sendall(b"\x03")
            except ConnectionError:
                return time.monotonic() - started
        return None

    def test_connection_limit_and_deadline(self):
        original_deadline = control.server.CONNECTION_DEADLINE
        control.server.CONNECTION_DEADLINE = 1.0
        before = self.store.stats()["rejections"].get("too_many_connections", 0)
        holder = extra = None
        try:
            holder = self.small_server_connection()
            time.sleep(0.2)  # 서버가 첫 연결을 받아 자리를 차지할 때까지
            extra = self.small_server_connection()
            self.assertIsNotNone(self.wait_until_closed(extra, 2), "한도를 넘는 연결이 닫히지 않음")
            self.wait_for_rejections("too_many_connections", before + 1)
            # 유휴 제한(5초)보다 자주 보내도 연결 전체 마감(1초)에 끊긴다
            elapsed = self.wait_until_closed(holder, 4)
            self.assertIsNotNone(elapsed, "연결 마감에 끊기지 않음")
            self.assertLess(elapsed, 3)
        finally:
            control.server.CONNECTION_DEADLINE = original_deadline
            for connection in (holder, extra):
                if connection:
                    connection.close()

    def test_sign_refuses_csr_with_other_subject(self):
        key, csr = make_key_and_csr(self.dir, "asks-other", common_name="home")
        with self.assertRaises(SystemExit):
            sign_device(f"{self.dir}/server", "asks-other", csr, key_sha256(key), f"{self.dir}/asks-other.pem")
        self.assertFalse(os.path.exists(f"{self.dir}/asks-other.pem"))

    def test_split_sign_and_register_without_ca_key(self):
        """CA 키가 있는 곳에서 서명하고, CA 키가 없는 서버 쪽 디렉터리에서 ca.pem만으로 확인해 등록한다."""
        key, csr = make_key_and_csr(self.dir, "split")
        sign_device(f"{self.dir}/server", "split", csr, key_sha256(key), f"{self.dir}/split.pem")
        server_side = f"{self.dir}/server-side"
        os.makedirs(server_side, exist_ok=True)
        shutil.copy(f"{self.dir}/server/ca.pem", server_side)
        register(self.store, server_side, "split", "client", f"{self.dir}/split.pem", "E" * 43 + "=")
        self.store.approve_pair("split", "home")
        self.assertEqual(self.client("split").open_session("home")["peer"], "home")

    def test_register_refuses_other_ca_name_mismatch_and_server_certificate(self):
        key, csr = make_key_and_csr(self.dir, "stranger")
        sign_device(f"{self.dir}/fake", "stranger", csr, key_sha256(key), f"{self.dir}/stranger.pem")
        cases = (("stranger", f"{self.dir}/stranger.pem"),  # 다른 CA
                 ("not-cli", f"{self.dir}/cli.pem"),  # 인증서의 이름과 다름
                 ("control", f"{self.dir}/server/server.pem"))  # 기기용이 아닌 서버 인증서
        for name, certificate in cases:
            with self.subTest(name=name), self.assertRaises(SystemExit):
                register(self.store, f"{self.dir}/server", name, "client", certificate, "F" * 43 + "=")
            self.assertNotIn(name, [device["name"] for device in self.store.devices()])

    def test_sign_drops_extensions_requested_by_csr(self):
        key, csr = f"{self.dir}/greedy.key", f"{self.dir}/greedy.csr"
        openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc", "-keyout", key,
                "-out", csr, "-subj", "/CN=greedy", "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "extendedKeyUsage=serverAuth,clientAuth", "-addext", "subjectAltName=IP:192.0.2.1")
        sign_device(f"{self.dir}/server", "greedy", csr, key_sha256(key), f"{self.dir}/greedy.pem")
        text = openssl("x509", "-in", f"{self.dir}/greedy.pem", "-noout", "-text").decode()
        self.assertIn("CA:FALSE", text)
        self.assertNotIn("CA:TRUE", text)
        self.assertNotIn("Server Authentication", text)
        self.assertNotIn("192.0.2.1", text)

    def admin(self, directory, *arguments):
        return subprocess.run([sys.executable, "-m", "control.admin", "--dir", directory, *arguments],
                              capture_output=True, text=True)

    def assertCleanFailure(self, result, message):
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("Traceback", result.stderr)
        self.assertEqual(len(result.stderr.strip().splitlines()), 1, result.stderr)
        self.assertIn(message, result.stderr)

    def test_command_line_sign_register_and_approve(self):
        ca_side, server_side = f"{self.dir}/cli-ca", f"{self.dir}/cli-server"
        for directory in (ca_side, server_side):
            os.makedirs(directory, exist_ok=True)
            shutil.copy(f"{self.dir}/fake/ca.pem", directory)
        shutil.copy(f"{self.dir}/fake/ca.key", ca_side)
        key, csr = make_key_and_csr(self.dir, "laptop")
        signed = self.admin(ca_side, "sign", "laptop", csr, "--expect", key_sha256(key), "--out", f"{self.dir}/laptop.pem")
        self.assertEqual(signed.returncode, 0, signed.stderr)
        self.assertEqual(sorted(os.listdir(ca_side)), ["ca.key", "ca.pem"])  # 서명 쪽에는 DB가 생기지 않는다
        registered = self.admin(server_side, "register", "laptop", "client", f"{self.dir}/laptop.pem", "G" * 43 + "=")
        self.assertEqual(registered.returncode, 0, registered.stderr)
        # CA 키가 없는 서버 쪽의 approve, 없는 인증서 파일, 다른 용도의 인증서는 한 줄 메시지로 끝난다
        self.assertCleanFailure(self.admin(server_side, "approve", "phone", "client", csr, "G" * 43 + "=",
                                           "--expect", key_sha256(key), "--out", f"{self.dir}/phone.pem"), "CA 키 없음")
        self.assertCleanFailure(self.admin(server_side, "register", "ghost", "client", f"{self.dir}/ghost.pem",
                                           "G" * 43 + "="), "파일 오류")
        self.assertCleanFailure(self.admin(server_side, "register", "control", "client", f"{self.dir}/fake/server.pem",
                                           "G" * 43 + "="), "기기 인증서가 아님")
        # CA 키가 한곳에 있으면 approve가 서명과 등록을 한 번에 한다
        tablet_key, tablet_csr = make_key_and_csr(self.dir, "tablet")
        approved = self.admin(f"{self.dir}/fake", "approve", "tablet", "home", tablet_csr, "H" * 43 + "=",
                              "--expect", key_sha256(tablet_key), "--out", f"{self.dir}/tablet.pem")
        self.assertEqual(approved.returncode, 0, approved.stderr)

    def test_csr_fingerprint_matches_device_key(self):
        key, csr = make_key_and_csr(self.dir, "check")
        device_side = openssl("pkey", "-in", key, "-pubout", "-outform", "DER")
        self.assertEqual(public_key_sha256(csr), hashlib.sha256(device_side).hexdigest())

    def test_file_permissions(self):
        for name in ("ca.key", "server.key", "control.db"):
            self.assertEqual(os.stat(f"{self.dir}/server/{name}").st_mode & 0o077, 0, name)


if __name__ == "__main__":
    unittest.main()
