# M3 집 연결의 복구 실험(home-recovery). lab/home_relay.sh가 함수를 정의한 뒤 불러온다(직접 실행하지 않는다).
# 끊긴 뒤 같은 집으로 다시 이어지는지, 그동안 평문이 나가지 않는지, 멈춰야 할 때 멈추는지 본다.
# HV_OLD에 M3 전 저장소 폴더를 주면 옛 판과의 조합도 본다.
saved_state() { [ "$(field $STATE_DIR/state.json 's["state"]')" = "$1" ]; }
elapsed_since() { echo "$(date +%s.%N) - $1" | bc; }
address=2  # cli의 바깥 주소 10.1.0.<address>
drop_address() { ip -n cli addr del 10.1.0.$address/24 dev eth0; }
take_address() { # take_address <마지막 옥텟>: 주소를 지우면 기본 경로도 사라지므로 다시 넣는다
  address=$1
  ip -n cli addr add 10.1.0.$1/24 dev eth0
  ip -n cli route add default via 10.1.0.1
}
swap_address() { drop_address; take_address $1; }
swap_nat() { ip -n nata addr del $1/24 dev wan; ip -n nata addr add $2/24 dev wan; }
unpair() { ip netns exec pub "$PY" -m control.admin --dir $C unpair cli home > /dev/null; }
pair() { ip netns exec pub "$PY" -m control.admin --dir $C pair cli home > /dev/null; }

