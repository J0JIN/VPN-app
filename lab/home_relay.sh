# M3 집 중계 실험(home-relay): 자동 선택, 강제 중계, 막힘, 한도 소진, 재연결, 옛 판과의 조합.
# lab/home.sh가 Agent를 띄우고 스냅숏을 찍은 뒤 불러온다(직접 실행하지 않는다). 함수와 변수는 home.sh의 것을 쓴다.
# HV_HOLD=<초>를 주면 중계 연결을 그만큼 유지해 할당과 권한의 갱신을 본다.
# HV_OLD에 M3 전 저장소 폴더(빌드된 client/target/release/homevpn 포함)를 주면 옛 판과의 조합도 본다.
RELAY_USAGE=$R/relay/usage.json
start_relay() { # start_relay [중계 서버 추가 인자...]
  ip netns exec pub "$BIN" relay --public $SERVER:3479 --grants $RELAY_GRANTS --usage $RELAY_USAGE "$@" 2>> $R/relay.log &
  relay_pid=$!
  sleep 0.3
}
stop_relay() { kill -TERM $relay_pid; wait $relay_pid 2> /dev/null; }
allocations() { # 중계 서버에 지금 있는 할당 수
  kill -USR1 $relay_pid; sleep 0.3
  grep -o '할당 [0-9]*' $R/relay.log | tail -1 | cut -d' ' -f2
}
"$BIN" relay init $RELAY_USAGE
start_relay

# 공용 구간에서 중계 서버의 UDP 3479가 받은 바이트를 센다.
ip netns exec pub nft -f - <<'NFT'
table inet hv_relay { counter relay_in { }
  chain input { type filter hook input priority 0; udp dport 3479 counter name relay_in; } }
NFT
relay_in() { ip netns exec pub nft -j list counter inet hv_relay relay_in | grep -o '"bytes": [0-9]*' | cut -d' ' -f2; }
# nata에서 막는다: 집으로 가는 직접 UDP, 중계 서버로 가는 UDP. 제어 서버와 STUN은 닿는다.
block() { # block <direct|direct_in|relay|all>
  local match="ip daddr $HOME_IP meta l4proto udp"
  [ $1 = direct_in ] && match="ip saddr $HOME_IP meta l4proto udp"
  [ $1 = all ] && match='iifname "lan"'
  [ $1 = relay ] && match="ip daddr $SERVER udp dport 3479"
  ip netns exec nata nft add table ip lab_block_$1
  ip netns exec nata nft add chain ip lab_block_$1 forward "{ type filter hook forward priority -10; $match drop; }"
}
unblock() { ip netns exec nata nft delete table ip lab_block_$1; }

