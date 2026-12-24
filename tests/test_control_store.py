import concurrent.futures
import contextlib
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest

from control.store import RateLimiter, Rejected, Store, validate_offer

KEY_A, KEY_B, KEY_C = ("A" * 43 + "=", "B" * 43 + "=", "C" * 43 + "=")
OFFER = {"ufrag": "u", "pwd": "p", "candidates": ["candidate:1 1 UDP 2130706431 10.1.0.2 40000 typ host"]}


class StoreTest(unittest.TestCase):
    def setUp(self):
        self.now = [1000.0]
        self.store = Store(":memory:", clock=lambda: self.now[0], session_ttl=60)
        self.store.approve_device("cli", "client", "AA", KEY_A)
        self.store.approve_device("home", "home", "bb", KEY_B)
        self.store.approve_device("other", "client", "cc", KEY_C)
        self.store.approve_pair("cli", "home")

    def assertRejected(self, reason, function, *args):
        with self.assertRaises(Rejected) as context:
            function(*args)
        self.assertEqual(context.exception.reason, reason)

    def test_authenticate(self):
        self.assertEqual(self.store.authenticate("aa"), "cli")
        self.assertRejected("unregistered_device", self.store.authenticate, "dd")
        self.store.revoke_device("cli")
        self.assertRejected("revoked_device", self.store.authenticate, "aa")

    def test_both_sides_get_same_session_with_registered_keys(self):
        from_client = self.store.open_session("cli", "home")
        from_home = self.store.open_session("home", "cli")
        self.assertEqual(from_client["session"], from_home["session"])
        self.assertEqual((from_client["peer_wg_pubkey"], from_home["peer_wg_pubkey"]), (KEY_B, KEY_A))
        self.assertEqual(from_client["expires_at"], 1060.0)

    def test_fresh_session_replaces_active_one(self):
        first = self.store.open_session("cli", "home")["session"]
        self.store.put_offer("cli", first, json.dumps(OFFER), OFFER)
        second = self.store.open_session("cli", "home", fresh=True)["session"]
        self.assertNotEqual(first, second)
        self.assertEqual(self.store.open_session("home", "cli")["session"], second)
        self.assertIsNone(self.store.get_offer("home", second))  # 지난 시도의 후보는 따라오지 않는다
        self.assertRejected("session_expired", self.store.get_offer, "home", first)
        self.assertEqual(self.store.stats()["sessions_expired"], 1)

    def test_peer_status_does_not_create_sessions(self):
        status = self.store.peer_status("home", "cli")
        self.assertEqual((status["session"], status["peer_wg_pubkey"]), (None, KEY_A))
        self.assertEqual(self.store.stats()["sessions_issued"], 0)
        session = self.store.open_session("cli", "home")["session"]
        self.assertEqual(self.store.peer_status("home", "cli")["session"], session)
        self.now[0] = 1060.0
        self.assertIsNone(self.store.peer_status("home", "cli")["session"])
        self.assertRejected("pair_not_approved", self.store.peer_status, "home", "other")
        self.store.revoke_device("cli")
        self.assertRejected("pair_not_approved", self.store.peer_status, "home", "cli")
        self.assertRejected("revoked_device", self.store.peer_status, "cli", "home")

    def test_offer_exchange(self):
        session = self.store.open_session("cli", "home")["session"]
        self.assertIsNone(self.store.get_offer("home", session))
        self.store.put_offer("cli", session, json.dumps(OFFER), OFFER)
        self.assertEqual(json.loads(self.store.get_offer("home", session)), OFFER)
        self.assertIsNone(self.store.get_offer("cli", session))  # 자기 후보는 받지 않는다

    def test_relay_credentials_are_per_member_and_stable(self):
        session = self.store.open_session("cli", "home")["session"]
        self.assertEqual(self.store.relay_grants(), [])
        cli, home = (self.store.relay_credentials(name, session) for name in ("cli", "home"))
        self.assertEqual(self.store.relay_credentials("cli", session), cli)
        self.assertNotEqual((cli["username"], cli["password"]), (home["username"], home["password"]))
        self.assertEqual(cli["expires_at"], 1060.0)
        (grant,) = self.store.relay_grants()
        self.assertEqual(grant["expires_at"], 1060.0)
        self.assertEqual({member["device"]: member["password"] for member in grant["members"]},
                         {"cli": cli["password"], "home": home["password"]})

    def test_relay_credentials_refused(self):
        self.store.approve_pair("other", "home")
        others = self.store.open_session("other", "home")["session"]
        self.assertRejected("not_session_member", self.store.relay_credentials, "cli", others)
        self.assertRejected("not_session_member", self.store.relay_credentials, "cli", "no-such-session")
        session = self.store.open_session("cli", "home")["session"]
        self.now[0] = 1060.0
        self.assertRejected("session_expired", self.store.relay_credentials, "cli", session)
        session = self.store.open_session("cli", "home")["session"]
        self.store.db.execute("DELETE FROM pairs WHERE client = 'cli'")  # 세션은 남기고 승인만 없앤 경우
        self.assertRejected("pair_not_approved", self.store.relay_credentials, "cli", session)

    def test_relay_grant_outlives_session_ttl_until_replaced(self):
        first = self.store.open_session("cli", "home")["session"]
        self.store.relay_credentials("cli", first)
        self.now[0] = 2000.0  # 맺은 터널은 세션 만료 뒤에도 유지된다
        self.assertEqual([grant["expires_at"] for grant in self.store.relay_grants()], [1060.0])
        self.store.approve_pair("other", "home")
        self.store.open_session("other", "home")  # 다른 쌍의 세션은 상관없다
        self.assertEqual(len(self.store.relay_grants()), 1)
        self.store.open_session("cli", "home", fresh=True)
        self.assertEqual(self.store.relay_grants(), [])

    def test_relay_grants_check_approval_even_if_credentials_remain(self):
        for statement in ("DELETE FROM pairs", "UPDATE devices SET revoked_at = 1 WHERE name = 'home'",
                          "UPDATE sessions SET ended_at = 1"):
            with self.subTest(statement=statement):
                self.setUp()
                self.store.relay_credentials("cli", self.store.open_session("cli", "home")["session"])
                self.assertEqual(len(self.store.relay_grants()), 1)
                self.store.db.execute(statement)
                self.assertEqual(self.store.relay_grants(), [])

    def test_deleted_relay_password_is_not_left_in_database_file(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "control.db")
            store = Store(path)
            self.addCleanup(store.db.close)
            store.approve_device("cli", "client", "aa", "A" * 43 + "=")
            store.approve_device("home", "home", "bb", "B" * 43 + "=")
            store.approve_pair("cli", "home")
            password = store.relay_credentials("cli", store.open_session("cli", "home")["session"])["password"].encode()
            with open(path, "rb") as file:
                self.assertTrue(password in file.read())
            store.revoke_pair("cli", "home")
            with open(path, "rb") as file:
                self.assertFalse(password in file.read())  # 실패해도 파일 내용을 출력하지 않는다
            store.db.close()

    def test_revocation_removes_relay_grants_even_after_expiry(self):
        for expired in (False, True):
            for revoke in (lambda: self.store.revoke_pair("cli", "home"), lambda: self.store.revoke_device("home")):
                with self.subTest(expired=expired):
                    self.setUp()
                    session = self.store.open_session("cli", "home")["session"]
                    self.store.relay_credentials("cli", session)
                    self.now[0] += 100 if expired else 0
                    revoke()
                    self.assertEqual(self.store.relay_grants(), [])
                    self.assertEqual(self.store.db.execute("SELECT COUNT(*) FROM relay_credentials").fetchone()[0], 0)
                    self.assertRejected("session_expired", self.store.relay_credentials, "cli", session)
        self.setUp()
        session = self.store.open_session("cli", "home")["session"]
        self.store.relay_credentials("cli", session)
        self.now[0] = 1100.0
        self.store.revoke_pair("cli", "home")
        self.store.approve_pair("cli", "home")  # 다시 승인해도 옛 자격 증명은 살아나지 않는다
        self.assertEqual(self.store.relay_grants(), [])

    def test_unapproved_pairs(self):
        self.assertRejected("pair_not_approved", self.store.open_session, "other", "home")
        self.assertRejected("pair_not_approved", self.store.open_session, "cli", "other")  # 같은 역할
        self.assertRejected("pair_not_approved", self.store.open_session, "cli", "nobody")
        with self.assertRaises(ValueError):
            self.store.approve_pair("home", "cli")  # 역할이 뒤바뀐 쌍

    def test_non_member_rejected(self):
        session = self.store.open_session("cli", "home")["session"]
        self.store.put_offer("cli", session, json.dumps(OFFER), OFFER)
        self.assertRejected("not_session_member", self.store.get_offer, "other", session)
        self.assertRejected("not_session_member", self.store.put_offer, "other", session, "{}", OFFER)
        self.assertRejected("not_session_member", self.store.get_offer, "cli", "no-such-session")

    def test_session_expires(self):
        session = self.store.open_session("cli", "home")["session"]
        self.store.put_offer("cli", session, json.dumps(OFFER), OFFER)
        self.now[0] = 1059.9
        self.store.get_offer("home", session)
        self.now[0] = 1060.0
        self.assertRejected("session_expired", self.store.get_offer, "home", session)
        self.assertRejected("session_expired", self.store.put_offer, "cli", session, "{}", OFFER)
        renewed = self.store.open_session("cli", "home")["session"]
        self.assertNotEqual(renewed, session)
        self.assertEqual(self.store.db.execute("SELECT COUNT(*) FROM offers").fetchone()[0], 0)
        self.assertEqual(self.store.stats()["sessions_expired"], 1)

    def test_revoke_ends_active_sessions_and_stops_issuing(self):
        session = self.store.open_session("cli", "home")["session"]
        self.store.put_offer("cli", session, json.dumps(OFFER), OFFER)
        self.assertEqual(self.store.revoke_device("home"), 1000.0)
        self.assertRejected("session_expired", self.store.get_offer, "cli", session)
        self.assertRejected("pair_not_approved", self.store.open_session, "cli", "home")
        self.assertEqual(self.store.db.execute("SELECT COUNT(*) FROM offers").fetchone()[0], 0)
        self.assertEqual(self.store.stats()["sessions_ended_by_revoke"], 1)
        with self.assertRaises(ValueError):
            self.store.revoke_device("home")

    def test_revoke_does_not_count_expired_sessions(self):
        self.store.open_session("cli", "home")
        self.now[0] = 1100.0
        self.store.revoke_device("home")
        stats = self.store.stats()
        self.assertEqual((stats["sessions_expired"], stats["sessions_ended_by_revoke"]), (1, 0))

    def test_unpair_ends_sessions_and_keeps_devices_and_history(self):
        self.store.approve_pair("other", "home")
        session = self.store.open_session("cli", "home")["session"]
        self.store.put_offer("cli", session, json.dumps(OFFER), OFFER)
        kept = self.store.open_session("other", "home")["session"]
        self.store.put_offer("other", kept, json.dumps(OFFER), OFFER)
        self.now[0] = 1010.0
        self.assertEqual(self.store.revoke_pair("cli", "home"), 1010.0)
        self.assertRejected("session_expired", self.store.get_offer, "home", session)
        self.assertRejected("pair_not_approved", self.store.open_session, "cli", "home")
        self.assertRejected("pair_not_approved", self.store.peer_status, "home", "cli")
        self.assertEqual(self.store.authenticate("aa"), "cli")
        self.assertEqual(json.loads(self.store.get_offer("home", kept)), OFFER)  # 다른 쌍은 그대로다
        self.assertEqual(self.store.db.execute("SELECT session_id FROM offers").fetchall(), [(kept,)])
        with self.assertRaises(ValueError):
            self.store.revoke_pair("cli", "home")
        self.now[0] = 1020.0
        self.store.approve_pair("cli", "home")
        self.now[0] = 1030.0
        self.store.approve_pair("cli", "home")  # 이미 승인된 쌍의 시각은 바뀌지 않는다
        self.assertNotEqual(self.store.open_session("cli", "home")["session"], session)
        self.assertEqual([tuple(pair.values()) for pair in self.store.pairs()],
                         [("cli", "home", 1000.0, 1010.0, False), ("other", "home", 1000.0, None, True),
                          ("cli", "home", 1020.0, None, True)])

    def test_pair_row_deleted_by_hand_can_be_approved_again(self):
        self.store.db.execute("DELETE FROM pairs")
        self.assertFalse(self.store.pairs()[0]["approved"])
        self.store.approve_pair("cli", "home")
        self.store.open_session("cli", "home")
        self.assertEqual([pair["approved"] for pair in self.store.pairs()], [True])

    def test_unpair_after_device_revocation(self):
        self.store.revoke_device("cli")
        self.store.revoke_pair("cli", "home")
        self.assertEqual(self.store.pairs()[0]["revoked_at"], 1000.0)

    def test_device_list_shows_key_and_active_sessions(self):
        self.store.open_session("cli", "home")
        devices = {device["name"]: device for device in self.store.devices()}
        self.assertEqual(devices["cli"]["wg_pubkey"], KEY_A)
        self.assertEqual([devices[name]["active_sessions"] for name in ("cli", "home", "other")], [1, 1, 0])
        self.store.revoke_device("cli")
        self.assertEqual([device["active_sessions"] for device in self.store.devices()], [0, 0, 0])

    def test_invalid_device_registration(self):
        with self.assertRaises(ValueError):
            self.store.approve_device("x", "client", "dd", "not-a-key")
        with self.assertRaises(Exception):
            self.store.approve_device("x", "server", "dd", KEY_A)
        with self.assertRaises(Exception):
            self.store.approve_device("x", "client", "aa", KEY_A)  # 같은 인증서 재사용

    def test_rejection_counts(self):
        self.store.reject("revoked_device")
        self.store.reject("revoked_device")
        self.assertEqual(self.store.stats()["rejections"], {"revoked_device": 2})


