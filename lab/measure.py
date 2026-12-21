"""lab-measure: 어댑터 비용, MTU, 루프백 접근 제한을 실험망(fixed 구성)에서 잰다.

lab.sh가 격리된 네임스페이스 안에서 부른다. 어댑터를 거친 터널(wg0, 10.99.0.0/24)과 어댑터 없이
WireGuard끼리 공용 주소로 바로 맺은 터널(wg1, 10.98.0.0/24)을 같은 실험망에서 비교한다.
송수신 도구는 lab/traffic.py에 있다.
"""
import argparse
import json
import os
import signal
import subprocess
import sys
import time

PYTHON = sys.executable
TUNNELS = {  # 이름: (cli 주소, home 주소)
    "adapter": ("10.99.0.1", "10.99.0.2"),
    "direct": ("10.98.0.1", "10.98.0.2"),
}
PUBLIC = {"cli": "203.0.113.11", "home": "203.0.113.12"}
SEGMENT_LINKS = [("cli", "eth0"), ("home", "eth0"), ("pub", "pcli"), ("pub", "phome")]
DIRECT_PORT = 51830
ECHO_PORT, TCP_PORT, UDP_PORT = 9000, 9001, 9002
TUNNEL_PAYLOAD = 1392  # 터널 MTU 1420 - IP 20 - UDP 8
GAME_PROFILES = [(60, 600), (250, 2500)]  # (초당 개수, 개수): 각 10초
UDP_RATES = [0, 20000, 30000, 50000]  # 초당 개수, 0은 송신기가 낼 수 있는 최대
TCP_SECONDS, UDP_SECONDS = 10, 5
CLOCK_TICKS = os.sysconf("SC_CLK_TCK")
# HV_PEER=rust: lab/peer.py 대신 Rust 피어(homevpn peer)로 잰다. 후보 교환은 lab.sh가 띄운 제어 서버로 한다.
RUST_PEER = os.environ.get("HV_PEER") == "rust"
RUST_BINARY = os.path.abspath("client/target/release/homevpn")


def netns(name, *command, unprivileged=False):
    # 같은 네임스페이스의 권한 없는 프로세스: 중첩 사용자 네임스페이스는 이 네트워크 네임스페이스에 대한 권한이 없다
    prefix = ["ip", "netns", "exec", name] + (["unshare", "-U"] if unprivileged else [])
    return prefix + list(command)


def log(message):
    print(f"[{time.strftime('%H:%M:%S')}] {message}", file=sys.stderr, flush=True)


def run(name, *command, unprivileged=False):
    return subprocess.run(netns(name, *command, unprivileged=unprivileged), capture_output=True, text=True, timeout=120)


def last_json(text):
    lines = [line for line in text.splitlines() if line.startswith("{")]
    return json.loads(lines[-1]) if lines else {"error": text.strip()[-300:]}


def tool(name, *arguments, unprivileged=False):
    result = run(name, PYTHON, "-m", "lab.traffic", *map(str, arguments), unprivileged=unprivileged)
    return last_json(result.stdout + result.stderr)


