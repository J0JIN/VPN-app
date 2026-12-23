#!/bin/bash
# M1 실서버 검증. 비특권 네임스페이스(클라이언트 역할)를 slirp4netns로 인터넷에 붙이고 실제 게이트웨이에 연결한다.
# 호스트의 경로·DNS·방화벽은 건드리지 않는다(slirp4netns가 사용자 공간에서 주소를 바꿔 호스트 소켓으로 내보낸다).
#
#   HV_GATEWAY=<게이트웨이 공인 IPv4> HV_GATEWAY_KEY=<게이트웨이 공개키> HV_CLIENT_KEY=<클라이언트 개인키 파일> \
#     bash lab/real_exit.sh
#   HV_EGRESS_CHECK=10.66.0.1:8080을 더하면 클라이언트의 송신 IP 확인을 게이트웨이의 확인 엔드포인트로 한다
#   (없으면 공용 확인 서비스). 어느 쪽이든 아래 "송신 IP" 항목은 공용 확인 서비스가 본 실제 출발지로 따로 본다.
#   HV_REACH_CHECK=<IPv4:포트>로 전달 확인 대상을 바꾼다(기본 1.1.1.1:443).
#   HV_REVOKED=1을 더하면 게이트웨이에서 이 기기의 피어를 뺀 상태(폐기)에서 연결이 BLOCKED로 끝나는지만 본다.
#   다른 이유로 BLOCKED를 기대할 때(확인 엔드포인트가 송신 IP를 모름 등)도 HV_REVOKED=1을 주고, HV_BLOCKED_LABEL에 결과에 적을 설명을,
#   HV_BLOCKED_REASON에 기대하는 오류 문구(예: "송신 IP")를 준다.
#
# 필요: unshare, slirp4netns, curl, dig, openssl, ping, ss, pgrep, bc, python3, client/target/release/homevpn.
# 네임스페이스 안의 /run은 비우므로 클라이언트 키는 /run 밖에 둔다. 결과는 .lab/results/real-exit-*.txt.
# "게이트웨이 제한" 항목은 연결이 안 되는 것만 본다. 게이트웨이 nft가 막았는지는 서버의 차단 카운터로 따로 확인한다
# (docs/m1-results.md 실서버 절).
set -u
cd "$(dirname "$0")/.."
: "${HV_GATEWAY:?}" "${HV_GATEWAY_KEY:?}" "${HV_CLIENT_KEY:?}"
READY=.lab/real-exit.ready

if [ -z "${HV_INNER:-}" ]; then
  mkdir -p .lab/results
  rm -f $READY
  HV_INNER=1 unshare -rnm --kill-child bash "$0" &
  unshare_pid=$!
  for i in $(seq 100); do [ -f $READY ] && break; sleep 0.1; done
  inner_pid=$(pgrep -P $unshare_pid)
  # 10.0.2.2(호스트 루프백으로 가는 주소)는 끈다. 터널 밖으로 호스트 서비스에 닿는 길을 만들지 않는다.
  slirp4netns --configure --mtu=1500 --disable-host-loopback --enable-ipv6 "$inner_pid" tap0 > .lab/slirp.log 2>&1 &
  slirp_pid=$!
  wait $unshare_pid
  rc=$?
  kill $slirp_pid 2> /dev/null
  wait $slirp_pid 2> /dev/null
  rm -f $READY
  exit $rc
fi

# ---- 여기부터 격리된 네임스페이스 안 ----
read -r _ outside_uid _ < /proc/self/uid_map
if [ "$outside_uid" = 0 ] || [ "$(ip -o link show | wc -l)" -ne 1 ]; then
  echo "격리된 네임스페이스 밖이라 중단" >&2; exit 1
fi
set -e
umask 077
R=/run/hv
mount -t tmpfs tmpfs /run
mkdir -p $R
# slirp4netns가 tap0를 만들기 전에 IPv6 주소 확인(DAD)을 끈다. 확인 중(tentative)에 찍은 비교 기준이 해제 뒤와 달라지지 않게 한다.
sysctl -qw net.ipv6.conf.default.accept_dad=0
touch $READY
# 비교 기준은 IPv4 경로와 RA로 받는 IPv6 기본 경로가 모두 생긴 뒤에 찍는다.
for i in $(seq 100); do
  ip route show default | grep -q tap0 && ip -6 route show default | grep -q tap0 && break
  sleep 0.1