# 쌍 이력이 생기기 전(031d09f)의 표와, 그 코드가 쌍 승인을 확인하던 질의
OLD_SCHEMA = """
CREATE TABLE devices (name TEXT PRIMARY KEY, role TEXT NOT NULL CHECK (role IN ('client', 'home')),
    cert_sha256 TEXT NOT NULL UNIQUE, wg_pubkey TEXT NOT NULL, approved_at REAL NOT NULL, revoked_at REAL);
CREATE TABLE pairs (client TEXT NOT NULL REFERENCES devices(name), home TEXT NOT NULL REFERENCES devices(name),
    PRIMARY KEY (client, home));
INSERT INTO devices VALUES ('cli', 'client', 'aa', 'A', 1, NULL), ('home', 'home', 'bb', 'B', 1, NULL);
INSERT INTO pairs VALUES ('cli', 'home');
"""
OLD_PAIR_QUERY = "SELECT 1 FROM pairs WHERE client = 'cli' AND home = 'home'"


class PairHistoryMigrationTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = f"{temporary.name}/control.db"
        with contextlib.closing(sqlite3.connect(self.path)) as database:
            database.executescript(OLD_SCHEMA)

    def open(self):
        store = Store(self.path, clock=lambda: 1000.0)
        self.addCleanup(store.db.close)
        return store

    def test_existing_pair_has_unknown_time_and_reopening_changes_nothing(self):
        expected = [{"client": "cli", "home": "home", "approved_at": None, "revoked_at": None, "approved": True}]
        for _ in range(3):
            self.assertEqual(self.open().pairs(), expected)
        self.open().open_session("cli", "home")

    def test_concurrent_first_open(self):
        with concurrent.futures.ThreadPoolExecutor(8) as executor:
            stores = [future.result() for future in [executor.submit(self.open) for _ in range(8)]]
        self.assertEqual(len(stores[0].pairs()), 1)

    def test_revoked_pair_stays_revoked_for_old_code_and_after_reopening(self):
        self.open().revoke_pair("cli", "home")
        with contextlib.closing(sqlite3.connect(self.path)) as database:
            self.assertIsNone(database.execute(OLD_PAIR_QUERY).fetchone())
            # 되돌린 동안 이전 코드가 다시 승인하면 시각은 모른다. 지난 이력은 남는다.
            self.open()
            database.execute("INSERT OR IGNORE INTO pairs (client, home) VALUES ('cli', 'home')")
            database.commit()
        self.assertEqual([(pair["approved_at"], pair["revoked_at"]) for pair in self.open().pairs()],
                         [(None, 1000.0), (None, None)])


