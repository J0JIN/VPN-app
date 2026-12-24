import hashlib
import io
import json
import os
import stat
import tempfile
import threading
import time
import unittest
from unittest import mock

from control import server
from control.relay import quota, write_grants
from control.store import Store

GRANTS = [{"expires_at": 1060.0, "members": [{"device": "cli", "username": "user", "password": "secret-password"}]}]


class RelayGrantsTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = temporary.name
        self.path = os.path.join(self.directory, "grants.json")

    def read(self):
        with open(self.path) as file:
            return json.load(file)

    def test_content_and_mode(self):
        write_grants(self.path, GRANTS, 1000.0)
        key = hashlib.md5(b"user:homevpn:secret-password").hexdigest()
        self.assertEqual(self.read(), {"written_at": 1000.0, "realm": "homevpn", "grants": [
            {"expires_at": 1060.0, "members": [{"device": "cli", "username": "user", "key": key}]}]})
        self.assertEqual(os.listdir(self.directory), ["grants.json"])
        if os.name == "posix":
            self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o640)

    def test_failed_write_keeps_previous_list(self):
        write_grants(self.path, GRANTS, 1000.0)
        with mock.patch("control.relay.os.replace", side_effect=OSError), self.assertRaises(OSError):
            write_grants(self.path, [], 1001.0)
        self.assertEqual(self.read()["written_at"], 1000.0)
        self.assertEqual(os.listdir(self.directory), ["grants.json"])

    def test_leftover_temporary_file_is_reused(self):
        with open(f"{self.path}.tmp", "w") as file:
            file.write("x" * 10000)  # 쓰는 중 강제 종료된 흔적
        write_grants(self.path, GRANTS, 1000.0)
        self.assertEqual(self.read()["written_at"], 1000.0)
        self.assertEqual(os.listdir(self.directory), ["grants.json"])

    def test_publisher_survives_when_neither_list_nor_log_can_be_written(self):
        failed, stop = threading.Event(), threading.Event()

        def full(*args):
            failed.set()
            raise OSError(28, "No space left on device")
        with mock.patch.object(server, "WRITE_INTERVAL", 0.01), mock.patch("sys.stderr") as log:
            log.write.side_effect = full
            with mock.patch.object(server, "write_grants", side_effect=full):
                thread = threading.Thread(target=server.publish_grants, args=(Store(":memory:"), self.path, stop))
                thread.start()
                self.assertTrue(failed.wait(5))
                time.sleep(0.05)
            deadline = time.monotonic() + 5
            while not os.path.exists(self.path) and time.monotonic() < deadline:
                time.sleep(0.01)
            stop.set()
            thread.join()
        self.assertEqual(self.read()["grants"], [])

    def test_publisher_follows_revocation_and_recovers_from_errors(self):
        store = Store(":memory:")
        store.approve_device("cli", "client", "aa", "A" * 43 + "=")
        store.approve_device("home", "home", "bb", "B" * 43 + "=")
        store.approve_pair("cli", "home")
        credentials = store.relay_credentials("cli", store.open_session("cli", "home")["session"])
        stop = threading.Event()

        def wait_for(condition):
            deadline = time.monotonic() + 5
            while not condition() and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertTrue(condition())
        with mock.patch.object(server, "WRITE_INTERVAL", 0.01), \
                mock.patch("sys.stderr", new_callable=io.StringIO) as log:
            thread = threading.Thread(target=server.publish_grants, args=(store, self.path, stop))
            thread.start()
            try:
                wait_for(lambda: os.path.exists(self.path))
                self.assertEqual(len(self.read()["grants"]), 1)
                with mock.patch.object(store, "relay_grants", side_effect=RuntimeError(credentials["password"])):
                    wait_for(lambda: "error=RuntimeError" in log.getvalue())
                wait_for(lambda: "error=-" in log.getvalue())
                store.revoke_pair("cli", "home")
                wait_for(lambda: self.read()["grants"] == [])
            finally:
                stop.set()
                thread.join()
        self.assertEqual(log.getvalue().count("error=RuntimeError"), 1)  # 바뀔 때만 남긴다
        self.assertNotIn(credentials["password"], log.getvalue())

    def test_quota(self):
        december = 1798000000.0  # 2026-12-23
        for text, expected in (('{"month": "2026-12", "used": 5, "exhausted": true}', (True, 0)),
                               ('{"month": "2026-12", "used": 5, "exhausted": false}', (False, 0)),
                               ('{"month": "2026-12", "used": 81, "exhausted": false, "limit": 100}', (False, 81)),
                               ('{"month": "2026-11", "used": 81, "exhausted": false, "limit": 100}', (False, 0)),
                               ('{"month": "2026-11", "used": 5, "exhausted": true}', (False, 0)),  # 지난달 기록
                               ("", (False, 0)), ("[]", (False, 0)), ("{}", (False, 0))):
            with self.subTest(text=text):
                with open(self.path, "w") as file:
                    file.write(text)
                self.assertEqual(quota(self.path, december), expected)
        self.assertEqual(quota(f"{self.path}.missing", december), (False, 0))

    def test_relay_address(self):
        self.assertEqual(server.relay_address("203.0.113.1:3479"), "203.0.113.1:3479")
        for text in ("203.0.113.1", "203.0.113.1:0", "203.0.113.1:65536", "example.com:3479", "[::1]:3479", ":3479"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                server.relay_address(text)


if __name__ == "__main__":
    unittest.main()
