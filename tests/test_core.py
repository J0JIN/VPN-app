import asyncio
import unittest

from lab.core import Mailbox, Session, attempt_connect

REG = {"cli": "KEY_CLI", "home": "KEY_HOME"}


class MailboxTest(unittest.TestCase):
    def test_offer_expires(self):
        now = [0.0]
        box = Mailbox(REG, ttl=30, clock=lambda: now[0])
        box.put("cli", "KEY_CLI", {"ufrag": "a"})
        now[0] = 29.9
        self.assertEqual(box.get("home", "KEY_HOME", "cli"), {"ufrag": "a"})
        now[0] = 30.0
        self.assertIsNone(box.get("home", "KEY_HOME", "cli"))

    def test_missing_offer_is_none(self):
        self.assertIsNone(Mailbox(REG).get("cli", "KEY_CLI", "home"))

    def test_wrong_peer_rejected(self):
        box = Mailbox(REG)
        box.put("cli", "KEY_CLI", {})
        for name, key in [("mallory", "KEY_X"), ("home", "KEY_CLI"), ("home", ""), ("home", None)]:
            with self.assertRaises(PermissionError):
                box.put(name, key, {})
            with self.assertRaises(PermissionError):
                box.get(name, key, "cli")
        with self.assertRaises(PermissionError):
            box.get("home", "KEY_HOME", "mallory")


class SessionTest(unittest.TestCase):
    def test_transitions(self):
        s = Session()
        s.to("CONNECTING")
        s.to("CONNECTED")
        s.to("BLOCKED", "path lost")
        self.assertEqual((s.state, s.reason), ("BLOCKED", "path lost"))
        s.to("CONNECTING")
        s.to("DISCONNECTED")

    def test_invalid_transitions(self):
        s = Session()
        for bad in ("CONNECTED", "BLOCKED", "DISCONNECTED", "NOPE"):
            with self.assertRaises(ValueError):
                s.to(bad)
        self.assertEqual(s.state, "DISCONNECTED")

    def test_duplicate_disconnect(self):
        s = Session()
        s.disconnect()
        s.to("CONNECTING")
        s.disconnect()
        s.disconnect()
        self.assertEqual(s.history, ["DISCONNECTED", "CONNECTING", "DISCONNECTED"])


class AttemptTest(unittest.TestCase):
    def run_attempt(self, attempt, timeout=1.0):
        s = Session()
        ok = asyncio.run(attempt_connect(s, attempt, timeout))
        return ok, s

    def test_success(self):
        async def attempt():
            pass
        ok, s = self.run_attempt(attempt)
        self.assertTrue(ok)
        self.assertEqual(s.state, "CONNECTED")

    def test_timeout_blocks_without_false_success(self):
        async def attempt():
            await asyncio.sleep(10)
        ok, s = self.run_attempt(attempt, timeout=0.05)
        self.assertFalse(ok)
        self.assertEqual((s.state, s.reason), ("BLOCKED", "timeout"))
        self.assertNotIn("CONNECTED", s.history)

    def test_failure_blocks(self):
        async def refused():
            raise ConnectionError("ICE negotiation failed")

        async def rejected():
            raise PermissionError("등록되지 않은 피어: x")

        for attempt in (refused, rejected):
            ok, s = self.run_attempt(attempt)
            self.assertFalse(ok)
            self.assertEqual(s.state, "BLOCKED")
            self.assertNotIn("CONNECTED", s.history)


if __name__ == "__main__":
    unittest.main()
