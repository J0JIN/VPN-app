"""Windows 집 출구 시험의 중계. 표준 라이브러리만 쓴다.

  python lab/windows/home_lab.py <ssh 대상> <원격 저장소 폴더> <공유 폴더> <결과 폴더>    개발 PC에서
  python3 lab/windows/home_lab.py remote <소켓 폴더>                                     home_lab.sh가 네임스페이스 안에서

개발 PC에서는 127.0.0.1에만 듣는다: TCP 8443(제어 서버, ssh -L), UDP 3478(STUN), UDP 40000(Home Agent로 가는 데이터),
UDP 3479(집 중계 서버).
게스트는 VirtualBox NAT의 10.0.2.2로 여기에 닿는다. 게스트가 결과 폴더의 request에 적은 명령을 실행하고 ack에 답한다:
udp-off, udp-on, relay-off, relay-on, quota(중계 한도 소진. 되돌리지 못한다), revoke.
"""
import os
import pathlib
import socket
import struct
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from scripts.stun_responder import response  # noqa: E402

DATA_PORT = 40000
RELAY_PORT = 3479
HEADER = struct.Struct("!HH")  # 길이, 게스트 소켓 번호


def send_frame(stream, lock, client, data):
    with lock:
        stream.sendall(HEADER.pack(len(data), client) + data)


def read_frames(stream):
    reader = stream.makefile("rb")
    while len(header := reader.read(HEADER.size)) == HEADER.size:
        length, client = HEADER.unpack(header)
        yield client, reader.read(length)


def pump(source, target):
    try:
        while data := source.recv(65536):
            target.sendall(data)
        target.shutdown(socket.SHUT_WR)
    except OSError:
        pass


def background(function, *arguments):
    threading.Thread(target=function, args=arguments, daemon=True).start()


# ---- 네임스페이스 안 ----
def remote(folder):
    agent = {}  # STUN으로 알아낸 Agent의 ICE 소켓 주소

    def stun():
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind(("10.0.2.2", 3478))
        while True:
            request, address = sock.recvfrom(1500)
            if answer := response(request, ("10.0.2.2", DATA_PORT)):
                agent["address"] = address
                sock.sendto(answer, address)

    def listen(name, handler):
        server = socket.socket(socket.AF_UNIX)
        server.bind(f"{folder}/{name}.sock")
        server.listen()
        while True:
            background(handler, server.accept()[0])

    def control(stream):
        upstream = socket.create_connection(("10.0.2.2", 8443))
        background(pump, upstream, stream)
        pump(stream, upstream)

    def run(variable):
        def handler(stream):
            stream.sendall(subprocess.run(os.environ[variable].split(), capture_output=True).stdout)
            stream.close()
        return handler

    def udp(stream, target):  # target: 지금 보낼 곳. 아직 모르면 None
        sockets, lock = {}, threading.Lock()

        def back(client, sock):
            try:
                while True:
                    send_frame(stream, lock, client, sock.recv(65535))
            except OSError:  # 시간 초과나 닫힌 상대. 연결마다 포트가 바뀐다. 닫지 않으면 수백 번 뒤 소켓을 더 열지 못한다
                sockets.pop(client, None)
                sock.close()

        for client, data in read_frames(stream):
            if not (address := target()):
                continue
            if not (sock := sockets.get(client)):
                sockets[client] = sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                sock.settimeout(120)
                sock.connect(address)
                background(back, client, sock)
            try:
                sock.send(data)
            except OSError:  # 상대가 소켓을 닫음
                pass

    background(stun)
    background(listen, "control", control)
    background(listen, "revoke", run("HV_REVOKE"))
    background(listen, "quota", run("HV_QUOTA"))
    background(listen, "turn", lambda stream: udp(stream, lambda: ("10.0.2.2", RELAY_PORT)))
    listen("udp", lambda stream: udp(stream, lambda: agent.get("address")))


