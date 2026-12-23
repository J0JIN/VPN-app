#!/usr/bin/env python3
"""기기 폐기를 한 번에: 제어 서버의 폐기와 서울 게이트웨이의 피어 제거. 서울 서버에서 root로 실행한다.

  sudo python3 /opt/homevpn-control/revoke_device.py <기기 이름>

한쪽이 실패해도 다른 쪽은 한다. 끝에 두 쪽의 실제 상태를 다시 읽어 줄마다 "확인" 또는 "실패"로 알리고,
"실패"가 하나라도 있으면 종료 코드가 1이다. 확인하지 못한 것도 실패다. 고친 뒤 다시 실행해도 된다.
게이트웨이 서비스를 다시 시작하지 않으므로 다른 기기의 터널은 끊기지 않는다.
게이트웨이에만 있고 제어 서버에 등록되지 않은 피어는 이름이 없어 다루지 않는다(docs/porting-manual.md 9장의 손 절차).
"""
import argparse
import base64
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

# 설정의 PYTHON(pyroute2가 있는 파이썬)으로 돌린다. 공개키를 주면 그 피어를 지우고, 늘 남은 피어를 출력한다.
PEERS_SCRIPT = """
import sys
from pyroute2 import WireGuard
with WireGuard() as wireguard:
    if len(sys.argv) > 2:
        wireguard.set(sys.argv[1], peer={"public_key": sys.argv[2], "remove": True})
    for message in wireguard.info(sys.argv[1]):
        for peer in message.get("WGDEVICE_A_PEERS") or []:
            key = peer.get("WGPEER_A_PUBLIC_KEY")
            print(key.decode() if isinstance(key, bytes) else key)
"""
# 값을 셸이 읽는 그대로 읽는다. gateway.sh와 같은 방법이다.
CONFIG_SCRIPT = 'set -eu; . "$1"; for name in PEERS WG_INTERFACE PYTHON; do printf "%s\\0" "${!name}"; done'


class Failed(Exception):
    pass


def run(*command, cwd=None):
    try:
        result = subprocess.run(command, capture_output=True, text=True, cwd=cwd, timeout=30, stdin=subprocess.DEVNULL)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Failed(f"{command[0]}: {error}") from None
    if result.returncode:
        lines = result.stderr.strip().splitlines() or ["이유 없음"]
        raise Failed(f"{os.path.basename(command[0])} 종료 코드 {result.returncode}: {lines[-1]}")
    return result.stdout


def same_key(left, right):
    """같은 32바이트인지. base64로 읽히지 않으면 글자 그대로 비교한다."""
    def raw(text):
        try:
            return base64.b64decode(text, validate=True)
        except ValueError:
            return text
    return raw(left) == raw(right)


def without_peer(text, public_key):
    """설정 글에서 이 공개키로 시작하는 PEERS 항목을 뺀다. 결과가 맞는지는 부르는 쪽이 셸로 다시 읽어 확인한다."""
    def strip(token):
        prefix = "PEERS=" if token.startswith("PEERS=") else ""
        entry = token[len(prefix):]
        return prefix if "," in entry and same_key(entry.split(",", 1)[0], public_key) else token
    return "".join(line if line.lstrip().startswith("#") else "".join(map(strip, re.split(r"""([\s"'])""", line)))
                   for line in text.splitlines(keepends=True))


class Gateway:
    def __init__(self, path):
        self.path = os.path.realpath(path)

    def read(self, path=None):
        """(피어 항목 목록, 인터페이스, 파이썬)"""
        fields = run("bash", "-c", CONFIG_SCRIPT, "bash", path or self.path).split("\0")
        if len(fields) != 4 or not fields[1] or not fields[2]:
            raise Failed("설정에서 PEERS, WG_INTERFACE, PYTHON을 읽지 못함")
        return fields[0].split(), fields[1], fields[2]

    def configured(self, public_key):
        return [entry for entry in self.read()[0] if same_key(entry.split(",", 1)[0], public_key)]

    def remove_from_config(self, name, public_key):
        """이 피어의 항목만 빠졌을 때만 한 번에 바꿔 넣는다. 바꾸기 전 파일의 경로를 돌려준다. 항목이 없으면 None."""
        if not self.configured(public_key):
            return None
        before = self.read()
        expected = [entry for entry in before[0] if not same_key(entry.split(",", 1)[0], public_key)]
        with open(self.path, newline="") as file:
            text = without_peer(file.read(), public_key)
        status = os.stat(self.path)
        descriptor, temporary = tempfile.mkstemp(dir=os.path.dirname(self.path), prefix="gateway.conf.")
        try:
            with os.fdopen(descriptor, "w", newline="") as file:
                file.write(text)
                os.fchown(file.fileno(), status.st_uid, status.st_gid)
                os.fchmod(file.fileno(), status.st_mode & 0o7777)
                file.flush()
                os.fsync(file.fileno())
            if self.read(temporary) != (expected, *before[1:]):
                raise Failed("PEERS에서 이 피어만 뺄 수 없는 모양이라 바꾸지 않음. 손으로 고친다")
            backup = f"{self.path}.before-revoke-{name}"
            shutil.copy2(self.path, backup)
            os.chown(backup, status.st_uid, status.st_gid)
            os.replace(temporary, self.path)
        finally:
            if os.path.exists(temporary):
                os.remove(temporary)
        return backup

    def live(self, remove=None):
        """떠 있는 인터페이스의 피어 공개키. remove를 주면 그 피어를 먼저 지운다."""
        _, interface, python = self.read()
        if not run("ip", "-o", "link", "show", "dev", interface, "up").strip():
            raise Failed(f"인터페이스 {interface}가 내려가 있음")
        return run(python, "-c", PEERS_SCRIPT, interface, *([remove] if remove else [])).split()


