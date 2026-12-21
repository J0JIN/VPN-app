"""lab-control의 보조 클라이언트: 폐기 지연 측정용 폴링, 폐기 뒤 세션 요청, 집계 조회. 결과는 JSON으로 출력한다."""
import argparse
import json
import time

from control.client import ControlClient, ControlRejected

POLL_INTERVAL = 0.05


def poll(client, peer, limit_seconds=30.0):
    """활성 세션의 후보를 거부될 때까지 읽는다. 마지막 성공 시각과 첫 거부 시각(epoch 초)을 남긴다."""
    session = client.open_session(peer)["session"]
    result = {"requests": 0, "last_ok_at": None, "rejected_at": None, "reason": None}
    deadline = time.time() + limit_seconds
    while time.time() < deadline:
        sent_at = time.time()
        try:
            client.get_offer(session)
            result["last_ok_at"] = sent_at
        except ControlRejected as rejected:
            if rejected.reason == "rate_limited":  # 폐기가 늦어져 빈도 제한에 먼저 걸리면 기다렸다 다시 묻는다
                result["rate_limited"] = result.get("rate_limited", 0) + 1
                time.sleep(1.0)
                continue
            result.update(rejected_at=time.time(), reason=rejected.reason)
            break
        finally:
            result["requests"] += 1
        time.sleep(POLL_INTERVAL)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", required=True)
    parser.add_argument("--control-port", type=int, required=True)
    for name in ("control-cert", "control-key", "control-ca"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("command", choices=("poll", "open", "stats"))
    parser.add_argument("--peer")
    parser.add_argument("--out")
    args = parser.parse_args()
    client = ControlClient(args.server, args.control_port, args.control_cert, args.control_key, args.control_ca)
    if args.command == "poll":
        result = poll(client, args.peer)
    elif args.command == "open":
        try:
            result = {"session_issued": bool(client.open_session(args.peer))}
        except ControlRejected as rejected:
            result = {"session_issued": False, "reason": rejected.reason}
    else:
        result = client.stats()
    output = json.dumps(result)
    if args.out:
        with open(args.out, "w") as file:
            file.write(output)
    else:
        print(output)


if __name__ == "__main__":
    main()
