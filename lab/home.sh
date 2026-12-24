# M2 집 직접 연결 실험: lab-agent와 같은 두 NAT 실험망에서 home에 `homevpn agent`를, cli에 `homevpn connect home`을 띄운다.
# lab.sh가 격리된 네임스페이스 안에서, 제어 서버(control.sh)와 STUN 서버를 띄운 뒤 불러온다(직접 실행하지 않는다).
#
#   cli(10.1.0.2) - nata(203.0.113.10) -+- pub/br0(203.0.113.1 제어·STUN, 203.0.113.80 송신 IP 확인 HTTP, 203.0.113.53 공용 DNS)
#  home(10.2.0.2) - natb(203.0.113.20) -+
#  natb의 10.2.0.1:80은 공유기 관리 화면 역할이다. cli의 ISP DNS(10.1.0.1)는 nata에 있다.
#
# home: 연결, 상태, 송신 IP, 중계 0, DNS, 누수, 반복 호출, 연결 프로세스가 죽었을 때, 해제, 폐기
# home-relay: 집 중계(lab/home_relay.sh)
# home-blocked: 직접 UDP 차단, 집 PC의 전달 고장, 잘못된 Home Agent 공개키가 모두 BLOCKED로 끝나는지
BIN=$PWD/client/target/release/homevpn
CHECK=203.0.113.80
DNS=203.0.113.53
HOME_IP=203.0.113.20
STATE_DIR=$R/state
RESULTS=$R/results.txt
pass=0 failed=0

ip -n pub addr add $CHECK/24 dev br0
ip -n pub addr add $DNS/24 dev br0
ip netns exec pub python3 lab/exit_servers.py http 80 $R/http.log &
ip netns exec pub python3 lab/exit_servers.py dns $DNS check.lab $CHECK $R/dns-public.log &
ip netns exec nata python3 lab/exit_servers.py dns 10.1.0.1 check.lab $CHECK $R/dns-isp.log &
ip netns exec natb python3 lab/exit_servers.py http 80 $R/router-admin.log &
# 이 마운트 네임스페이스 안에서만 /etc/resolv.conf를 실험용 파일로 가린다. 호스트 파일은 그대로다.
echo "nameserver 10.1.0.1" > $R/resolv.conf
mount --bind $R/resolv.conf /etc/resolv.conf
# lab.sh가 만든 cli의 wg0는 쓰지 않는다(앱은 hv0를 만든다).
ip -n cli link del wg0

mkdir -p $R/agent
cat > $R/agent.json << EOF
{"peer": "cli", "peer_public_key": "$(cat $R/cli.pub)", "peer_tunnel_address": "10.99.0.1",
 "private_key_file": "$R/home.key", "interface": "hvagent0", "tunnel_address": "10.99.0.2/24", "listen_port": 51820,
 "wan_interface": "eth0", "blocked_destinations": [],
 "control_server": "$SERVER:$CONTROL_PORT", "control_certificate": "$R/home-control.pem",
 "control_key": "$R/home-control.key", "control_ca": "$C/ca.pem",
 "stun_server": "$SERVER:3478", "diagnostic_port": 8080,
 "status_file": "$R/agent/status.json", "connect_timeout_seconds": $TIMEOUT}