# 복구 내내 평문을 시도한다. 바깥 주소에 묶은 TCP는 응답 규칙(from <주소>)에 맞아 바깥으로 향하므로 차단표가 막아야 한다.
plaintext_loop() { while :; do attempt_traffic; done; } > /dev/null 2>&1
bound_loop() { # 교체된 주소에도 바로 묶는다. 짧게 끊어 여러 번 시도한다.
  while :; do
    for bound in $(ip -n cli -o -4 addr show dev eth0 | grep -o '10\.1\.0\.[0-9]*/' | tr -d /); do
      in_cli curl -s -m 0.2 --interface $bound --local-port 5556 http://$SERVER:$CONTROL_PORT/
      in_cli curl -s -m 0.2 --interface $bound http://$CHECK/
    done
    sleep 0.1
  done
} > /dev/null 2>&1
# 복구 중 허용: 앱이 제어 서버, STUN, 중계 서버, Home Agent 후보로 보내는 것뿐
outside_recovery() {
  grep -E ' 5556 ' $R/$1.capture
  grep -Ev "^(arp|ipv4 tcp 10\.1\.0\.[27] [0-9]+ $SERVER $CONTROL_PORT|ipv4 udp 10\.1\.0\.[27] [0-9]+ ($SERVER (3478|3479)|($HOME_IP|10\.2\.0\.2) [0-9]+))\$" $R/$1.capture
}
# 앱의 차단표와 따로 센다. tried_N: 바깥 주소 10.1.0.N에 묶은 표시 없는 TCP 시도, passed: 차단표를 지나 바깥으로 나간 표시 없는 패킷.
watch_start() {
  capture_start watch
  ip netns exec cli nft -f - <<'COUNT'
table inet lab_watch {
  counter tried_2 {}
  counter tried_7 {}
  counter passed {}
  chain tried {
    type filter hook output priority -300
    oifname "eth0" ip saddr 10.1.0.2 tcp flags syn meta mark != 18518 counter name tried_2
    oifname "eth0" ip saddr 10.1.0.7 tcp flags syn meta mark != 18518 counter name tried_7
  }
  chain passed {
    type filter hook postrouting priority 300
    oifname "eth0" meta mark != 18518 counter name passed
  }
}
COUNT
  plaintext_loop & loop_pid=$!
  bound_loop & bound_pid=$!
}
counted() { ip netns exec cli nft list counter inet lab_watch $1 | grep -o 'packets [0-9]*' | cut -d' ' -f2; }
watch_stop() { # watch_stop <설명>
  kill -KILL $loop_pid $bound_pid; wait $loop_pid $bound_pid 2> /dev/null
  capture_stop watch
  local tried passed
  tried=$(counted tried_$address); passed=$(counted passed)
  ip netns exec cli nft delete table inet lab_watch
  note "$1: 지금 주소(10.1.0.$address)에 묶은 평문 시도 $tried개, 표시 없이 바깥으로 나간 패킷 $passed개"
  check "$1: 지금 주소에 묶은 평문을 실제로 시도했고 모두 막힘" test "$tried" -gt 0 -a "$passed" = 0
  check "$1: 그동안 누수 없음" no_leak watch outside_recovery
  report_capture watch outside_recovery
}
cut_noticed() { # cut_noticed <설명>: RECOVERING이 되고, 출구와 차단표가 그대로인지
  wait_for 20 saved_state RECOVERING
  note "$1: 끊은 뒤 RECOVERING까지 $(elapsed_since $cut_at)초"
  check "$1: status RECOVERING, 출구 home, 차단표 있음" \
    sh -c "ip netns exec cli env HOMEVPN_CONFIG=$R/config.json $BIN status --json | tee $R/status-last.json | grep -q '\"state\": \"RECOVERING\"' && grep -q '\"exit\": \"home\"' $R/status-last.json && grep -q '\"killswitch_active\": true' $R/status-last.json"
}
recovers() { # recovers <설명> <경로> <끊는 명령...>
  local label=$1 path=$2
  watch_start
  cut_at=$(date +%s.%N)
  "${@:3}"
  cut_noticed "$label"
  wait_for 60 saved_state CONNECTED
  note "$label: 끊은 뒤 CONNECTED까지 $(elapsed_since $cut_at)초"
  watch_stop "$label"
  status_is CONNECTED home
  check "$label: 같은 집으로 복구, 경로 $path, 오류 없음, ping 100개 응답, 응답 규칙은 지금 주소 하나" \
    test "$(only_current_rule && echo yes)" = yes -a "$(field $R/status-last.json 's["state"], s["path"], s["error"]')" = "('CONNECTED', '$path', None)" -a "$(egress)" = $HOME_IP -a "$(pings && echo yes)" = yes
}
gives_up() { # gives_up <설명> <기다릴 초> <오류 문구>: 연결 프로세스가 BLOCKED로 끝나는지
  wait_for $2 fails test -d /proc/$connect_pid
  note "$1: 끊은 뒤 끝나기까지 $(elapsed_since $cut_at)초, 오류: $(field $STATE_DIR/state.json 's["error"]')"
  if [ -d /proc/$connect_pid ]; then rc=running; else wait $connect_pid; rc=$?; fi
  sleep 1  # 바로 끝난 경우에도 차단된 상태에서 평문을 시도할 시간을 준다
  watch_stop "$1"
  status_is BLOCKED home
  check "$1: BLOCKED(종료 코드 1), 출구 유지, 터널 내림, 오류에 '$3'" \
    sh -c "test $rc = 1 && grep -q BLOCKED $R/status-last.json && grep -q '\"exit\": \"home\"' $R/status-last.json && grep -q '$3' $R/status-last.json && ! ip -n cli link show hv0"
}
back_to_start() { # back_to_start <설명>: 해제한 뒤 바꾼 주소를 되돌리고 연결 전과 비교한다
  hv disconnect; local rc=$?
  wait $connect_pid 2> /dev/null
  [ $address = 2 ] || swap_address 2
  check "$1: disconnect 뒤 연결 전과 같음(규칙 남지 않음)" test $rc = 0 -a -z "$(same_as_before after)"
}
only_current_rule() { [ "$(ip -n cli -4 rule | grep ^31999 | tr -s '\t ' ' ')" = "31999: from 10.1.0.$address lookup main proto 86" ]; }
recoveries() { grep -c ': RECOVERING (' $R/cli.log; }
agent_ready() { wait_for 45 grep -q '"state": "WAITING"' $R/agent/status.json; }
start_agent() {
  ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent 2>> $R/agent.log &
  agent_pid=$!
}