connect_with() { # connect_with <클라이언트 실행 파일> <경로 인자...>
  local binary=$1; shift
  ip netns exec cli env HOMEVPN_CONFIG=$R/config.json "$binary" connect home "$@" 2>> $R/cli.log &
  connect_pid=$!
}
reach_server() { # 제어 서버, 중계 서버, 전달 확인 대상이 모두 같은 주소(서울 서버의 구성)
  cp $R/config.json $R/config.keep
  sed -i "s/\"reach_check\": \"$CHECK:80\"/\"reach_check\": \"$SERVER:$CONTROL_PORT\"/" $R/config.json
  check "시험 조건: 전달 확인 대상을 서버 주소로 바꿈" grep -q "\"reach_check\": \"$SERVER:$CONTROL_PORT\"" $R/config.json
}
reach_default() { cp $R/config.keep $R/config.json; }
# 죽은 연결이 남긴 BLOCKED를 새 연결의 결과로 읽지 않는다: 연결됐거나 새 연결 프로세스가 끝났을 때만 결과로 본다.
arrived() { status_is CONNECTED home || ! kill -0 $connect_pid; }
connected_by() { # connected_by <설명> <direct|relay> <실행 파일> <경로 인자...>
  local label=$1 path=$2 start
  start=$(date +%s.%N)
  connect_with "${@:3}"
  wait_for $((TIMEOUT + 5)) arrived
  status_is CONNECTED home
  note "$label: 결과까지 $(echo "$(date +%s.%N) - $start" | bc)초, 오류 $(field $R/status-last.json 's["error"]')"
  check "$label: CONNECTED, 경로 $path, 송신 IP 집 NAT 주소" \
    test "$(field $R/status-last.json 's["state"] + " " + s["path"]')" = "CONNECTED $path" -a "$(egress)" = $HOME_IP
}
leave() { hv disconnect; local rc=$?; wait $connect_pid; check "$1: disconnect 뒤 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after)"; }
blocked_by() { # blocked_by <설명> <캡처 허용 함수> <오류 문구> <경로 인자...>
  local label=$1 allowed=$2 text=$3 start elapsed
  capture_start blocked
  start=$(date +%s.%N)
  hv connect home "${@:4}"; rc=$?
  elapsed=$(echo "$(date +%s.%N) - $start" | bc)
  attempt_traffic
  capture_stop blocked
  status_is BLOCKED home
  note "$label: ${elapsed}초, 오류: $(field $R/status-last.json 's["error"]')"
  check "$label: 종료 코드 1, 제한 시간 + 3초 안, status BLOCKED(출구 유지)" \
    test $rc = 1 -a "$(echo "$elapsed < $TIMEOUT + 3" | bc)" = 1 -a "$(field $R/status-last.json 's["state"] + s["exit"]')" = BLOCKEDhome
  check "$label: 오류에 '$text'" grep -q "$text" $R/status-last.json
  check "$label: 누수 없음" no_leak blocked $allowed
  report_capture blocked $allowed
  hv disconnect
}
# 연결 시도 중 허용: 직접 후보까지 보는 auto는 outside_connect에 중계 서버를 더한 것, relay는 직접 후보를 뺀 것
outside_auto() { outside_connect $1 | grep -Ev "^ipv4 udp 10\.1\.0\.2 [0-9]+ $SERVER 3479\$"; }
outside_relay() {
  grep -Ev "^(arp|ipv4 tcp 10\.1\.0\.2 [0-9]+ $SERVER $CONTROL_PORT|ipv4 udp 10\.1\.0\.2 [0-9]+ $SERVER (3478|3479))\$" $R/$1.capture
}
outside_relayed() { grep -Ev "^(arp|ipv4 udp 10\.1\.0\.2 [0-9]+ $SERVER 3479)\$" $R/$1.capture; }
remember_secrets() { # 지금 세션의 두 기기의 TURN 비밀번호와 키. 다음 세션이 열리면 DB에서 지워지므로 연결 중에 모은다.
  python3 - $RELAY_GRANTS $C/control.db >> $R/secrets <<'PY'
import json, sqlite3, sys
for grant in json.load(open(sys.argv[1]))["grants"]:
    print(*(member["key"] for member in grant["members"]), sep="\n")
for row in sqlite3.connect(sys.argv[2]).execute("SELECT password FROM relay_credentials"):
    print(*row)
PY
}
pings() { in_cli ping -q -c 100 -i 0.02 -W 1 10.99.0.2 | grep -q ' 100 received'; }

restart_control() { # restart_control <소스 폴더> [추가 인자...]
  local source=$1; shift
  # unshare가 SIGTERM 무시를 자식에게 물려줘, 처리기가 없는 제어 서버는 TERM으로 끝나지 않는다.
  kill -KILL $control_pid; wait $control_pid 2> /dev/null
  (cd "$source" && exec ip netns exec pub "$PY" -m control.server --dir $C --port $CONTROL_PORT "$@") 2>> $R/control.log &
  control_pid=$!
  wait_for 5 probe cli stats
}
restart_agent() {
  kill -TERM $agent_pid; wait $agent_pid
  ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$1" agent 2>> $R/agent.log &
  agent_pid=$!
  wait_for 10 grep -q '"state": "WAITING"' $R/agent/status.json
}
if [ "$MODE" = home-recovery ]; then . lab/home_recovery.sh; return; fi  # 복구 실험은 위의 함수까지만 함께 쓴다

# 1. 직접이 되면 auto는 직접이고, 데이터가 중계로 가지 않는다.
connected_by "auto(생략), 직접 가능" direct "$BIN"
sleep 1
before=$(relay_in)
check "auto(생략), 직접 가능: ping 100개 응답" pings
check "auto(생략), 직접 가능: 그동안 중계 서버가 받은 바이트 0" test "$(relay_in)" = "$before"
check "auto(생략), 직접 가능: 두 할당을 반납함" test "$(allocations)" = 0
status_is CONNECTED home
check "auto(생략), 직접 가능: relay_bytes 0" test "$(field $R/status-last.json 's["relay_bytes"]')" = 0
hv connect home --path relay; rc=$?
check "직접으로 연결된 동안 --path relay: 거부(종료 코드 2), 연결 유지" test $rc = 2 -a "$(egress)" = $HOME_IP
leave "auto(생략), 직접 가능"

