"""실험 한 회의 관측값을 모아 합격 여부를 판정하고 JSON으로 남긴다."""
import json
import os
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


def control_log(run):
    try:
        return open(f"{run}/control.log").read()
    except OSError:
        return ""


def control_checks(run, test_server_puts):
    """M2: 제어 서버 경유 교환, home 폐기 뒤 활성 세션이 거부되기까지의 시간, 폐기 뒤 새 세션 거부."""
    poll, reopen, stats = load(f"{run}/revoke-poll.json"), load(f"{run}/reopen.json"), load(f"{run}/control.json")
    try:
        revoked_at = float(open(f"{run}/revoked_at").read())
    except (OSError, ValueError):
        revoked_at = None
    rejected_at, last_ok_at = poll.get("rejected_at"), poll.get("last_ok_at")
    latency = rejected_at - revoked_at if rejected_at and revoked_at else None
    try:
        control_log = open(f"{run}/control.log").read()
        public_keys = [open(f"{run}/{name}.pub").read().strip() for name in ("cli", "home")]
    except OSError:
        control_log, public_keys = "", []
    # 로그 정책: 주소, 키, ICE 자격 증명이 없어야 한다(세션 ID 전체는 session= 8자만 남기는 코드로 확인)
    log_findings = [line for line in control_log.splitlines()
                    if re.search(r"\d+\.\d+\.\d+\.\d+|PRIVATE|ufrag|pwd", line) or any(key in line for key in public_keys)]
    log_clean = bool(control_log) and not log_findings
    return {
        "revoke_to_reject_seconds": latency and round(latency, 4), "poll": poll, "reopen": reopen, "stats": stats,
        "log_bytes": len(control_log), "log_findings": log_findings,
        "checks": {
            "테스트 서버 후보 교환 미사용": not test_server_puts,
            "제어 서버 세션 1개 발급": stats.get("sessions_issued") == 1,
            "폐기 전 활성 세션 조회 성공": bool(last_ok_at and revoked_at and last_ok_at < revoked_at),
            # 인증과 세션 조회 사이에 폐기되면 끝난 세션으로 거부된다. 저절로 만료된 것이 아닌지는 아래의 집계가 본다
            "폐기 뒤 활성 세션 거부": poll.get("reason") in ("revoked_device", "session_expired") and latency is not None and latency >= 0,
            "폐기 뒤 새 세션 발급 거부": reopen.get("session_issued") is False
            and reopen.get("reason") == "pair_not_approved",
            "폐기로 끝난 세션 집계": stats.get("sessions_ended_by_revoke") == 1,
            "제어 서버 로그에 주소·키 없음": log_clean,
        },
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

    if mode in ("fixed", "direct", "control"):
        checks = {
            "양쪽 CONNECTED": reached == ["CONNECTED", "CONNECTED"],
            "cli→home 100개 수신": pings["cli_to_home"]["received"] == 100,
            "home→cli 100개 수신": pings["home_to_cli"]["received"] == 100,
            "WireGuard 핸드셰이크": all((peer.get("wg") or {}).get("last_handshake", 0) > 0 for peer in peers),
            "선택 경로가 중계 아님": "relay" not in pair_types and "없음" not in pair_types,
            "서버 경유 비STUN UDP 0바이트": server.get("non_stun_udp_bytes") == 0,
        }
        if os.environ.get("HV_STUN") == "responder" and mode != "fixed":  # NAT 뒤라 srflx는 STUN 응답기에서만 나온다
            checks["STUN 응답기로 얻은 srflx 후보로 연결"] = "srflx" in pair_types
        if mode == "fixed":  # lab.sh가 제3자 주소에서 cli로 보낸 5개
            checks["제3자 데이터그램 5개를 버림"] = (cli.get("adapter") or {}).get("dropped_foreign_packets") == 5
            if os.environ.get("HV_PEER") == "rust":  # lab.sh가 cli의 다른 프로세스에서 어댑터 소켓으로 보낸 5개
                checks["어댑터 소켓에 온 로컬 데이터그램 5개를 버림"] = \
                    (cli.get("adapter") or {}).get("dropped_local_packets") == 5
        if mode == "control":
            control = control_checks(run, puts)
            checks.update(control.pop("checks"))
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
        if os.environ.get("HV_PEER") == "rust":  # Rust 피어는 후보를 제어 서버에만 올린다
            checks["제어 서버에는 양쪽 모두 도달"] = all(
                re.search(rf"device={name} op=put_offer .*status=200", control_log(run)) for name in ("cli", "home"))
    result = {
        "mode": mode, "pass": all(checks.values()), "checks": checks, "timeout_seconds": float(timeout),
        "settle_seconds": settle, "ping": pings, "server": server, "cli": cli, "home": home,
        "control": control if mode == "control" else None,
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
    if mode == "control":
        print(f"  제어 서버: 폐기→거부 {control['revoke_to_reject_seconds']}초, 폴링 {control['poll']}, 집계 {control['stats']}")
    print(f"결과: {'합격' if result['pass'] else '불합격'} ({out})")
    return 0 if result["pass"] else 1


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:5]))