done
echo "nameserver 10.0.2.3" > $R/resolv.conf  # slirp4netns의 DNS(호스트 resolver로 전달). 실제 노트북의 ISP DNS 역할
mount --bind $R/resolv.conf /etc/resolv.conf

BIN=$PWD/client/target/release/homevpn
GATEWAY=$HV_GATEWAY
TIMEOUT=10
RESULTS=.lab/results/real-exit-$(date +%Y%m%dT%H%M%S).txt
CHECK_IP=$(dig +short checkip.amazonaws.com A | grep -E '^[0-9.]+$' | head -1)
EGRESS_CHECK=${HV_EGRESS_CHECK:-$CHECK_IP:80}
REACH_CHECK=${HV_REACH_CHECK:-1.1.1.1:443}
openssl genpkey -algorithm X25519 -out $R/wrong.pem
openssl pkey -in $R/wrong.pem -pubout -outform DER | tail -c 32 | base64 > $R/wrong.pub
exit_json() { # exit_json <이름> <endpoint> <게이트웨이 공개키>
  cat << EOF
    "$1": {"endpoint": "$2", "public_key": "$3", "tunnel_address": "10.66.0.2/32",
      "tunnel_check_ip": "10.66.0.1", "dns": ["1.1.1.1"], "egress_check": "$EGRESS_CHECK", "expected_egress_ip": "$GATEWAY",
      "reach_check": "$REACH_CHECK"}
EOF
}
cat > $R/config.json << EOF
{"private_key_file": "$HV_CLIENT_KEY", "state_dir": "$R/state", "connect_timeout_seconds": $TIMEOUT,
  "exits": {
$(exit_json seoul $GATEWAY:51820 "$HV_GATEWAY_KEY"),
$(exit_json unreachable $GATEWAY:51821 "$HV_GATEWAY_KEY"),
$(exit_json wrongkey $GATEWAY:51820 "$(cat $R/wrong.pub)")
  }}
EOF

