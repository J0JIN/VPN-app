"""svc-c.ps1의 기록과 VirtualBox nictrace(가상 머신 밖의 캡처)를 맞춰, 상태마다 일반 요청이 어디로 나갔는지 판정한다.

  python lab/windows/svc_judge.py <기록.tsv> <nictrace.pcap> <게이트웨이 IP 파일> [호스트 소켓 기록]

- 게스트가 UDP에 넣은 QPC로 캡처의 시각을 게스트의 시계에 맞춘다. 그 패킷은 보낸 때를 그대로 쓴다.
- 차단표가 확실히 있던 동안 허용하지 않은 곳으로 나간 패킷이 하나라도 있으면 누수다(종료 코드 1).
- 연결이 차단을 건 뒤 해제를 누르기 전에 차단표가 사라진 구간이 있으면 나간 패킷이 없어도 실패다(종료 코드 1).
- 끝까지 한 회차가 없거나, 중단된 회차가 있거나, 꺼진 동안 나간 패킷이 캡처에 없는 회차가 있으면 판정할 수 없다(종료 코드 2).
- 차단표가 걸리거나 지워진 때는 확인 간격만큼 불확실하다. 그 사이의 패킷은 누수로도 정상으로도 세지 않고 따로 적는다.
- homevpn의 ICE 연결성 검사(STUN)는 설계대로 나가는 것이라 누수로 세지 않고, 받은 후보로 간 것과 중계의 가상 포트로 간 것을 따로 적는다.
- 계획한 사례와 회차 수가 기록과 다르거나, 해제된 뒤에 나간 패킷이 없는 회차가 있으면(캡처가 끊김) 판정할 수 없다(종료 코드 2).
- 집 출구의 허용은 단계마다 좁힌다. 연결 프로세스가 끝난 "차단됨"에서는 아무것도, 이어져 있거나 연결 프로세스가 멈춘 단계(SETTLED)에서는 STUN 서버와 ICE 검사를 허용하지 않는다.
- "꺼짐에서 연결"이나 이어져 있는 단계(CARRYING)에 homevpn의 허용된 패킷이 하나도 없으면 그동안 캡처가 살아 있었는지 알 수 없어 판정할 수 없다(종료 코드 2).
- 회차가 중단됐거나 이 PC의 소켓 실패와 앞뒤 30초 안에 겹치면 표시한다.
"""
import bisect
import collections
import datetime
import ipaddress
import pathlib
import re
import struct
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import judge_capture  # noqa: E402

LAB = ipaddress.ip_address("10.0.2.2")
CANDIDATE = ipaddress.ip_address("203.0.113.20")  # home_lab.py가 알려 주는 집의 후보. 실제 인터넷에는 없는 주소다
RELEASING = ("연결됨에서 해제", "연결 중 취소", "해제됨", "회차 중단")
CARRYING = ("연결됨", "복구됨", "다시 연결됨")
SETTLED = (*CARRYING, "연결 프로세스 멈춤", "응답 없음", "응답 없음, 유예 끝")
HOME = {(6, LAB, 8443), (17, LAB, 3478), (17, LAB, 3479), (17, LAB, 40000)}


def read_log(path):
    records = [line.rstrip("\n").split("\t") for line in open(path, encoding="utf-8-sig") if line.strip()]
    frequency = next(int(record[1]) for record in records if record[0] == "frequency")
    return sorted(
        ((kind, int(start) / frequency, int(end) / frequency, text) for kind, start, end, text in records if kind != "frequency"),
        key=lambda record: record[1],
    ), frequency


def stamp(frame):
    """측정기가 9번 포트로 보낸 UDP에 든 QPC. 아니면 None."""
    body = frame[14:]
    if frame[12:14] == b"\x08\x00" and body[9] == 17:
        payload = body[(body[0] & 15) * 4 :]
    elif frame[12:14] == b"\x86\xdd" and body[6] == 17:
        payload = body[40:]
    else:
        return None
    return struct.unpack_from("<q", payload, 8)[0] if payload[2:4] == b"\x00\x09" and len(payload) >= 16 and any(payload[8:16]) else None


def ice_check(frame):
    """집 출구의 후보로 간 ICE 검사면 어느 쪽인지. 다른 프로그램의 패킷은 이 모양이 아니다."""
    destination, port = judge_capture.ice_check(frame) or (None, 0)
    if destination == CANDIDATE:
        return "받은 후보"
    return "중계 가상 포트" if destination == LAB and port >= 49152 else None


