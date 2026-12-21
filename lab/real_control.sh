#!/bin/bash
# 실서버 제어 서버 검증. 비특권 네임스페이스를 slirp4netns로 인터넷에 붙이고 실제 제어 서버(TCP 8443)에 닿는다.
# 호스트의 경로·DNS·방화벽은 건드리지 않는다.
#
#   HV_CONTROL=<제어 서버 공인 IPv4> HV_CONTROL_DIR=<디렉터리> bash lab/real_control.sh
#
# <디렉터리>: ca.pem, 그리고 쌍으로 승인된 기기 cli(client)와 home(home)의 cli.pem·cli.key·home.pem·home.key.
# 기기 키는 이 PC에서 만들고 서버에서는 CSR만 승인한다(docs/control-deploy-results.md).
# 마지막 항목은 서버의 출발지별 새 연결 제한을 일부러 넘긴 뒤 1분 기다려 풀리는지 본다(약 70초).
# 그동안 같은 공인 IP(같은 NAT) 뒤의 실제 기기도 제어 서버에 새 연결을 잠깐 맺지 못한다.
# 필요: unshare, slirp4netns, python3, openssl. 기기 이름은 인증서의 CN에서 읽는다. 결과는 .lab/results/real-control-*.txt.
set -u
cd "$(dirname "$0")/.."
: "${HV_CONTROL:?}" "${HV_CONTROL_DIR:?}"
READY=.lab/real-control.ready

if [ -z "${HV_INNER:-}" ]; then
  mkdir -p .lab/results
  rm -f $READY
  HV_INNER=1 unshare -rn --kill-child bash "$0" &
  unshare_pid=$!
  for i in $(seq 100); do [ -f $READY ] && break; sleep 0.1; done
  inner_pid=$(pgrep -P $unshare_pid)
  slirp4netns --configure --mtu=1500 --disable-host-loopback "$inner_pid" tap0 > .lab/slirp-control.log 2>&1 &
  slirp_pid=$!
  wait $unshare_pid
  exit_code=$?
  kill $slirp_pid 2> /dev/null
  wait $slirp_pid 2> /dev/null
  rm -f $READY
  exit $exit_code
fi

# ---- 여기부터 격리된 네임스페이스 안 ----
read -r _ outside_uid _ < /proc/self/uid_map
if [ "$outside_uid" = 0 ] || [ "$(ip -o link show | wc -l)" -ne 1 ]; then
  echo "격리된 네임스페이스 밖이라 중단" >&2; exit 1
fi
touch $READY
for i in $(seq 100); do ip route show default | grep -q tap0 && break; sleep 0.1; done
RESULTS=.lab/results/real-control-$(date +%Y%m%dT%H%M%S).txt
echo "실행: $(date -Is), Target PC 부하: $(cut -d' ' -f1-3 /proc/loadavg)" | tee $RESULTS
device_name() { openssl x509 -in "$HV_CONTROL_DIR/$1.pem" -noout -subject -nameopt RFC2253 | sed 's/^subject=CN=//'; }
python3 - "$HV_CONTROL" "$HV_CONTROL_DIR" "$(device_name cli)" "$(device_name home)" << 'EOF' | tee -a $RESULTS
import socket
import ssl
import sys
import time

from control.client import ControlClient, ControlRejected

server, directory, cli_name, home_name = sys.argv[1:5]
passed = failed = 0


def client(name):
    return ControlClient(server, 8443, f"{directory}/{name}.pem", f"{directory}/{name}.key", f"{directory}/ca.pem")


def check(label, condition):
    global passed, failed
    passed, failed = passed + condition, failed + (not condition)
    print(("PASS  " if condition else "FAIL  ") + label)




started = time.monotonic()
session = client("cli").open_session(home_name)["session"]
print(f"      세션 발급 {(time.monotonic() - started) * 1000:.0f}ms")
offer = {"ufrag": "realtest", "pwd": "p" * 22, "candidates": ["candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host"]}
client("cli").put_offer(session, offer)
check("인터넷 경유: 등록된 기기(cli)가 세션 발급, 상대(home)도 같은 세션", client("home").open_session(cli_name)["session"] == session)
check("인터넷 경유: cli가 올린 후보를 home이 그대로 읽음", client("home").get_offer(session) == offer)
check("인터넷 경유: 집계 조회", "rejections" in client("home").stats())
status = client("home").request("GET", f"/peers/{cli_name}")
check("인터넷 경유: GET /peers/<이름>이 활성 세션 ID를 돌려주고, 그 뒤 발급 요청도 같은 세션",
      status["session"] == session and client("cli").open_session(home_name)["session"] == session)
fresh = client("cli").request("POST", "/sessions", {"peer": home_name, "fresh": True})["session"]
check("인터넷 경유: fresh 발급은 새 세션이고 상대의 조회에도 새 세션이 보임",
      fresh != session and client("home").request("GET", f"/peers/{cli_name}")["session"] == fresh)
try:
    client("home").get_offer(session)
    old_refused = False
except ControlRejected as rejected:
    old_refused = rejected.reason == "session_expired"
check("인터넷 경유: fresh 뒤 이전 세션의 후보 읽기는 session_expired", old_refused)


def rejected_without_certificate():
    context = ssl.create_default_context(cafile=f"{directory}/ca.pem")
    # 연결 자체가 안 되는 경우(시간 초과, 연결 제한)를 거부로 세지 않게 TCP 연결은 try 밖에서 맺는다.
    connection = socket.create_connection((server, 8443), timeout=5)
    try:
        with context.wrap_socket(connection, server_hostname=server) as tls:
            tls.sendall(b"GET /stats HTTP/1.0\r\n\r\n")
            return not tls.recv(100)  # 서버가 TLS 경고 없이 닫은 경우
    except (ssl.SSLError, ConnectionResetError):
        return True


check("인터넷 경유: 클라이언트 인증서 없이는 TLS 단계에서 거부", rejected_without_certificate())
try:
    ControlClient(server, 8443, f"{directory}/cli.pem", f"{directory}/cli.key", f"{directory}/cli.pem").stats()
    impersonation_refused = False
except ssl.SSLError:
    impersonation_refused = True
check("인터넷 경유: 다른 신뢰 기준으로는 서버 인증서를 받지 않음(서버 사칭 판정)", impersonation_refused)

refused = 0
for _ in range(40):
    try:
        socket.create_connection((server, 8443), timeout=1).close()
    except OSError:
        refused += 1
print(f"      빠른 새 연결 40회 중 실패 {refused}")
check("연결 제한: 빠른 새 연결 40회 중 일부가 막힘", refused > 0)
time.sleep(65)
try:
    recovered = "rejections" in client("cli").stats()
except (OSError, ControlRejected):
    recovered = False
check("연결 제한: 1분 뒤 같은 출발지의 정상 요청이 다시 통과", recovered)
print(f"      합계: 통과 {passed}, 실패 {failed}")
sys.exit(failed != 0)
EOF
exit ${PIPESTATUS[0]}
