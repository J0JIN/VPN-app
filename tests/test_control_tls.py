"""루프백에서 제어 서버를 띄워 TLS 기기 인증과 거부 경우를 확인한다(수용 시험 A07). openssl 명령이 필요하다."""
import hashlib
import http.client
import os
import shutil
import socket
import ssl
import tempfile
import threading
import unittest

from control.admin import init, public_key_sha256, sign, DEVICE_EXTENSIONS, openssl
from control.client import ControlClient, ControlRejected
from control.server import ControlServer, tls_context
from control.store import RateLimiter, Store

OFFER = {"ufrag": "u", "pwd": "p", "candidates": ["candidate:1 1 UDP 2130706431 10.1.0.2 40000 typ host"]}
FAILED_TLS = (ssl.SSLError, ConnectionError, OSError)


def make_key_and_csr(directory, name):
    key, csr = f"{directory}/{name}.key", f"{directory}/{name}.csr"
    openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc",
            "-keyout", key, "-out", csr, "-subj", f"/CN={name}")
    return key, csr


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
        _, csr = make_key_and_csr(directory, "unregistered")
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

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.temporary.cleanup()

    def client(self, name, cert=None, key=None, ca=None):
        return ControlClient("127.0.0.1", self.port, cert or f"{self.dir}/{name}.pem", key or f"{self.dir}/{name}.key",
                             ca or f"{self.dir}/server/ca.pem")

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

    def test_no_client_certificate(self):
        context = ssl.create_default_context(cafile=f"{self.dir}/server/ca.pem")
        connection = http.client.HTTPSConnection("127.0.0.1", self.port, context=context, timeout=5)
        with self.assertRaises(FAILED_TLS):
            connection.request("GET", "/stats")
            connection.getresponse()

    def test_plain_tcp_without_tls(self):
        before = self.store.stats()["rejections"].get("tls_handshake_failed", 0)
        with socket.create_connection(("127.0.0.1", self.port), timeout=5) as connection:
            connection.sendall(b"GET /stats HTTP/1.0\r\n\r\n")
            try:
                self.assertNotIn(b"sessions_issued", connection.recv(4096))
            except ConnectionResetError:  # 서버가 읽지 않은 평문을 남기고 닫으면 RST
                pass
        self.assertEqual(self.store.stats()["rejections"]["tls_handshake_failed"], before + 1)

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
        self.assertEqual(self.store.stats()["rejections"]["bad_request"], before + 1)
        self.assertIsNone(self.client("home").get_offer(session))

    def test_csr_fingerprint_matches_device_key(self):
        key, csr = make_key_and_csr(self.dir, "check")
        device_side = openssl("pkey", "-in", key, "-pubout", "-outform", "DER")
        self.assertEqual(public_key_sha256(csr), hashlib.sha256(device_side).hexdigest())

    def test_file_permissions(self):
        for name in ("ca.key", "server.key", "control.db"):
            self.assertEqual(os.stat(f"{self.dir}/server/{name}").st_mode & 0o077, 0, name)


if __name__ == "__main__":
    unittest.main()