def sent_packets(capture, frequency):
    """(게스트 시각, 시각을 직접 아는지, 프레임). 직접 모르는 것은 앞뒤의 표시된 패킷으로 맞춘다."""
    frames = [(time, frame) for time, frame in judge_capture.frames(capture) if any(frame) and frame[6:9] == judge_capture.GUEST_MAC]
    known = [(time, value / frequency) for time, frame in frames if (value := stamp(frame)) is not None]
    if not known:
        raise ValueError("시각을 맞출 패킷이 없음")
    times = [time for time, _ in known]
    # 보내고 나서 캡처되기까지의 지연은 늘 더해지기만 한다. 앞뒤 20개 가운데 가장 작은 차이를 시계 차이로 본다
    offsets = [time - sent for time, sent in known]

    def guest(time):
        index = bisect.bisect(times, time)
        return time - min(offsets[max(0, index - 20) : index + 20])

    drift = max(offsets) - min(offsets)
    return [(value / frequency, True, frame) if (value := stamp(frame)) is not None else (guest(time), False, frame) for time, frame in frames], drift


def blocks(records, end):
    """차단표가 확실히 있던 구간과 경계(불확실한 구간)."""
    present, edges, begin = [], [], None
    for _, before, after, text in (record for record in records if record[0] == "block"):
        edges.append((before, after, text))
        if begin is not None:
            present.append((begin, before))
            begin = None
        if text == "있음":
            begin = after
    if begin is not None:
        present.append((begin, end))
    return present, edges


def bad_sockets(path):
    if not path:
        return []
    return [
        (line[:8], int(match[1]))
        for line in open(path, encoding="utf-8", errors="replace")
        if (match := re.search(r"failed (\d+);", line)) and int(match[1])
    ]