# 1. 직접 연결에서 주소, NAT, 회선이 바뀜
reach_server  # 제어, 중계, STUN, 전달 확인이 모두 같은 주소(서울 서버의 구성)
check "시험 조건: cli의 역경로 검사가 strict" test "$(in_cli sysctl -n net.ipv4.conf.eth0.rp_filter)" = 1 -a "$(in_cli sysctl -n net.ipv4.conf.all.rp_filter)" != 2
# 남의 규칙: 표시만 같거나, 우선순위와 표시가 같고 경로표가 다르다. 끝까지 남아야 한다.
foreign_rules() { ip -n cli -4 rule | grep -c 'from 198\.51\.100\.[89] '; }
ip -n cli -4 rule add pref 30000 from 198.51.100.8 table main protocol 86
ip -n cli -4 rule add pref 31999 from 198.51.100.9 table 77 protocol 86
connected_by "남의 규칙이 있을 때" direct "$BIN"
hv disconnect; wait $connect_pid
check "남의 규칙(같은 표시)은 연결과 해제 뒤에도 남음" test "$(foreign_rules)" = 2
ip -n cli -4 rule del pref 30000 from 198.51.100.8; ip -n cli -4 rule del pref 31999 from 198.51.100.9 table 77
check "남의 규칙을 치우면 연결 전과 같음" test -z "$(same_as_before after)"

connected_by "직접" direct "$BIN"
watch_start; sleep 15; watch_stop "평소(끊김 없음)"
check "시험 조건: 바깥 주소에 묶은 일반 TCP는 바깥 인터페이스로 향함" sh -c "ip -n cli route get $CHECK from 10.1.0.2 | grep -q 'dev eth0'"
check "일반 TCP는 터널로 향함" sh -c "ip -n cli route get $SERVER | grep -q 'dev hv0'"
recovers "주소 교체(직접)" direct swap_address 7
recovers "주소와 NAT 주소 교체(직접)" direct eval "swap_address 2; swap_nat 203.0.113.10 203.0.113.11"
swap_nat 203.0.113.11 203.0.113.10
wait_for 30 saved_state RECOVERING; wait_for 60 saved_state CONNECTED
check "NAT 주소만 바뀌어도 이어짐" test "$(egress)" = $HOME_IP
line_out() { drop_address; sleep 20; take_address 2; }
watch_start; cut_at=$(date +%s.%N); line_out
cut_noticed "회선이 20초 없음"
wait_for 60 saved_state CONNECTED
note "회선이 20초 없음: 끊은 뒤 CONNECTED까지 $(elapsed_since $cut_at)초"
watch_stop "회선이 20초 없음"
check "회선이 20초 없음: 복구" test "$(egress)" = $HOME_IP

link_down() { ip -n cli link set eth0 down; sleep 15; ip -n cli link set eth0 up; ip -n cli route add default via 10.1.0.1; }
recovers "바깥 인터페이스가 15초 내려감" direct link_down

# 헛복구: 짧은 끊김에는 넘어가지 않아야 한다. 손실은 결과만 적는다.
block direct_in
block direct; before=$(recoveries); sleep 5; unblock direct; unblock direct_in; sleep 12
check "5초 완전 끊김: 복구로 넘어가지 않음" test "$(recoveries)" = "$before" -a "$(saved_state CONNECTED && echo yes)" = yes
for loss in 20 30; do
  before=$(recoveries)
  ip netns exec nata nft -f - <<LOSS
