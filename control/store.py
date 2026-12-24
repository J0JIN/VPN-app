"""제어 서버의 순수 로직: 기기 승인과 폐기, 세션 발급과 만료, 후보 교환 권한, 빈도 제한.

표준 라이브러리(sqlite3)만 쓴다. 기기 인증(TLS)은 server.py가 하고, 여기에는 인증서 지문이 들어온다.
"""
import base64
import collections
import ipaddress
import secrets
import sqlite3
import threading
import time

# pairs는 지금 승인된 쌍만 담는다. 취소하면 행을 지우므로, 이력을 모르는 이전 코드로 되돌려도 취소한 쌍은 거부된다.
# 이력은 pair_history에 둔다. approved_at이 NULL이면 승인 시각을 모르는 쌍이다(이력이 생기기 전에 승인함).
SCHEMA = """
CREATE TABLE IF NOT EXISTS devices (
    name TEXT PRIMARY KEY,
    role TEXT NOT NULL CHECK (role IN ('client', 'home')),
    cert_sha256 TEXT NOT NULL UNIQUE,
    wg_pubkey TEXT NOT NULL,
    approved_at REAL NOT NULL,
    revoked_at REAL
);
CREATE TABLE IF NOT EXISTS pairs (
    client TEXT NOT NULL REFERENCES devices(name),
    home TEXT NOT NULL REFERENCES devices(name),
    PRIMARY KEY (client, home)
);
CREATE TABLE IF NOT EXISTS pair_history (
    id INTEGER PRIMARY KEY,
    client TEXT NOT NULL REFERENCES devices(name),
    home TEXT NOT NULL REFERENCES devices(name),
    approved_at REAL,
    revoked_at REAL
);
CREATE UNIQUE INDEX IF NOT EXISTS pair_history_open ON pair_history (client, home) WHERE revoked_at IS NULL;
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    client TEXT NOT NULL,
    home TEXT NOT NULL,
    created_at REAL NOT NULL,
    expires_at REAL NOT NULL,
    ended_at REAL
);
CREATE TABLE IF NOT EXISTS offers (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    device TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (session_id, device)
);
CREATE TABLE IF NOT EXISTS relay_credentials (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    device TEXT NOT NULL,
    username TEXT NOT NULL UNIQUE,
    password TEXT NOT NULL,
    PRIMARY KEY (session_id, device)
);
"""

SESSION_TTL = 600.0
MAX_CANDIDATES = 32
MAX_CANDIDATE_LENGTH = 256
MAX_CREDENTIAL_LENGTH = 256
CANDIDATE_TYPES = {"host", "srflx", "prflx", "relay"}


class Rejected(Exception):
    """요청 거부. reason은 집계와 로그에 쓰는 짧은 영문 식별자다."""

    def __init__(self, reason, status=403):
        super().__init__(reason)
        self.reason, self.status = reason, status


def validate_candidate(line):
    """ICE 후보 SDP 한 줄의 형식만 본다. 어떤 주소가 터널 주소인지는 서버가 알 수 없어 거르지 않는다."""
    fields = line.split()
    # 형식: [candidate:]foundation component transport priority address port typ type ...
    if (len(line) > MAX_CANDIDATE_LENGTH or len(fields) < 8 or fields[2].lower() != "udp" or fields[6] != "typ" or fields[7] not in CANDIDATE_TYPES):
        raise Rejected("bad_offer", 400)
    try:
        ipaddress.IPv4Address(fields[4])
        port = int(fields[5])
    except ValueError:
        raise Rejected("bad_offer", 400) from None
    if not 0 < port < 65536:
        raise Rejected("bad_offer", 400)


def validate_offer(offer):
    if not isinstance(offer, dict) or set(offer) != {"ufrag", "pwd", "candidates"}:
        raise Rejected("bad_offer", 400)
    for key in ("ufrag", "pwd"):
        if not isinstance(offer[key], str) or not 0 < len(offer[key]) <= MAX_CREDENTIAL_LENGTH:
            raise Rejected("bad_offer", 400)
    candidates = offer["candidates"]
    if not isinstance(candidates, list) or not 0 < len(candidates) <= MAX_CANDIDATES:
        raise Rejected("bad_offer", 400)
    for line in candidates:
        if not isinstance(line, str):
            raise Rejected("bad_offer", 400)
        validate_candidate(line)


class RateLimiter:
    """기기별 고정 창. 창마다 limit회까지 허용한다."""

    def __init__(self, limit=100, window=10.0, clock=time.monotonic):
        self.limit, self.window, self.clock = limit, window, clock
        self.windows = {}
        self.lock = threading.Lock()

    def check(self, device):
        now = self.clock()
        with self.lock:
            start, count = self.windows.get(device, (now, 0))
            if now - start >= self.window:
                start, count = now, 0
            if count >= self.limit:
                raise Rejected("rate_limited", 429)
            self.windows[device] = (start, count + 1)