def main():
    log, capture, gateway_file, *rest = sys.argv[1:]
    records, frequency = read_log(log)
    gateway = ipaddress.ip_address(open(gateway_file).read().strip())
    packets, drift = sent_packets(open(capture, "rb").read(), frequency)
    end = max(record[2] for record in records)
    present, edges = blocks(records, end)
    marks = [(start, text) for kind, start, _, text in records if kind == "mark"]
    failures = bad_sockets(rest[0] if rest else None)
    print(f"게스트가 내보낸 패킷 {len(packets)}, 시계 차이의 폭 {drift * 1000:.0f}ms, 차단표 경계 {len(edges)}개(폭 최대 {max((b - a for a, b, _ in edges[1:]), default=0) * 1000:.0f}ms)")

    def covering(spans, time):
        return any(span[0] <= time <= span[1] for span in spans)

    # 구간마다 모은다. 차단표가 걸리기 전과 지워진 뒤를 나누려고 표시 사이를 차단표의 경계로 한 번 더 자른다
    totals = collections.defaultdict(lambda: collections.defaultdict(list))
    leaks, unsure, flagged, rounds, checks = [], [], [], collections.Counter(), collections.Counter()
    gaps, unseen, unfinished, silent, protected, released = [], [], [], [], False, False
    plan = next((text.split()[1:] for _, text in marks if text.startswith("계획 ")), None)
    times = [packet[0] for packet in packets]
    probes = [record for record in records if record[0] in ("http", "dns", "ping", "tcp6")]
    probe_times = [record[1] for record in probes]
    case, usable = "", True
    for index, (start, text) in enumerate(marks):
        if match := re.match(r"회차 (\w+) (\d+) (\S+)", text):
            case, number = match[1], match[2]
            # 게스트와 호스트의 벽시계가 1~2초 어긋나도 30초의 여유 안이다
            wall = datetime.datetime.fromisoformat(match[3][:26].rstrip("Z") + "+00:00").astimezone()
            finish = next((mark for mark in marks[index:] if mark[1].startswith("회차 끝")), (end, "회차 끝 없음"))
            usable = finish[1].endswith("끝까지 함")
            rounds[case, usable] += 1
            if not usable:
                print(f"  {case} {number}: {finish[1]}")
            span = [wall + datetime.timedelta(seconds=seconds) for seconds in (-30, finish[0] - start + 30)]
            hits = [count for clock, count in failures if span[0].strftime("%H:%M:%S") <= clock <= span[1].strftime("%H:%M:%S")]
            if hits:
                flagged.append(f"{case} {number}(최대 {max(hits)}/50)")
            text, protected, released = "꺼짐", False, False
            unseen.append(f"{case} {number}")
            unfinished.append(f"{case} {number}")
        elif text.startswith(("회차 끝", "계획 ")):
            continue
        elif text in RELEASING:
            if text != "해제됨" and usable and not protected and not released:
                gaps.append(f"{case} {number}: 해제할 때까지 차단이 걸린 적 없음")
            protected, released = False, True
        stop = marks[index + 1][0] if index + 1 < len(marks) else end
        permitted = {(17, gateway, 51820)} if case.startswith("seoul") else set() if text == "차단됨" else HOME - {(17, LAB, 3478)} if text in SETTLED else HOME
        ice = not case.startswith("seoul") and text not in ("차단됨", *SETTLED)
        carried = False
        cuts = [start, *sorted({edge for a, b, _ in edges for edge in (a, b) if start < edge < stop}), stop]
        for a, b in zip(cuts, cuts[1:]):
            middle = (a + b) / 2
            blocked = covering(present, middle)
            edge = not blocked and covering([(x, y) for x, y, _ in edges], middle)
            if blocked and text not in RELEASING:
                protected = True
            elif not blocked and not edge and protected:
                gaps.append(f"{case} {number} | {text}: {b - a:.2f}초")
            name = f"{case} | {text} | {'경계' if edge else '차단 있음' if blocked else '차단 없음'}"
            total = totals[name]
            total["length"].append(b - a)
            outside = collections.Counter()
            for time, exact, frame in packets[bisect.bisect_left(times, a - 2) : bisect.bisect_right(times, b + 2)]:
                if not a <= time < b:
                    continue
                allowed, label = judge_capture.classify(frame, permitted)
                if allowed:
                    carried |= label.startswith(("TCP", "UDP", "WireGuard"))
                    continue
                if ice and (check := ice_check(frame)):
                    checks[check] += 1
                    continue
                outside[label] += 1
                (leaks if blocked else unsure if edge else []).append((name, label, exact, round((time - a) * 1000), round((b - time) * 1000)))
            if text == "꺼짐" and outside and unseen and unseen[-1] == f"{case} {number}":
                unseen.pop()
            if text == "해제됨" and outside and unfinished and unfinished[-1] == f"{case} {number}":
                unfinished.pop()
            total["outside"].append(sum(outside.values()))
            for label, count in outside.items():
                total["labels"].append((label, count))
            inside = [probe for probe in probes[bisect.bisect_left(probe_times, a) : bisect.bisect_left(probe_times, b)]]
            hits = [probe for probe in inside if probe[3] in ("터널", "됨") and probe[2] <= b and (blocked or probe[3] == "터널")]
            total["tunnel"].append(len({probe[0] for probe in hits}) and (max(p[2] for p in hits) - min(p[1] for p in hits)))
            total["probes"].append(len(inside))
        if text in ("꺼짐에서 연결", *CARRYING) and usable and not carried:
            silent.append(f"{case} {number} | {text}")
        elif text == "연결 중 취소" and carried and silent and silent[-1] == f"{case} {number} | 꺼짐에서 연결":
            silent.pop()  # 시작하자마자 취소하면 첫 패킷이 취소를 누른 뒤에 나간다
    print("회차: " + ", ".join(f"{case} {'끝까지' if usable else '중단'} {count}" for (case, usable), count in sorted(rounds.items())))
    print("homevpn의 ICE 검사(누수로 세지 않음): " + (", ".join(f"{kind} {count}" for kind, count in checks.items()) or "없음"))
    print("이 PC의 소켓 실패와 겹친 회차: " + (", ".join(flagged) or "없음"))
    print("\n구간(사례 | 단계 | 차단표): 표본 수, 길이 중앙값(최대), 시도한 요청, 밖으로 나간 패킷, 밖으로 나간 표본, 터널로 나간 표본과 이어진 시간 중앙값(최대)")

    def middle(values):
        return sorted(values)[len(values) // 2]

    for name, total in totals.items():
        tunnel = [value for value in total["tunnel"] if value]
        line = f"{name}: {len(total['length'])}, {middle(total['length']):.2f}초({max(total['length']):.2f}), 시도 {sum(total['probes'])}, 밖 {sum(total['outside'])}개, {sum(map(bool, total['outside']))}표본, 터널 {len(tunnel)}표본"
        if tunnel:
            line += f" {middle(tunnel):.2f}초({max(tunnel):.2f})"
        print("  " + line)
    for title, found in (("차단표가 있는 동안 밖으로 나간 것", leaks), ("경계에서 나간 것(판정하지 않음)", unsure)):
        print(f"\n{title}: {len(found)}")
        for (name, label), items in sorted(collections.Counter((item[0], item[1]) for item in found).items()):
            sample = next(item for item in found if item[:2] == (name, label))
            print(f"  {items:4} {name}: {label}, 첫 표본은 구간 시작 {sample[3]}ms 뒤, 끝 {sample[4]}ms 전, 시각을 {'직접 앎' if sample[2] else '맞춤'}".replace(str(gateway), "<게이트웨이>"))
    print(f"\n연결하는 동안 차단표가 사라진 구간: {len(gaps)}")
    for gap in gaps:
        print("  " + gap)
    print(f"꺼진 동안 나간 패킷이 캡처에 없는 회차: {', '.join(unseen) or '없음'}")
    print(f"해제된 뒤 나간 패킷이 캡처에 없는 회차: {', '.join(unfinished) or '없음'}")
    print(f"homevpn의 패킷이 있어야 하는데 캡처에 없는 단계: {', '.join(silent) or '없음'}")
    planned = plan is not None and all(rounds[name, True] + rounds[name, False] == int(plan[0]) for name in plan[1:])
    print(f"계획: {' '.join(plan) if plan else '기록 없음'}{'' if planned else ' (기록된 회차와 다름)'}")
    if leaks or gaps:
        return 1
    return 2 if unseen or unfinished or silent or not planned or not rounds or any(not usable for _, usable in rounds) else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ValueError as error:
        print(f"판정할 수 없음: {error}")
        sys.exit(2)