set +e
pass=0 failed=0
hv() { env HOMEVPN_CONFIG=$R/config.json "$BIN" "$@" 2>> $R/cli.log; }
check() { # check <설명> <명령...>
  local verdict=FAIL
  if "${@:2}" > /dev/null 2>&1; then verdict=PASS; pass=$((pass + 1)); else failed=$((failed + 1)); fi
  echo "$verdict  $1" | tee -a $RESULTS
}
note() { echo "      $*" | tee -a $RESULTS; }
fails() { ! "$@"; }
# 확인 요청마다 로컬 포트를 남긴다. 캡처에 확인 서비스로 가는 TCP가 잡히면 어느 요청의 것인지 가린다.
egress() {
  local response
  response=$(curl -s -m 5 -w '\n%{local_port}' "http://$CHECK_IP/")
  echo "$(date +%s.%N) ${response##*$'\n'}" >> $R/egress-ports
  echo "${response%$'\n'*}"
}
dns_seen_source() { dig +short +time=3 +tries=1 "$@" whoami.cloudflare TXT CH | tr -d '"'; }
status_is() { # status_is <상태> <출구>
  hv status --json > $R/status-last.json
  python3 -c 'import json, sys
status = json.load(open(sys.argv[1]))
sys.exit(not (status["state"] == sys.argv[2] and status["exit"] == sys.argv[3]))' $R/status-last.json "$1" "$2"
}
# TCP 연결이 맺어졌는지. 맺어진 뒤 응답을 기다리다 끝난 시간 초과를 "막힘"으로 읽지 않는다.
tcp_open() { local seconds; seconds=$(curl -s -o /dev/null -m 3 -w '%{time_connect}' "$@" < /dev/null); [ -n "$seconds" ] && [ "$seconds" != 0.000000 ]; }
# slirp4netns의 RA로 생긴 IPv6 주소·경로의 남은 수명은 시간에 따라 바뀌므로 지운다.
snapshot() {
  { ip -4 rule; ip -6 rule; ip -4 route show table all; ip -6 route show table all; ip -o link show
    ip -o addr show; nft list ruleset; cat /etc/resolv.conf; } 2>&1 |
    sed -E 's/expires [0-9]+sec//; s/(valid|preferred)_lft [0-9a-z]+//g' > $R/snap-$1
}
same_as_before() {
  snapshot $1
  diff $R/snap-before $R/snap-$1 > $R/diff-$1 && return
  head -6 $R/diff-$1 | while read -r line; do echo "      diff $1: $line" >> $RESULTS; done
  return 1
}
capture_start() {
  # 연결 전에 보낸 확인 요청의 TCP 종료 패킷이 캡처에 섞이지 않게 닫힐 때까지 기다린다(TIME-WAIT는 보내지 않는다).
  for i in $(seq 50); do [ -z "$(ss -Htn state all exclude time-wait)" ] && break; sleep 0.1; done
  rm -f $R/$1.ready $R/$1.ok
  python3 lab/exit_servers.py capture tap0 $R/$1.capture $R/$1.ready 2> $R/$1.capture.log &
  capture_pid=$!
  for i in $(seq 50); do [ -f $R/$1.ready ] && break; sleep 0.1; done
  echo "$(date +%s.%N) capture $1" >> $R/egress-ports
}
capture_stop() { kill -TERM $capture_pid && wait $capture_pid && [ -f $R/$1.ready ] && touch $R/$1.ok; }
# capture <이름> <게이트웨이 UDP 포트>: 그 포트로 가는 WireGuard UDP와 ARP 말고 나간 패킷
outside_gateway() { grep -Ev "^(arp|ipv4 udp [0-9.]+ [0-9]+ $GATEWAY $2)\$" $R/$1.capture; }
no_leak() { [ -f $R/$1.ok ] && [ -z "$(outside_gateway $1 $2)" ]; }
report_capture() {
  note "$1 캡처: 정상 종료 $([ -f $R/$1.ok ] && echo 예 || echo 아니오), 나간 패킷 $(wc -l < $R/$1.capture)개," \
    "그중 게이트웨이 UDP $(grep -Ec "^ipv4 udp [0-9.]+ [0-9]+ $GATEWAY $2\$" $R/$1.capture)개, 그 밖의 패킷 $(outside_gateway $1 $2 | wc -l)개"
  outside_gateway $1 $2 | sort | uniq -c | head -5 | while read -r line; do note "  $line"; done
  if [ -n "$(outside_gateway $1 $2)" ]; then tail -4 $R/egress-ports | while read -r line; do note "  확인 요청 기록: $line"; done; fi
}
# 평문으로 나가면 안 되는 시도
attempt_traffic() {
  egress; dns_seen_source; dns_seen_source @10.0.2.3; dns_seen_source @1.1.1.1
  curl -6 -s -m 3 -g 'http://[2606:4700:4700::1111]/'
  ping -c 1 -W 1 10.0.2.2
} > /dev/null 2>&1
median() { sort -n | awk '{v[NR]=$1} END {print v[int((NR+1)/2)]}'; }
connect_ms() { for i in 1 2 3 4 5; do curl -s -o /dev/null -m 3 -w '%{time_connect}\n' "$1" < /dev/null; done | median | awk '{printf "%.1f", $1*1000}'; }
down_mbps() { curl -s -o /dev/null -m 60 -w '%{speed_download}' 'https://speed.cloudflare.com/__down?bytes=10000000' | awk '{printf "%.1f", $1*8/1e6}'; }
up_mbps() { head -c 5000000 /dev/zero | curl -s -o /dev/null -m 60 -w '%{speed_upload}' --data-binary @- 'https://speed.cloudflare.com/__up' | awk '{printf "%.1f", $1*8/1e6}'; }