class OfferValidationTest(unittest.TestCase):
    def test_valid(self):
        validate_offer(OFFER)
        validate_offer(dict(OFFER, candidates=["candidate:a 1 udp 1 203.0.113.10 1 typ srflx raddr 0.0.0.0 rport 0"]))

    def test_invalid(self):
        line = OFFER["candidates"][0]
        for offer in (None, [], {}, dict(OFFER, extra=1), dict(OFFER, ufrag=""), dict(OFFER, pwd="x" * 257),
                      dict(OFFER, candidates=[]), dict(OFFER, candidates=[line] * 33), dict(OFFER, candidates=[1]),
                      dict(OFFER, candidates=[line.replace("UDP", "TCP")]),
                      dict(OFFER, candidates=[line.replace("10.1.0.2", "fe80::1")]),
                      dict(OFFER, candidates=[line.replace("40000", "70000")]),
                      dict(OFFER, candidates=[line.replace("host", "evil")]),
                      dict(OFFER, candidates=[line + " x" * 200]), dict(OFFER, candidates=["garbage"])):
            with self.assertRaises(Rejected, msg=repr(offer)):
                validate_offer(offer)


class RateLimiterTest(unittest.TestCase):
    def test_window(self):
        now = [0.0]
        limiter = RateLimiter(limit=3, window=10, clock=lambda: now[0])
        for _ in range(3):
            limiter.check("cli")
        with self.assertRaises(Rejected):
            limiter.check("cli")
        limiter.check("home")  # 기기별로 따로 센다
        now[0] = 10.0
        limiter.check("cli")


