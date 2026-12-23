# M2 Home Agent 실험: lab-control과 같은 두 NAT 실험망에서 home에 `homevpn agent`를 띄운다.
# lab.sh가 격리된 네임스페이스 안에서, 제어 서버(control.sh)와 STUN 서버를 띄운 뒤 불러온다(직접 실행하지 않는다).
#
#   cli(10.1.0.2) - nata(203.0.113.10) -+- pub/br0(203.0.113.1 제어·STUN, 203.0.113.80 송신 IP 확인 HTTP)
#  home(10.2.0.2) - natb(203.0.113.20) -+
#                   natb lan2(10.2.1.1) - lanhost(10.2.1.2): 집 LAN의 다른 기기
#  natb의 10.2.0.1:80은 공유기 관리 화면, home의 :22는 Agent 기기의 관리 포트 역할이다.
#
# 클라이언트 쪽은 실험용 피어(homevpn peer --fresh-session --full-tunnel)다. 연결 시도마다 새 세션을 연다.
BIN=$PWD/client/target/release/homevpn
CHECK=203.0.113.80
GRACE=6  # 제어 서버 불통 유예. 실사용 기본값은 60초이고, 실험 시간을 줄이려고 이 값만 줄인다
RESULTS=$R/results.txt
pass=0 failed=0

ip -n pub addr add $CHECK/24 dev br0
ip netns add lanhost
ip -n lanhost link set lo up
ip -n natb link add lan2 type veth peer name eth0 netns lanhost
ip -n natb addr add 10.2.1.1/24 dev lan2
ip -n natb link set lan2 up
ip -n lanhost addr add 10.2.1.2/24 dev eth0
ip -n lanhost link set eth0 up
ip -n lanhost route add default via 10.2.1.1

ip netns exec pub python3 lab/exit_servers.py http 80 $R/http.log &
ip netns exec natb python3 lab/exit_servers.py http 80 $R/router-admin.log &
ip netns exec lanhost python3 lab/exit_servers.py http 80 $R/lanhost.log &
ip netns exec home python3 lab/exit_servers.py http 22 $R/home-ssh.log &