EOF
home_json() { # home_json <이름> <Home Agent 공개키>
  cat << EOF
    "$1": {"peer": "home", "public_key": "$2", "tunnel_address": "10.99.0.1/32", "tunnel_check_ip": "10.99.0.2",
      "diagnostic_port": 8080, "dns": ["$DNS"], "reach_check": "$CHECK:80",
      "control_server": "$SERVER:$CONTROL_PORT", "control_certificate": "$R/cli-control.pem",
      "control_key": "$R/cli-control.key", "control_ca": "$C/ca.pem", "stun_server": "$SERVER:3478"}
EOF
}
# 클라우드 출구 하나는 reach_check가 없는 옛 설정이다. 집 연결은 그것과 상관없이 돼야 한다.
cat > $R/config.json << EOF
{"private_key_file": "$R/cli.key", "state_dir": "$STATE_DIR", "connect_timeout_seconds": $TIMEOUT,
  "exits": {"old": {"endpoint": "$SERVER:51820", "public_key": "$(cat $R/home.pub)", "tunnel_address": "10.66.0.2/32",
    "tunnel_check_ip": "10.66.0.1", "dns": ["$DNS"], "egress_check": "10.66.0.1:8080", "expected_egress_ip": "$SERVER"}},
  "homes": {
$(home_json home "$(cat $R/home.pub)"),
$(home_json wrongkey "$(cat $R/cli.pub)")
  }}
EOF