table ip lab_loss {
  chain forward {
    type filter hook forward priority -10
    ip daddr $HOME_IP meta l4proto udp numgen random mod 100 < $loss drop
    ip saddr $HOME_IP meta l4proto udp numgen random mod 100 < $loss counter drop
  }
}
LOSS
  sleep 60
  note "방향마다 손실 $loss%, 60초: 복구 $(($(recoveries) - before))번, 받는 쪽에서 버린 $(ip netns exec nata nft list table ip lab_loss | grep -o 'packets [0-9]*')"
  ip netns exec nata nft delete table ip lab_loss
  wait_for 60 saved_state CONNECTED
done
check "손실이 끝난 뒤 연결됨" test "$(egress)" = $HOME_IP

# 끊김이 되풀이됨
swaps_at=$(date +%s.%N)
for host in 7 2 7 2 7 2 7 2; do swap_address $host; wait_for 5 saved_state RECOVERING; wait_for 30 saved_state CONNECTED; done
note "주소를 8번 잇달아 바꿈: $(elapsed_since $swaps_at)초"
check "주소를 8번 잇달아 바꿈: 연결됨, 옛 주소의 규칙이 쌓이지 않음" test "$(egress)" = $HOME_IP -a "$(only_current_rule && echo yes)" = yes

# 2. 직접과 중계의 전환
agent_pair() { field $R/agent/status.json 's["state"], s["pair"]'; }
old_pair=$(agent_pair)
agent_moved() { [ "$(agent_pair)" != "$old_pair" ]; }
recovers "보내는 쪽만 끊김(직접 → 중계)" relay block direct
unblock direct
recovers "중계 → 직접(1)" direct swap_address 7
old_pair=$(agent_pair); watch_start; cut_at=$(date +%s.%N); block direct_in
cut_noticed "받는 쪽만 끊김(직접 → 중계)"
wait_for 40 agent_moved; note "받는 쪽만 끊김: Agent가 옛 연결을 떠나기까지 $(elapsed_since $cut_at)초"
wait_for 60 saved_state CONNECTED; note "받는 쪽만 끊김: 끊은 뒤 CONNECTED까지 $(elapsed_since $cut_at)초"
watch_stop "받는 쪽만 끊김"
status_is CONNECTED home
check "받는 쪽만 끊김: 중계로 복구" test "$(field $R/status-last.json 's["path"]')" = relay -a "$(egress)" = $HOME_IP
unblock direct_in
recovers "중계 → 직접(2)" direct swap_address 2
block direct
wait_for 20 saved_state RECOVERING; wait_for 60 saved_state CONNECTED
recovers "중계에서 주소 교체" relay swap_address 7
unblock direct
recovers "중계 → 직접" direct swap_address 2
back_to_start "전환"

# 3. relay는 직접이 돼도 중계로만 복구한다.
connected_by "relay" relay "$BIN" --path relay
recovers "relay에서 주소 교체" relay swap_address 7
check "relay에서 주소 교체: 집으로 직접 나간 패킷 없음" sh -c "test -s $R/watch.capture && ! grep -E ' ($HOME_IP|10\.2\.0\.2) ' $R/watch.capture"
back_to_start "relay"

# 연결된 채 바깥에서 차단표가 지워짐: 앱이 알려야 한다. 바깥 주소에 묶은 통신은 이때 터널 밖으로 나간다(알려진 한계).
connected_by "차단표가 지워짐" direct "$BIN"
watch_start
ip netns exec cli nft delete table inet homevpn
sleep 2
kill -KILL $loop_pid $bound_pid; wait $loop_pid $bound_pid 2> /dev/null; capture_stop watch
check "시험 조건: 차단표가 없으면 누수 카운터와 캡처가 누수를 잡음" test "$(counted passed)" -gt 0 -a -n "$(outside_recovery watch)"
ip netns exec cli nft delete table inet lab_watch
hv status --json > $R/status-last.json
check "차단표가 지워짐: status가 보호되지 않음을 알림" sh -c "grep -q '\"killswitch_active\": false' $R/status-last.json && grep -q '보호되지 않음' $R/status-last.json"
note "차단표가 지워짐: 일반 연결의 송신 IP $(egress), 바깥 주소에 묶은 연결의 종료 코드 $(in_cli curl -s -m 2 -o /dev/null --interface 10.1.0.2 http://$CHECK/; echo $?)"
back_to_start "차단표가 지워짐"

