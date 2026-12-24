"""lab-relay의 진행과 판정. pub 네임스페이스에서 돌고, 기기의 소켓은 setns로 cli와 home 네임스페이스에 연다."""
import argparse
import contextlib
import ctypes
import json
import os
import re
import signal
import socket
import subprocess
import sys
import time

from control.client import ControlClient, ControlRejected
from lab.turn_client import ALLOCATE, REFRESH, SUCCESS, TRANSPORT, TurnClient, TurnError, message, parse

NAMESPACE = {"cli": "cli", "home": "home", "other": "cli", "otherhome": "home"}
WIREGUARD = bytes([4, 0, 0, 0]) + bytes(range(96))
CLONE_NEWNET = 0x40000000
CLASS_MASK = 0x110
libc = ctypes.CDLL(None, use_errno=True)
results = []


def check(name, passed, detail=""):
    results.append(bool(passed))
    print(f"{'PASS' if passed else 'FAIL'}  {name}{f' ({detail})' if detail != '' else ''}", flush=True)


@contextlib.contextmanager
def inside(namespace):
    """이 안에서 연 소켓은 그 네임스페이스에 속한다."""
    with open("/proc/self/ns/net") as original, open(f"/run/netns/{namespace}") as target:
        if libc.setns(target.fileno(), CLONE_NEWNET):
            raise OSError(ctypes.get_errno(), "setns")
        try:
            yield
        finally:
            if libc.setns(original.fileno(), CLONE_NEWNET):
                raise OSError(ctypes.get_errno(), "setns")


def udp(namespace):
    with inside(namespace):
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    # 다 보낸 뒤에 읽으므로 기본 버퍼로는 큰 패킷 100개를 담지 못해 이 소켓에서 잃는다(RcvbufErrors로 확인).
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 20)
    return sock


class Lab:
    def __init__(self, args):
        self.args, self.relays = args, {}
        self.usage = {port: f"{args.run_dir}/relay/usage{suffix}.json" for port, suffix in ((3479, ""), (3480, "-small"))}

    def admin(self, *command):
        subprocess.run([sys.executable, "-m", "control.admin", "--dir", self.args.control_dir, *command], check=True,
                       stdout=subprocess.DEVNULL)

    def start(self, port, *extra):
        log = open(f"{self.args.run_dir}/relay-{port}.log", "a")
        self.relays[port] = subprocess.Popen(
            [self.args.binary, "relay", "--public", f"{self.args.server}:{port}", "--grants",
             f"{self.args.run_dir}/relay/grants.json", "--usage", self.usage[port], *extra], stderr=log)
        time.sleep(0.3)

    def stop(self, port, how=signal.SIGTERM):
        process = self.relays.pop(port)
        process.send_signal(how)
        return process.wait(5)

    def init_usage(self, port):
        subprocess.run([self.args.binary, "relay", "init", self.usage[port]], check=True)

    def recorded(self, port):
        with open(self.usage[port]) as file:
            return json.load(file)

    def log(self, port):
        with open(f"{self.args.run_dir}/relay-{port}.log") as file:
            return file.read()

    def credentials(self, name, peer, port=3479, fresh=False):
        prefix = f"{self.args.run_dir}/{name}-control"
        with inside(NAMESPACE[name]):
            client = ControlClient(self.args.server, self.args.control_port, f"{prefix}.pem", f"{prefix}.key",
                                   f"{self.args.control_dir}/ca.pem")
            session = client.request("POST", "/sessions", {"peer": peer, "fresh": fresh})["session"]
            answer = client.request("GET", f"/sessions/{session}/relay")
        return {**answer, "server": f"{self.args.server}:{port}"}

    def pair(self, client, home, port=3479, fresh=True):
        """두 기기가 자격 증명을 받아 할당하고, 채널을 묶는다. 목록이 1초마다 써지고 0.5초마다 읽히므로 그만큼 기다린다."""
        credentials = [self.credentials(client, home, port, fresh), self.credentials(home, client, port)]
        time.sleep(1.8)
        ends = [TurnClient(udp(NAMESPACE[name]), item) for name, item in zip((client, home), credentials)]
        for end in ends:
            end.allocate()
        ends[0].bind(ends[1].relayed)
        ends[1].bind(ends[0].relayed)
        return ends

    def counter(self, name):
        output = subprocess.run(["nft", "list", "counter", "inet", "hv_relay", name], check=True, capture_output=True, text=True)
        return [int(value) for value in re.search(r"packets (\d+) bytes (\d+)", output.stdout).groups()]