class Control:
    def __init__(self, directory, account):
        here = os.path.dirname(os.path.realpath(__file__))
        # 설치된 자리(/opt/homevpn-control)에서는 control/이 옆에, 저장소에서는 한 단계 위에 있다.
        self.code = here if os.path.isdir(f"{here}/control") else os.path.dirname(here)
        # root가 서비스 계정 소유의 DB를 직접 다루지 않게 서비스 계정으로 돌린다.
        self.command = [*(["runuser", "-u", account, "--"] if account else []),
                        sys.executable, "-B", "-m", "control.admin", "--dir", directory]

    def devices(self):
        try:
            return {device["name"]: device for device in json.loads(run(*self.command, "list", cwd=self.code))}
        except (ValueError, KeyError, TypeError) as error:
            raise Failed(f"기기 목록을 읽지 못함: {error}") from None

    def revoke(self, name):
        run(*self.command, "revoke", name, cwd=self.code)


def revoke(control, gateway, name):
    """모두 확인되면 True."""
    results = []

    def attempt(label, function):
        """실패를 알리고 다음으로 넘어간다. 끝의 확인이 실제 상태로 판정한다."""
        try:
            print(f"{label}: {function()}")
        except (Failed, OSError, UnicodeError) as error:
            print(f"{label}: 하지 못함({error})")
            results.append(False)

    def verify(label, function):
        try:
            passed, detail = function()
        except (Failed, OSError, UnicodeError) as error:
            passed, detail = False, f"확인하지 못함({error})"
        print(f"{'확인' if passed else '실패'}  {label}: {detail}")
        results.append(passed)

    try:
        devices = control.devices()
        device = devices[name]
        public_key = device["wg_pubkey"]
        sharing = [other["name"] for other in devices.values()
                   if other["name"] != name and other["revoked_at"] is None and same_key(other["wg_pubkey"], public_key)]
    except Failed as error:
        print(f"실패  제어 서버: {error}. 공개키를 몰라 아무것도 바꾸지 않음")
        return False
    except KeyError as error:
        print(f"실패  제어 서버: 목록에 {error}가 없음. 아무것도 바꾸지 않음")
        return False

    def revoke_in_control():
        if device["revoked_at"] is not None:
            return "이미 폐기됨"
        control.revoke(name)
        return "폐기함"

    def remove_from_config():
        backup = gateway.remove_from_config(name, public_key)
        return f"피어를 지움. 바꾸기 전 파일: {backup}" if backup else "지울 피어 없음(이미 지웠거나, 없었거나, 다른 키로 넣음)"

    def remove_from_interface():
        if not any(same_key(key, public_key) for key in gateway.live()):
            return "지울 피어 없음(이미 지웠거나, 없었거나, 다른 키로 넣음)"
        gateway.live(remove=public_key)
        return "피어를 지움"

    def control_revoked():
        revoked_at = control.devices()[name]["revoked_at"]
        return revoked_at is not None, f"폐기 시각 {revoked_at}"

    def control_sessions():
        count = control.devices()[name]["active_sessions"]
        return count == 0, f"{count}개"

    def config_absent():
        found, rest = gateway.configured(public_key), gateway.read()[0]
        return not found, f"{'남아 있음' if found else '없음'}. 지금 PEERS: {' '.join(rest) or '비어 있음'}"

    def interface_absent():
        keys = gateway.live()
        found = any(same_key(key, public_key) for key in keys)
        return not found, f"{'남아 있음' if found else '없음'}. 지금 피어: {' '.join(keys) or '없음'}"

    attempt("제어 서버", revoke_in_control)
    if sharing:
        print(f"실패  게이트웨이: 폐기되지 않은 다른 기기({', '.join(sharing)})가 같은 공개키를 써서 피어를 건드리지 않음")
        results.append(False)
    else:
        attempt("게이트웨이 설정", remove_from_config)
        attempt("게이트웨이 인터페이스", remove_from_interface)
    verify("제어 서버의 폐기", control_revoked)
    verify("제어 서버의 활성 세션", control_sessions)
    if not sharing:
        verify("게이트웨이 설정의 피어", config_absent)
        verify("게이트웨이 인터페이스의 피어", interface_absent)
    print("집 출구의 터널은 여기서 볼 수 없다. 상대 집 PC의 Agent 상태(status.json의 state, last_cut)로 확인한다.")
    return all(results)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("name")
    parser.add_argument("--dir", default="/var/lib/homevpn-control")
    parser.add_argument("--config", default="/etc/homevpn-gateway/gateway.conf")
    parser.add_argument("--account", default="homevpn-control", help="제어 서버의 서비스 계정. 빈 값이면 지금 계정")
    args = parser.parse_args()
    passed = revoke(Control(args.dir, args.account), Gateway(args.config), args.name)
    print("결과: 모두 확인됨" if passed else "결과: 실패가 있음. 위의 '실패'와 '하지 못함'을 고치고 다시 실행한다")
    sys.exit(0 if passed else 1)


if __name__ == "__main__":
    main()
