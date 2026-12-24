"""중계 서버에 넘기는 권한 목록. 제어 서버가 주기적으로 쓰고, 중계 서버는 이 파일만 읽는다(DB와 서버 키는 읽지 못한다).

  {"written_at": epoch 초, "realm": ..., "grants": [{"expires_at": epoch 초, "members": [{"device", "username", "key"}]}]}

- grants의 항목 하나가 세션 하나다. 같은 항목의 members끼리만 중계한다.
- expires_at이 지나면 새 할당만 막는다. 맺은 할당은 항목이 목록에 있는 동안 유지한다(폐기, 쌍 취소, 새 세션이면 빠진다).
- key는 TURN 장기 자격 증명의 키(RFC 8489 9.2.2)다. 비밀번호와 같은 힘을 가지므로 파일은 소유자와 그룹만 읽는다.
"""
import hashlib
import json
import os
import time

REALM = "homevpn"
WRITE_INTERVAL = 1.0
WARN_PERCENT = 80  # 이만큼 썼으면 자격 증명과 함께 사용률을 알린다


def turn_key(username, password):
    # MD5는 TURN 표준이 정한 값이다. 비밀번호가 무작위 192비트라 사전 대입이 되지 않는다.
    return hashlib.md5(f"{username}:{REALM}:{password}".encode(), usedforsecurity=False).hexdigest()


def quota(path, now):
    """중계 서버의 사용량 파일(client/src/quota.rs)을 보고 (이번 달 한도를 다 썼는지, 사용률 %)를 돌려준다.
    읽지 못하면 다 쓰지 않은 것으로 본다: 막는 일은 중계 서버가 한다. 사용률은 미리 기록한 몫(최대 1%)만큼 클 수 있다."""
    try:
        with open(path) as file:
            usage = json.load(file)
        if usage["month"] != time.strftime("%Y-%m", time.gmtime(now)):
            return False, 0
        limit = usage.get("limit", 0)
        return usage["exhausted"] is True, usage["used"] * 100 // limit if limit else 0
    except (OSError, ValueError, LookupError, TypeError):
        return False, 0


def write_grants(path, grants, now):
    """임시 파일에 다 쓴 뒤 바꿔 치운다. 읽는 쪽은 이전 목록이나 새 목록만 본다."""
    document = {"written_at": now, "realm": REALM, "grants": [
        {"expires_at": grant["expires_at"], "members": [
            {"device": member["device"], "username": member["username"],
             "key": turn_key(member["username"], member["password"])} for member in grant["members"]]}
        for grant in grants]}
    temporary = f"{path}.tmp"  # 쓰는 쪽은 하나뿐이다. 이름을 고정해야 쓰는 중 강제 종료돼도 키가 든 파일이 쌓이지 않는다
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(descriptor, "w") as file:
            json.dump(document, file)
        # umask와 무관하게 그룹(중계 계정)만 더 읽는다. 그룹은 디렉터리의 setgid로 정한다.
        os.chmod(temporary, 0o640)
        os.replace(temporary, path)
    except BaseException:
        os.unlink(temporary)
        raise