def exchange(ends, count=100, data=WIREGUARD):
    """양쪽이 count개씩 보내고 각각 온전히 받은 수를 돌려준다."""
    for _ in range(count):
        for end in ends:
            end.send(data)
        time.sleep(0.002)
    return [sum(received == data for received in end.receive(0.3)) for end in ends]


def refused(action):
    try:
        action()
    except (TurnError, ControlRejected) as error:
        return getattr(error, "reason", None) or str(error)
    return None


def cut_after(ends, action):
    """action을 시작한 때부터 마지막으로 데이터가 도착한 때까지의 초. 20ms마다 보내고, 0.5초 동안 오지 않으면 끊긴 것으로 본다."""
    if exchange(ends, 20) != [20, 20]:
        raise SystemExit("끊기 전에 중계가 되지 않음")
    start = time.monotonic()
    action()
    last = time.monotonic()
    while time.monotonic() - start < 10 and time.monotonic() - last < 0.5:
        for end in ends:
            end.send(WIREGUARD)
        if any(end.receive(0.01) for end in ends):
            last = time.monotonic()
    return round(last - start, 2)


def forwarding(lab):
    ends = lab.pair("cli", "home")
    check("할당: 중계 주소가 서버 공인 주소의 가상 포트", all(end.relayed[0] == lab.args.server and end.relayed[1] >= 49152 for end in ends))
    received = exchange(ends)
    check("두 NAT 뒤의 기기가 채널로 100개씩 주고받음", received == [100, 100], received)
    size = bytes([4, 0, 0, 0]) + bytes(1448)
    received = exchange(ends, data=size)
    check("터널 MTU 1420의 가장 큰 WireGuard 패킷(1452바이트)", received == [100, 100], received)
    ends[0].permit(ends[1].relayed)
    ends[1].permit(ends[0].relayed)
    ends[0].send(WIREGUARD, peer=ends[1].relayed)
    check("Send 지시로도 전달", ends[1].receive(0.3) == [WIREGUARD])
    check("할당 갱신", ends[0].refresh() == 600)
    ends[0].send(b"GET / HTTP/1.1\r\n\r\n")
    check("WireGuard도 STUN도 아닌 데이터는 버림", ends[1].receive(0.3) == [])
    return ends


def isolation(lab, ends):
    others = lab.pair("other", "otherhome")
    check("다른 쌍도 동시에 중계됨", exchange(others, 20) == [20, 20])
    server = lab.args.server
    codes = {peer: refused(lambda: others[0].permit((peer, 80))) for peer in
             ("127.0.0.1", "10.2.0.2", "169.254.169.254", "203.0.113.20", "0.0.0.0", "224.0.0.1")}
    check("다른 주소로의 권한 요청은 모두 403", set(codes.values()) == {"403"}, codes)
    ports = {port: refused(lambda: others[0].bind((server, port), 0x4001)) for port in
             (22, 3478, 3479, lab.args.control_port, ends[0].relayed[1], ends[1].relayed[1], others[0].relayed[1])}
    check("서버의 다른 포트, 다른 쌍의 할당, 자기 할당으로의 채널은 모두 403", set(ports.values()) == {"403"}, ports)
    others[0].permit((server, 80))  # 권한은 주소 단위라 받아들여지지만 데이터마다 포트를 다시 본다
    for port in ports:
        others[0].send(WIREGUARD, peer=(server, port))
    check("다른 쌍에는 아무것도 도착하지 않음", [end.receive(0.3) for end in ends] == [[], []])
    check("중계 서버가 두 NAT 말고 다른 곳으로 보낸 패킷 0", lab.counter("elsewhere")[0] == 0)
    return others