# ---- 개발 PC ----
def local(target, repository, share, results):
    # ssh -L의 소켓 경로는 절대 경로여야 한다
    repository = subprocess.run(["ssh", target, f"cd {repository} && pwd"], check=True, capture_output=True, text=True).stdout.strip()
    work = f"{repository}/.lab/w"
    share, results = pathlib.Path(share), pathlib.Path(results)
    subprocess.run(["ssh", target, f"mkdir -p -m 700 {work} && rm -f {work}/ready"], check=True)
    for name in ("windows.csr", "windows.fingerprint", "windows.pub"):
        text = (results / name).read_text(encoding="utf-8-sig").replace("\r\n", "\n").strip() + "\n"
        subprocess.run(["ssh", target, f"cat > {work}/{name}"], input=text.encode(), check=True)
    commands = {"revoke": 18443, "quota": 18446}
    forwards = {8443: "control", **{port: name for name, port in commands.items()}, 18444: "udp", 18445: "turn"}
    arguments = [part for port, name in forwards.items() for part in ("-L", f"127.0.0.1:{port}:{work}/{name}.sock")]
    ssh = subprocess.Popen(["ssh", "-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=15", *arguments, target,
                            f"cd {repository} && bash lab/windows/home_lab.sh"], stdin=subprocess.PIPE)
    for _ in range(100):
        if ssh.poll() is not None:
            sys.exit("집 쪽을 띄우지 못함")
        if subprocess.run(["ssh", target, f"test -e {work}/ready"]).returncode == 0:
            break
        time.sleep(0.3)
    else:
        ssh.terminate()
        sys.exit("집 쪽이 준비되지 않음")
    (share / "home").mkdir(exist_ok=True)
    for name in ("windows.pem", "ca.pem", "home.pub"):
        (share / "home" / name).write_bytes(subprocess.run(["ssh", target, f"cat {work}/{name}"], check=True, capture_output=True).stdout)

    passing = {"udp": True, "relay": True}

    def bridge(name, port, forward):  # 게스트가 port로 보낸 UDP를 ssh로 잇는다
        stream, lock = socket.create_connection(("127.0.0.1", forward)), threading.Lock()
        data = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        data.bind(("127.0.0.1", port))
        clients, addresses = {}, {}
        # 닿지 않는 포트로 보낸 뒤의 수신이 ConnectionReset으로 실패하지 않게 한다
        if hasattr(socket, "SIO_RCVALL"):
            import ctypes
            returned = ctypes.c_ulong()
            ctypes.windll.ws2_32.WSAIoctl(ctypes.c_size_t(data.fileno()), 0x9800000C, ctypes.byref(ctypes.c_ulong(0)), 4,
                                          None, 0, ctypes.byref(returned), None, None)

        def guest_to_home():
            while True:
                packet, address = data.recvfrom(65535)
                if address not in clients:
                    clients[address] = len(clients)
                    addresses[clients[address]] = address
                if passing[name]:
                    send_frame(stream, lock, clients[address], packet)

        def home_to_guest():
            for client, packet in read_frames(stream):
                if passing[name]:
                    data.sendto(packet, addresses[client])
            print("집 쪽과 이은 중계가 끊김", flush=True)
            ssh.terminate()

        background(guest_to_home)
        background(home_to_guest)

    def stun():
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind(("127.0.0.1", 3478))
        while True:
            request, address = sock.recvfrom(1500)
            if answer := response(request, ("198.51.100.7", address[1])):  # 아무도 쓰지 않는 문서용 주소
                sock.sendto(answer, address)

    bridge("udp", DATA_PORT, 18444)
    bridge("relay", RELAY_PORT, 18445)
    background(stun)
    print("준비됨", flush=True)
    request, ack = results / "request", share / "home" / "ack"
    ack.write_text("")
    done = request.read_text() if request.exists() else ""
    while ssh.poll() is None:
        time.sleep(0.2)
        text = request.read_text() if request.exists() else ""
        if text == done or not text.endswith("\n"):
            continue
        done = text
        number, command = text.split()  # "<번호> <명령>"
        if command in ("udp-off", "udp-on", "relay-off", "relay-on"):
            name, state = command.split("-")
            passing[name] = state == "on"
        elif command in commands:
            with socket.create_connection(("127.0.0.1", commands[command])) as stream:
                assert stream.recv(100), f"{command} 실패"
        else:
            sys.exit(f"모르는 명령: {command}")
        print(time.strftime("%H:%M:%S"), command, flush=True)
        ack.write_text(number)


if __name__ == "__main__":
    if sys.argv[1:2] == ["remote"]:
        remote(sys.argv[2])
    elif len(sys.argv) == 5:
        local(*sys.argv[1:])
    else:
        sys.exit(__doc__)