mkdir -p $R/agent
cat > $R/agent.json << EOF
{"peer": "cli", "peer_public_key": "$(cat $R/cli.pub)", "peer_tunnel_address": "10.99.0.1",
 "private_key_file": "$R/home.key", "interface": "hvagent0", "tunnel_address": "10.99.0.2/24", "listen_port": 51820,
 "wan_interface": "eth0",
 "blocked_destinations": ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "100.64.0.0/10"],
 "control_server": "$SERVER:$CONTROL_PORT", "control_certificate": "$R/home-control.pem",
 "control_key": "$R/home-control.key", "control_ca": "$C/ca.pem",
 "stun_server": "$SERVER:3478", "diagnostic_port": 8080,
 "status_file": "$R/agent/status.json", "connect_timeout_seconds": $TIMEOUT,
 "control_unreachable_grace_seconds": $GRACE}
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
agent_field() { field $R/agent/status.json "$1"; }
wait_for() { # wait_for <초> <명령...>
  local until=$(($(date +%s%N) + $1 * 1000000000))
  while [ "$(date +%s%N)" -lt $until ]; do "${@:2}" > /dev/null 2>&1 && return 0; sleep 0.1; done
  "${@:2}" > /dev/null 2>&1
}
agent_state_is() { [ "$(agent_field 's["state"]')" = "$1" ]; }
peer_connected() { grep -q '"state": "CONNECTED"' $R/$1.json 2> /dev/null; }
both_connected() { peer_connected $1 && agent_state_is CONNECTED; }
in_cli() { ip netns exec cli "$@"; }
get() { in_cli curl -s -m 2 "$@"; }
egress() { get http://$CHECK/; }
diagnostic() { get http://10.99.0.2:8080/; }
agent_counter() { # agent_counter <규칙에 들어 있는 글자>  해당 nft 규칙의 패킷 수
  ip netns exec home nft list table inet homevpn_agent | grep -F -- "$1" | sed -n 's/.*counter packets \([0-9]*\).*/\1/p'
}
# 클라이언트 피어를 새로 띄운다. 터널 인터페이스를 다시 만들어 이전 실행의 주소와 피어를 남기지 않는다.
start_client() { # start_client <이름>
  ip -n cli link del wg0 2> /dev/null
  ip -n cli link add wg0 type wireguard
  # in_cli 함수가 아니라 ip netns exec로 바로 띄운다(start_ping 설명과 같은 이유).
  ip netns exec cli "$BIN" peer --name cli --peer home --server $SERVER --key $R/cli.key --pubkey "$(cat $R/cli.pub)" \
    --peer-pubkey "$(cat $R/home.pub)" --wg-addr 10.99.0.1/24 --peer-ip 10.99.0.2 --timeout $TIMEOUT \
    --status $R/$1.json --controlling --fresh-session --full-tunnel $(control_args cli) 2> $R/$1.log &
  client_pid=$!
}
stop_client() { kill -TERM $client_pid; wait $client_pid; }
# 연결되면 확인 서버와 집 LAN 쪽 주소만 터널로 보낸다. 제어·STUN 서버(203.0.113.1)는 바깥으로 나가야 한다.
route_through_tunnel() { ip -n cli route replace $CHECK/32 dev wg0 && ip -n cli route replace 10.2.0.0/16 dev wg0; }
connect_client() { # connect_client <이름>  연결까지 걸린 시간을 남긴다
  local start=$(date +%s.%N)
  start_client $1
  wait_for $((TIMEOUT + 5)) sh -c "grep -q '\"state\": \"CONNECTED\"' $R/$1.json && grep -q '\"state\": \"CONNECTED\"' $R/agent/status.json"
  local rc=$?
  note "$1: 클라이언트 시작부터 양쪽 CONNECTED까지 $(echo "$(date +%s.%N) - $start" | bc)초"
  route_through_tunnel
  return $rc
}
# 끊김 시각을 알 수 있게 터널 ping을 시각과 함께 남긴다(0.1초 간격).
# 셸 함수를 백그라운드로 띄우면 $!가 중간 셸을 가리키고, 그것을 죽이면 실험 셸(PID 1)까지 끝났다. 명령을 바로 띄운다.
start_ping() { ip netns exec cli ping -D -n -i 0.1 -W 1 10.99.0.2 > $R/$1.ping 2>&1 & ping_pid=$!; }
stop_ping() { kill -INT $ping_pid; wait $ping_pid; }
last_reply() { sed -n 's/^\[\([0-9.]*\)\].*bytes from.*/\1/p' $R/$1.ping | tail -1; }

# ---- 연결 전 ----
ip netns exec home sysctl -qw net.ipv4.ip_forward=0
# 집 PC 호스트의 기본 경로, 정책 규칙, DNS. Agent는 이것들을 바꾸지 않아야 한다.
home_host() { ip netns exec home sh -c 'ip -4 route show default; ip -4 rule; cat /etc/resolv.conf'; }
home_host > $R/home-host-before
home_host_unchanged() { home_host | diff $R/home-host-before -; }
# 집 LAN에서 집 PC의 관리 포트(SSH 자리)와 집 PC에서 인터넷. Agent가 켜져 있어도 그대로여야 한다.
host_traffic_ok() { ip netns exec lanhost curl -s -m 2 http://10.2.0.2:22/ && ip netns exec home curl -s -m 2 http://$CHECK/; }
# 이전 세션이 남아 있으면 WAITING은 잠깐만 보이고 바로 CONNECTING이 된다.
agent_up() { agent_state_is WAITING || agent_state_is CONNECTING; }
start_agent() { # ip netns exec로 바로 띄운다(start_ping 설명과 같은 이유)
  ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent 2>> $R/agent.log &
  agent_pid=$!
}
# lab.sh가 만든 home의 wg0를 다른 VPN의 인터페이스로 본다. 그 이름을 주면 Agent는 쓰지도 지우지도 않아야 한다.
ip -n home addr add 10.77.0.1/24 dev wg0
sed 's/"interface": "hvagent0"/"interface": "wg0"/' $R/agent.json > $R/agent-existing.json
timeout 10 ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent-existing.json "$BIN" agent 2> $R/agent-existing.log
existing_rc=$?
check "Agent: 이미 있는 인터페이스(wg0)는 거부하고 그 인터페이스와 주소를 그대로 둠, nft 표와 ip_forward도 되돌림" sh -c \
  "test $existing_rc != 0 -a $existing_rc != 124 && ip -n home addr show dev wg0 | grep -q 10.77.0.1 && ! ip netns exec home nft list table inet homevpn_agent && test \$(ip netns exec home sysctl -n net.ipv4.ip_forward) = 0"
note "이미 있는 인터페이스: $(tail -1 $R/agent-existing.log)"
checked_interface=$(ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent check 2>> $R/agent.log)
check "agent check: 실험망 설정은 통과하고 터널 인터페이스 이름을 출력(시스템은 바꾸지 않음: 표 없음, ip_forward 0)" sh -c \
  "test $? = 0 -a '$checked_interface' = hvagent0 && ! ip netns exec home nft list table inet homevpn_agent && test \$(ip netns exec home sysctl -n net.ipv4.ip_forward) = 0"
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent-existing.json "$BIN" agent check > /dev/null 2>> $R/agent.log
check "agent check: 이미 있는 인터페이스(wg0)를 쓰는 설정은 거부(설치 스크립트가 firewalld에 넣기 전에)" test $? != 0
# Agent가 만든 hvagent0가 남은 채(정리 없이 죽음) 설정을 다른 VPN의 wg0로 바꾼 경우
mkdir -p $R/agent && echo hvagent0 > $R/agent/interface.created && ip -n home link add hvagent0 type wireguard
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent-existing.json "$BIN" agent check > /dev/null 2>> $R/agent.log
check "agent check: 만들어 둔 hvagent0가 남았는데 설정이 wg0면 거부" test $? != 0
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent-existing.json "$BIN" agent cleanup 2>> $R/agent.log
check "그 상태의 agent cleanup: 설정의 wg0가 아니라 표시된 hvagent0를 지움(wg0와 주소는 그대로)" sh -c \
  "ip -n home addr show dev wg0 | grep -q 10.77.0.1 && ! ip -n home link show hvagent0 && test ! -f $R/agent/interface.created"
ip netns exec home env HOMEVPN_AGENT_CONFIG=$PWD/scripts/agent.json.example "$BIN" agent check 2> $R/agent-example.log
check "agent check: 채우지 않은 설정 예시(scripts/agent.json.example)는 거부" test $? != 0
note "설정 예시 거부 이유: $(tail -1 $R/agent-example.log)"
start_agent
check "Agent: 제어 서버 확인 뒤 WAITING" wait_for 10 sh -c "grep -q '\"state\": \"WAITING\"' $R/agent/status.json && grep -q '\"last_check_unix\": [0-9]' $R/agent/status.json"
for i in $(seq 50); do get http://$CHECK/ > /dev/null && break; sleep 0.1; done
check "연결 전: 확인 서버가 본 cli 출발지가 nata 주소(203.0.113.10)" test "$(egress)" = 203.0.113.10
check "시험 대상이 살아 있음: home에서 공유기 관리(10.2.0.1:80, 공인 주소 203.0.113.20:80)와 lanhost(10.2.1.2:80)에 닿음" sh -c \
  "ip netns exec home curl -s -m 2 http://10.2.0.1/ && ip netns exec home curl -s -m 2 http://203.0.113.20/ && ip netns exec home curl -s -m 2 http://10.2.1.2/"
check "시험 대상이 살아 있음: lanhost에서 Agent 기기의 관리 포트(10.2.0.2:22)에 닿음" ip netns exec lanhost curl -s -m 2 http://10.2.0.2:22/
check "Agent: ip_forward를 켬" test "$(ip netns exec home sysctl -n net.ipv4.ip_forward)" = 1

# ---- 1. 연결 ----
connect_client client1
check "client1: 클라이언트와 Agent 모두 CONNECTED" both_connected client1
note "Agent 선택 경로: $(agent_field 's["pair"]'), 거른 상대 후보 $(agent_field 's["refused_candidates"]')개"
check "직접 경로(relay 아님), 상대 후보 중 막힌 대역(cli의 10.1.0.2)을 거름" sh -c \
  "test \"\$(python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); p=s[\"pair\"]; print(p and \"relay\" not in (p[\"local\"][0], p[\"remote\"][0]) and s[\"refused_candidates\"] >= 1)' $R/agent/status.json)\" = True"
ip netns exec pub "$PY" -m lab.server --stats $SERVER > $R/server.json
check "STUN 서버를 지난 비STUN UDP 0바이트(중계 없음)" test "$(field $R/server.json 's["non_stun_udp_bytes"]')" = 0
check "터널 ping 100개 모두 응답" sh -c "ip netns exec cli ping -q -c 100 -i 0.02 -W 1 10.99.0.2 | grep -q ' 100 received'"
seen=$(egress)
check "송신 IP: 터널을 거친 확인 서버 응답이 집 NAT 주소(203.0.113.20)" test "$seen" = 203.0.113.20
reported=$(diagnostic)
check "진단 포트: Agent가 STUN으로 얻은 집 주소(srflx)를 돌려주고, 터널을 거친 확인 서버가 본 송신 IP와 같음" test -n "$reported" -a "$reported" = "$seen"
check "Agent 상태의 home_address가 진단 포트 응답과 같음" test "$(field $R/agent/status.json 's["home_address"]')" = "$reported"
note "송신 IP: 확인 서버가 본 클라이언트(터널) $seen, Agent 진단 포트(srflx) $reported"
blocked_before=$(agent_counter "@blocked_destinations")
lines() { cat $R/router-admin.log $R/lanhost.log $R/home-ssh.log 2> /dev/null | wc -l; }
lines_before=$(lines)
check "차단: 터널로 공유기 관리 화면(10.2.0.1:80)" fails get http://10.2.0.1/
check "차단: 터널로 집 LAN의 다른 기기(10.2.1.2:80)" fails get http://10.2.1.2/
check "차단: 터널로 Agent 기기의 관리 포트(터널 주소 10.99.0.2:22)" fails get http://10.99.0.2:22/
check "차단: 터널로 Agent 기기의 관리 포트(LAN 주소 10.2.0.2:22)" fails get http://10.2.0.2:22/
check "차단 집계: 막힌 대역으로 간 시도가 nft 카운터에 잡힘" test "$(agent_counter "@blocked_destinations")" -gt "$blocked_before"
# 공유기의 WAN 주소(집 공인 IP)로 가면 공유기에 LAN 쪽 접속으로 닿는다. 경로표를 바꾸면 ICE 경로까지 터널로 들어가므로 이 요청만 wg0에 묶는다.
check "차단: 터널로 집 공인 IP(203.0.113.20:80, 공유기)" fails in_cli curl -s -m 2 --interface wg0 http://203.0.113.20/
check "막힌 곳(공유기, lanhost, 관리 포트, 공인 IP)의 접속 기록이 차단 시도 동안 늘지 않음" test "$(lines)" = "$lines_before"
check "Agent가 STUN으로 얻은 자기 공인 주소(srflx 203.0.113.20)를 막음" test "$(agent_field 's["blocked_public_addresses"] == ["203.0.113.20"]')" = True
# 집 PC의 포트 하나를 컨테이너로 DNAT한다. 목적지가 바뀐 패킷은 INPUT이 아니라 FORWARD로 간다.
ip netns add box
ip -n home link add box0 type veth peer name eth0 netns box
ip -n home addr add 10.3.0.1/24 dev box0 && ip -n home link set box0 up
ip -n box addr add 10.3.0.2/24 dev eth0 && ip -n box link set eth0 up && ip -n box route add default via 10.3.0.1
ip netns exec box python3 lab/exit_servers.py http 8000 $R/box.log & box_pid=$!
ip netns exec home nft 'add table ip lab_container; add chain ip lab_container pre { type nat hook prerouting priority -100; }; add rule ip lab_container pre fib daddr type local tcp dport 8000 dnat to 10.3.0.2:8000'
box_open() { ip netns exec lanhost curl -s -m 2 http://10.2.0.2:8000/; }
check "컨테이너 포트(DNAT): 집 LAN에서는 열려 있음" wait_for 5 box_open
box_lines=$(wc -l < $R/box.log)
check "차단: 터널로 컨테이너 포트(터널 주소 10.99.0.2:8000)" fails get http://10.99.0.2:8000/
check "차단: 터널로 컨테이너 포트(LAN 주소 10.2.0.2:8000)" fails get http://10.2.0.2:8000/
ip -n cli route add 10.3.0.0/24 dev wg0
check "차단: 터널로 컨테이너 주소(10.3.0.2:8000)" fails get http://10.3.0.2:8000/
check "컨테이너의 접속 기록이 차단 시도 동안 늘지 않음" test "$(wc -l < $R/box.log)" = "$box_lines"
# 판정의 검증: Agent의 전달 차단을 비켜 가면 같은 요청이 컨테이너에 닿아야 한다.
ip netns exec home nft insert rule inet homevpn_agent forward iifname hvagent0 accept
check "판정 검증: 전달 차단이 없으면 터널 주소, LAN 주소, 컨테이너 주소 모두 컨테이너에 닿음" sh -c \
  "ip netns exec cli curl -s -m 2 http://10.99.0.2:8000/ && ip netns exec cli curl -s -m 2 http://10.2.0.2:8000/ && ip netns exec cli curl -s -m 2 http://10.3.0.2:8000/"
ip netns exec home nft delete rule inet homevpn_agent forward handle \
  "$(ip netns exec home nft -a list chain inet homevpn_agent forward | sed -n 's/.*iifname "hvagent0" accept # handle //p')"
check "규칙을 되돌린 뒤 다시 막힘" fails get http://10.2.0.2:8000/
kill $box_pid; ip netns exec home nft delete table ip lab_container; ip -n home link del box0
ip -n cli route del 10.3.0.0/24 dev wg0 2> /dev/null
# 진단 포트는 터널 주소에만 열려 있고, 그 주소로 오더라도 피어의 터널 주소가 아니면 답하지 않는다.
ip -n natb route add 10.99.0.0/24 via 10.2.0.2
check "진단 포트: 집 LAN(lanhost)에서 터널 주소로 보낸 요청에는 답하지 않음" sh -c \
  "test -z \"\$(ip netns exec lanhost curl -s -m 2 http://10.99.0.2:8080/)\""
ip -n natb route del 10.99.0.0/24 via 10.2.0.2
# 바깥(집 LAN)에서 WireGuard 포트로 바로 보낸 데이터그램은 어댑터를 거치지 않으므로 nft가 버려야 한다.
wg_port_before=$(agent_counter 'udp dport 51820')
ip netns exec lanhost python3 -c '
import socket
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for _ in range(5):
    sock.sendto(bytes([1, 0, 0, 0]) + b"x" * 144, ("10.2.0.2", 51820))
'
sleep 0.3
wg_port_after=$(agent_counter 'udp dport 51820')
check "연결 중: 집 LAN에서 집 PC의 관리 포트(10.2.0.2:22)와 집 PC에서 인터넷은 그대로 닿음" host_traffic_ok
check "연결 중: 집 PC 호스트의 기본 경로, 정책 규칙, DNS가 Agent 시작 전과 같음" test -z "$(home_host_unchanged)"
check "WireGuard 포트: 집 LAN에서 51820으로 바로 보낸 5개를 nft가 버림" test $((wg_port_after - wg_port_before)) = 5
note "WireGuard 포트 차단 카운터: $wg_port_before → $wg_port_after"
check "그 뒤에도 터널 응답" in_cli ping -c 3 -i 0.2 -W 1 10.99.0.2

# ---- 2. 클라이언트 재연결: 새 세션이 생기면 Agent가 지금 터널을 끝내고 새 시도에 붙는다 ----
stop_client
connect_client client2
check "client2: 같은 세션 TTL 안의 재연결도 양쪽 CONNECTED" both_connected client2
check "Agent: 앞 터널을 '상대의 새 연결 시도'로 끝내고 두 번째 시도" sh -c \
  "test \"\$(python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); print(s[\"attempts\"] == 2 and \"새 연결 시도\" in s[\"last_cut\"][\"reason\"])' $R/agent/status.json)\" = True"
check "client2: 터널 응답과 송신 IP" sh -c "ip netns exec cli ping -q -c 5 -i 0.1 -W 1 10.99.0.2 | grep -q ' 5 received' && test \"\$(ip netns exec cli curl -s -m 2 http://$CHECK/)\" = 203.0.113.20"

# STUN이 답하지 않으면 집 공인 주소를 몰라 막을 수 없다. 그런 시도에는 터널을 열지 않아야 한다.
ip netns exec natb nft "add table ip lab_block_stun; add chain ip lab_block_stun forward { type filter hook forward priority -10; }; add rule ip lab_block_stun forward ip daddr $SERVER udp dport 3478 drop"
stop_client
start_client nostun
check "STUN 무응답: Agent가 터널을 열지 않고 시도를 끝냄" wait_for 10 sh -c \
  "python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); sys.exit(not (\"집 공인 주소를 확인하지 못함\" in s[\"last_cut\"][\"reason\"] and not s[\"last_cut\"][\"connected\"]))' $R/agent/status.json"
stop_client
ip netns exec natb nft delete table ip lab_block_stun
connect_client client2b
check "STUN이 돌아온 뒤: 다시 양쪽 CONNECTED" both_connected client2b

# ---- 3. 제어 서버 불통: 유예 동안은 유지하고, 넘으면 끊는다 ----
start_ping unreachable
ip netns exec natb nft add table ip lab_block_control
ip netns exec natb nft add chain ip lab_block_control forward "{ type filter hook forward priority -10; ip daddr $SERVER tcp dport $CONTROL_PORT drop; }"
blocked_at=$(date +%s.%N)
wait_for $((GRACE + 10)) sh -c "grep -q '제어 서버 확인 실패' $R/agent/status.json"
cut_at=$(agent_field 's["last_cut"]["unix"]')
last_ok=$(agent_field 's["last_check_unix"]')
sleep 1.5
stop_ping
ip netns exec natb nft delete table ip lab_block_control
check "불통: Agent가 '제어 서버 확인 실패'로 터널을 끊음" sh -c "python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); sys.exit(\"제어 서버 확인 실패\" not in s[\"last_cut\"][\"reason\"])' $R/agent/status.json"
cut_after_ok=$(echo "$cut_at - $last_ok" | bc)
note "불통: 차단 시작 → 끊김 $(echo "$cut_at - $blocked_at" | bc)초, 마지막 확인 성공 → 끊김 ${cut_after_ok}초(유예 ${GRACE}초, 확인 간격 2초)"
check "불통: 마지막 확인 성공부터 유예 이상 기다린 뒤 유예 + 1초 안에 끊음" sh -c \
  "test \$(echo '$cut_after_ok >= $GRACE && $cut_after_ok <= $GRACE + 1' | bc) = 1"
reply=$(last_reply unreachable)
note "불통: 차단 시작 → 마지막 터널 응답 $(echo "$reply - $blocked_at" | bc)초"
check "불통: 유예 동안은 터널이 응답하고, 끊긴 뒤에는 응답 없음" sh -c \
  "test \$(echo '$reply - $blocked_at >= $GRACE - 2 && $reply <= $cut_at + 0.5' | bc) = 1"
check "불통이 풀리면 Agent가 WAITING으로 돌아옴" wait_for 5 agent_state_is WAITING
stop_client

# ---- 3b. Agent가 정리 없이 죽었을 때(SIGKILL, 전원): 다시 뜨면 남은 표와 인터페이스를 이어 쓰고, cleanup은 되돌린다 ----
connect_client client-crash
kill -KILL $agent_pid; wait $agent_pid 2> /dev/null
leftovers() { ip netns exec home nft list table inet homevpn_agent && ip -n home link show hvagent0 && test "$(ip netns exec home sysctl -n net.ipv4.ip_forward)" = 1; }
check "SIGKILL 직후: nft 표, hvagent0, ip_forward=1이 남음(정리 없이 죽음)" leftovers
check "SIGKILL 직후: 어댑터가 없어 터널은 응답 없음" fails in_cli ping -c 2 -i 0.2 -W 1 10.99.0.2
check "SIGKILL 직후에도 집 LAN에서 관리 포트와 집 PC의 인터넷은 그대로" host_traffic_ok
stop_client
start_agent
check "다시 시작: 남은 인터페이스를 이어 써서 뜸" wait_for 10 agent_up
connect_client client-restarted
check "다시 시작 뒤: 클라이언트가 다시 연결되고 송신 IP가 집 NAT 주소" sh -c \
  "grep -q '\"state\": \"CONNECTED\"' $R/client-restarted.json && test \"\$(ip netns exec cli curl -s -m 2 http://$CHECK/)\" = 203.0.113.20"
check "다시 시작 뒤: ip_forward의 원래 값(0)을 기억함" test "$(cat $R/agent/ip_forward.original)" = 0
kill -KILL $agent_pid; wait $agent_pid 2> /dev/null
stop_client
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup 2>> $R/agent.log; cleanup_rc=$?
check "agent cleanup(유닛의 ExecStopPost): 종료 코드 0, 표와 hvagent0를 지우고 ip_forward를 원래 값(0)으로, 다른 wg0는 그대로" sh -c \
  "test $cleanup_rc = 0 && ! ip netns exec home nft list table inet homevpn_agent && ! ip -n home link show hvagent0 && ip -n home link show wg0 && test \$(ip netns exec home sysctl -n net.ipv4.ip_forward) = 0 && test ! -f $R/agent/ip_forward.original -a ! -f $R/agent/interface.created"
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent cleanup 2>> $R/agent.log
check "agent cleanup 반복: 종료 코드 0" test $? = 0
check "cleanup 뒤 집 PC 호스트의 기본 경로, 정책 규칙, DNS가 Agent 시작 전과 같음" test -z "$(home_host_unchanged)"
start_agent
check "cleanup 뒤 다시 시작: 뜸" wait_for 10 agent_up
check "cleanup 뒤 다시 시작: ip_forward 1" test "$(ip netns exec home sysctl -n net.ipv4.ip_forward)" = 1

# ---- 3c. 다른 프로그램이 Agent의 표를 지우면(nftables 다시 읽기, flush ruleset) 정리하고 실패로 끝낸다(유닛이 다시 시작) ----
connect_client client-flushed
ip netns exec home nft delete table inet homevpn_agent
flushed_at=$(date +%s.%N)
wait_for 8 sh -c "! kill -0 $agent_pid 2> /dev/null"
stopped_after=$(echo "$(date +%s.%N) - $flushed_at" | bc)
wait $agent_pid; flushed_rc=$?
note "표 삭제 → Agent 종료 ${stopped_after}초(확인 간격 2초)"
check "표가 사라지면: Agent가 실패(0 아님)로 끝나고 hvagent0와 ip_forward를 되돌림" sh -c \
  "test $flushed_rc != 0 && ! ip -n home link show hvagent0 && test \$(ip netns exec home sysctl -n net.ipv4.ip_forward) = 0 && test ! -f $R/agent/ip_forward.original"
check "표가 사라지면: 확인 간격 2초 + 1.5초 안에 멈춤" test "$(echo "$stopped_after <= 3.5" | bc)" = 1
stop_client
start_agent

# ---- 4. 폐기: 확인 간격(2초) 안에 끊는다 ----
# 다시 시작한 Agent는 아직 만료되지 않은 이전 세션에 붙는다. 상대는 이미 없어 ICE 검사가 끝나지 않는다.
# 그때 새로 연결하면 이전 시도의 제한 시간을 기다리지 않고 새 세션으로 옮겨야 한다.
in_ice() { agent_state_is CONNECTING && test "$(agent_field 's["refused_candidates"] is not None')" = True; }  # 거른 후보 수는 ICE를 시작하며 적는다
check "표가 사라진 뒤 다시 시작: Agent가 이전 세션의 ICE 검사에 들어감(아래 판정의 전제)" wait_for 10 in_ice
switch_from=$(date +%s.%N)
connect_client client3; rc=$?
switch_took=$(echo "$(date +%s.%N) - $switch_from" | bc)
check "client3: 다시 양쪽 CONNECTED" test $rc = 0
check "client3: 이전 세션의 제한 시간(${TIMEOUT}초)을 기다리지 않고 7초 안에 연결" test "$(echo "$switch_took < 7" | bc)" = 1
check "Agent: 이전 세션의 ICE 검사를 '상대의 새 연결 시도'로 그만둠" test "$(agent_field 's["last_cut"]["reason"] == "상대의 새 연결 시도" and not s["last_cut"]["connected"]')" = True
# 쌍만 취소: 기기는 등록된 채로 확인 간격 안에 끊기고, 다시 승인하면 다시 연결된다.
admin() { ip netns exec pub "$PY" -m control.admin --dir $C "$@"; }
start_ping unpair
sleep 1
unpaired_at=$(admin unpair cli home)
wait_for 10 agent_state_is BLOCKED
sleep 1
stop_ping
# 응답이 하나도 없으면 마지막 응답이 큰 음수가 되어 아래의 "응답 없음"이 저절로 맞는다. 취소 직전까지 응답이 있었는지도 본다.
unpair_latency=$(echo "$(agent_field 's["last_cut"]["unix"]') - $unpaired_at" | bc)
unpair_reply_latency=$(echo "$(last_reply unpair) - $unpaired_at" | bc)
note "쌍 취소: 취소 → Agent가 터널을 끊음 ${unpair_latency}초, 취소 → 마지막 터널 응답 ${unpair_reply_latency}초, 끊은 이유: $(agent_field 's["last_cut"]["reason"]')"
check "쌍 취소: 확인 간격 2초 + 1초 안에 Agent가 끊음" test "$(echo "$unpair_latency > 0 && $unpair_latency <= 3" | bc)" = 1
check "쌍 취소: 끊은 뒤 터널 응답 없음" test "$(echo "$unpair_reply_latency >= -0.5 && $unpair_reply_latency <= $unpair_latency + 0.2" | bc)" = 1
check "쌍 취소: 끊은 이유가 pair_not_approved" test "$(agent_field '"pair_not_approved" in s["last_cut"]["reason"]')" = True
stop_client
probe cli open --peer home > $R/unpaired-open.json 2>&1
check "쌍 취소: 등록된 기기(cli)도 새 세션을 받지 못함(pair_not_approved)" grep -q pair_not_approved $R/unpaired-open.json
admin pair cli home > /dev/null
paired_at=$(date +%s.%N)
check "다시 승인: Agent가 거부 때의 확인 간격(30초) 안에 BLOCKED에서 벗어남" wait_for 35 agent_up
note "다시 승인: 승인 → Agent가 BLOCKED에서 벗어남 $(echo "$(date +%s.%N) - $paired_at" | bc)초"
connect_client client4
check "다시 승인: 다시 양쪽 CONNECTED" both_connected client4
admin pairs > $R/pairs.json
check "쌍 이력: 취소한 행과 다시 승인한 행이 모두 남음" test "$(field $R/pairs.json 'len(s) == 2 and s[0]["revoked_at"] > s[0]["approved_at"] and s[1]["approved_at"] > s[0]["revoked_at"] and s[1]["revoked_at"] is None')" = True
start_ping revoke
sleep 1
ip netns exec pub "$PY" -m control.admin --dir $C revoke cli > $R/revoked_at
revoked_at=$(cat $R/revoked_at)
wait_for 10 sh -c "grep -q 'revoked_device\|pair_not_approved' $R/agent/status.json && grep -q '\"state\": \"BLOCKED\"' $R/agent/status.json"
sleep 1
stop_ping
cut_at=$(agent_field 's["last_cut"]["unix"]')
revoke_latency=$(echo "$cut_at - $revoked_at" | bc)
reply_latency=$(echo "$(last_reply revoke) - $revoked_at" | bc)
note "폐기: 폐기 → Agent가 터널을 끊음 ${revoke_latency}초, 폐기 → 마지막 터널 응답 ${reply_latency}초, 끊은 이유: $(agent_field 's["last_cut"]["reason"]')"
check "폐기: 확인 간격 2초 + 1초 안에 Agent가 끊음" test "$(echo "$revoke_latency > 0 && $revoke_latency <= 3" | bc)" = 1
check "폐기: 끊은 뒤 터널 응답 없음" test "$(echo "$reply_latency >= -0.5 && $reply_latency <= $revoke_latency + 0.2" | bc)" = 1
check "폐기: Agent가 BLOCKED(쌍 승인 없음)로 남음" sh -c "grep -q '\"state\": \"BLOCKED\"' $R/agent/status.json && grep -q pair_not_approved $R/agent/status.json"
echo "{\"revoke_to_cut_seconds\": $revoke_latency, \"revoke_to_last_reply_seconds\": $reply_latency, \"unreachable_cut_after_last_ok_seconds\": $cut_after_ok}" > $R/latency.json
stop_client

# ---- 종료 ----
kill -TERM $agent_pid
wait $agent_pid; agent_rc=$?
check "Agent 종료: 종료 코드 0, 만든 hvagent0와 nft 표를 지우고 ip_forward를 원래 값(0)으로, 다른 wg0는 그대로" sh -c \
  "test $agent_rc = 0 && ! ip -n home link show hvagent0 && ip -n home link show wg0 && ! ip netns exec home nft list table inet homevpn_agent && test \$(ip netns exec home sysctl -n net.ipv4.ip_forward) = 0 && test ! -f $R/agent/ip_forward.original -a ! -f $R/agent/interface.created"
check "Agent 종료 뒤: 집 PC 호스트의 기본 경로, 정책 규칙, DNS가 Agent 시작 전과 같음" test -z "$(home_host_unchanged)"
check "Agent 상태 파일과 로그에 개인키 없음" sh -c "test -s $R/agent.log -a -s $R/agent/status.json && ! grep -rqF '$(cat $R/home.key)' $R/agent.log $R/agent"
cp $R/agent/status.json $R/agent-final.json
note "합계: 통과 $pass, 실패 $failed"
stamp=$(date +%Y%m%dT%H%M%S)
cp $RESULTS ".lab/results/agent-$stamp.txt"
cp $R/latency.json ".lab/results/agent-$stamp.json"
if [ $failed -ne 0 ]; then tail -n 20 $R/agent.log $R/client*.log; exit 1; fi
exit 0
