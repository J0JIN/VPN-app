"""M0 피어: ICE로 검증한 UDP 경로에 로컬 WireGuard를 얹는 어댑터.

WireGuard는 루프백의 어댑터(127.0.0.1:51821)를 피어 주소로 쓰고, 어댑터는 ICE가 검증한
바로 그 소켓으로 이미 암호화된 데이터그램을 옮긴다. 암호화와 패킷 인증은 WireGuard에 맡긴다.
"""
import argparse
import asyncio
import json
import os
import signal
import struct
import subprocess
import time

import aioice
from aioice import stun
from pyroute2 import WireGuard

from control.client import ControlClient
from lab.core import Session, attempt_connect
from lab.server import STUN_PORT, rpc

WG_PORT, ADAPTER_PORT = 51820, 51821
WG_ADDR = ("127.0.0.1", WG_PORT)


def is_stun(data):
    try:
        stun.parse_message(data)
    except (ValueError, struct.error):  # 속성 길이가 잘린 메시지는 struct.error
        return False
    return True


class Adapter(asyncio.DatagramProtocol):
    def __init__(self, connection):
        self.connection = connection
        self.stats = {"to_peer_packets": 0, "to_peer_bytes": 0, "from_peer_packets": 0, "from_peer_bytes": 0,
                      "dropped_foreign_packets": 0}

    def drop_foreign_data(self):
        """상대가 아닌 곳에서 온 STUN 아닌 데이터그램을 버린다. 후보 수집 직후, 후보를 알리기 전에 부른다.

        WireGuard에는 모든 패킷이 127.0.0.1에서 온 것으로 보여 출발지별 핸드셰이크 제한이 듣지 않으므로
        출처는 여기서 거른다. STUN은 aioice가 무결성 검사로 처리하므로 그대로 넘긴다.
        """
        connection = self.connection

        def allowed_sources():
            pair = connection._nominated.get(1)
            if pair:
                return {pair.remote_addr}
            # 선택 전에는 상대가 알린 후보(무결성 검사를 통과한 요청으로 배운 prflx 포함)만 허용한다.
            # 상대의 첫 핸드셰이크가 이쪽 connect()가 끝나기 전에 올 수 있다.
            return {(candidate.host, candidate.port) for candidate in connection._remote_candidates}

        # aioice 0.10에는 출처 주소를 주는 수신 API가 없어 내부의 _protocols, _nominated, _remote_candidates, _queue를 쓴다.
        for protocol in connection._protocols:
            def filtered(data, addr, original=protocol.datagram_received):
                if (addr[0], addr[1]) not in allowed_sources() and not is_stun(data):
                    self.stats["dropped_foreign_packets"] += 1
                    return
                original(data, addr)
            protocol.datagram_received = filtered
        # 소켓은 후보 수집 중에 열린다. 아직 후보를 알리지 않았으니 그동안 쌓인 데이터는 상대가 보낸 것일 수 없다.
        while not connection._queue.empty():
            connection._queue.get_nowait()
            self.stats["dropped_foreign_packets"] += 1

    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, data, addr):
        if addr != WG_ADDR:  # 로컬 WireGuard가 보낸 것만 받는다
            return
        self.stats["to_peer_packets"] += 1
        self.stats["to_peer_bytes"] += len(data)
        # ponytail: 패킷마다 태스크를 만든다. 처리량이 문제 되면 선택된 ICE 소켓에 직접 sendto.
        asyncio.ensure_future(self._send(data))

    async def _send(self, data):
        try:
            await self.connection.sendto(data, 1)
        except ConnectionError:
            pass

    async def pump_from_peer(self):
        while True:
            data, _ = await self.connection.recvfrom()  # 경로가 끊기면 ConnectionError
            self.stats["from_peer_packets"] += 1
            self.stats["from_peer_bytes"] += len(data)
            self.transport.sendto(data, WG_ADDR)


def bring_tunnel_down():
    # 터널 확인 단계에서 실패하면 WireGuard 설정과 인터페이스가 남아 BLOCKED 상태와 어긋난다
    subprocess.run(["ip", "link", "set", "wg0", "down"], check=False)