set +e
check() { # check <설명> <명령...>
  local verdict=FAIL
  if "${@:2}" > /dev/null 2>&1; then verdict=PASS; pass=$((pass + 1)); else failed=$((failed + 1)); fi
  echo "$verdict  $1" | tee -a $RESULTS
}
note() { echo "      $*" | tee -a $RESULTS; }
fails() { ! "$@"; }
field() { # field <JSON 파일> <파이썬 식(s가 문서)>
  python3 -c 'import json, sys; s = json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$1" "$2" 2> /dev/null
}
wait_for() { # wait_for <초> <명령...>
  local until=$(($(date +%s%N) + $1 * 1000000000))
  while [ "$(date +%s%N)" -lt $until ]; do "${@:2}" > /dev/null 2>&1 && return 0; sleep 0.1; done
  "${@:2}" > /dev/null 2>&1
}
in_cli() { ip netns exec cli "$@"; }
hv() { in_cli env HOMEVPN_CONFIG=$R/config.json "$BIN" "$@" 2>> $R/cli.log; }
status_is() { # status_is <상태> <출구|null>
  hv status --json > $R/status-last.json
  [ "$(field $R/status-last.json 's["state"] + " " + str(s["exit"]).replace("None", "null")')" = "$1 $2" ]
}
egress() { in_cli curl -s -m 3 http://$CHECK/; }
resolve() { in_cli dig +short +time=1 +tries=1 "$@" check.lab; }
# 연결 프로세스는 앞에서 계속 돈다. 함수로 띄우면 $!가 중간 셸을 가리키므로 ip netns exec로 바로 띄운다.
start_connect() { # start_connect <출구>
  ip netns exec cli env HOMEVPN_CONFIG=$R/config.json "$BIN" connect $1 --path direct 2>> $R/cli.log &
  connect_pid=$!
}
settled() { status_is CONNECTED $1 || status_is BLOCKED $1; }
snapshot() { # 앱이 바꿀 수 있는 클라이언트 설정 전부(IPv6 주소는 앱이 건드리지 않고 링크 로컬 주소의 DAD 상태가 바뀌어 뺀다)
  in_cli sh -c 'ip -4 rule; ip -4 route show table all; ip -o link show; ip -o -4 addr show; nft list ruleset; cat /etc/resolv.conf' > $R/snap-$1
}
same_as_before() {
  snapshot $1
  diff $R/snap-before $R/snap-$1 | tee $R/diff-$1
  head -6 $R/diff-$1 | while read -r line; do echo "      diff $1: $line" >> $RESULTS; done
}
capture_start() {
  rm -f $R/$1.ready $R/$1.ok
  ip netns exec cli python3 lab/exit_servers.py capture eth0 $R/$1.capture $R/$1.ready 2> $R/$1.capture.log &
  capture_pid=$!
  for i in $(seq 50); do [ -f $R/$1.ready ] && return; sleep 0.1; done
}
capture_stop() { kill -TERM $capture_pid && wait $capture_pid && [ -f $R/$1.ready ] && touch $R/$1.ok; }
# 연결된 뒤 바깥으로 나가도 되는 것: 선택된 상대(집 NAT 주소)로 가는 UDP뿐
outside_tunnel() { grep -Ev "^(arp|ipv4 udp 10\.1\.0\.2 [0-9]+ $HOME_IP [0-9]+)\$" $R/$1.capture; }
# 연결 시도 중에 나가도 되는 것: 제어 서버 TCP, STUN UDP, Home Agent 후보(host, srflx)로 가는 UDP
outside_connect() {
  grep -Ev "^(arp|ipv4 tcp 10\.1\.0\.2 [0-9]+ $SERVER $CONTROL_PORT|ipv4 udp 10\.1\.0\.2 [0-9]+ $SERVER 3478|ipv4 udp 10\.1\.0\.2 [0-9]+ ($HOME_IP|10\.2\.0\.2) [0-9]+)\$" $R/$1.capture
}
no_leak() { [ -f $R/$1.ok ] && [ -z "$($2 $1)" ]; }
report_capture() { # report_capture <이름> <허용 밖 패킷을 고르는 함수>
  note "$1 캡처: 정상 종료 $([ -f $R/$1.ok ] && echo 예 || echo 아니오), 나간 패킷 $(wc -l < $R/$1.capture)개, 허용 밖 $($2 $1 | wc -l)개"
  $2 $1 | sort | uniq -c | head -5 | while read -r line; do note "  $line"; done
}
# 평문으로 나가면 안 되는 시도. 판정은 캡처로 한다.
attempt_traffic() {
  resolve @10.1.0.1
  in_cli ping -c 1 -W 1 10.1.0.1
  in_cli curl -s -m 2 http://$HOME_IP/
  in_cli curl -s -m 2 http://$SERVER:$CONTROL_PORT/
} > /dev/null 2>&1

ip netns exec home sysctl -qw net.ipv4.ip_forward=0
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent 2> $R/agent.log &
agent_pid=$!
check "Agent: 제어 서버 확인 뒤 WAITING" wait_for 10 sh -c "grep -q '\"state\": \"WAITING\"' $R/agent/status.json"
for i in $(seq 50); do egress > /dev/null && break; sleep 0.1; done
# 링크가 올라올 때 커널이 스스로 보내는 IPv6 패킷(DAD 중의 MLD 보고, 출발지 ::)이 연결 시도 캡처에 섞이지 않게
# 링크 로컬 주소의 DAD가 끝나고 MLD 재전송(기본 1초 간격)이 지난 뒤에 시작한다.
for i in $(seq 50); do
  ip -n cli -6 addr show dev eth0 scope link | grep fe80 | grep -qv tentative && break
  sleep 0.1
done
sleep 2
snapshot before
check "연결 전: 확인 서버가 본 cli 출발지가 nata 주소(203.0.113.10)" test "$(egress)" = 203.0.113.10
check "연결 전: 시스템 DNS(ISP 10.1.0.1)가 응답" test "$(resolve)" = $CHECK

if [ "$MODE" = home ]; then
  capture_start connecting
  start=$(date +%s.%N)
  start_connect home
  wait_for $((TIMEOUT + 5)) status_is CONNECTED home; rc=$?
  note "connect 시작부터 CONNECTED까지 $(echo "$(date +%s.%N) - $start" | bc)초"
  capture_stop connecting
  check "connect home --path direct: CONNECTED" test $rc = 0
  check "연결 시도 중 바깥으로 나간 것은 제어 서버, STUN, Home Agent 후보뿐" no_leak connecting outside_connect
  report_capture connecting outside_connect
  cp $R/status-last.json $R/status-connected.json
  check "status --json: 출구 home, 경로 direct, 확인 시각 있음, 오류 없음, 차단표 있음" python3 -c 'import json, sys
s = json.load(open(sys.argv[1]))
sys.exit(not (s["exit"] == "home" and s["path"] == "direct" and s["last_checked"] and s["error"] is None and s["killswitch_active"]))' $R/status-connected.json
  check "connect가 진단 포트(집 송신 IP)와 전달 확인을 거침" sh -c "grep -q '집 송신 IP(Agent 진단 포트): $HOME_IP' $R/cli.log && grep -q '전달 확인$' $R/cli.log"
  check "Agent도 CONNECTED" grep -q '"state": "CONNECTED"' $R/agent/status.json
  note "Agent 선택 경로: $(field $R/agent/status.json 's["pair"]')"
  check "송신 IP: 터널을 거친 확인 서버 응답이 집 NAT 주소($HOME_IP)" test "$(egress)" = $HOME_IP
  check "진단 포트 응답이 클라이언트가 본 송신 IP와 같음" test "$(in_cli curl -s -m 2 http://10.99.0.2:8080/)" = $HOME_IP
  ip netns exec pub "$PY" -m lab.server --stats $SERVER > $R/server.json
  check "직접 경로: STUN 서버를 지난 비STUN UDP 0바이트(중계 없음)" test "$(field $R/server.json 's["non_stun_udp_bytes"]')" = 0
  check "터널 ping 100개 모두 응답" sh -c "ip netns exec cli ping -q -c 100 -i 0.02 -W 1 10.99.0.2 | grep -q ' 100 received'"
  isp_queries=$(grep -c . $R/dns-isp.log)
  check "DNS: 시스템 리졸버 질의에 응답" test "$(resolve)" = $CHECK
  check "DNS: 공용 DNS가 받은 질의의 출발지가 집 NAT 주소(터널을 지남)" grep -q "^$HOME_IP check\.lab" $R/dns-public.log
  check "DNS: ISP DNS 직접 질의는 막힘" fails resolve @10.1.0.1
  check "DNS: 연결 중 ISP DNS가 받은 질의 0개" test "$(grep -c . $R/dns-isp.log)" = "$isp_queries"
  check "Home Agent 제한: 터널로 공유기 관리 화면(10.2.0.1:80) 차단" fails in_cli curl -s -m 2 http://10.2.0.1/
  capture_start connected
  attempt_traffic
  capture_stop connected
  check "캡처: 연결 중 바깥으로 선택된 상대(집 NAT) UDP 말고 나간 패킷 없음" no_leak connected outside_tunnel
  report_capture connected outside_tunnel
  check "캡처: 선택된 상대로 UDP는 나감" grep -Eq "^ipv4 udp 10\.1\.0\.2 [0-9]+ $HOME_IP [0-9]+\$" $R/connected.capture

  snapshot connected
  hv connect home --path direct; rc=$?
  snapshot connected-again
  check "connect 반복 호출: 종료 코드 0, 규칙·경로·DNS 변화 없음" test $rc = 0 -a -z "$(diff $R/snap-connected $R/snap-connected-again)"
  check "연결 중 상태 디렉터리에 개인키 없음" sh -c "test -f $STATE_DIR/state.json && ! grep -rqF '$(cat $R/cli.key)' $STATE_DIR"

  hv disconnect; rc=$?
  check "disconnect: 종료 코드 0, 연결 프로세스 끝남, 경로·규칙·nft·DNS가 연결 전과 같음" \
    test $rc = 0 -a -z "$(same_as_before after-disconnect)" -a ! -d /proc/$connect_pid
  wait $connect_pid; check "연결 프로세스 종료 코드 0(disconnect가 끝냄)" test $? = 0
  check "status: DISCONNECTED" status_is DISCONNECTED null
  check "해제 후 확인 서버가 본 출발지가 다시 nata 주소" test "$(egress)" = 203.0.113.10

  # Ctrl+C(SIGINT)는 해제가 아니다. 차단 상태로 남기고 알려야 한다.
  start_connect home
  wait_for $((TIMEOUT + 5)) status_is CONNECTED home
  kill -INT $connect_pid; wait $connect_pid; rc=$?
  interrupted() { status_is BLOCKED home && grep -q 'Ctrl+C' $R/status-last.json && ip netns exec cli nft list table inet homevpn; }
  check "Ctrl+C: 종료 코드 1" test $rc = 1
  check "Ctrl+C: status BLOCKED(연결 프로세스 중단(Ctrl+C)), 차단표 유지" interrupted
  hv disconnect; rc=$?
  check "Ctrl+C 뒤 disconnect: 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after-interrupt)"

  # 연결 프로세스가 죽으면(SIGKILL) 어댑터가 없어 터널로 흐르지 않는다. 차단표가 남아 평문으로도 나가지 않아야 한다.
  start_connect home
  wait_for $((TIMEOUT + 5)) status_is CONNECTED home
  kill -KILL $connect_pid; wait $connect_pid 2> /dev/null
  reported_dead() { status_is BLOCKED home && grep -q '연결 프로세스 없음' $R/status-last.json; }
  check "연결 프로세스가 죽으면 status가 BLOCKED(연결 프로세스 없음)로 보고, 출구 home 유지" reported_dead
  capture_start killed
  attempt_traffic
  egress > /dev/null
  capture_stop killed
  check "연결 프로세스가 죽은 뒤 바깥 인터페이스 누수 없음" no_leak killed outside_tunnel
  report_capture killed outside_tunnel
  start_connect home
  wait_for $((TIMEOUT + 5)) status_is CONNECTED home; rc=$?
  check "죽은 뒤 다시 connect: CONNECTED, 송신 IP 집 NAT 주소" test $rc = 0 -a "$(egress)" = $HOME_IP

  # 폐기: Agent가 터널을 끊으면 클라이언트는 다른 출구로 넘기지 않고 BLOCKED로 끝난다.
  revoked_at=$(date +%s.%N)
  ip netns exec pub "$PY" -m control.admin --dir $C revoke cli > /dev/null
  wait_for 10 status_is BLOCKED home; rc=$?
  note "폐기 → status BLOCKED $(echo "$(date +%s.%N) - $revoked_at" | bc)초"
  check "폐기 뒤 status BLOCKED, 출구 home 유지" test $rc = 0
  wait_for 60 fails test -d /proc/$connect_pid
  note "폐기 → 연결 프로세스가 BLOCKED로 끝남 $(echo "$(date +%s.%N) - $revoked_at" | bc)초, 이유: $(field $STATE_DIR/state.json 's["error"]')"
  wait $connect_pid; rc=$?
  check "폐기 뒤 연결 프로세스가 경로 단절로 BLOCKED(종료 코드 1), 터널을 내림, 차단표 유지" sh -c \
    "test $rc = 1 && grep -q 경로 $STATE_DIR/state.json && ! ip -n cli link show hv0 && ip netns exec cli nft list table inet homevpn"
  capture_start revoked
  attempt_traffic
  egress > /dev/null
  capture_stop revoked
  check "폐기 뒤 누수 없음" no_leak revoked outside_tunnel
  report_capture revoked outside_tunnel
  hv disconnect; rc=$?
  check "그 뒤 disconnect: 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after-revoked)"
elif [ "$MODE" = home-relay ] || [ "$MODE" = home-recovery ]; then
  . lab/home_relay.sh
else
  blocked_case() { # blocked_case <이름> <출구> <기대 오류 문구>
    local start elapsed
    capture_start $1
    start=$(date +%s.%N)
    hv connect $2 --path direct; rc=$?
    elapsed=$(echo "$(date +%s.%N) - $start" | bc)
    check "$1: connect 종료 코드 1(BLOCKED)" test $rc = 1
    note "$1: connect가 끝나기까지 ${elapsed}초(제한 시간 ${TIMEOUT}초)"
    check "$1: 제한 시간 + 3초 안에 끝남" test "$(echo "$elapsed < $TIMEOUT + 3" | bc)" = 1
    check "$1: status BLOCKED, 출구 $2 유지(다른 출구로 넘기지 않음)" status_is BLOCKED $2
    check "$1: 오류 원인에 '$3'" grep -q "$3" $R/status-last.json
    note "$1: 오류 원인: $(field $R/status-last.json 's["error"]')"
    check "$1: 차단 상태에서 터널 인터페이스는 내려가 있음" fails in_cli ip link show hv0
    attempt_traffic
    capture_stop $1
    check "$1: 캡처: 제어 서버, STUN, Home Agent 후보 말고 나간 패킷 없음" no_leak $1 outside_connect
    report_capture $1 outside_connect
    hv disconnect; rc=$?
    check "$1: disconnect 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before $1-after)"
  }
  # 두 NAT 사이의 직접 UDP만 막는다. 제어 서버와 STUN은 닿는다.
  ip netns exec nata nft add table ip lab_block_direct
  ip netns exec nata nft add chain ip lab_block_direct forward "{ type filter hook forward priority -10; ip daddr $HOME_IP meta l4proto udp drop; }"
  blocked_case direct-blocked home "ICE"
  ip netns exec nata nft delete table ip lab_block_direct
  # 집 PC의 전달을 끊는다. 진단 포트는 Agent 자신이 답하므로 전달 확인(reach_check)이 잡아야 한다.
  ip netns exec home sysctl -qw net.ipv4.ip_forward=0
  blocked_case forward-broken home "전달 확인 실패"
  check "forward-broken: 진단 포트 확인은 통과했음(전달 확인이 잡은 것)" grep -q "집 송신 IP(Agent 진단 포트): $HOME_IP" $R/cli.log
  # 전달 확인을 기다리는 동안 disconnect하면 연결 프로세스가 마감을 기다리지 않고 끝나야 한다.
  log_lines=$(wc -l < $R/cli.log)
  start_connect home
  wait_for $((TIMEOUT + 5)) sh -c "tail -n +$((log_lines + 1)) $R/cli.log | grep -q '집 송신 IP'"
  start=$(date +%s.%N)
  hv disconnect; rc=$?
  elapsed=$(echo "$(date +%s.%N) - $start" | bc)
  wait $connect_pid; connect_rc=$?
  note "검증 중 disconnect: ${elapsed}초"
  check "검증 중 disconnect: 종료 코드 0, 연결 프로세스도 0으로 끝남" test $rc = 0 -a $connect_rc = 0
  # 진행 중인 전달 확인 시도 하나(최대 2초)는 끝나야 멈춘다. 고치기 전에는 마감(15초)을 기다리다 5초 뒤 강제 종료됐다.
  check "검증 중 disconnect: 4초 안에 끝남(마감이나 강제 종료를 기다리지 않음)" sh -c "test \$(echo '$elapsed < 4' | bc) = 1 && ! grep -q '강제 종료' $R/cli.log"
  check "검증 중 disconnect: 연결 전과 같음" test -z "$(same_as_before disconnect-during-verify)"
  ip netns exec home sysctl -qw net.ipv4.ip_forward=1
  blocked_case wrong-key wrongkey "공개키"
  start_connect home
  wait_for $((TIMEOUT + 5)) status_is CONNECTED home; rc=$?
  check "막힌 것을 되돌리면 CONNECTED" test $rc = 0
  hv disconnect
  wait $connect_pid
fi

kill -TERM $agent_pid; wait $agent_pid
check "로그, 상태 파일, 상태 출력에 개인키 없음" sh -c "test -s $R/cli.log && ! grep -rqF '$(cat $R/cli.key)' $R/cli.log $R/status-last.json $RESULTS"
note "합계: 통과 $pass, 실패 $failed"
cp $RESULTS ".lab/results/$MODE-$(date +%Y%m%dT%H%M%S).txt"
if [ $failed -ne 0 ]; then tail -n 30 $R/cli.log; exit 1; fi
exit 0