# 2. 직접만 막히면 auto는 중계로 이어진다. 3회.
block direct
# Agent가 앞의 직접 연결로 늦게 보내는 UDP에 커널이 ICMP(포트 닿지 않음)로 답한다. 그것이 캡처에 섞이지 않게 기다린다.
check "Agent가 앞의 직접 연결을 정리함" wait_for 45 grep -q '"state": "WAITING"' $R/agent/status.json
for round in 1 2 3; do  # i는 capture_start가 쓴다
  capture_start connecting
  connected_by "auto, 직접 차단 $round/3" relay "$BIN" --path auto
  capture_stop connecting
  check "auto, 직접 차단 $round/3: 연결 중 누수 없음" no_leak connecting outside_auto
  report_capture connecting outside_auto
  capture_start relayed
  check "auto, 직접 차단 $round/3: ping 100개 응답" pings
  check "auto, 직접 차단 $round/3: DNS 응답" test "$(resolve)" = $CHECK
  attempt_traffic
  capture_stop relayed
  check "auto, 직접 차단 $round/3: 연결 뒤 중계 서버 말고 나간 패킷 없음" no_leak relayed outside_relayed
  report_capture relayed outside_relayed
  [ $round = 1 ] && { sleep 10; status_is CONNECTED home
    note "relay_bytes $(field $R/status-last.json 's["relay_bytes"]'), Agent 경로 $(field $R/agent/status.json 's["pair"]')"
    check "relay_bytes가 ping 100개보다 큼" test "$(field $R/status-last.json 's["relay_bytes"] > 100 * 2 * 116')" = True
    hv connect home --path direct; rc=$?
    check "중계로 연결된 동안 --path direct: 거부(종료 코드 2)" test $rc = 2
    hv connect home; rc=$?
    check "중계로 연결된 동안 경로 생략: 이미 연결됨(종료 코드 0)" test $rc = 0; }
  remember_secrets
  leave "auto, 직접 차단 $round/3"
done
sleep 1
check "해제하면 할당을 반납함(클라이언트)" test "$(allocations)" -le 1

# 3. 연결 프로세스가 죽은 직후 다시 연결해도 옛 할당에 걸리지 않는다.
connected_by "강제 종료 전" relay "$BIN"
kill -KILL $connect_pid; wait $connect_pid 2> /dev/null
capture_start killed; attempt_traffic; capture_stop killed
check "중계 중 연결 프로세스 강제 종료 뒤 누수 없음" no_leak killed outside_relayed
connected_by "강제 종료 직후 다시 연결" relay "$BIN"
leave "강제 종료 직후 다시 연결"
if [ -n "${HV_HOLD:-}" ]; then
  connected_by "중계 유지 ${HV_HOLD}초" relay "$BIN"
  in_cli ping -q -c $HV_HOLD -i 1 -W 1 10.99.0.2 > $R/hold.log
  note "중계 유지 ${HV_HOLD}초: $(grep received $R/hold.log)"
  check "중계 유지 ${HV_HOLD}초: ping 손실 0" grep -q ' 0% packet loss' $R/hold.log
  leave "중계 유지 ${HV_HOLD}초"
fi
unblock direct

# 4. relay는 직접이 돼도 중계로만 간다.
capture_start forced
connected_by "relay, 직접 가능" relay "$BIN" --path relay
check "relay, 직접 가능: ping 100개 응답" pings
capture_stop forced
check "relay, 직접 가능: 집이나 집 후보로 직접 나간 패킷 없음" no_leak forced outside_relay
report_capture forced outside_relay
leave "relay, 직접 가능"
# 전달 확인 대상이 중계 서버와 같은 주소여도(문서의 권장값) 확인은 터널로 가야 한다. 역경로 검사가 strict일 때 본다.
check "시험 조건: cli의 역경로 검사가 strict" test "$(in_cli sysctl -n net.ipv4.conf.eth0.rp_filter)" = 1 -a "$(in_cli sysctl -n net.ipv4.conf.all.rp_filter)" != 2
reach_server
capture_start same_address
connected_by "relay, 전달 확인 대상이 중계 서버와 같은 주소" relay "$BIN" --path relay
# 표시 없는 UDP는 경로 규칙을 따라 바깥으로 향하므로 차단표가 막아야 한다(중계 서버 포트 포함).
for port in 3478 $CONTROL_PORT 3479; do
  check "표시 없는 UDP가 중계 서버 주소의 $port로 못 나감(EPERM)" in_cli python3 -c '
import socket, sys
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); sock.bind(("10.1.0.2", 5555))
try: sock.sendto(b"x", (sys.argv[1], int(sys.argv[2])))
except PermissionError: sys.exit(0)
sys.exit(1)' $SERVER $port
done
capture_stop same_address
check "표시 없는 UDP가 캡처에 없음" sh -c "test -s $R/same_address.capture && ! grep -q ' 5555 ' $R/same_address.capture"
check "relay, 전달 확인 대상이 중계 서버와 같은 주소: 누수 없음" no_leak same_address outside_relay
leave "relay, 전달 확인 대상이 중계 서버와 같은 주소"
reach_default

