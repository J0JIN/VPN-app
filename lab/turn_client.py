"""실험용 TURN 클라이언트(RFC 8656 중 UDP 할당에 필요한 것만). 표준 라이브러리만 쓴다.

중계 서버와 기기가 같은 라이브러리(rtc-turn)를 쓰므로, 둘이 같이 틀린 것을 잡으려고 따로 만들었다. 실제 기기는 쓰지 않는다.
"""
import hashlib
import hmac
import os
import socket
import struct
import time

COOKIE = 0x2112A442
ALLOCATE, REFRESH, SEND, DATA, CREATE_PERMISSION, CHANNEL_BIND = 0x003, 0x004, 0x006, 0x007, 0x008, 0x009
INDICATION, SUCCESS, ERROR = 0x010, 0x100, 0x110
USERNAME, INTEGRITY, ERROR_CODE, CHANNEL_NUMBER = 0x0006, 0x0008, 0x0009, 0x000C
LIFETIME, PEER, PAYLOAD, REALM, NONCE, RELAYED, TRANSPORT = 0x000D, 0x0012, 0x0013, 0x0014, 0x0015, 0x0016, 0x0019


def attribute(kind, value):
    return struct.pack("!HH", kind, len(value)) + value + bytes(-len(value) % 4)


def xor_address(address):
    host, port = address
    return struct.pack("!BBHI", 0, 1, port ^ (COOKIE >> 16), struct.unpack("!I", socket.inet_aton(host))[0] ^ COOKIE)


def parse_address(value):
    _, _, port, host = struct.unpack("!BBHI", value)
    return socket.inet_ntoa(struct.pack("!I", host ^ COOKIE)), port ^ (COOKIE >> 16)


def message(kind, attributes, key=None, transaction=None):
    body = b"".join(attribute(*item) for item in attributes)
    transaction = transaction or os.urandom(12)
    header = struct.pack("!HHI", kind, len(body) + (24 if key else 0), COOKIE) + transaction
    if key:
        body += attribute(INTEGRITY, hmac.new(key, header + body, hashlib.sha1).digest())
    return header + body


def parse(data):
    """(종류, 거래 ID, 속성). STUN이 아니면 None."""
    if len(data) < 20 or data[0] & 0xC0:
        return None
    kind, length, cookie = struct.unpack_from("!HHI", data)
    if cookie != COOKIE or length + 20 != len(data):
        return None
    attributes, offset = {}, 20
    while offset < len(data):
        name, size = struct.unpack_from("!HH", data, offset)
        attributes.setdefault(name, data[offset + 4:offset + 4 + size])
        offset += 4 + size + (-size % 4)
    return kind, data[8:20], attributes


class TurnError(Exception):
    pass


class TurnClient:
    def __init__(self, sock, credentials):
        self.sock, self.credentials = sock, credentials
        host, port = credentials["server"].rsplit(":", 1)
        self.server = (host, int(port))
        self.username, self.realm = credentials["username"].encode(), credentials["realm"].encode()
        self.key = hashlib.md5(b":".join((self.username, self.realm, credentials["password"].encode()))).digest()
        self.nonce, self.relayed, self.last_request = b"", None, None
        self.inbox = []

    def signed(self, method, attributes):
        return message(method, attributes + [(USERNAME, self.username), (REALM, self.realm), (NONCE, self.nonce)], self.key)

    def exchange(self, request, wait=0.3, attempts=4):
        """응답 하나를 기다린다. 그 사이 온 데이터는 inbox에 넣는다. 답이 없으면 같은 바이트를 다시 보낸다."""
        for _ in range(attempts):
            self.sock.sendto(request, self.server)
            deadline = time.monotonic() + wait
            while (remaining := deadline - time.monotonic()) > 0:
                self.sock.settimeout(remaining)
                try:
                    data = self.sock.recv(65535)
                except socket.timeout:
                    break
                answer = parse(data)
                if answer and answer[1] == request[8:20]:
                    return answer
                self.keep(data)
        raise TurnError("timeout")

    def request(self, method, attributes):
        for _ in range(2):  # 첫 요청은 서명 없이 보내 401과 nonce를 받는다. 438이면 새 nonce로 한 번 더
            self.last_request = self.signed(method, attributes) if self.nonce else message(method, attributes)
            kind, _, answer = self.exchange(self.last_request)
            if kind == method | SUCCESS:
                return answer
            code = answer[ERROR_CODE][2] * 100 + answer[ERROR_CODE][3]
            if code not in (401, 438) or NONCE not in answer or answer[NONCE] == self.nonce:
                break
            self.nonce = answer[NONCE]
        raise TurnError(str(code))

    def allocate(self):
        self.relayed = parse_address(self.request(ALLOCATE, [(TRANSPORT, bytes([17, 0, 0, 0]))])[RELAYED])
        return self.relayed

    def refresh(self):
        return struct.unpack("!I", self.request(REFRESH, [(LIFETIME, struct.pack("!I", 600))])[LIFETIME])[0]

    def permit(self, peer):
        self.request(CREATE_PERMISSION, [(PEER, xor_address(peer))])

    def bind(self, peer, channel=0x4000):
        self.request(CHANNEL_BIND, [(CHANNEL_NUMBER, struct.pack("!HH", channel, 0)), (PEER, xor_address(peer))])

    def send(self, data, peer=None, channel=0x4000):
        """peer를 주면 Send 지시로, 아니면 채널로 보낸다."""
        if peer:
            packet = message(SEND | INDICATION, [(PEER, xor_address(peer)), (PAYLOAD, data)])
        else:
            packet = struct.pack("!HH", channel, len(data)) + data
        self.sock.sendto(packet, self.server)

    def keep(self, data):
        if data[:1] and data[0] & 0xC0 == 0x40:
            self.inbox.append(data[4:4 + struct.unpack_from("!H", data, 2)[0]])
            return
        answer = parse(data)
        if answer and answer[0] == DATA | INDICATION:
            self.inbox.append(answer[2].get(PAYLOAD, b""))

    def receive(self, wait):
        """wait초 동안 온 데이터를 모두 모아 돌려준다."""
        deadline = time.monotonic() + wait
        while (remaining := deadline - time.monotonic()) > 0:
            self.sock.settimeout(remaining)
            try:
                self.keep(self.sock.recv(65535))
            except socket.timeout:
                break
        received, self.inbox = self.inbox, []
        return received