# Agent가 혼자 알아채는 시간: 클라이언트를 멈춰 새 세션을 열지 못하게 한다.
connected_by "Agent의 단절 판정" direct "$BIN"
old_pair=$(agent_pair); cut_at=$(date +%s.%N); kill -STOP $connect_pid
wait_for 45 agent_moved; rc=$?
note "Agent의 단절 판정: 클라이언트가 멈춘 뒤 $(elapsed_since $cut_at)초"
check "Agent의 단절 판정: 45초 안에 연결을 떠남" test $rc = 0
kill -CONT $connect_pid
back_to_start "Agent의 단절 판정"; agent_ready

# 4. Agent가 죽었다가 켜짐. 복구 중 해제, 강제 종료.
connected_by "Agent 재시작 전" direct "$BIN"
restart_later() { kill -KILL $agent_pid; wait $agent_pid 2> /dev/null; sleep 40; ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup; start_agent; }
watch_start; cut_at=$(date +%s.%N); restart_later
cut_noticed "Agent가 40초 꺼짐"
wait_for 90 saved_state CONNECTED
note "Agent가 40초 꺼짐: 끊은 뒤 CONNECTED까지 $(elapsed_since $cut_at)초"
watch_stop "Agent가 40초 꺼짐"
check "Agent가 40초 꺼짐: 복구" test "$(egress)" = $HOME_IP
kill_agent() { kill -KILL $agent_pid; wait $agent_pid 2> /dev/null; }
for wait in 1 6 13; do  # 후보 교환 중, 대기 중 등 서로 다른 때에 해제한다
  saved_state CONNECTED || connected_by "해제 시험 $wait" direct "$BIN"
  cut_at=$(date +%s.%N); kill_agent
  cut_noticed "복구 ${wait}초째 해제"
  sleep $wait
  stop_at=$(date +%s.%N); hv disconnect; rc=$?
  note "복구 ${wait}초째 해제: $(elapsed_since $stop_at)초"
  check "복구 ${wait}초째 해제: 3초 안에 끝남, 강제 종료 없음" test $rc = 0 -a "$(echo "$(elapsed_since $stop_at) < 3" | bc)" = 1 -a "$(grep -c '강제 종료' $R/cli.log)" = 0
  wait $connect_pid; check "복구 ${wait}초째 해제: 연결 전과 같음" test $? = 0 -a -z "$(same_as_before after)"
  ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup; start_agent; agent_ready
done
connected_by "바깥이 죽은 회선" direct "$BIN"
for wait in 1 3 6; do  # STUN 대기, 제어 서버 연결 대기 등 서로 다른 때에 해제한다
  saved_state CONNECTED || connected_by "바깥이 죽은 회선 $wait" direct "$BIN"
  cut_at=$(date +%s.%N); block all
  cut_noticed "바깥이 죽은 회선, ${wait}초째 해제"
  sleep $wait
  stop_at=$(date +%s.%N); hv disconnect; rc=$?; took=$(elapsed_since $stop_at)
  wait $connect_pid; connect_rc=$?
  unblock all
  note "바깥이 죽은 회선, ${wait}초째 해제: ${took}초"
  check "바깥이 죽은 회선, ${wait}초째 해제: 3초 안에 끝남, 강제 종료 없음, 연결 전과 같음" \
    test $rc = 0 -a $connect_rc = 0 -a "$(echo "$took < 3" | bc)" = 1 -a -z "$(same_as_before after)"
  agent_ready