# 5. 중계 서버로 가는 길이 막힌 경우
block relay
blocked_by "relay, 중계 차단" outside_relay "중계 할당 실패" --path relay
connected_by "auto, 중계 차단" direct "$BIN"
leave "auto, 중계 차단"
block direct
blocked_by "auto, 둘 다 차단" outside_auto "ICE" --path auto
unblock relay

# 6. 한도 소진: 쓰는 중에 다 쓰면 끊기고 까닭을 알린다. 그 뒤 중계는 거부되고 직접은 된다.
stop_relay
rm $RELAY_USAGE; "$BIN" relay init $RELAY_USAGE
start_relay --limit-bytes 3000000
reach_server
connected_by "한도 3MB, 직접 차단" relay "$BIN"
capture_start exhausted
in_cli ping -q -c 3000 -i 0.002 -s 1200 -W 1 10.99.0.2 > /dev/null 2>&1
check "한도를 다 씀" grep -q '"exhausted":true' $RELAY_USAGE
wait_for 45 fails test -d /proc/$connect_pid
wait $connect_pid; rc=$?
attempt_traffic; egress > /dev/null
capture_stop exhausted
status_is BLOCKED home
note "쓰는 중 소진: 오류 $(field $R/status-last.json 's["error"]')"
check "쓰는 중 소진: 종료 코드 1, BLOCKED, 오류에 한도 소진" test $rc = 1 -a "$(field $R/status-last.json '"이번 달 중계 한도를 다 씀" in s["error"]')" = True
check "쓰는 중 소진: 누수 없음" no_leak exhausted outside_auto
report_capture exhausted outside_auto
hv disconnect
reach_default
blocked_by "소진 뒤 relay" outside_relay "이번 달 중계 한도를 다 씀" --path relay
blocked_by "소진 뒤 auto, 직접 차단" outside_auto "이번 달 중계 한도를 다 씀" --path auto
unblock direct
connected_by "소진 뒤 auto, 직접 가능" direct "$BIN"
leave "소진 뒤 auto, 직접 가능"
stop_relay

# 7. 옛 판과의 조합
control_pid=$(pgrep -f 'control[.]server --dir')
restart_control "$PWD"
connected_by "중계를 켜지 않은 제어 서버, auto" direct "$BIN"
leave "중계를 켜지 않은 제어 서버, auto"
blocked_by "중계를 켜지 않은 제어 서버, relay" outside_relay "제어 서버에 중계가 없음" --path relay
if [ -n "${HV_OLD:-}" ]; then
  OLD_BIN=$HV_OLD/client/target/release/homevpn
  restart_control "$HV_OLD"
  connected_by "옛 제어 서버, 새 Agent와 클라이언트(auto)" direct "$BIN"
  leave "옛 제어 서버, 새 Agent와 클라이언트(auto)"
  blocked_by "옛 제어 서버, relay" outside_relay "제어 서버에 중계가 없음" --path relay
  restart_control "$PWD" --relay $SERVER:3479 --relay-grants $RELAY_GRANTS --relay-usage $RELAY_USAGE
  rm $RELAY_USAGE; "$BIN" relay init $RELAY_USAGE
  start_relay
  sleep 1
  foreign="pref 31999 to 198.51.100.9 table main"  # 다른 프로그램의 규칙 역할
  ip -n cli -4 rule add $foreign
  connected_by "새 Agent, 옛 클라이언트" direct "$OLD_BIN"
  check "시험 조건: 옛 판의 경로 규칙(프로토콜 없음)이 있음" sh -c "ip -n cli -4 rule | grep 'to $HOME_IP ' | grep -qv ipproto"
  hv disconnect; rc=$?; wait $connect_pid
  check "옛 판이 만든 연결을 새 판이 해제: 다른 프로그램의 규칙은 남음" sh -c "ip -n cli -4 rule | grep -q 'to 198.51.100.9 '"
  ip -n cli -4 rule del $foreign
  check "옛 판이 만든 연결을 새 판이 해제: 옛 규칙까지 지워 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after)"
  restart_agent "$OLD_BIN"
  connected_by "옛 Agent, 새 클라이언트(auto)" direct "$BIN"
  leave "옛 Agent, 새 클라이언트(auto)"
  blocked_by "옛 Agent, 새 클라이언트(relay)" outside_relay "ICE" --path relay
  stop_relay
else
  note "HV_OLD가 없어 옛 판과의 조합은 하지 않음"
fi
check "로그에 TURN 비밀번호와 키 없음(비교한 값 $(wc -l < $R/secrets)개)" sh -c \
  "test \$(wc -l < $R/secrets) -ge 12 || exit 1; grep -aFq -f $R/secrets $R/cli.log $R/agent.log $R/relay.log $R/control.log $R/agent/status.json; test \$? = 1"
