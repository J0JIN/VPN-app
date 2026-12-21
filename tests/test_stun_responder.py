"""STUN 응답기(scripts/stun_responder.py)를 시험한다."""
import importlib.util
import os
import pathlib
import socket
import struct
import threading
import unittest

spec = importlib.util.spec_from_file_location(
    "stun_responder", pathlib.Path(__file__).parent.parent / "scripts" / "stun_responder.py")
stun_responder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stun_responder)

COOKIE = struct.pack("!I", 0x2112A442)


def binding_request(transaction, attributes=b""):
    return struct.pack("!HH", 0x0001, len(attributes)) + COOKIE + transaction + attributes


def mapped_address(answer):
    """XOR-MAPPED-ADDRESS를 RFC 5389대로 풀어 (주소, 포트)로."""
    attribute_type, length, _, family, port = struct.unpack_from("!HHBBH", answer, 20)
    assert (attribute_type, length, family) == (0x0020, 8, 1)
    address = bytes(a ^ b for a, b in zip(answer[28:32], COOKIE))
    return socket.inet_ntoa(address), port ^ 0x2112


class ResponseTest(unittest.TestCase):
    def test_binding_request_gets_only_xor_mapped_address(self):
        transaction = os.urandom(12)
        answer = stun_responder.response(binding_request(transaction), ("198.51.100.7", 40001))
        self.assertEqual(len(answer), 32)  # 요청 20바이트의 1.6배
        self.assertEqual(answer[:4], struct.pack("!HH", 0x0101, 12))
        self.assertEqual(answer[4:20], COOKIE + transaction)
        self.assertEqual(mapped_address(answer), ("198.51.100.7", 40001))

    def test_request_with_attributes_is_answered_without_echoing_them(self):
        software = struct.pack("!HH", 0x8022, 4) + b"test"
        answer = stun_responder.response(binding_request(os.urandom(12), software), ("198.51.100.7", 1))
        self.assertEqual(len(answer), 32)

    def test_malformed_or_other_messages_get_no_answer(self):
        transaction = os.urandom(12)
        request = binding_request(transaction)
        cases = {
            "짧음": request[:19],
            "응답": struct.pack("!HH", 0x0101, 0) + COOKIE + transaction,
            "지시": struct.pack("!HH", 0x0011, 0) + COOKIE + transaction,
            "RFC 3489(쿠키 없음)": struct.pack("!HH", 0x0001, 0) + os.urandom(16),
            "길이 필드가 큼": struct.pack("!HH", 0x0001, 8) + COOKIE + transaction,
            "길이 필드가 작음": request + b"\0" * 8,
            "4바이트 정렬 아님": struct.pack("!HH", 0x0001, 2) + COOKIE + transaction + b"\0\0",
            "STUN 아님": b"x" * 48,
        }
        for name, data in cases.items():
            self.assertIsNone(stun_responder.response(data, ("198.51.100.7", 1)), name)


class BudgetTest(unittest.TestCase):
    def test_caps_answers_per_second(self):
        now = [0.0]
        budget = stun_responder.Budget(3, clock=lambda: now[0])
        self.assertEqual([budget.allow() for _ in range(4)], [True, True, True, False])
        now[0] = 1.0
        self.assertTrue(budget.allow())


class SocketTest(unittest.TestCase):
    def test_answers_binding_and_ignores_other_datagrams(self):
        server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        server.bind(("127.0.0.1", 0))
        threading.Thread(target=stun_responder.serve, args=(server, stun_responder.Budget(100)), daemon=True).start()
        client = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        client.bind(("127.0.0.1", 0))
        client.settimeout(1)
        self.addCleanup(client.close)
        client.sendto(b"x" * 48, server.getsockname())  # 답이 없어야 한다
        # 길이 필드가 잘린 크기(528)와 맞는 긴 요청: 잘려서 통과하면 안 된다
        client.sendto(binding_request(os.urandom(12), b"\0" * 528)[:20] + b"\0" * 980, server.getsockname())
        transaction = os.urandom(12)
        client.sendto(binding_request(transaction), server.getsockname())
        answer, source = client.recvfrom(100)
        self.assertEqual(source, server.getsockname())
        self.assertEqual(answer[8:20], transaction)  # 첫 응답이 마지막 요청의 것: 앞의 둘에는 답하지 않았다
        self.assertEqual(mapped_address(answer), client.getsockname())


if __name__ == "__main__":
    unittest.main()