def start_tool(name, *arguments, unprivileged=False):
    return subprocess.Popen(netns(name, PYTHON, "-m", "lab.traffic", *map(str, arguments), unprivileged=unprivileged),
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def start_listener(name, *arguments):
    """받는 쪽 도구를 띄우고 소켓을 연 뒤에 돌려준다. 고정 대기만 하면 느린 기동 때 첫 패킷을 잃는다."""
    process = start_tool(name, *arguments)
    ready = process.stdout.readline()
    if "ready" not in ready:
        raise RuntimeError(f"{name} {arguments[0]} 기동 실패: {ready.strip()}")
    return process


def finish_tool(process, timeout=60):
    output, _ = process.communicate(timeout=timeout)
    return last_json(output)


def load_json(path):
    try:
        with open(path) as file:
            return json.load(file)
    except (OSError, ValueError):
        return {}


def load_average():
    return [float(value) for value in open("/proc/loadavg").read().split()[:3]]


def process_cpu_seconds(pid):
    fields = open(f"/proc/{pid}/stat").read().rpartition(")")[2].split()
    return (int(fields[11]) + int(fields[12])) / CLOCK_TICKS  # utime + stime


def system_cpu_seconds():
    """(바쁜 시간, 전체 시간). 호스트 전체 값이라 다른 프로세스 부하도 섞인다."""
    values = [int(value) for value in open("/proc/stat").readline().split()[1:9]]
    idle = values[3] + values[4]
    return (sum(values) - idle) / CLOCK_TICKS, sum(values) / CLOCK_TICKS


def snmp(name):
    lines = run(name, "cat", "/proc/net/snmp").stdout.splitlines()
    table = {}
    for header, values in zip(lines[::2], lines[1::2]):
        protocol = header.split(":")[0]
        table[protocol] = dict(zip(header.split()[1:], map(int, values.split()[1:])))
    return {"Udp": {key: table["Udp"][key] for key in ("InDatagrams", "OutDatagrams", "RcvbufErrors", "SndbufErrors")},
            "Ip": {key: table["Ip"][key] for key in ("FragCreates", "FragFails", "ReasmOKs", "ReasmFails")}}


def link_stats(name, interface):
    stats = json.loads(run(name, "ip", "-j", "-s", "link", "show", "dev", interface).stdout)[0]["stats64"]
    return {"tx_packets": stats["tx"]["packets"], "tx_dropped": stats["tx"]["dropped"],
            "rx_packets": stats["rx"]["packets"], "rx_dropped": stats["rx"]["dropped"]}


def difference(after, before):
    if isinstance(after, dict):
        return {key: difference(after[key], before[key]) for key in after}
    return round(after - before, 4) if isinstance(after, float) else after - before


def ping(name, target, count, interval, size=56, dont_fragment=False):
    command = ["ping", "-n", "-c", str(count), "-i", str(interval), "-W", "1", "-s", str(size)]
    if dont_fragment:
        command += ["-M", "do"]
    result = run(name, *command, target)
    rtts = sorted(float(line.split("time=")[1].split()[0]) for line in result.stdout.splitlines() if "time=" in line)
    errors = sorted({line.strip() for line in (result.stdout + result.stderr).splitlines()
                     if "error" in line or "too long" in line or "wrong data" in line})
    summary = {"sent": count, "received": len(rtts), "errors": errors}
    if rtts:
        summary.update(median_ms=rtts[len(rtts) // 2], p95_ms=rtts[int(len(rtts) * 0.95) - 1] if len(rtts) >= 20 else None,
                       max_ms=rtts[-1])
    return summary


class Lab:
    def __init__(self, run_dir, server, timeout):
        self.run_dir, self.server, self.timeout = run_dir, server, timeout
        self.peers = {}
        self.server_process = None

    def start_server(self):
        self.server_process = subprocess.Popen(
            netns("pub", PYTHON, "-m", "lab.server", "--peers", f"{self.run_dir}/peers.json"),
            stderr=open(f"{self.run_dir}/server.log", "a"))
        for _ in range(50):
            if run("pub", PYTHON, "-m", "lab.server", "--stats", self.server).returncode == 0:
                return
            time.sleep(0.1)
        raise RuntimeError("테스트 서버가 뜨지 않음")

    def stop_server(self):
        self.server_process.kill()  # 실행 환경에 따라 SIGTERM이 무시된 채 상속되는 경우가 있었다
        self.server_process.wait()

    def reset_wireguard(self):
        for name in ("cli", "home"):
            subprocess.run(["ip", "-n", name, "link", "del", "wg0"], check=False)
            subprocess.run(["ip", "-n", name, "link", "add", "wg0", "type", "wireguard"], check=True)

    def start_peers(self):
        """lab.sh의 peer()와 같은 인자로 띄우고 양쪽 상태가 정해질 때까지 기다린다."""
        directions = {"cli": ("home", "10.99.0.1", "10.99.0.2", ["--controlling"]),
                      "home": ("cli", "10.99.0.2", "10.99.0.1", [])}
        for name, (other, address, peer_ip, extra) in directions.items():
            status = f"{self.run_dir}/{name}.json"
            if os.path.exists(status):
                os.remove(status)
            command = [RUST_BINARY, "peer"] if RUST_PEER else [PYTHON, "-m", "lab.peer"]
            if RUST_PEER:
                extra = extra + ["--control-cert", f"{self.run_dir}/{name}-control.pem",
                                 "--control-key", f"{self.run_dir}/{name}-control.key",
                                 "--control-ca", f"{self.run_dir}/control/ca.pem"]
            self.peers[name] = subprocess.Popen(netns(
                name, *command, "--name", name, "--peer", other, "--server", self.server,
                "--key", f"{self.run_dir}/{name}.key", "--pubkey", self.public_key(name),
                "--peer-pubkey", self.public_key(other), "--wg-addr", address + "/24", "--peer-ip", peer_ip,
                "--timeout", str(self.timeout), "--status", status, *extra),
                stderr=open(f"{self.run_dir}/{name}.log", "a"))
        deadline = time.monotonic() + self.timeout + 10
        while time.monotonic() < deadline:
            states = [self.status(name).get("state") for name in self.peers]
            if all(state in ("CONNECTED", "BLOCKED") for state in states):
                break
            time.sleep(0.1)
        return {name: {"state": self.status(name).get("state"), "reason": self.status(name).get("reason")}
                for name in self.peers}

    def stop_peers(self):
        for process in self.peers.values():
            process.send_signal(signal.SIGTERM)
        for process in self.peers.values():
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        final = {name: {key: self.status(name).get(key) for key in ("reached", "reached_reason", "adapter")}
                 for name in self.peers}
        self.peers = {}
        return final

    def public_key(self, name):
        return open(f"{self.run_dir}/{name}.pub").read().strip()

    def status(self, name):
        return load_json(f"{self.run_dir}/{name}.json")

    def adapter_stats(self, name):
        """SIGUSR1을 받은 피어가 상태 파일에 어댑터 집계를 다시 쓴다(측정용 훅)."""
        before = self.status(name).get("updated")
        self.peers[name].send_signal(signal.SIGUSR1)
        for _ in range(200):
            status = self.status(name)
            if status.get("updated") != before and "adapter" in status:
                return status["adapter"]
            time.sleep(0.01)
        raise RuntimeError(f"{name} 어댑터 집계를 읽지 못함")

    def cpu_sample(self):
        busy, total = system_cpu_seconds()
        return {"time": time.monotonic(), "busy": busy, "total": total,
                "peers": {name: process_cpu_seconds(process.pid) for name, process in self.peers.items()}}

    def mark_traffic(self):
        """트래픽이 실제로 흐르는 구간의 시작과 끝. 표시하면 CPU는 이 구간으로만 계산한다(기동·수신 대기 제외)."""
        self.traffic_marks.append(self.cpu_sample())

    def snapshot(self, tunnel):
        """집계 변화 계산용. 어댑터 집계는 어댑터 터널에서만 의미가 있다."""
        values = {"snmp": {name: snmp(name) for name in ("cli", "home")},
                  "link": {name: link_stats(name, "wg0" if tunnel == "adapter" else "wg1") for name in ("cli", "home")}}
        if tunnel == "adapter":
            values["adapter"] = {name: self.adapter_stats(name) for name in self.peers}
        return values

    def measured(self, tunnel, action):
        """action을 실행하고 그동안의 CPU, 어댑터 집계, 커널 집계 변화를 붙인다."""
        load = load_average()
        self.traffic_marks = []
        before = self.snapshot(tunnel)
        cpu_before = self.cpu_sample()
        result = action()
        cpu_after = self.cpu_sample()
        after = self.snapshot(tunnel)
        if len(self.traffic_marks) == 2:
            cpu_before, cpu_after = self.traffic_marks
        cpu_change = difference(cpu_after, cpu_before)
        seconds = cpu_change["time"]
        result.update(difference(after, before), load_average=load, cpu_window_seconds=round(seconds, 3),
                      peer_cpu_percent={name: round(100 * used / seconds, 1) for name, used in cpu_change["peers"].items()},
                      system_busy_cores=round(cpu_change["busy"] / cpu_change["total"] * os.cpu_count(), 2)
                      if cpu_change["total"] else None)
        return result


def performance(lab, tunnel):
    home_address = TUNNELS[tunnel][1]
    log(f"{tunnel}: 성능")
    results = {"load_average": load_average(),
               "ping": lab.measured(tunnel, lambda: ping("cli", home_address, 1000, 0.01))}

    def probe(rate, count):
        return dict(tool("cli", "udp-probe", "--host", home_address, "--port", ECHO_PORT, "--size", 100,
                         "--rate", rate, "--count", count), rate=rate, size=100)

    echo = start_listener("home", "udp-echo", "--port", ECHO_PORT)
    results["game"] = [lab.measured(tunnel, lambda: probe(rate, count)) for rate, count in GAME_PROFILES]

    def probe_during_download():
        """같은 방향으로 TCP 대량 전송이 도는 동안의 게임형 지연(내려받기 중 게임)."""
        sink = start_listener("home", "tcp-sink", "--port", TCP_PORT)
        sender = start_tool("cli", "tcp-send", "--host", home_address, "--port", TCP_PORT, "--seconds", 12)
        time.sleep(1)
        lab.mark_traffic()
        result = probe(60, 600)
        lab.mark_traffic()
        finish_tool(sender)
        result["download"] = finish_tool(sink)
        return result
    results["game_during_download"] = lab.measured(tunnel, probe_during_download)
    echo.kill()
    echo.wait()

    def tcp():
        sink = start_listener("home", "tcp-sink", "--port", TCP_PORT)
        lab.mark_traffic()
        sent = tool("cli", "tcp-send", "--host", home_address, "--port", TCP_PORT, "--seconds", TCP_SECONDS)
        lab.mark_traffic()
        received = finish_tool(sink)
        return {"sent": sent, "received": received,
                "mbit_per_second": round(received["bytes"] * 8 / received["seconds"] / 1e6, 1) if received.get("seconds") else None}
    results["tcp"] = lab.measured(tunnel, tcp)

    results["udp"] = []
    for rate in UDP_RATES:
        def udp():
            sink = start_listener("home", "udp-sink", "--port", UDP_PORT)
            lab.mark_traffic()
            sent = tool("cli", "udp-blast", "--host", home_address, "--port", UDP_PORT, "--size", TUNNEL_PAYLOAD,
                        "--seconds", UDP_SECONDS, "--rate", rate)
            lab.mark_traffic()
            received = finish_tool(sink)
            return {"rate": rate, "sent": sent, "received": received,
                    "loss_percent": round(100 * (1 - received["packets"] / sent["sent"]), 2) if sent.get("sent") else None,
                    "received_mbit_per_second": round(received["bytes"] * 8 / sent["seconds"] / 1e6, 1)}
        results["udp"].append(lab.measured(tunnel, udp))
    return results


def set_mtu(links, mtu):
    for name, interface in links:
        subprocess.run(["ip", "-n", name, "link", "set", interface, "mtu", str(mtu)], check=True)


def mtu_tests(lab):
    results = {}
    for tunnel, (_, home_address) in TUNNELS.items():
        results[tunnel] = {
            "df_largest_fit": ping("cli", home_address, 5, 0.05, size=TUNNEL_PAYLOAD, dont_fragment=True),
            "df_one_over": ping("cli", home_address, 5, 0.05, size=TUNNEL_PAYLOAD + 1, dont_fragment=True),
            "fragmented_3000": ping("cli", home_address, 5, 0.05, size=3000),
        }
    log("MTU")
    for outer_mtu in (1400, 1280):
        set_mtu(SEGMENT_LINKS, outer_mtu)
        for tunnel, (_, home_address) in TUNNELS.items():
            def checks():
                return {"df_largest_fit": ping("cli", home_address, 5, 0.05, size=TUNNEL_PAYLOAD, dont_fragment=True),
                        "fragmented_3000": ping("cli", home_address, 5, 0.05, size=3000),
                        "tcp": tcp_brief(home_address)}
            results[tunnel][f"outer_{outer_mtu}"] = lab.measured(tunnel, checks)
        set_mtu(SEGMENT_LINKS, 1500)
    # 어댑터가 큰 데이터그램을 자르지 않는지: 터널 MTU를 9000으로 올리고 DF 핑의 응답과 내용 검사를 본다
    tunnel_links = [("cli", "wg0"), ("home", "wg0"), ("cli", "wg1"), ("home", "wg1")]
    set_mtu(tunnel_links, 9000)
    for tunnel, (_, home_address) in TUNNELS.items():
        results[tunnel]["tunnel_9000_df_8972"] = lab.measured(
            tunnel, lambda: ping("cli", home_address, 5, 0.05, size=8972, dont_fragment=True))
    set_mtu(tunnel_links, 1420)
    return results


def tcp_brief(home_address):
    sink = start_listener("home", "tcp-sink", "--port", TCP_PORT)
    tool("cli", "tcp-send", "--host", home_address, "--port", TCP_PORT, "--seconds", 3)
    received = finish_tool(sink)
    return {"bytes": received.get("bytes"),
            "mbit_per_second": round(received["bytes"] * 8 / received["seconds"] / 1e6, 1) if received.get("seconds") else None}


def loopback_while_connected(lab):
    """연결된 상태에서 같은 기기(cli)의 다른 프로세스가 어댑터·WireGuard 포트에 접근한다."""
    home_address = TUNNELS["adapter"][1]
    initiation_like = "01000000" + "00" * 144  # WireGuard 핸드셰이크 시작 메시지 길이(148바이트)와 유형만 흉내
    cases = {
        "send_to_adapter_port": lambda: tool("cli", "udp-send", "--host", "127.0.0.1", "--port", 51821,
                                             "--hex", initiation_like, "--count", 100, unprivileged=True),
        "send_to_wireguard_port": lambda: tool("cli", "udp-send", "--host", "127.0.0.1", "--port", 51820,
                                               "--hex", initiation_like, "--count", 100, unprivileged=True),
        "bind_wireguard_address_reuse": lambda: tool(
            "cli", "udp-bind", "--host", "127.0.0.1", "--port", 51820, "--seconds", 0.2,
            "--option", "SO_REUSEADDR", "--option", "SO_REUSEPORT", unprivileged=True),
        "bind_adapter_address_reuse": lambda: tool(
            "cli", "udp-bind", "--host", "127.0.0.1", "--port", 51821, "--seconds", 0.2,
            "--option", "SO_REUSEADDR", "--option", "SO_REUSEPORT", unprivileged=True),
        "spoof_wireguard_source_unprivileged": lambda: tool(
            "cli", "raw-spoof", "--port", 51821, "--src-port", 51820, "--hex", initiation_like, "--count", 100,
            unprivileged=True),
        # 실제 기기에서 root 또는 CAP_NET_RAW를 가진 프로세스에 해당한다
        "spoof_wireguard_source_privileged": lambda: tool(
            "cli", "raw-spoof", "--port", 51821, "--src-port", 51820, "--hex", initiation_like, "--count", 100),
    }
    results = {}
    for case, action in cases.items():
        log(f"루프백: {case}")
        before = {name: lab.adapter_stats(name) for name in lab.peers}
        wireguard_before = {name: tool(name, "wg-endpoint", "--interface", "wg0") for name in lab.peers}
        outcome = action()
        time.sleep(0.3)
        after = {name: lab.adapter_stats(name) for name in lab.peers}
        wireguard_after = {name: tool(name, "wg-endpoint", "--interface", "wg0") for name in lab.peers}
        results[case] = {
            "outcome": outcome,
            "adapter_change": {name: difference(after[name], before[name]) for name in after},
            "wireguard_before": wireguard_before, "wireguard_after": wireguard_after,
            "tunnel_ping_after": ping("cli", home_address, 5, 0.05),
        }
    # 커널 WireGuard는 루프백만이 아니라 모든 주소에서 듣는지 본다
    results["listening_udp_sockets"] = run("cli", "ss", "-ulnp").stdout.splitlines()
    return results


def loopback_squatters(lab):
    """피어를 띄우기 전에 같은 기기(cli)의 권한 없는 프로세스가 포트를 먼저 잡는다."""
    results = {}
    for host, port in [("127.0.0.1", 51821), ("0.0.0.0", 51821), ("127.0.0.1", 51820), ("0.0.0.0", 51820), (None, None)]:
        log(f"루프백 선점: {host}:{port}")
        lab.reset_wireguard()
        lab.start_server()
        squatter = None
        if host:
            squatter = start_tool("cli", "udp-bind", "--host", host, "--port", port, "--seconds", lab.timeout + 3,
                                  unprivileged=True)
            bound = json.loads(squatter.stdout.readline())
        states = lab.start_peers()
        tunnel = ping("cli", TUNNELS["adapter"][1], 3, 0.05)
        final = lab.stop_peers()
        lab.stop_server()
        case = f"{host}:{port}" if host else "control_no_squatter"
        results[case] = {"squatter_bound": bound if host else None, "states": states, "tunnel_ping": tunnel,
                         "adapter": {name: final[name]["adapter"] for name in final},
                         "squatter_received": finish_tool(squatter, timeout=lab.timeout + 10) if squatter else None}
    return results


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--run-dir", required=True)
    parser.add_argument("--server", required=True)
    parser.add_argument("--timeout", type=float, required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    lab = Lab(args.run_dir, args.server, args.timeout)
    report = {"started": time.time(), "load_average_start": load_average()}
    lab.start_server()
    report["connect"] = lab.start_peers()
    log(f"연결: {report['connect']}")
    if any(state["state"] != "CONNECTED" for state in report["connect"].values()):
        print(json.dumps(report, ensure_ascii=False, indent=1))
        return 1
    # 비교용 터널은 ICE 후보 수집이 끝난 뒤에 만든다. 먼저 만들면 그 주소가 후보로 올라간다.
    for name, other in (("cli", "home"), ("home", "cli")):
        own, peer_ip = TUNNELS["direct"] if name == "cli" else TUNNELS["direct"][::-1]
        run(name, PYTHON, "-m", "lab.traffic", "wg-direct", "--interface", "wg1", "--key", f"{args.run_dir}/{name}.key",
            "--peer-pubkey", lab.public_key(other), "--endpoint", PUBLIC[other], "--listen-port", str(DIRECT_PORT),
            "--address", own + "/24", "--peer-ip", peer_ip)
    ping("cli", TUNNELS["direct"][1], 3, 0.2)  # 비교용 터널 핸드셰이크

    report["performance"] = {tunnel: performance(lab, tunnel) for tunnel in TUNNELS}
    report["mtu"] = mtu_tests(lab)
    report["peer"] = "rust" if RUST_PEER else "python"
    # 루프백 시나리오는 Python 어댑터의 고정 포트(51821)를 전제로 한다. Rust 어댑터는 커널이 고른 포트를 쓴다.
    if not RUST_PEER:
        report["loopback_connected"] = loopback_while_connected(lab)
    lab.stop_peers()
    lab.stop_server()
    if not RUST_PEER:
        report["loopback_squatters"] = loopback_squatters(lab)
    report["load_average_end"] = load_average()

    os.makedirs(os.path.dirname(args.out), exist_ok=True)
    with open(args.out, "w") as file:
        json.dump(report, file, ensure_ascii=False, indent=1)
    print(f"결과: {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