done

# 회선이 바뀌며 네트워크 관리자가 DNS를 다시 씀
cp /etc/resolv.conf $R/resolv.keep
connected_by "DNS가 다시 쓰임" direct "$BIN"
swap_with_dns() { swap_address 7; printf '# new line\nnameserver 10.1.0.1\n' > /etc/resolv.conf; }
recovers "주소 교체와 DNS 다시 쓰임" direct swap_with_dns
check "주소 교체와 DNS 다시 쓰임: 앱의 DNS로 이름 해석됨" test "$(resolve)" = $CHECK -a "$(grep -c '^# new line' /etc/resolv.conf)" = 0
hv disconnect; wait $connect_pid
check "주소 교체와 DNS 다시 쓰임: 해제하면 새 회선의 DNS로 돌아감" grep -q '^# new line' /etc/resolv.conf
cat $R/resolv.keep > /etc/resolv.conf
swap_address 2
check "주소 교체와 DNS 다시 쓰임: 되돌리면 연결 전과 같음" test -z "$(same_as_before after)"

connected_by "강제 종료 시험" direct "$BIN"
watch_start; cut_at=$(date +%s.%N); kill_agent
cut_noticed "복구 중 강제 종료"
sleep 3; kill -KILL $connect_pid; wait $connect_pid 2> /dev/null
sleep 5; watch_stop "복구 중 강제 종료"
status_is BLOCKED home
check "복구 중 강제 종료: 스스로 복구하지 않고 status BLOCKED(연결 프로세스 없음)" grep -q '연결 프로세스 없음' $R/status-last.json
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup; start_agent; agent_ready
connected_by "복구 중 강제 종료 뒤 다시 connect" direct "$BIN"
back_to_start "복구 중 강제 종료 뒤"

# 5. 멈춰야 할 때: 5분, 쌍 취소, 다른 공개키, 한도 소진
connected_by "5분 시험" direct "$BIN"
watch_start; cut_at=$(date +%s.%N); kill_agent
cut_noticed "Agent가 돌아오지 않음"
gives_up "Agent가 돌아오지 않음" 330 "5분 안에 복구하지 못함"
check "Agent가 돌아오지 않음: 약 5분(290~330초)" test "$(echo "$(elapsed_since $cut_at) > 290 && $(elapsed_since $cut_at) < 330" | bc)" = 1
"$PY" - $R/control.log > $R/rate <<'PY'
import datetime, sys
times = [datetime.datetime.fromisoformat(line.split()[0]) for line in open(sys.argv[1]) if " device=cli " in f" {line} " or "device=cli " in line]
print(max(sum(1 for other in times if 0 <= (other - time).total_seconds() < 60) for time in times))
PY
note "클라이언트의 제어 서버 요청: 가장 많은 60초에 $(cat $R/rate)회"
check "제어 서버 요청이 분당 120회(실서버의 연결 제한) 안" test "$(cat $R/rate)" -gt 10 -a "$(cat $R/rate)" -lt 120
hv disconnect
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup; start_agent; agent_ready

connected_by "쌍 취소 시험" direct "$BIN"
watch_start; cut_at=$(date +%s.%N); unpair
gives_up "쌍 취소" 30 "pair_not_approved"
hv disconnect; pair; agent_ready

connected_by "공개키 시험" direct "$BIN"
home_key=$(cat $R/home.pub)
set_home_key() { "$PY" -c 'import sqlite3, sys; db = sqlite3.connect(sys.argv[1]); db.execute("UPDATE devices SET wg_pubkey = ? WHERE name = ?", (sys.argv[2], "home")); db.commit()' $C/control.db "$1"; }
watch_start; cut_at=$(date +%s.%N); set_home_key "$(cat $R/cli.pub)"; swap_address 7
gives_up "집의 공개키가 바뀜" 30 "공개키가 설정의 public_key와 다름"
set_home_key "$home_key"
back_to_start "집의 공개키가 바뀜"
agent_ready

