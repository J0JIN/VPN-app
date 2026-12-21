"""실험 한 회의 관측값을 모아 합격 여부를 판정하고 JSON으로 남긴다."""
import json
import re
import sys


def load(path):
    try:
        return json.load(open(path))
    except (OSError, ValueError):
        return {}


def ping(path):
    try:
        text = open(path).read()
    except OSError:
        text = ""
    sent = re.search(r"(\d+) packets transmitted, (\d+) received", text)
    rtt = re.search(r"= ([\d.]+)/([\d.]+)/([\d.]+)/([\d.]+) ms", text)
    return {
        "sent": int(sent.group(1)) if sent else 0,
        "received": int(sent.group(2)) if sent else 0,
        "rtt_ms": dict(zip(("min", "avg", "max", "mdev"), map(float, rtt.groups()))) if rtt else None,
    }


def main(mode, run, timeout, out):
    cli, home, server = load(f"{run}/cli.json"), load(f"{run}/home.json"), load(f"{run}/server.json")
    pings = {"cli_to_home": ping(f"{run}/ping-cli.txt"), "home_to_cli": ping(f"{run}/ping-home.txt")}
    try:
        settle = float(open(f"{run}/settle_seconds").read())
    except (OSError, ValueError):
        settle = None
    peers = (cli, home)
    reached = [peer.get("reached") for peer in peers]
    pair_types = [t for peer in peers for t in ((peer.get("pair") or {}).get(k, ["없음"])[0] for k in ("local", "remote"))]
    puts = server.get("signal_puts", {})

    if mode in ("fixed", "direct"):
        checks = {
            "양쪽 CONNECTED": reached == ["CONNECTED", "CONNECTED"],
            "cli→home 100개 수신": pings["cli_to_home"]["received"] == 100,
            "home→cli 100개 수신": pings["home_to_cli"]["received"] == 100,
            "WireGuard 핸드셰이크": all((peer.get("wg") or {}).get("last_handshake", 0) > 0 for peer in peers),
            "선택 경로가 중계 아님": "relay" not in pair_types and "없음" not in pair_types,
            "서버 경유 비STUN UDP 0바이트": server.get("non_stun_udp_bytes") == 0,
        }
        if mode == "fixed":  # lab.sh가 제3자 주소에서 cli로 보낸 5개
            checks["제3자 데이터그램 5개를 버림"] = (cli.get("adapter") or {}).get("dropped_foreign_packets") == 5
    else:
        checks = {
            "양쪽 BLOCKED": reached == ["BLOCKED", "BLOCKED"],
            "ICE 단계에서 실패": all(peer.get("ice") is False for peer in peers),
            "거짓 CONNECTED 없음": all("CONNECTED" not in peer.get("history", ["CONNECTED"]) for peer in peers),
            "제한 시간 내 실패": all(peer.get("connect_seconds", 1e9) <= float(timeout) + 2 for peer in peers),
            "터널 인터페이스 내려감": all(peer.get("tunnel_interface_up") is False for peer in peers),
            "터널 내부 응답 없음": pings["cli_to_home"]["received"] == 0 and pings["home_to_cli"]["received"] == 0,
            "제어 서버에는 양쪽 모두 도달": puts.get("cli", 0) >= 1 and puts.get("home", 0) >= 1,
        }
    result = {
        "mode": mode, "pass": all(checks.values()), "checks": checks, "timeout_seconds": float(timeout),
        "settle_seconds": settle, "ping": pings, "server": server, "cli": cli, "home": home,
    }
    with open(out, "w") as f:
        json.dump(result, f, ensure_ascii=False, indent=1)

    for name, ok in checks.items():
        print(("PASS  " if ok else "FAIL  ") + name)
    for peer in peers:
        print(f"  {peer.get('name')}: {peer.get('reached')} ({peer.get('reached_reason')}), {peer.get('connect_seconds')}초, "
              f"경로 {peer.get('pair')}, 어댑터 {peer.get('adapter')}, wg {peer.get('wg')}")
    print(f"  ping {pings}")
    print(f"  서버 {server}")
    print(f"결과: {'합격' if result['pass'] else '불합격'} ({out})")
    return 0 if result["pass"] else 1


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:5]))