def tunnel_interface_up():
    """wg0가 없거나 조회에 실패하면 None. 판정에서 '내려감'으로 세지 않게 한다."""
    result = subprocess.run(["ip", "-o", "link", "show", "wg0"], capture_output=True, text=True)
    if result.returncode != 0:
        return None
    return "UP" in result.stdout.partition("<")[2].partition(">")[0].split(",")


def wg_peer_info():
    try:
        with WireGuard() as wireguard:
            peers = wireguard.info("wg0")[0].get("WGDEVICE_A_PEERS")
        if not peers:  # 아직 피어를 설정하지 않음
            return {}
        peer = peers[0]
        return {
            "last_handshake": peer.get("WGPEER_A_LAST_HANDSHAKE_TIME")["tv_sec"],
            "rx_bytes": peer.get("WGPEER_A_RX_BYTES"),
            "tx_bytes": peer.get("WGPEER_A_TX_BYTES"),
        }
    except Exception as e:  # 진단용 값이라 실패해도 실험 결과를 바꾸지 않는다
        return {"error": repr(e)}


async def main(args):
    session = Session()
    status = {"name": args.name, "ice": False, "tunnel": False, "pair": None, "started": time.time()}

    def write():
        status.update(state=session.state, reason=session.reason, history=session.history, updated=time.time())
        with open(args.status + ".tmp", "w") as f:
            json.dump(status, f)
        os.replace(args.status + ".tmp", args.status)

    def step(name):
        status["step"] = name
        write()

    private_key = open(args.key).read().strip()
    me = {"name": args.name, "pubkey": args.pubkey}
    connection = aioice.Connection(ice_controlling=args.controlling, stun_server=(args.server, STUN_PORT), use_ipv6=False)
    adapter = Adapter(connection)
    # lab-measure용: 실행 중에 어댑터 집계를 상태 파일에 쓴다. 전달 동작은 바꾸지 않는다.
    asyncio.get_running_loop().add_signal_handler(signal.SIGUSR1, lambda: (status.update(adapter=adapter.stats), write()))
    pump = None

    async def signal_rpc(**req):
        res = await rpc(args.server, dict(me, **req))
        if not res["ok"]:
            raise PermissionError(res["error"])
        return res

    if args.control_cert:  # M2 제어 서버: TLS 기기 인증, 승인된 쌍의 세션 안에서만 후보를 주고받는다
        control = ControlClient(args.server, args.control_port, args.control_cert, args.control_key, args.control_ca)
        opened = {}

        async def put_offer(offer):
            opened.update(await asyncio.to_thread(control.open_session, args.peer))
            # 신뢰할 공개키는 미리 등록한 값(--peer-pubkey)이다. 서버가 다른 값을 주면 연결하지 않는다.
            if opened["peer_wg_pubkey"] != args.peer_pubkey:
                raise PermissionError("제어 서버가 준 상대 공개키가 등록값과 다름")
            status["control_session"] = opened["session"][:8]
            await asyncio.to_thread(control.put_offer, opened["session"], offer)

        async def get_offer():
            return await asyncio.to_thread(control.get_offer, opened["session"])
    else:
        async def put_offer(offer):
            await signal_rpc(op="put", offer=offer)

        async def get_offer():
            return (await signal_rpc(op="get", target=args.peer))["offer"]

    async def attempt():
        nonlocal pump
        step("후보 수집")
        await connection.gather_candidates()
        adapter.drop_foreign_data()
        step("후보 교환")
        await put_offer({
            "ufrag": connection.local_username,
            "pwd": connection.local_password,
            "candidates": [c.to_sdp() for c in connection.local_candidates],
        })
        while not (offer := await get_offer()):
            await asyncio.sleep(0.2)
        for sdp in offer["candidates"]:
            await connection.add_remote_candidate(aioice.Candidate.from_sdp(sdp))
        await connection.add_remote_candidate(None)
        connection.remote_username, connection.remote_password = offer["ufrag"], offer["pwd"]
        step("ICE 연결성 검사")
        await connection.connect()

        pair = connection._nominated[1]  # aioice 0.10에는 선택된 후보 쌍의 공개 접근자가 없다
        status.update(ice=True, ice_seconds=round(time.time() - status["started"], 3), pair={
            "local": [pair.local_candidate.type, *pair.local_addr],
            "remote": [pair.remote_candidate.type, *pair.remote_addr],
        })
        write()

        await asyncio.get_running_loop().create_datagram_endpoint(
            lambda: adapter, local_addr=("127.0.0.1", ADAPTER_PORT))

        step("WireGuard 설정")
        # 신뢰할 공개키는 서버가 준 값이 아니라 미리 등록한 값(--peer-pubkey)만 쓴다.
        # pyroute2의 동기 API는 자체 이벤트 루프를 돌리므로 별도 스레드에서 부른다.
        def configure_wireguard():
            with WireGuard() as wireguard:
                wireguard.set("wg0", private_key=private_key, listen_port=WG_PORT, peer={
                    "public_key": args.peer_pubkey,
                    "endpoint_addr": "127.0.0.1",
                    "endpoint_port": ADAPTER_PORT,
                    "allowed_ips": [args.peer_ip + "/32"],
                })
        await asyncio.to_thread(configure_wireguard)
        # 터널 주소는 ICE 후보 수집이 끝난 뒤에 붙인다. 먼저 붙이면 터널 주소가 후보로 올라간다.
        subprocess.run(["ip", "addr", "add", args.wg_addr, "dev", "wg0"], check=True)
        subprocess.run(["ip", "link", "set", "wg0", "up"], check=True)
        # 수신 전달은 WireGuard가 준비된 뒤에 시작한다. 먼저 시작하면 상대의 첫 핸드셰이크가
        # 아직 열리지 않은 포트로 전달돼 유실되고 5초 뒤 재시도까지 연결이 늦어진다(M0에서 관측).
        pump = asyncio.ensure_future(adapter.pump_from_peer())

        step("터널 응답 확인")
        # 터널 내부 응답까지 확인해야 연결 완료다.
        # 핸드셰이크는 controlling 쪽만 시작한다. 양쪽이 동시에 시작하면 서로의 핸드셰이크를
        # 덮어써 WireGuard의 재시도 주기(5초)만큼 연결이 늦어진다(M0에서 관측).
        if not args.controlling:
            while (await asyncio.to_thread(wg_peer_info)).get("last_handshake", 0) <= 0:
                await asyncio.sleep(0.1)
        ping = ["ping", "-c1", "-W1", args.peer_ip]
        while (await asyncio.to_thread(subprocess.run, ping, capture_output=True)).returncode != 0:
            await asyncio.sleep(0.2)
        status["tunnel"] = True

    stop = asyncio.Event()
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, stop.set)
    write()
    connected = await attempt_connect(session, attempt, args.timeout)
    status["connect_seconds"] = round(time.time() - status["started"], 3)
    if not connected:
        bring_tunnel_down()
    write()

    stopping = asyncio.ensure_future(stop.wait())
    if connected:
        await asyncio.wait([stopping, pump], return_when=asyncio.FIRST_COMPLETED)
        if not stopping.done():
            session.to("BLOCKED", "경로 단절")
            bring_tunnel_down()
            write()
    await stopping

    status.update(reached=session.state, reached_reason=session.reason, wg=await asyncio.to_thread(wg_peer_info),
                  adapter=adapter.stats, tunnel_interface_up=tunnel_interface_up())
    session.disconnect()
    if pump:  # 시간 초과로 attempt가 취소돼도 pump는 남아 있다
        pump.cancel()
        await asyncio.gather(pump, return_exceptions=True)
    await connection.close()
    write()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for arg in ("name", "peer", "server", "key", "pubkey", "peer-pubkey", "wg-addr", "peer-ip", "status"):
        parser.add_argument("--" + arg, required=True)
    parser.add_argument("--timeout", type=float, default=15.0)
    parser.add_argument("--controlling", action="store_true")
    parser.add_argument("--control-port", type=int, default=8443)
    for arg in ("control-cert", "control-key", "control-ca"):  # 주면 테스트 서버 대신 제어 서버로 후보를 교환한다
        parser.add_argument("--" + arg)
    asyncio.run(main(parser.parse_args()))