class AdminCommandTest(unittest.TestCase):
    """store가 거부한 관리 명령은 traceback 없이 한 줄 메시지와 0이 아닌 종료 코드로 끝난다."""

    def admin(self, directory, *arguments):
        return subprocess.run([sys.executable, "-m", "control.admin", "--dir", directory, *arguments],
                              capture_output=True, text=True)

    def test_rejected_commands_exit_cleanly(self):
        with tempfile.TemporaryDirectory() as directory:
            store = Store(f"{directory}/control.db")
            store.approve_device("cli", "client", "aa", KEY_A)
            store.approve_device("home", "home", "bb", KEY_B)
            store.db.close()
            self.assertEqual(self.admin(directory, "pair", "cli", "home").returncode, 0)
            self.assertGreater(float(self.admin(directory, "unpair", "cli", "home").stdout), 0)
            self.assertIsNotNone(json.loads(self.admin(directory, "pairs").stdout)[0]["revoked_at"])
            self.assertEqual(self.admin(directory, "revoke", "cli").returncode, 0)
            cases = {
                ("pair", "home", "cli"): "client 역할",
                ("unpair", "cli", "home"): "승인된 쌍이 아님",
                ("revoke", "nosuch"): "없거나 이미 폐기된 기기: nosuch",
                ("revoke", "cli"): "없거나 이미 폐기된 기기: cli",
            }
            for arguments, message in cases.items():
                result = self.admin(directory, *arguments)
                self.assertNotEqual(result.returncode, 0, arguments)
                self.assertNotIn("Traceback", result.stderr, arguments)
                self.assertEqual(len(result.stderr.strip().splitlines()), 1, arguments)
                self.assertIn(message, result.stderr, arguments)


if __name__ == "__main__":
    unittest.main()
