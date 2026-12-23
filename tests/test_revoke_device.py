"""scripts/revoke_device.py의 순수 로직: 설정에서 피어 하나 빼기, 한쪽만 성공했을 때의 판정. 실제 WireGuard는 make lab-revoke가 본다."""
import contextlib
import importlib.util
import io
import os
import shutil
import stat
import tempfile
import unittest
from unittest import mock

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

    def test_change_made_meanwhile_is_not_overwritten(self):
        self.write(f'PEERS="{TARGET},10.66.0.2/32 {OTHER},10.66.0.3/32"')
        gateway = Gateway(self.path)
        real_read = gateway.read

        def read(path=None):
            if path and "before-revoke" not in path:  # 새 설정을 확인하는 순간 다른 쪽이 OTHER를 지운다
                self.write(f'PEERS="{TARGET},10.66.0.2/32"')
            return real_read(path)
        with mock.patch.object(gateway, "read", read), self.assertRaises(Failed):
            gateway.remove_from_config("laptop", TARGET)
        self.assertEqual(real_read()[0], [f"{TARGET},10.66.0.2/32"])

    def test_lock_excludes_another_run(self):
        import fcntl
        self.write('PEERS=""')
        held = Gateway(self.path).lock()
        other = os.open(os.path.dirname(self.path), os.O_RDONLY)
        try:
            with self.assertRaises(BlockingIOError):
                fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
            os.close(held)
            fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
        finally:
            os.close(other)

    def test_removed_before(self):
        self.write(f'PEERS="{TARGET},10.66.0.2/32"')
        gateway = Gateway(self.path)
        self.assertFalse(gateway.removed_before(TARGET))
        gateway.remove_from_config("laptop", TARGET)
        self.assertTrue(gateway.removed_before(TARGET))
        self.assertFalse(gateway.removed_before(OTHER))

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
    def row(name, key, role="client", active_sessions=0):
        return {"name": name, "role": role, "wg_pubkey": key, "revoked_at": None, "active_sessions": active_sessions}

    def devices(self):
        return {name: dict(row) for name, row in self.rows.items()}

    def revoke(self, name):
        if self.broken:
            raise Failed("고장")
        self.rows[name]["revoked_at"] = 1.0


class FakeGateway:
    def __init__(self, config_broken=False, live_broken=False):
        self.config, self.interface, self.removed = [TARGET, OTHER], [TARGET, OTHER], set()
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
        self.removed.add(key)
        return "backup"

    def removed_before(self, key):
        return key in self.removed

    def live(self, remove=None):
        if self.live_broken:
            raise Failed("고장")
        if remove:
            self.interface.remove(remove)
        return list(self.interface)


class RevokeTest(unittest.TestCase):
    def revoke(self, control, gateway, name="laptop", **options):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            passed = revoke(control, gateway, name, **options)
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

    def test_remaining_session_is_a_failure(self):
        control = FakeControl(laptop=FakeControl.row("laptop", TARGET, active_sessions=1))
        passed, output = self.revoke(control, FakeGateway())
        self.assertFalse(passed)
        self.assertIn("실패  제어 서버의 활성 세션: 1개", output)

    def test_peer_never_found_is_a_failure_unless_told(self):
        control = FakeControl(tablet=FakeControl.row("tablet", THIRD), homepc=FakeControl.row("homepc", THIRD[:-3] + "BA=", "home"))
        gateway = FakeGateway()
        passed, output = self.revoke(control, gateway, "tablet")
        self.assertFalse(passed)
        self.assertIn("찾지 못함", output)
        self.assertIsNotNone(control.rows["tablet"]["revoked_at"])
        self.assertTrue(self.revoke(control, gateway, "tablet", no_gateway_peer=True)[0])
        self.assertTrue(self.revoke(control, gateway, "homepc")[0])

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
        self.assertTrue(self.revoke(control, gateway)[0])  # 옛 이름으로 다시 실행해도 된다

    def test_peer_only_on_interface(self):
        control, gateway = FakeControl(), FakeGateway()
        gateway.config.remove(TARGET)
        self.assertTrue(self.revoke(control, gateway)[0])
        self.assertEqual(gateway.interface, [OTHER])
        # 지웠다는 기록이 없어 다시 실행하면 확인하지 못한다. 안내한 대로 알려 주면 된다.
        passed, output = self.revoke(control, gateway)
        self.assertFalse(passed)
        self.assertIn("인터페이스에서만 지움", output)
        self.assertTrue(self.revoke(control, gateway, no_gateway_peer=True)[0])

    def test_without_lock_only_control_is_revoked(self):
        control, gateway = FakeControl(), FakeGateway()
        self.assertFalse(self.revoke(control, gateway, locked=False)[0])
        self.assertIsNotNone(control.rows["laptop"]["revoked_at"])
        self.assertEqual((gateway.config, gateway.interface), ([TARGET, OTHER], [TARGET, OTHER]))


if __name__ == "__main__":
    unittest.main()