class Store:
    def __init__(self, path, clock=time.time, session_ttl=SESSION_TTL):
        # 서버는 요청 스레드마다 같은 Store를 쓴다. 연결 하나를 잠금으로 직렬화한다.
        # ponytail: 전역 잠금. 동시 요청이 많아지면 스레드별 연결과 WAL로 바꾼다.
        self.db = sqlite3.connect(path, check_same_thread=False, isolation_level=None)
        self.db.execute("PRAGMA foreign_keys = ON")
        self.db.execute("PRAGMA secure_delete = ON")  # 지운 중계 비밀번호를 DB 파일에도 남기지 않는다
        self.lock = threading.RLock()
        self._transaction(self._create_tables)
        self.clock, self.session_ttl = clock, session_ttl
        # 거부 수는 메모리에 센다. 인증 전 실패(TLS)마다 DB에 쓰면 그 쓰기가 정상 요청의 잠금을 막는다.
        self.rejections = collections.Counter()
        self.rejections_lock = threading.Lock()

    def _transaction(self, function):
        with self.lock:
            self.db.execute("BEGIN IMMEDIATE")
            try:
                result = function()
            except BaseException:
                self.db.execute("ROLLBACK")
                raise
            self.db.execute("COMMIT")
            return result

    def _create_tables(self):
        """서버와 관리 CLI가 동시에 처음 열어도 겹치지 않게 한 쓰기 트랜잭션에서 한다(executescript는 먼저 커밋해 버린다)."""
        for statement in SCHEMA.split(";"):
            self.db.execute(statement)
        self.db.execute("INSERT INTO pair_history (client, home) SELECT client, home FROM pairs WHERE NOT EXISTS "
                        "(SELECT 1 FROM pair_history AS history WHERE history.client = pairs.client "
                        "AND history.home = pairs.home AND history.revoked_at IS NULL)")

    # ---- 관리 명령(서버 기기의 로컬 CLI만 부른다) ----

    def approve_device(self, name, role, cert_sha256, wg_pubkey):
        try:
            valid_key = len(base64.b64decode(wg_pubkey, validate=True)) == 32
        except ValueError:
            valid_key = False
        if not valid_key:
            raise ValueError("WireGuard 공개키는 32바이트 base64여야 한다")
        self._transaction(lambda: self.db.execute(
            "INSERT INTO devices (name, role, cert_sha256, wg_pubkey, approved_at) VALUES (?, ?, ?, ?, ?)",
            (name, role, cert_sha256.lower(), wg_pubkey, self.clock())))

    def approve_pair(self, client, home):
        def approve():
            roles = dict(self.db.execute("SELECT name, role FROM devices WHERE name IN (?, ?)", (client, home)))
            if roles.get(client) != "client" or roles.get(home) != "home":
                raise ValueError("pair는 client 역할 기기와 home 역할 기기여야 한다")
            if self.db.execute("INSERT OR IGNORE INTO pairs (client, home) VALUES (?, ?)", (client, home)).rowcount:
                # OR IGNORE: 누가 pairs의 행만 손으로 지웠으면 닫히지 않은 이력이 남아 있다. 그 행을 이어 쓴다.
                self.db.execute("INSERT OR IGNORE INTO pair_history (client, home, approved_at) VALUES (?, ?, ?)",
                                (client, home, self.clock()))
        self._transaction(approve)

    def _end_sessions(self, condition, names, now):
        """활성 세션을 끝내고 후보와 중계 자격 증명을 지운다. condition은 이 파일의 고정 문자열이다."""
        self.db.execute(f"UPDATE sessions SET ended_at = ? WHERE ({condition}) AND ended_at IS NULL AND expires_at > ?",
                        (now, *names, now))
        for table in ("offers", "relay_credentials"):
            self.db.execute(f"DELETE FROM {table} WHERE session_id IN (SELECT id FROM sessions WHERE {condition})", names)

    def revoke_pair(self, client, home):
        """취소 시각을 돌려준다. 기기는 그대로 두고 이 쌍의 승인, 활성 세션, 후보만 없앤다."""
        def revoke():
            now = self.clock()
            if not self.db.execute("DELETE FROM pairs WHERE client = ? AND home = ?", (client, home)).rowcount:
                raise ValueError(f"승인된 쌍이 아님: {client} ↔ {home}")
            self.db.execute("UPDATE pair_history SET revoked_at = ? WHERE client = ? AND home = ? AND revoked_at IS NULL",
                            (now, client, home))
            self._end_sessions("client = ? AND home = ?", (client, home), now)
            return now
        return self._transaction(revoke)

    def pairs(self):
        """승인한 순서의 이력. approved는 지금 승인돼 있는지다. approved_at이 None이면 승인 시각을 모르는 쌍이다."""
        with self.lock:
            rows = self.db.execute(
                "SELECT client, home, approved_at, revoked_at, revoked_at IS NULL AND EXISTS (SELECT 1 FROM pairs "
                "WHERE pairs.client = history.client AND pairs.home = history.home) FROM pair_history AS history ORDER BY id")
            return [dict(zip(("client", "home", "approved_at", "revoked_at"), row), approved=bool(row[4])) for row in rows]

    def revoke_device(self, name):
        """폐기 시각을 돌려준다. 새 세션 발급을 멈추고, 이 기기가 속한 활성 세션과 후보를 지운다."""
        def revoke():
            now = self.clock()
            if not self.db.execute("UPDATE devices SET revoked_at = ? WHERE name = ? AND revoked_at IS NULL",
                                   (now, name)).rowcount:
                raise ValueError(f"없거나 이미 폐기된 기기: {name}")
            self._end_sessions("client = ? OR home = ?", (name, name), now)
            return now
        return self._transaction(revoke)

    def devices(self):
        with self.lock:
            rows = self.db.execute(
                "SELECT name, role, cert_sha256, wg_pubkey, approved_at, revoked_at, (SELECT COUNT(*) FROM sessions "
                "WHERE name IN (client, home) AND ended_at IS NULL AND expires_at > ?) FROM devices ORDER BY name",
                (self.clock(),))
            return [dict(zip(("name", "role", "cert_sha256", "wg_pubkey", "approved_at", "revoked_at",
                              "active_sessions"), row)) for row in rows]

    # ---- 기기 요청 ----

    def reject(self, reason):
        with self.rejections_lock:
            self.rejections[reason] += 1

    def authenticate(self, cert_sha256):
        """TLS가 검증한 클라이언트 인증서의 지문으로 기기를 찾는다."""
        with self.lock:
            row = self.db.execute("SELECT name, revoked_at FROM devices WHERE cert_sha256 = ?",
                                  (cert_sha256.lower(),)).fetchone()
        if row is None:
            raise Rejected("unregistered_device")
        if row[1] is not None:
            raise Rejected("revoked_device")
        return row[0]

    def _approved_pair(self, device, peer):
        """(client, home, 상대의 등록 공개키). 둘 다 살아 있고 승인된 쌍이 아니면 거부한다."""
        rows = dict((name, (role, revoked_at, wg_pubkey)) for name, role, revoked_at, wg_pubkey in self.db.execute(
            "SELECT name, role, revoked_at, wg_pubkey FROM devices WHERE name IN (?, ?)", (device, peer)))
        if device not in rows or rows[device][1] is not None:
            raise Rejected("revoked_device")
        if peer not in rows or rows[peer][1] is not None or rows[device][0] == rows[peer][0]:
            raise Rejected("pair_not_approved")
        client, home = (device, peer) if rows[device][0] == "client" else (peer, device)
        if not self.db.execute("SELECT 1 FROM pairs WHERE client = ? AND home = ?", (client, home)).fetchone():
            raise Rejected("pair_not_approved")
        return client, home, rows[peer][2]

    def _active_session(self, client, home, now):
        return self.db.execute(
            "SELECT id, expires_at FROM sessions WHERE client = ? AND home = ? AND ended_at IS NULL "
            "AND expires_at > ? ORDER BY expires_at DESC LIMIT 1", (client, home, now)).fetchone()

    def open_session(self, device, peer, fresh=False):
        """승인된 쌍이면 활성 세션을 돌려주고, 없으면 새로 발급한다. 상대의 WireGuard 공개키는 등록된 값이다.

        fresh면 활성 세션을 만료시키고 새로 발급한다. 연결 시도마다 새 세션을 쓰면 지난 시도의 후보를 받을 일이 없다.
        """
        def open_or_create():
            now = self.clock()
            client, home, peer_wg_pubkey = self._approved_pair(device, peer)
            if fresh:
                self.db.execute("UPDATE sessions SET expires_at = ? WHERE client = ? AND home = ? AND ended_at IS NULL "
                                "AND expires_at > ?", (now, client, home, now))
            # 만료된 세션의 후보 주소는 더 둘 이유가 없다
            self.db.execute("DELETE FROM offers WHERE session_id IN (SELECT id FROM sessions WHERE expires_at <= ?)",
                            (now,))
            row = self._active_session(client, home, now)
            if row is None:
                # 쌍의 중계 권한은 마지막 세션에만 있다. 만료만 된 세션의 것은 새 세션이 생길 때까지 둔다(맺은 중계가 쓴다).
                self.db.execute("DELETE FROM relay_credentials WHERE session_id IN "
                                "(SELECT id FROM sessions WHERE client = ? AND home = ?)", (client, home))
                row = (secrets.token_urlsafe(24), now + self.session_ttl)
                self.db.execute("INSERT INTO sessions (id, client, home, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
                                (row[0], client, home, now, row[1]))
            return {"session": row[0], "expires_at": row[1], "peer": peer, "peer_wg_pubkey": peer_wg_pubkey}
        return self._transaction(open_or_create)

    def peer_status(self, device, peer):
        """세션을 만들지 않는 조회. Home Agent가 폐기 확인과 새 연결 시도(활성 세션) 감지에 주기적으로 부른다."""
        with self.lock:
            now = self.clock()
            client, home, peer_wg_pubkey = self._approved_pair(device, peer)
            row = self._active_session(client, home, now)
        return {"peer": peer, "peer_wg_pubkey": peer_wg_pubkey, "session": row and row[0]}

    def _member_session(self, device, session_id):
        """세션의 상대 이름. 세션이 없거나 이 기기가 속하지 않으면 같은 이유로 거부해 세션 존재를 드러내지 않는다."""
        row = self.db.execute("SELECT client, home, expires_at, ended_at FROM sessions WHERE id = ?",
                              (session_id,)).fetchone()
        if row is None or device not in row[:2]:
            raise Rejected("not_session_member")
        if row[3] is not None or row[2] <= self.clock():
            raise Rejected("session_expired")
        return row[1] if device == row[0] else row[0]

    def put_offer(self, device, session_id, offer_json, offer):
        validate_offer(offer)

        def put():
            self._member_session(device, session_id)
            self.db.execute("INSERT OR REPLACE INTO offers (session_id, device, body) VALUES (?, ?, ?)",
                            (session_id, device, offer_json))
        self._transaction(put)

    def get_offer(self, device, session_id):
        """상대가 올린 후보 JSON 문자열. 아직 없으면 None."""
        def get():
            peer = self._member_session(device, session_id)
            row = self.db.execute("SELECT body FROM offers WHERE session_id = ? AND device = ?",
                                  (session_id, peer)).fetchone()
            return row and row[0]
        return self._transaction(get)

    def relay_credentials(self, device, session_id):
        """이 세션에서 이 기기가 쓸 중계(TURN) 자격 증명. 같은 세션에서 다시 부르면 같은 값을 돌려준다."""
        def get_or_create():
            self._approved_pair(device, self._member_session(device, session_id))
            self.db.execute("INSERT OR IGNORE INTO relay_credentials (session_id, device, username, password) "
                            "VALUES (?, ?, ?, ?)",
                            (session_id, device, secrets.token_urlsafe(12), secrets.token_urlsafe(24)))
            row = self.db.execute("SELECT username, password, expires_at FROM relay_credentials JOIN sessions "
                                  "ON sessions.id = session_id WHERE session_id = ? AND device = ?",
                                  (session_id, device)).fetchone()
            return dict(zip(("username", "password", "expires_at"), row))
        return self._transaction(get_or_create)

    def relay_grants(self):
        """지금 중계해도 되는 세션과 그 구성원의 자격 증명. 두 기기가 살아 있고 쌍이 승인된 것만이다."""
        with self.lock:
            rows = self.db.execute(
                "SELECT sessions.id, expires_at, device, username, password FROM relay_credentials "
                "JOIN sessions ON sessions.id = session_id JOIN pairs USING (client, home) "
                "WHERE ended_at IS NULL AND NOT EXISTS (SELECT 1 FROM devices "
                "WHERE name IN (client, home) AND revoked_at IS NOT NULL) ORDER BY session_id, device").fetchall()
        grants = {}
        for session_id, expires_at, device, username, password in rows:
            grant = grants.setdefault(session_id, {"expires_at": expires_at, "members": []})
            grant["members"].append({"device": device, "username": username, "password": password})
        return list(grants.values())

    def stats(self):
        with self.lock:
            now = self.clock()
            issued, ended, expired = self.db.execute(
                "SELECT COUNT(*), COUNT(ended_at), "
                "SUM(CASE WHEN ended_at IS NULL AND expires_at <= ? THEN 1 ELSE 0 END) FROM sessions",
                (now,)).fetchone()
        with self.rejections_lock:
            rejections = dict(self.rejections)
        return {"sessions_issued": issued, "sessions_ended_by_revoke": ended, "sessions_expired": expired or 0,
                "rejections": rejections}