def hostile_packets(lab, ends):
    server = (lab.args.server, 3479)
    allocate, replayed = message(ALLOCATE, [(TRANSPORT, bytes([17, 0, 0, 0]))]), ends[0].last_request
    outsider = udp("home")
    tampered = bytearray(ends[0].signed(REFRESH, []))
    tampered[-1] ^= 1
    packets = [b"", b"\x00", allocate[:19], allocate[:-1], allocate + b"\x00", allocate[:2] + b"\xff\xff" + allocate[4:],
               allocate[:20] + b"\x00\x19\xff\xff" + allocate[24:], b"\x40\x00\xff\xff", b"\x40\x00\x00\x04\x04\x00\x00\x00",
               bytes(1500), b"\xff" * 1500, bytes(tampered), replayed]
    for _ in range(20):
        for packet in packets:
            outsider.sendto(packet, server)
    outsider.settimeout(0.3)
    kinds = set()
    with contextlib.suppress(socket.timeout):
        while True:
            answer = parse(outsider.recv(65535))
            kinds.add(answer and answer[0] & CLASS_MASK)
    check("할당이 없는 곳의 잘못된 패킷, 변조, 재생에는 성공 응답이 없음", SUCCESS not in kinds, kinds)
    time.sleep(2.5)  # 같은 NAT 뒤라 응답 제한이 찰 때까지
    ends[0].sock.sendto(bytes(tampered), server)
    answers = [ends[0].exchange(ends[0].last_request)[0] & CLASS_MASK for _ in range(5)]
    check("같은 요청의 재전송은 처음의 성공 응답을 받음", set(answers) == {SUCCESS})
    check("그 뒤에도 중계가 정상", exchange(ends, 20) == [20, 20] and lab.relays[3479].poll() is None)


def unsigned_flood(lab, ends):
    """cli 쪽 NAT 주소에서 인증 없는 요청을 쏟아낸다. 같은 주소의 맺은 중계는 그대로여야 한다."""
    time.sleep(3)
    flood = udp("cli")
    flood.settimeout(0.0)
    replies, sizes, received = 0, set(), [0, 0]
    request = message(ALLOCATE, [(TRANSPORT, bytes([17, 0, 0, 0]))])
    for _ in range(100):  # 약 2초에 2000개
        for _ in range(20):
            flood.sendto(message(ALLOCATE, [(TRANSPORT, bytes([17, 0, 0, 0]))]), (lab.args.server, 3479))
        for end in ends:
            end.send(WIREGUARD)
        for index, end in enumerate(ends):
            received[index] += len(end.receive(0.01))
        with contextlib.suppress(BlockingIOError):
            while True:
                sizes.add(len(flood.recv(65535)))
                replies += 1
    received = [count + len(end.receive(0.3)) for count, end in zip(received, ends)]
    check("인증 없는 요청 2000개에 답한 수가 출발지 제한 안", 1 <= replies <= 30, f"{replies}개, 요청 {len(request)}바이트에 응답 {sizes}바이트")
    check("그동안 같은 주소의 맺은 중계는 잃지 않음", received == [100, 100], received)


def many_devices_behind_one_nat(lab):
    """기기 20대가 한 NAT 뒤에서 한꺼번에 첫 요청을 보내고 rtc-turn 클라이언트의 간격으로 다시 보낸다."""
    time.sleep(3)
    waiting = {udp("cli"): message(ALLOCATE, [(TRANSPORT, bytes([17, 0, 0, 0]))]) for _ in range(20)}
    start, last = time.monotonic(), None
    for at in (0.0, 0.2, 0.6, 1.4, 3.0, 4.6):
        time.sleep(max(0.0, start + at - time.monotonic()))
        for sock, request in waiting.items():
            sock.sendto(request, (lab.args.server, 3479))
        time.sleep(0.1)
        for sock in list(waiting):
            sock.settimeout(0.0)
            with contextlib.suppress(BlockingIOError):
                sock.recv(2048)
                del waiting[sock]
                last = round(time.monotonic() - start, 1)
        if not waiting:
            break
    check("한 NAT 뒤 기기 20대가 동시에 시작해도 모두 응답을 받음", not waiting and last < 5, f"{last}초")