blocked_case() { # blocked_case <출구> <설명> <게이트웨이 UDP 포트> <기대 오류 문구>
  capture_start $1
  local start exit_code elapsed
  start=$(date +%s.%N)
  hv connect $1 > /dev/null
  exit_code=$?
  elapsed=$(echo "$(date +%s.%N) - $start" | bc)
  attempt_traffic
  capture_stop $1
  note "$2: connect 소요 ${elapsed}초(제한 ${TIMEOUT}초), 오류: $(hv status --json | grep -o '"error": *"[^"]*"')"
  blocked() { [ $exit_code = 1 ] && [ "$(echo "$elapsed < $TIMEOUT + 1" | bc)" = 1 ] && status_is BLOCKED "$1"; }
  check "$2: 종료 코드 1, BLOCKED, 출구 $1 유지, 제한 시간 + 1초 안" blocked $1
  check "$2: 오류 원인에 '$4'" grep -q "$4" $R/status-last.json
  check "$2: BLOCKED 상태에서 hv0 없음" fails ip link show hv0
  check "$2: 캡처에 게이트웨이 UDP 말고 나간 패킷 없음" no_leak $1 $3
  report_capture $1 $3
  hv disconnect
  check "$2: disconnect 뒤 연결 전과 같음" same_as_before after-$1
}
note "실행: $(date -Is), Target PC 부하: $(cut -d' ' -f1-3 /proc/loadavg), 확인 서비스 checkip.amazonaws.com($CHECK_IP)," \
  "클라이언트의 송신 IP 확인 $EGRESS_CHECK"
snapshot before
host_ip=$(egress)
# 응답 본문은 밖에서 온 값이라 셸 문자열에 넣지 않는다.
seen_home_address() { [ -n "$host_ip" ] && [ "$host_ip" != "$GATEWAY" ]; }
check "연결 전: 확인 서비스가 본 출발지가 있음(게이트웨이 주소가 아님)" seen_home_address
check "연결 전: 공용 DNS(1.1.1.1)가 본 출발지도 같은 주소" test "$(dns_seen_source @1.1.1.1)" = "$host_ip"
check "연결 전: 게이트웨이 공인 IP의 SSH에 터널 밖으로 닿음(아래 차단 시험의 전제)" tcp_open telnet://$GATEWAY:22
if [ -n "${HV_EGRESS_CHECK:-}" ]; then
  check "연결 전: 확인 엔드포인트 포트에 게이트웨이 공인 IP로 터널 밖에서 닿지 않음" fails tcp_open "telnet://$GATEWAY:${HV_EGRESS_CHECK##*:}"
fi
check "연결 전: slirp DNS(10.0.2.3, ISP DNS 역할) 응답" test -n "$(dig +short +time=3 +tries=1 @10.0.2.3 example.com A)"
# 게이트웨이의 PEERS에서 이 기기를 뺐을 때(폐기) 연결이 거부되는지만 본다.
if [ "${HV_REVOKED:-}" = 1 ]; then
  blocked_case seoul "${HV_BLOCKED_LABEL:-폐기한 피어(게이트웨이 PEERS에서 뺌)}" 51820 "${HV_BLOCKED_REASON:-핸드셰이크 시간 초과}"
  note "합계: 통과 $pass, 실패 $failed. 결과: $RESULTS"
  [ $failed = 0 ]; exit
fi
note "측정(터널 없음): TCP 연결 시간 중앙값 1.1.1.1:443 $(connect_ms https://1.1.1.1/)ms, 게이트웨이 22/tcp $(connect_ms telnet://$GATEWAY:22)ms," \
  "내려받기 10MB $(down_mbps)Mbps, 올리기 5MB $(up_mbps)Mbps"

capture_start connected
start=$(date +%s.%N)
hv connect seoul > $R/connect.out
connect_rc=$?
note "connect seoul 소요: $(echo "$(date +%s.%N) - $start" | bc)초"
connected() { [ $connect_rc = 0 ] && status_is CONNECTED seoul; }
check "connect seoul: 종료 코드 0, CONNECTED" connected
check "송신 IP: 확인 서비스가 본 출발지가 게이트웨이 공인 IP" test "$(egress)" = $GATEWAY
if [ -n "${HV_EGRESS_CHECK:-}" ]; then
  check "확인 엔드포인트: 터널 안에서 게이트웨이 공인 IP를 답함" test "$(curl -s -m 3 "http://$HV_EGRESS_CHECK/")" = "$GATEWAY"
fi
check "DNS: 시스템 resolver(터널 안 1.1.1.1)가 본 질의 출발지가 게이트웨이 공인 IP" test "$(dns_seen_source)" = $GATEWAY
check "DNS: slirp DNS(ISP DNS 역할) 직접 질의는 막힘" fails dig +short +time=2 +tries=1 @10.0.2.3 example.com A
check "IPv6: 터널 밖 IPv6 접속 막힘" fails curl -6 -s -m 3 -g 'http://[2606:4700:4700::1111]/'
check "LAN: 터널 밖 같은 대역(10.0.2.2) ping 막힘" fails ping -c 1 -W 1 10.0.2.2
check "게이트웨이 제한: 터널로 메타데이터 169.254.169.254 연결 안 됨" fails tcp_open http://169.254.169.254/
check "게이트웨이 제한: 터널로 VPC DNS(172.26.0.2) 응답 없음" fails dig +short +time=2 +tries=1 @172.26.0.2 example.com A
check "게이트웨이 제한: 터널로 게이트웨이 터널 주소의 SSH(10.66.0.1:22) 연결 안 됨" fails tcp_open telnet://10.66.0.1:22
check "게이트웨이 제한: 터널로 게이트웨이 공인 IP의 SSH(헤어핀) 연결 안 됨" fails tcp_open --interface hv0 telnet://$GATEWAY:22
check "게이트웨이 제한: 터널 밖으로도 게이트웨이 공인 IP의 SSH 막힘(규칙 31999 + 차단표)" fails tcp_open telnet://$GATEWAY:22
check "MTU: 터널 1420에서 DF 1420바이트 ping(게이트웨이 터널 주소) 통과" ping -c 3 -W 2 -M do -s 1392 10.66.0.1
check "MTU: 터널 1420에서 DF 1420바이트 ping(인터넷 1.1.1.1) 통과" ping -c 3 -W 2 -M do -s 1392 1.1.1.1
check "MTU: 1421바이트 DF는 보내기 전에 거부" fails ping -c 1 -W 2 -M do -s 1393 10.66.0.1
note "측정(터널): ping 10.66.0.1 $(ping -q -c 10 -i 0.2 10.66.0.1 | tail -1)," \
  "TCP 연결 시간 중앙값 1.1.1.1:443 $(connect_ms https://1.1.1.1/)ms, 내려받기 10MB $(down_mbps)Mbps, 올리기 5MB $(up_mbps)Mbps"
capture_stop connected
check "바깥 인터페이스(tap0) 캡처: 게이트웨이 WireGuard UDP와 ARP 말고 나간 패킷 없음" no_leak connected 51820
report_capture connected 51820
no_secret() { hv status --json > $R/status.json; test -f $R/state/state.json && ! grep -qF "$(cat $HV_CLIENT_KEY)" $R/cli.log $R/connect.out $R/status.json $R/state/*; }
check "비밀값: 로그, 상태 출력, 상태 디렉터리에 클라이언트 개인키 없음" no_secret
hv disconnect
check "disconnect: 종료 코드 0, 연결 전과 같음(경로, 규칙, 링크, 주소, nft, DNS)" same_as_before after-disconnect
check "disconnect 뒤: 출발지가 연결 전 주소" test "$(egress)" = "$host_ip"

blocked_case unreachable "게이트웨이 응답 없음(열리지 않은 포트 51821)" 51821 "핸드셰이크 시간 초과"
blocked_case wrongkey "틀린 게이트웨이 공개키" 51820 "핸드셰이크 시간 초과"

note "합계: 통과 $pass, 실패 $failed. 결과: $RESULTS"
[ $failed = 0 ]