new_quota() { stop_relay; rm $RELAY_USAGE; "$BIN" relay init $RELAY_USAGE; start_relay "$@"; sleep 1; }
spend_quota() { in_cli ping -q -c 3000 -i 0.002 -s 1200 -W 1 10.99.0.2 > /dev/null 2>&1; cut_at=$(date +%s.%N); }
block direct
new_quota --limit-bytes 3000000
connected_by "한도, auto" relay "$BIN"
direct_only() { grep -c '중계 없이 직접 연결만 시도: 이번 달 중계 한도를 다 씀' $R/cli.log; }
tries=$(direct_only)
watch_start; spend_quota
gives_up "쓰는 중 소진(auto, 직접 차단)" 45 "이번 달 중계 한도를 다 씀"
check "쓰는 중 소진(auto, 직접 차단): 직접은 한 번만 시도" test $(($(direct_only) - tries)) = 1
hv disconnect
new_quota --limit-bytes 3000000
connected_by "한도, auto, 직접이 풀림" relay "$BIN"
watch_start; unblock direct; spend_quota
wait_for 20 saved_state RECOVERING; wait_for 60 saved_state CONNECTED
watch_stop "쓰는 중 소진(auto, 직접 가능)"
status_is CONNECTED home
check "쓰는 중 소진(auto, 직접 가능): 직접으로 복구" test "$(field $R/status-last.json 's["path"]')" = direct -a "$(egress)" = $HOME_IP
hv disconnect; wait $connect_pid
new_quota --limit-bytes 3000000
connected_by "한도, relay" relay "$BIN" --path relay
watch_start; spend_quota
gives_up "쓰는 중 소진(relay)" 20 "이번 달 중계 한도를 다 씀"
check "쓰는 중 소진(relay): 집으로 직접 나간 패킷 없음" sh -c "test -s $R/watch.capture && ! grep -E ' ($HOME_IP|10\.2\.0\.2) ' $R/watch.capture"
back_to_start "쓰는 중 소진(relay)"
new_quota

# 6. 옛 판과의 조합
if [ -n "${HV_OLD:-}" ]; then
  OLD_BIN=$HV_OLD/client/target/release/homevpn
  restart_agent "$OLD_BIN"
  connected_by "옛 Agent" direct "$BIN"
  recovers "옛 Agent에서 주소 교체" direct swap_address 7
  cut_at=$(date +%s.%N); kill_agent
  cut_noticed "옛 판으로 해제"
  hv_old() { in_cli env HOMEVPN_CONFIG=$R/config.json "$OLD_BIN" "$@" 2>> $R/cli.log; }
  hv_old disconnect; rc=$?; wait $connect_pid
  check "새 판의 RECOVERING을 옛 판이 해제: 종료 코드 0, 차단표와 터널 없음, 인터넷 됨" \
    sh -c "test $rc = 0 && ! ip netns exec cli nft list table inet homevpn && ! ip -n cli link show hv0 && ip netns exec cli curl -s -m 3 http://$CHECK/"
  note "옛 판이 남긴 규칙: $(ip -n cli -4 rule | grep 31999 | tr '\n' ';')"
  back_to_start "옛 판으로 해제한 뒤 새 판의 disconnect"
  "$OLD_BIN" agent cleanup > /dev/null 2>&1
  ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup; start_agent; agent_ready
else
  note "HV_OLD가 없어 옛 판과의 조합은 하지 않음"
fi

# 7. 폐기(이 기기는 다시 쓸 수 없으므로 마지막)
connected_by "폐기 시험" direct "$BIN"
watch_start; cut_at=$(date +%s.%N)
ip netns exec pub "$PY" -m control.admin --dir $C revoke cli > /dev/null
gives_up "폐기" 30 "revoked_device"
back_to_start "폐기"
stop_relay