def unavailable(lab):
    """중계 서버는 살아서 인증 전 요청에는 답하지만(401) 할당은 해 주지 않는다. 그 답도 한도 밖이라 기기에는 시간 초과로 보인다."""
    reason = refused(lambda: lab.pair("cli", "home", 3480))
    sock = udp("home")
    probe = TurnClient(sock, {"server": f"{lab.args.server}:3480", "username": "", "realm": "", "password": ""})
    kind = probe.exchange(message(ALLOCATE, [(TRANSPORT, bytes([17, 0, 0, 0]))]))[0]
    return reason == "timeout" and kind & CLASS_MASK == CLASS_MASK and lab.relays[3480].poll() is None


def excluded_bytes(lab):
    """종료할 때 남긴 통계에서 한도에 넣지 않은 양."""
    report = [line for line in lab.log(3480).splitlines() if "Counters" in line][-1]
    return sum(int(re.search(rf"{name}: (\d+)", report).group(1)) for name in ("outside_received_bytes", "unsigned_reply_bytes"))


def quota(lab):
    limit = 300_000
    lab.init_usage(3480)
    lab.start(3480, "--limit-bytes", str(limit))
    ends = lab.pair("cli", "home", 3480)
    rounds = 0
    while exchange(ends, 20) == [20, 20] and rounds < 100:
        rounds += 1
    sent = lab.counter("small_out")[1]
    check("한도에서 멈춤", 0 < rounds < 100 and lab.recorded(3480)["exhausted"], lab.recorded(3480))
    exchange(ends, 20)
    check("소진 뒤 나간 데이터 0", lab.counter("small_out")[1] == sent)
    check("소진 뒤 새 할당 거부", unavailable(lab))
    for name, how in (("정상 종료", signal.SIGTERM), ("SIGKILL", signal.SIGKILL)):
        lab.stop(3480, how)
        if how == signal.SIGTERM:
            # 커널이 센 송수신 합에서 우리가 뺐다고 적은 양을 빼면 한도에 넣은 양이다. 한도를 넘겨 받은 마지막 하나까지만 봐준다.
            counted = lab.counter("small_in")[1] + lab.counter("small_out")[1] - excluded_bytes(lab)
            recorded = lab.recorded(3480)["used"]
            check("송수신 합이 한도 안이고 기록보다 많지 않음", counted <= recorded <= limit + 200, f"{counted}/{recorded}/{limit}바이트")
        lab.start(3480, "--limit-bytes", str(limit))
        check(f"{name} 뒤 재시작해도 거부", unavailable(lab))
    lab.stop(3480)
    recorded, before = lab.recorded(3480)["used"], lab.counter("small_in")[1] + lab.counter("small_out")[1]
    lab.start(3480, "--limit-bytes", str(limit * 4))
    ends = lab.pair("cli", "home", 3480)
    check("한도를 올려 재시작하면 다시 중계", exchange(ends, 20) == [20, 20])
    lab.stop(3480)
    counted = lab.counter("small_in")[1] + lab.counter("small_out")[1] - before - excluded_bytes(lab)
    recorded = lab.recorded(3480)["used"] - recorded
    check("정상 종료 뒤의 기록이 커널이 센 양과 같음", counted == recorded, f"{counted}/{recorded}바이트")
    with open(lab.usage[3480], "w") as file:
        json.dump({"month": "2026-01", "used": limit, "exhausted": True}, file)
    lab.start(3480, "--limit-bytes", str(limit))
    check("지난달 기록이면 0부터 다시 셈", exchange(lab.pair("cli", "home", 3480), 20) == [20, 20])
    for name, text in (("손상된", "{"), ("없는", None), ("미래 달의", '{"month": "9999-01", "used": 0, "exhausted": false}')):
        lab.stop(3480)
        with contextlib.suppress(FileNotFoundError):
            os.remove(lab.usage[3480])
        if text:
            with open(lab.usage[3480], "w") as file:
                file.write(text)
        lab.start(3480, "--limit-bytes", str(limit))
        check(f"{name} 사용량 파일이면 거부", unavailable(lab))
    lab.stop(3480)


