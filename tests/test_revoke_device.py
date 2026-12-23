"""scripts/revoke_device.py의 순수 로직: 설정에서 피어 하나 빼기, 한쪽만 성공했을 때의 판정. 실제 WireGuard는 make lab-revoke가 본다."""
import contextlib
import importlib.util
import io
import os
import shutil
import stat
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("revoke_device", os.path.join(os.path.dirname(__file__), "../scripts/revoke_device.py"))
revoke_device = importlib.util.module_from_spec(spec)
spec.loader.exec_module(revoke_device)
Failed, Gateway, revoke = revoke_device.Failed, revoke_device.Gateway, revoke_device.revoke

TARGET = "+/a+" + "A" * 39 + "="  # 정규식으로 읽으면 다른 뜻이 되는 글자가 든 키
OTHER, THIRD = "B" * 42 + "A=", "C" * 42 + "A="
REST = 'WG_INTERFACE=wg0\nPYTHON=/usr/bin/python3\nBLOCKED_DESTINATIONS="10.0.0.0/8 172.16.0.0/12"\n'


@unittest.skipUnless(shutil.which("bash") and hasattr(os, "fchown"), "Linux에서만")
class GatewayConfigTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = f"{temporary.name}/gateway.conf"

    def write(self, peers):
        with open(self.path, "w") as file:
            file.write(f"# 예: {TARGET},10.66.0.2/32\n{peers}\n{REST}")
        os.chmod(self.path, 0o640)

    def test_removes_only_this_peer(self):
        target, other, third = f"{TARGET},10.66.0.2/32", f"{OTHER},10.66.0.3/32", f"{THIRD},10.66.0.4/32"
        cases = {
            f'PEERS="{target}"': [], f"PEERS={target}": [], f"PEERS='{target} {other}'": [other],
            f'PEERS="{other} {target}"': [other], f'PEERS="{other} {target} {third}"': [other, third],
            f'PEERS="{target}\n  {other}\n  {target}"': [other], f'PEERS="{target},10.70.0.0/24 {other}"': [other],
        }
        for peers, expected in cases.items():
            with self.subTest(peers=peers):
                self.write(peers)
                with open(self.path) as file:
                    before = file.read()
                backup = Gateway(self.path).remove_from_config("laptop", TARGET)
                self.assertEqual(Gateway(self.path).read(), (expected, "wg0", "/usr/bin/python3"))
                with open(self.path) as file:
                    self.assertTrue(file.read().endswith(REST))
                with open(backup) as file:
                    self.assertEqual(file.read(), before)
                for path in (self.path, backup):
                    self.assertEqual(stat.S_IMODE(os.stat(path).st_mode), 0o640)
                self.assertIsNone(Gateway(self.path).remove_from_config("laptop", TARGET))  # 다시 실행
                self.assertEqual(sorted(os.listdir(os.path.dirname(self.path))), ["gateway.conf", os.path.basename(backup)])

    def test_unusual_shape_is_not_touched(self):
        self.write(f'KEY="{TARGET}"\nPEERS="$KEY,10.66.0.2/32 {OTHER},10.66.0.3/32"')
        with open(self.path) as file:
            before = file.read()
        with self.assertRaises(Failed):
            Gateway(self.path).remove_from_config("laptop", TARGET)
        with open(self.path) as file:
            self.assertEqual(file.read(), before)
        self.assertEqual(os.listdir(os.path.dirname(self.path)), ["gateway.conf"])

    def test_unreadable_config_is_a_failure(self):
        with self.assertRaises(Failed):
            Gateway(self.path).configured(TARGET)
        self.write("")  # PEERS 없음
        with self.assertRaises(Failed):
            Gateway(self.path).configured(TARGET)


class FakeControl:
    def __init__(self, broken=False, **extra):
        self.broken = broken
        self.rows = {"laptop": self.row("laptop", TARGET), "phone": self.row("phone", OTHER), **extra}

    @staticmethod
    def row(name, key, revoked_at=None):
        return {"name": name, "wg_pubkey": key, "revoked_at": revoked_at, "active_sessions": 0}

    def devices(self):
        return {name: dict(row) for name, row in self.rows.items()}

    def revoke(self, name):
        if self.broken:
            raise Failed("고장")
        self.rows[name]["revoked_at"] = 1.0


class FakeGateway:
    def __init__(self, config_broken=False, live_broken=False):
        self.config, self.interface = [TARGET, OTHER], [TARGET, OTHER]
        self.config_broken, self.live_broken = config_broken, live_broken

    def read(self):
        if self.config_broken:
            raise Failed("고장")
        return [f"{key},10.66.0.2/32" for key in self.config], "wg0", "python3"

    def configured(self, key):
        return [entry for entry in self.read()[0] if entry.startswith(key)]

    def remove_from_config(self, name, key):
        if not self.configured(key):
            return None
        self.config.remove(key)
        return "backup"

    def live(self, remove=None):
        if self.live_broken:
            raise Failed("고장")
        if remove:
            self.interface.remove(remove)
        return list(self.interface)


class RevokeTest(unittest.TestCase):
    def revoke(self, control, gateway, name="laptop"):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            passed = revoke(control, gateway, name)
        return passed, output.getvalue()

    def test_both_sides_and_again(self):
        control, gateway = FakeControl(), FakeGateway()
        for _ in range(2):
            self.assertTrue(self.revoke(control, gateway)[0])
            self.assertEqual((gateway.config, gateway.interface), ([OTHER], [OTHER]))
        self.assertIsNone(control.rows["phone"]["revoked_at"])

    def test_one_side_fails(self):
        control, gateway = FakeControl(broken=True), FakeGateway()
        self.assertFalse(self.revoke(control, gateway)[0])
        self.assertEqual((gateway.config, gateway.interface), ([OTHER], [OTHER]))  # 게이트웨이 쪽은 한다
        for broken in ({"config_broken": True}, {"live_broken": True}):
            control = FakeControl()
            passed, output = self.revoke(control, FakeGateway(**broken))
            self.assertFalse(passed)
            self.assertIn("확인하지 못함", output)
            self.assertIsNotNone(control.rows["laptop"]["revoked_at"])

    def test_unknown_device_changes_nothing(self):
        control, gateway = FakeControl(), FakeGateway()
        self.assertFalse(self.revoke(control, gateway, "nosuch")[0])
        self.assertEqual((gateway.config, gateway.interface), ([TARGET, OTHER], [TARGET, OTHER]))

    def test_key_shared_with_active_device_keeps_the_peer(self):
        control, gateway = FakeControl(laptop2=FakeControl.row("laptop2", TARGET)), FakeGateway()
        passed, output = self.revoke(control, gateway)
        self.assertFalse(passed)
        self.assertIn("laptop2", output)
        self.assertIsNotNone(control.rows["laptop"]["revoked_at"])
        self.assertEqual((gateway.config, gateway.interface), ([TARGET, OTHER], [TARGET, OTHER]))
        # 그 기기까지 폐기하면 피어를 지운다
        self.assertTrue(self.revoke(control, gateway, "laptop2")[0])
        self.assertEqual(gateway.interface, [OTHER])


if __name__ == "__main__":
    unittest.main()
