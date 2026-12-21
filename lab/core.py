"""M0 실험의 순수 로직: 후보 교환함(만료, 등록 피어 검사)과 연결 상태 전이.

표준 라이브러리만 쓰므로 일반 권한의 `make test`로 검증한다.
"""
import asyncio
import time

# M0에서 쓰는 상태만 둔다. RECOVERING은 재협상을 구현하는 M3에서 추가한다.
TRANSITIONS = {
    "DISCONNECTED": {"CONNECTING"},
    "CONNECTING": {"CONNECTED", "BLOCKED", "DISCONNECTED"},
    "CONNECTED": {"BLOCKED", "DISCONNECTED"},
    "BLOCKED": {"CONNECTING", "DISCONNECTED"},
}


class Mailbox:
    """테스트 서버의 후보 교환함. 미리 등록된 (이름, 공개키) 쌍만 읽고 쓸 수 있다."""

    def __init__(self, registered, ttl=30.0, clock=time.monotonic):
        self.registered = dict(registered)
        self.ttl = ttl
        self.clock = clock
        self.offers = {}

    def _auth(self, name, pubkey):
        if not pubkey or self.registered.get(name) != pubkey:
            raise PermissionError(f"등록되지 않은 피어: {name}")

    def put(self, name, pubkey, offer):
        self._auth(name, pubkey)
        self.offers[name] = (self.clock() + self.ttl, offer)

    def get(self, name, pubkey, target):
        self._auth(name, pubkey)
        if target not in self.registered:
            raise PermissionError(f"등록되지 않은 피어: {target}")
        expires, offer = self.offers.get(target, (0, None))
        if offer is None or self.clock() >= expires:
            self.offers.pop(target, None)
            return None
        return offer


class Session:
    def __init__(self):
        self.state = "DISCONNECTED"
        self.reason = None
        self.history = ["DISCONNECTED"]

    def to(self, new, reason=None):
        if new not in TRANSITIONS[self.state]:
            raise ValueError(f"허용되지 않은 상태 전이: {self.state} -> {new}")
        self.state, self.reason = new, reason
        self.history.append(new)

    def disconnect(self):
        """여러 번 불러도 안전하다."""
        if self.state != "DISCONNECTED":
            self.to("DISCONNECTED")


async def attempt_connect(session, attempt, timeout):
    """attempt()가 제한 시간 안에 끝나야만 CONNECTED. 그 외에는 전부 BLOCKED."""
    session.to("CONNECTING")
    try:
        await asyncio.wait_for(attempt(), timeout)
    except asyncio.TimeoutError:
        session.to("BLOCKED", "timeout")
        return False
    except Exception as e:  # 예상하지 못한 오류도 연결 성공으로 보지 않는다
        session.to("BLOCKED", str(e) or type(e).__name__)
        return False
    session.to("CONNECTED")
    return True