def exhausted_answer(lab):
    """제어 서버가 보는 사용량 파일(3479)이 소진되면 자격 증명 대신 이유를 알린다."""
    lab.stop(3479)
    before = lab.recorded(3479)
    lab.start(3479, "--limit-bytes", "1000")
    reason = refused(lambda: lab.credentials("cli", "home"))
    check("소진되면 제어 서버가 relay_quota_exhausted로 답함", reason == "relay_quota_exhausted", reason)
    lab.stop(3479)
    check("정상 종료와 재시작에 사용량이 유지됨", lab.recorded(3479)["used"] == before["used"], before["used"])
    lab.start(3479)


def revocation(lab):
    ends, others = lab.pair("cli", "home"), lab.pair("other", "otherhome")
    seconds = cut_after(others, lambda: lab.admin("unpair", "other", "otherhome"))
    check("쌍 취소 뒤 2초 안에 끊김", seconds <= 2, f"{seconds}초")
    check("취소한 쌍의 자격 증명으로 새 할당 거부", refused(TurnClient(udp("cli"), others[0].credentials).allocate) == "401")
    check("다른 쌍의 중계는 유지", exchange(ends, 20) == [20, 20])
    seconds = cut_after(ends, lambda: lab.admin("revoke", "home"))
    check("기기 폐기 뒤 2초 안에 끊김", seconds <= 2, f"{seconds}초")
    check("폐기한 기기의 자격 증명으로 새 할당 거부", refused(TurnClient(udp("home"), ends[1].credentials).allocate) == "401")
    check("폐기한 기기는 자격 증명을 받지 못함", refused(lambda: lab.credentials("home", "cli")) == "revoked_device")


def control_outage(lab):
    lab.admin("pair", "other", "otherhome")
    ends = lab.pair("other", "otherhome")
    os.kill(lab.args.control_pid, signal.SIGKILL)
    start = time.monotonic()
    time.sleep(50)
    check("제어 서버가 죽고 50초까지는 중계 유지", exchange(ends, 20) == [20, 20])
    last = time.monotonic()
    while time.monotonic() - start < 75 and time.monotonic() - last < 1:
        if sum(exchange(ends, 5)):
            last = time.monotonic()
    check("약 60초 뒤 모두 닫힘", 58 <= last - start <= 63, f"{last - start:.1f}초")


def main():
    parser = argparse.ArgumentParser()
    for name in ("run-dir", "server", "control-dir", "binary"):
        parser.add_argument(f"--{name}", required=True)
    for name in ("control-port", "control-pid"):
        parser.add_argument(f"--{name}", type=int, required=True)
    lab = Lab(parser.parse_args())
    lab.init_usage(3479)
    lab.start(3479)
    ends = forwarding(lab)
    others = isolation(lab, ends)
    hostile_packets(lab, ends)
    unsigned_flood(lab, ends)
    many_devices_behind_one_nat(lab)
    quota(lab)
    exhausted_answer(lab)
    revocation(lab)
    control_outage(lab)
    secrets = [end.username.decode() for end in ends + others] + [end.key.hex() for end in ends + others]
    logs = lab.log(3479) + lab.log(3480)
    check("중계 서버 로그에 이름, 키, 기기 주소가 없음", not any(secret in logs for secret in secrets) and "203.0.113." not in logs)
    check("중계 서버가 정상 종료(0)", lab.stop(3479) == 0)
    print(f"      합계: 통과 {sum(results)}, 실패 {len(results) - sum(results)}")
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()
