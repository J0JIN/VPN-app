"""M0 테스트 서버: STUN 주소 관찰(UDP 3478)과 후보 교환(TCP 8080)만 한다. 중계 기능은 없다."""
import argparse
import asyncio
import json

from lab.core import Mailbox

STUN_PORT, SIGNAL_PORT = 3478, 8080
REQUEST_READ_TIMEOUT = 5.0  # 연결만 열고 요청을 보내지 않는 클라이언트가 연결을 쌓지 못하게 닫는다


async def rpc(host, req):
    reader, writer = await asyncio.open_connection(host, SIGNAL_PORT)
    writer.write(json.dumps(req).encode() + b"\n")
    await writer.drain()
    line = await reader.readline()
    writer.close()
    return json.loads(line)


class Stun(asyncio.DatagramProtocol):
    def __init__(self, stats):
        self.stats = stats

    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, data, addr):
        from aioice import stun

        try:
            msg = stun.parse_message(data)
            binding = msg.message_method == stun.Method.BINDING and msg.message_class == stun.Class.REQUEST
        except ValueError:
            binding = False
        if not binding:
            # STUN이 아닌 UDP는 응답도 전달도 하지 않고 집계만 한다(중계 미사용 증거).
            self.stats["non_stun_udp_packets"] += 1
            self.stats["non_stun_udp_bytes"] += len(data)
            return
        self.stats["stun_requests"] += 1
        res = stun.Message(
            message_method=stun.Method.BINDING,
            message_class=stun.Class.RESPONSE,
            transaction_id=msg.transaction_id,
        )
        res.attributes["XOR-MAPPED-ADDRESS"] = addr
        self.transport.sendto(bytes(res), addr)


async def serve(peers, stun=True):
    box = Mailbox(peers)
    stats = {"stun_requests": 0, "non_stun_udp_packets": 0, "non_stun_udp_bytes": 0,
             "signal_puts": {}, "rejected": 0}

    async def handle(reader, writer):
        try:
            line = await asyncio.wait_for(reader.readline(), REQUEST_READ_TIMEOUT)
        except (asyncio.TimeoutError, ValueError, ConnectionError):  # ValueError: 64KiB 넘는 줄
            writer.close()
            return
        try:
            req = json.loads(line)
            if req["op"] == "put":
                box.put(req["name"], req["pubkey"], req["offer"])
                stats["signal_puts"][req["name"]] = stats["signal_puts"].get(req["name"], 0) + 1
                res = {"ok": True}
            elif req["op"] == "get":
                res = {"ok": True, "offer": box.get(req["name"], req["pubkey"], req["target"])}
            elif req["op"] == "stats":
                res = {"ok": True, "stats": stats}
            else:
                res = {"ok": False, "error": "알 수 없는 요청"}
        except PermissionError as e:
            stats["rejected"] += 1
            res = {"ok": False, "error": str(e)}
        except (ValueError, KeyError, TypeError):
            res = {"ok": False, "error": "잘못된 요청"}
        writer.write(json.dumps(res).encode() + b"\n")
        await writer.drain()
        writer.close()

    loop = asyncio.get_running_loop()
    if stun:
        await loop.create_datagram_endpoint(lambda: Stun(stats), local_addr=("0.0.0.0", STUN_PORT))
    server = await asyncio.start_server(handle, "0.0.0.0", SIGNAL_PORT)
    await server.serve_forever()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--peers", help="{이름: 공개키} JSON 파일")
    parser.add_argument("--stats", metavar="HOST", help="실행 중인 서버의 집계를 출력")
    parser.add_argument("--no-stun", action="store_true", help="STUN은 다른 응답기가 맡는다(UDP 집계는 0으로 남는다)")
    args = parser.parse_args()
    if args.stats:
        print(json.dumps(asyncio.run(rpc(args.stats, {"op": "stats"}))["stats"]))
    else:
        asyncio.run(serve(json.load(open(args.peers)), stun=not args.no_stun))
