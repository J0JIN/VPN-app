# M1 실험망: 클라우드 출구. lab.sh가 격리된 네임스페이스 안임을 확인한 뒤 불러온다(직접 실행하지 않는다).
#
#   cli(eth0 198.51.100.2, 2001:db8:1::2) - isp(라우터) -+- gw(wan 203.0.113.10, wg0 10.66.0.1): scripts/gateway.sh로 구성
#                                                       +- web(192.0.2.10 송신 IP 확인 HTTP, 192.0.2.53 공용 DNS, 2001:db8:2::10)
#   isp는 ISP DNS(198.51.100.1)와, 터널로 닿으면 안 되는 주소(메타데이터 169.254.169.254, 사설망 172.16.0.1)의 HTTP도 맡는다.
#
# exit: 연결, 누수 캡처, 게이트웨이 접근 제한, 반복 호출, 해제 후 비교, connect 강제 종료 뒤 정리, 손으로 하는 복구
# exit-blocked: 게이트웨이 불가, 잘못된 게이트웨이 키, 송신 IP 불일치, 게이트웨이 전달 고장이 모두 BLOCKED로 끝나는지
BIN=$PWD/client/target/release/homevpn
GW=203.0.113.10
CONNECT_TIMEOUT=5
STATE_DIR=$R/state
RESULTS=$R/results.txt
pass=0 failed=0

for n in isp cli gw web box; do
  ip netns add $n
  # IPv6 주소 확인(DAD)과 라우터 탐색을 끄고 MLD 보고 재전송 간격(기본 1초)을 줄인다.
  # 그래야 링크가 올라올 때 커널이 스스로 보내는 패킷이 connect 직전에 시작한 캡처에 섞이지 않는다.
  ip netns exec $n sysctl -qw net.ipv6.conf.default.accept_dad=0 net.ipv6.conf.default.router_solicitations=0 \
    net.ipv6.conf.default.mldv1_unsolicited_report_interval=10 net.ipv6.conf.default.mldv2_unsolicited_report_interval=10
  ip -n $n link set lo up
done
link() { # link <ns A> <if A> <ns B> <if B>
  ip -n $1 link add $2 type veth peer name $4 netns $3
  ip -n $1 link set $2 up
  ip -n $3 link set $4 up
}
link isp lc cli eth0
link isp lg gw wan
link isp lw web eth0
# box는 cli가 전달하는 컨테이너·VM 역할이다. 전달 트래픽은 output 훅을 지나지 않으므로 따로 시험한다.
link cli ctr box eth0
ip -n isp addr add 198.51.100.1/24 dev lc
ip -n isp addr add 2001:db8:1::1/64 dev lc
ip -n isp addr add 203.0.113.1/24 dev lg
ip -n isp addr add 169.254.169.254/32 dev lg
ip -n isp addr add 172.16.0.1/32 dev lg
ip -n isp addr add 192.0.2.1/24 dev lw
ip -n isp addr add 2001:db8:2::1/64 dev lw
ip netns exec isp sysctl -qw net.ipv4.ip_forward=1 net.ipv6.conf.all.forwarding=1
ip -n cli addr add 198.51.100.2/24 dev eth0
ip -n cli addr add 2001:db8:1::2/64 dev eth0
ip -n cli route add default via 198.51.100.1
ip -n cli -6 route add default via 2001:db8:1::1
ip -n gw addr add $GW/24 dev wan
ip -n gw route add default via 203.0.113.1
ip -n web addr add 192.0.2.10/24 dev eth0
ip -n web addr add 192.0.2.53/24 dev eth0
ip -n web addr add 2001:db8:2::10/64 dev eth0
ip -n web route add default via 192.0.2.1
ip -n web -6 route add default via 2001:db8:2::1
ip -n cli addr add 198.18.0.1/24 dev ctr
ip -n cli addr add 2001:db8:3::1/64 dev ctr
ip netns exec cli sysctl -qw net.ipv4.ip_forward=1 net.ipv6.conf.all.forwarding=1
ip -n box addr add 198.18.0.2/24 dev eth0
ip -n box addr add 2001:db8:3::2/64 dev eth0
ip -n box route add default via 198.18.0.1
ip -n box -6 route add default via 2001:db8:3::1

# 앱과 무관한 기존 설정. 해제 뒤에도 그대로 남아야 한다.
ip -n cli route add blackhole 192.0.2.251/32
ip -n cli rule add from 198.51.100.99 table 100 pref 500
ip netns exec cli nft -f - << 'EOF'
table inet lab_existing {
  chain output { type filter hook output priority 10; policy accept; ip daddr 192.0.2.250 drop; }
  chain container_nat { type nat hook postrouting priority 100; ip saddr 198.18.0.0/24 masquerade; ip6 saddr 2001:db8:3::/64 masquerade; }
}
EOF
# 이 마운트 네임스페이스 안에서만 /etc/resolv.conf를 실험용 파일로 가린다. 호스트 파일은 그대로다.
echo "nameserver 198.51.100.1" > $R/resolv.conf
mount --bind $R/resolv.conf /etc/resolv.conf

for n in client gw wrong; do  # 실행할 때마다 새 키를 만든다
  openssl genpkey -algorithm X25519 -out $R/$n.pem
  openssl pkey -in $R/$n.pem -outform DER | tail -c 32 | base64 > $R/$n.key
  openssl pkey -in $R/$n.pem -pubout -outform DER | tail -c 32 | base64 > $R/$n.pub
  rm $R/$n.pem
done

# 게이트웨이는 실서버와 같은 스크립트로 올린다. 차단 대역은 실서버 기본값 그대로다(실험망 주소는 사설 대역이 아니다).
cat > $R/gateway.conf << EOF
WG_INTERFACE=wg0
WAN_INTERFACE=wan
TUNNEL_ADDRESS=10.66.0.1/24
LISTEN_PORT=51820
PRIVATE_KEY_FILE=$R/gw.key
PEERS="$(cat $R/client.pub),10.66.0.2/32"
BLOCKED_DESTINATIONS="169.254.0.0/16 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10"
PYTHON=$PY
STATE_DIR=$R/gateway-state
EGRESS_CHECK_PORT=8080
EOF
# 새 네임스페이스는 호스트 값을 물려받으므로 실서버 기본값(ip_forward=0)에 맞춰 둔다. down이 이 값으로 되돌려야 한다.
ip netns exec gw sysctl -qw net.ipv4.ip_forward=0
# 두 번 올린다. 반복 실행해도 규칙이 겹치지 않아야 한다(실험은 두 번째 결과 위에서 돈다).
ip netns exec gw bash scripts/gateway.sh up $R/gateway.conf
ip netns exec gw bash scripts/gateway.sh up $R/gateway.conf

ip netns exec web python3 lab/exit_servers.py http 80 $R/http.log &
ip netns exec web python3 lab/exit_servers.py dns 192.0.2.53 check.lab 192.0.2.10 $R/dns-public.log &
ip netns exec isp python3 lab/exit_servers.py dns 198.51.100.1 check.lab 192.0.2.10 $R/dns-isp.log &
ip netns exec isp python3 lab/exit_servers.py http 80 $R/http-forbidden.log &
# 게이트웨이의 SSH 자리(22)에 확인용 TCP 서버를 둔다.
ip netns exec gw python3 lab/exit_servers.py http 22 $R/gateway-ssh.log &
# 실서버의 터널 안 송신 IP 엔드포인트(egress_check.py) 역할. 게이트웨이 자신이 답하므로 전달이 고장 나도 기대값을 돌려준다.
ip netns exec gw python3 lab/exit_servers.py fixed 10.66.0.1 8080 $GW &
for i in $(seq 50); do
  ip netns exec web curl -s -m 1 http://192.0.2.10/ > /dev/null &&
    ip netns exec isp curl -s -m 1 http://169.254.169.254/ > /dev/null &&
    ip netns exec isp curl -s -m 1 http://203.0.113.10:22/ > /dev/null &&
    ip netns exec isp dig +short +time=1 +tries=1 @198.51.100.1 check.lab > /dev/null &&
    ip netns exec isp dig +short +time=1 +tries=1 @192.0.2.53 check.lab > /dev/null && break
  sleep 0.1
done

exit_json() { # exit_json <이름> <게이트웨이 주소:포트> <게이트웨이 공개키 파일> <기대 송신 IP> [송신 IP 확인 서버] [전달 확인 대상]
  cat << EOF
    "$1": {"endpoint": "$2", "public_key": "$(cat $3)", "tunnel_address": "10.66.0.2/32",
      "tunnel_check_ip": "10.66.0.1", "dns": ["192.0.2.53"], "egress_check": "${5:-192.0.2.10:80}",
      "expected_egress_ip": "$4", "reach_check": "${6:-192.0.2.10:80}"}
EOF
}
cat > $R/config.json << EOF
{"private_key_file": "$R/client.key", "state_dir": "$STATE_DIR", "connect_timeout_seconds": $CONNECT_TIMEOUT,
  "exits": {
$(exit_json seoul $GW:51820 $R/gw.pub $GW),
$(exit_json endpoint $GW:51820 $R/gw.pub $GW 10.66.0.1:8080),
$(exit_json backup 203.0.113.20:51820 $R/gw.pub 203.0.113.20),
$(exit_json wrongkey $GW:51820 $R/wrong.pub $GW),
$(exit_json wrongegress $GW:51820 $R/gw.pub 203.0.113.99)
  }}
EOF

# reach_check가 필수가 되기 전의 설정
sed 's/, "reach_check": "[^"]*"//' $R/config.json > $R/config-old.json
if grep -q reach_check $R/config-old.json; then echo "옛 설정을 만들지 못함" >&2; exit 1; fi

set +e
in_cli() { ip netns exec cli "$@"; }
hv() { in_cli env HOMEVPN_CONFIG=${CONFIG:-$R/config.json} "$BIN" "$@" 2>> $R/cli.log; }
fails() { ! "$@"; }
check() { # check <설명> <명령...>
  local verdict=FAIL
  if "${@:2}" > /dev/null 2>&1; then verdict=PASS; pass=$((pass + 1)); else failed=$((failed + 1)); fi
  echo "$verdict  $1" | tee -a $RESULTS
}
note() { echo "      $*" | tee -a $RESULTS; }
# 앱이 바꿀 수 있는 클라이언트 설정 전부: 정책 규칙, 모든 경로표, 링크와 주소, nft 규칙, DNS
snapshot() {
  in_cli sh -c 'ip -4 rule; ip -6 rule; ip -4 route show table all; ip -6 route show table all
    ip -o link show; ip -o addr show; nft list ruleset; cat /etc/resolv.conf' > $R/snap-$1
}
# 차이를 출력한다(비어 있으면 같음). 다르면 앞부분을 결과에도 남긴다.
same_as_before() {
  snapshot $1
  diff $R/snap-before $R/snap-$1 | tee $R/diff-$1
  head -6 $R/diff-$1 | while read -r line; do echo "      diff $1: $line" >> $RESULTS; done
}
egress() { in_cli curl -s -m 3 http://192.0.2.10/; }
box_egress() { ip netns exec box curl -s -m 3 http://192.0.2.10/; }
box_ipv6() { ip netns exec box curl -s -m 2 -g "http://[2001:db8:2::10]/"; }
resolve() { in_cli dig +short +time=1 +tries=1 "$@" check.lab; }
status_is() { # status_is <상태> <출구|null>
  hv status --json > $R/status-last.json
  python3 -c 'import json, sys
status = json.load(open(sys.argv[1]))
sys.exit(not (status["state"] == sys.argv[2] and str(status["exit"]).replace("None", "null") == sys.argv[3]))' \
    $R/status-last.json "$1" "$2"
}
# 바깥 인터페이스(eth0)에서 나가는 패킷의 헤더 요약을 잡는다. 캡처가 정상으로 끝났을 때만 .ok가 생기고,
# 누수 판정은 .ok가 있어야 통과한다(캡처가 죽어 빈 결과가 "누수 없음"으로 읽히지 않게).
capture_start() {
  rm -f $R/$1.ready $R/$1.ok
  # 함수로 띄우면 $!가 중간 셸을 가리켜 종료 신호가 파이썬에 닿지 않는다. ip netns exec는 exec로 바뀐다.
  ip netns exec cli python3 lab/exit_servers.py capture eth0 $R/$1.capture $R/$1.ready 2> $R/$1.capture.log &
  capture_pid=$!
  for i in $(seq 50); do [ -f $R/$1.ready ] && return; sleep 0.1; done
}
capture_stop() { kill -TERM $capture_pid && wait $capture_pid && [ -f $R/$1.ready ] && touch $R/$1.ok; }
outside_gateway() { grep -Ev "^(arp|ipv4 udp [0-9.]+ [0-9]+ $GW 51820)\$" $R/$1.capture; }
no_leak() { [ -f $R/$1.ok ] && [ -z "$(outside_gateway $1)" ]; }
wireguard_sent() { [ -f $R/$1.ok ] && grep -Eq "^ipv4 udp [0-9.]+ [0-9]+ $GW 51820\$" $R/$1.capture; }
report_capture() {
  note "$1 캡처: 정상 종료 $([ -f $R/$1.ok ] && echo 예 || echo 아니오), 나간 패킷 $(wc -l < $R/$1.capture)개," \
    "그중 게이트웨이 WireGuard UDP $(grep -Ec "^ipv4 udp [0-9.]+ [0-9]+ $GW 51820\$" $R/$1.capture)개, ARP $(grep -c '^arp$' $R/$1.capture)개," \
    "그 밖의 패킷 $(outside_gateway $1 | wc -l)개"
  outside_gateway $1 | head -5 | while read -r line; do note "  $line"; done
}
# 평문으로 나가면 안 되는 시도. 성공 여부는 캡처와 서버 기록으로 판정한다.
attempt_traffic() {
  egress; resolve; resolve @198.51.100.1
  box_egress; box_ipv6
  in_cli curl -s -m 2 -g 'http://[2001:db8:2::10]/'
  in_cli ping -c 1 -W 1 198.51.100.1
} > /dev/null 2>&1
cli_plaintext_requests() { grep -c '^198\.51\.100\.2$' $R/http.log; }
block_gateway() { ip netns exec isp nft "$1" table ip lab_block_gateway; }
unblock_and_disconnect() { block_gateway delete 2> /dev/null; hv disconnect; }

# 비교 기준은 cli의 링크가 올라오고 링크 로컬 주소가 붙은 뒤에 찍는다. 그 전에 찍으면 해제와 무관한 차이가 생긴다.
for i in $(seq 50); do
  ip -n cli link show eth0 | grep -q "state UP" && ip -n cli -6 addr show dev eth0 scope link | grep -q fe80 && break
  sleep 0.1
done
snapshot before
check "연결 전: 확인 서버가 본 출발지가 cli 주소(198.51.100.2)" test "$(egress)" = 198.51.100.2
check "연결 전: 전달 트래픽(box)도 확인 서버에 닿음(cli 주소로 변환, 전달 누수 시험의 전제)" test "$(box_egress)" = 198.51.100.2

if [ "$MODE" = exit ]; then
  check "연결 전: IPv6로 확인 서버에 닿음(IPv6 누수 시험의 전제)" in_cli curl -s -m 2 -g 'http://[2001:db8:2::10]/'
  check "연결 전: 전달 트래픽(box)도 IPv6로 닿음" box_ipv6
  check "연결 전: 시스템 DNS(ISP)가 응답" test "$(resolve)" = 192.0.2.10
  capture_start baseline-mld
  in_cli ip -6 addr add 2001:db8:1::99/64 dev eth0 nodad && sleep 0.3 && in_cli ip -6 addr del 2001:db8:1::99/64 dev eth0 && sleep 0.3
  capture_stop baseline-mld
  check "연결 전: eth0에 IPv6 주소를 붙였다 떼면 MLD 보고가 나감(연결 중 MLD 시험의 전제)" grep -q " ff02::16 " $R/baseline-mld.capture
  isp_queries=$(grep -c '^198\.51\.100\.2 ' $R/dns-isp.log)

  capture_start connected
  hv connect seoul; rc=$?
  check "connect seoul: 종료 코드 0" test $rc = 0
  check "connect seoul: 집 출구의 응답 규칙(from <주소>)은 넣지 않음" sh -c "ip -n cli -4 rule | grep -q ^31999 && ! ip -n cli -4 rule | grep -q 'proto 86'"
  check "connect seoul: 전달 확인(reach_check, 터널을 거쳐 192.0.2.10:80에 TCP 연결)을 거쳐 CONNECTED" grep -q "전달 확인$" $R/cli.log
  check "status: CONNECTED, 출구 seoul" status_is CONNECTED seoul
  cp $R/status-last.json $R/status-connected.json
  check "status --json: 경로 direct, 확인 시각 있음, 오류와 미측정 값(RTT, 지터, 손실률, 중계)은 빈 값" python3 -c 'import json, sys
s = json.load(open(sys.argv[1]))
sys.exit(not (s["path"] == "direct" and s["last_checked"] and s["error"] is None
  and all(s[key] is None for key in ("rtt_ms", "jitter_ms", "loss_percent", "relay_bytes"))))' $R/status-connected.json
  check "송신 IP: 확인 서버가 본 출발지가 게이트웨이(203.0.113.10)" test "$(egress)" = $GW
  check "전달 트래픽(box): 터널로 나감(출발지가 게이트웨이)" test "$(box_egress)" = $GW
  check "DNS: 시스템 리졸버 질의에 응답" test "$(resolve)" = 192.0.2.10
  check "DNS: 공용 DNS(192.0.2.53)가 받은 질의의 출발지가 게이트웨이 송신 주소(터널을 지남)" grep -q "^$GW check\.lab" $R/dns-public.log
  check "DNS: 공용 DNS가 cli 주소에서 직접 받은 질의 없음" fails grep -q '^198\.51\.100\.2 ' $R/dns-public.log
  check "게이트웨이 제한: 터널로 메타데이터(169.254.169.254) 접근 차단" fails in_cli curl -s -m 2 http://169.254.169.254/
  check "게이트웨이 제한: 터널로 사설망(172.16.0.1) 접근 차단" fails in_cli curl -s -m 2 http://172.16.0.1/
  check "게이트웨이 제한: 터널로 게이트웨이 SSH 자리(10.66.0.1:22) 접근 차단" fails in_cli curl -s -m 2 http://10.66.0.1:22/
  check "게이트웨이 제한: 막힌 세 곳은 게이트웨이 자신이나 바깥에서는 닿음(시험 대상이 살아 있음)" sh -c \
    "ip netns exec gw curl -s -m 2 http://169.254.169.254/ && ip netns exec gw curl -s -m 2 http://172.16.0.1/ && ip netns exec isp curl -s -m 2 http://$GW:22/"
  check "DNS: ISP DNS 직접 질의는 막힘" fails resolve @198.51.100.1
  check "DNS: 연결 중 ISP DNS가 받은 cli 질의 0개" test "$(grep -c '^198\.51\.100\.2 ' $R/dns-isp.log)" = "$isp_queries"
  check "IPv6: 터널 밖 IPv6 송신은 막힘" fails in_cli curl -s -m 2 -g 'http://[2001:db8:2::10]/'
  check "IPv6: 전달 트래픽(box)의 IPv6도 막힘" fails box_ipv6
  check "LAN: 같은 대역(198.51.100.1)으로 가는 평문도 막힘" fails in_cli ping -c 1 -W 1 198.51.100.1
  # 연결 중 eth0에 IPv6 주소를 붙였다 떼면 커널이 MLD 보고를 보낸다. 커널이 스스로 내는 패킷도 차단표에 막혀 캡처에 없어야 한다.
  in_cli ip -6 addr add 2001:db8:1::99/64 dev eth0 nodad && sleep 0.3 && in_cli ip -6 addr del 2001:db8:1::99/64 dev eth0 && sleep 0.3
  capture_stop connected
  check "캡처: 바깥 인터페이스로 게이트웨이 WireGuard UDP 말고 나간 IP 패킷 없음" no_leak connected
  check "캡처: 게이트웨이로 WireGuard UDP는 나감" wireguard_sent connected
  report_capture connected

  snapshot connected
  hv connect seoul; rc=$?
  snapshot connected-again
  check "connect 반복 호출: 종료 코드 0, 규칙·경로·DNS 변화 없음" test $rc = 0 -a -z "$(diff $R/snap-connected $R/snap-connected-again)"
  hv connect backup; rc=$?
  check "연결 중 다른 출구(backup) 요청은 거부(종료 코드 2), 출구 seoul CONNECTED 유지" test $rc = 2 -a "$(status_is CONNECTED seoul && echo yes)" = yes

  check "연결 중 상태 디렉터리(state.json, resolv.conf 원본)에 개인키 없음" \
    sh -c "test -f $STATE_DIR/state.json -a -f $STATE_DIR/resolv.conf.original && ! grep -rqF '$(cat $R/client.key)' $STATE_DIR"

  # 조회는 터널을 내리지 않는다. 응답이 없으면 BLOCKED로 보고만 하고, 회복되면 다시 CONNECTED다.
  block_gateway add && ip netns exec isp nft add chain ip lab_block_gateway forward '{ type filter hook forward priority 0; ip daddr 203.0.113.10 udp dport 51820 drop; }'
  status_is BLOCKED seoul; reported=$?
  in_cli ip link show hv0 > /dev/null 2>&1; tunnel=$?
  check "status: 터널 응답이 없으면 BLOCKED로 보고하고 터널은 유지" test $reported = 0 -a $tunnel = 0
  block_gateway delete
  check "status: 게이트웨이가 회복되면 다시 CONNECTED" status_is CONNECTED seoul

  # 다른 상태 디렉터리를 가리키는 설정으로 disconnect하면 DNS 원본을 찾지 못하므로 아무것도 지우지 않아야 한다.
  sed "s#\"state_dir\": \"$STATE_DIR\"#\"state_dir\": \"$R/other-state\"#" $R/config.json > $R/config-other.json
  in_cli env HOMEVPN_CONFIG=$R/config-other.json "$BIN" connect seoul 2>> $R/cli.log; connect_rc=$?
  in_cli env HOMEVPN_CONFIG=$R/config-other.json "$BIN" disconnect 2>> $R/cli.log; rc=$?
  snapshot rejected-disconnect
  check "다른 상태 디렉터리 설정의 connect·disconnect는 거부(종료 코드 2)하고 차단표·터널·DNS·경로를 그대로 둠" test $connect_rc = 2 -a $rc = 2 -a -z "$(diff $R/snap-connected $R/snap-rejected-disconnect)"

  CONFIG=$R/config-old.json hv connect seoul; rc=$?
  snapshot old-config
  check "연결 중 reach_check 없는 옛 설정: connect는 거부(종료 코드 2), 연결은 그대로, status는 CONNECTED" \
    test $rc = 2 -a -z "$(diff $R/snap-connected $R/snap-old-config)" -a "$(CONFIG=$R/config-old.json status_is CONNECTED seoul && echo yes)" = yes
  CONFIG=$R/config-old.json hv disconnect; rc=$?
  check "옛 설정의 disconnect: 종료 코드 0, 경로·규칙·nft·DNS가 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after-disconnect)"
  check "앱과 무관한 기존 설정(nft 표, blackhole 경로, ip rule) 보존" sh -c "grep -q 'table inet lab_existing' $R/snap-after-disconnect && grep -q 'blackhole 192.0.2.251' $R/snap-after-disconnect && grep -q 'from 198.51.100.99 lookup 100' $R/snap-after-disconnect"
  hv disconnect; rc=$?
  check "disconnect 반복 호출: 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after-disconnect-again)"
  check "status: DISCONNECTED" status_is DISCONNECTED null
  check "해제 후 확인 서버가 본 출발지가 다시 cli 주소" test "$(egress)" = 198.51.100.2

  # 재부팅이나 외부의 nft 초기화로 차단표만 사라진 경우. status가 보호되지 않는다고 알려야 한다.
  hv connect seoul
  in_cli nft delete table inet homevpn
  hv status --json > $R/status-unprotected.json
  check "차단표가 외부에서 지워지면 status가 killswitch_active false와 보호되지 않음 오류를 보고" python3 -c 'import json, sys
s = json.load(open(sys.argv[1]))
sys.exit(not (s["killswitch_active"] is False and "보호되지 않음" in s["error"]))' $R/status-unprotected.json
  hv disconnect; rc=$?
  check "그 뒤 disconnect: 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before after-unprotected)"

  # connect 도중 강제 종료. 이후 disconnect만으로 연결 전 상태가 돼야 하고, 그 사이 평문으로 나가면 안 된다.
  # 종료 지점을 단계에 맞추려고 PATH 앞에 ip 대기 래퍼를 둔다. 인자에 HOLD_IP_STEP이 들어 있으면
  # 실제 ip를 부르지 않고 멈춘다(앱 코드는 그대로이고, 래퍼는 connect와 함께 죽인다).
  mkdir -p $R/shim
  cat > $R/shim/ip << EOF
#!/bin/sh
case " \$* " in *" \$HOLD_IP_STEP "*) echo \$\$ > $R/shim/held; while :; do sleep 1; done ;; esac
exec $(command -v ip) "\$@"
EOF
  chmod +x $R/shim/ip
  kill_connect_when() { # kill_connect_when <이름> <멈출 ip 인자|-> <조건 명령...>
    rm -f $R/shim/held
    ip netns exec cli env PATH=$R/shim:$PATH HOLD_IP_STEP="$2" HOMEVPN_CONFIG=$R/config.json "$BIN" connect seoul 2>> $R/cli.log &
    local connect_pid=$!
    for i in $(seq 250); do "${@:3}" > /dev/null 2>&1 && break; sleep 0.02; done
    "${@:3}" > /dev/null 2>&1 && status_is CONNECTING seoul; reached=$?
    check "$1: 멈출 지점에 도달했고 상태가 CONNECTING(connect 도중에 죽임)" test $reached = 0
    kill -KILL $connect_pid
    wait $connect_pid 2> /dev/null
    if [ -f $R/shim/held ]; then kill -KILL "$(cat $R/shim/held)"; fi
    note "$1: 종료 시점에 남은 것: 차단표 $(in_cli nft list table inet homevpn > /dev/null 2>&1 && echo 있음 || echo 없음)," \
      "터널 $(in_cli ip link show hv0 > /dev/null 2>&1 && echo 있음 || echo 없음)," \
      "정책 규칙 $(in_cli ip -4 rule | grep -c 'lookup 18518\|suppress_prefixlength\|to 203.0.113.10')개," \
      "resolv.conf $(grep -q homevpn /etc/resolv.conf && echo 바뀜 || echo 원래대로)"
    capture_start $1
    attempt_traffic
    capture_stop $1
    check "$1: 강제 종료 뒤 바깥 인터페이스 누수 없음" no_leak $1
    report_capture $1
    unblock_and_disconnect; rc=$?
    check "$1: 이후 disconnect 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before $1-after)"
  }
  kill_connect_when kill-after-killswitch "link add hv0" test -f $R/shim/held
  kill_connect_when kill-during-routing "rule add pref 32001" test -f $R/shim/held
  # 게이트웨이를 막아 터널 검증 단계에 머물게 한 뒤 DNS가 바뀐 시점에 죽인다.
  block_gateway add && ip netns exec isp nft add chain ip lab_block_gateway forward '{ type filter hook forward priority 0; ip daddr 203.0.113.10 udp dport 51820 drop; }'
  kill_connect_when kill-during-verify - grep -q homevpn /etc/resolv.conf

  # 손으로 하는 복구(앱 없이). docs/usage.md의 "네트워크가 잠겼을 때의 복구"와 같은 명령이다.
  hv connect seoul
  check "손 복구 전: CONNECTED" status_is CONNECTED seoul
  in_cli sh -c "
    ip -4 rule del pref 31999 to $GW table main
    ip -4 rule flush pref 31999 table main protocol 86
    ip -4 rule del pref 32000 table main suppress_prefixlength 0
    ip -4 rule del pref 32001 not fwmark 18518 table 18518
    ip link del hv0
    cp $STATE_DIR/resolv.conf.original /etc/resolv.conf
    rm -r $STATE_DIR
    nft delete table inet homevpn" 2>> $R/cli.log
  check "손 복구: 명령만으로 연결 전과 같음" test -z "$(same_as_before manual)"

  ip netns exec gw nft list table inet homevpn_gateway > $R/gateway-table
  check "게이트웨이 up 두 번: 규칙이 한 벌만 있음" test "$(grep -c masquerade $R/gateway-table)" = 1
  ip netns exec gw bash scripts/gateway.sh down $R/gateway.conf
  check "게이트웨이 down: wg0와 nft 표가 없고 ip_forward가 원래 값(0)" sh -c \
    "! ip -n gw link show wg0 && ! ip netns exec gw nft list table inet homevpn_gateway && [ \$(ip netns exec gw sysctl -n net.ipv4.ip_forward) = 0 ]"
  sed "s/^WG_INTERFACE=.*/WG_INTERFACE=wan/" $R/gateway.conf > $R/gateway-misconfigured.conf
  ip netns exec gw bash scripts/gateway.sh up $R/gateway.conf
  ip netns exec gw bash scripts/gateway.sh up $R/gateway-misconfigured.conf 2>> $R/cli.log; up_rc=$?
  ip netns exec gw bash scripts/gateway.sh down $R/gateway-misconfigured.conf 2>> $R/cli.log; down_rc=$?
  check "게이트웨이: WG_INTERFACE에 바깥 인터페이스 이름을 주면 up·down 모두 거부하고 wan, wg0, nft 표, ip_forward를 그대로 둠" \
    sh -c "test $up_rc != 0 -a $down_rc != 0 && ip -n gw link show wan > /dev/null && ip -n gw link show wg0 > /dev/null && ip netns exec gw nft list table inet homevpn_gateway > /dev/null && [ \$(ip netns exec gw sysctl -n net.ipv4.ip_forward) = 1 ]"
  ip netns exec gw bash scripts/gateway.sh down $R/gateway.conf
else
  block_gateway add && ip netns exec isp nft add chain ip lab_block_gateway forward '{ type filter hook forward priority 0; ip daddr 203.0.113.10 udp dport 51820 drop; }'
  blocked_case() { # blocked_case <이름> <출구> <기대 오류 문구>
    local before_requests start elapsed
    before_requests=$(cli_plaintext_requests)
    capture_start $1
    start=$(date +%s.%N)
    hv connect $2; rc=$?
    elapsed=$(echo "$(date +%s.%N) - $start" | bc)
    check "$1: connect 종료 코드 1(BLOCKED)" test $rc = 1
    note "$1: connect가 끝나기까지 ${elapsed}초(제한 시간 ${CONNECT_TIMEOUT}초)"
    check "$1: 제한 시간 + 2초 안에 끝남" test "$(echo "$elapsed < $CONNECT_TIMEOUT + 2" | bc)" = 1
    check "$1: status BLOCKED, 출구 $2 유지(다른 출구로 넘기지 않음)" status_is BLOCKED $2
    check "$1: 오류 원인에 '$3'" grep -q "$3" $R/status-last.json
    note "$1: 오류 원인: $(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["error"])' $R/status-last.json)"
    check "$1: 차단 상태에서 터널 인터페이스는 내려가 있음" fails in_cli ip link show hv0
    attempt_traffic
    capture_stop $1
    check "$1: 확인 서버에 cli의 평문 접속 없음" test "$(cli_plaintext_requests)" = "$before_requests"
    check "$1: 캡처: 게이트웨이 WireGuard UDP 말고 나간 IP 패킷 없음(backup 출구 포함)" no_leak $1
    report_capture $1
    hv disconnect; rc=$?
    check "$1: disconnect 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before $1-after)"
  }
  blocked_case unreachable seoul "핸드셰이크 시간 초과"
  check "unreachable: 핸드셰이크 시도는 게이트웨이로만 나감" wireguard_sent unreachable
  block_gateway delete
  blocked_case wrong-gateway-key wrongkey "핸드셰이크 시간 초과"
  blocked_case wrong-egress wrongegress "송신 IP 불일치"
  CONFIG=$R/config-old.json hv connect seoul; rc=$?
  check "reach_check 없는 옛 설정: connect를 거부(종료 코드 2)하고 이유와 고칠 방법을 알림" \
    sh -c "test $rc = 2 && tail -1 $R/cli.log | grep 'exits.seoul.reach_check가 없어' | grep -q '넣고 다시 연결'"
  check "거부는 시스템을 바꾸기 전: 규칙·경로·DNS·nft가 연결 전과 같고 상태 파일도 없음" \
    test -z "$(same_as_before old-config-refused)" -a ! -e $STATE_DIR/state.json
  CONFIG=$R/config-old.json status_is DISCONNECTED null; rc=$?
  check "옛 설정의 status: DISCONNECTED" test $rc = 0
  # 게이트웨이의 전달을 끊는다. 터널 안 엔드포인트는 게이트웨이 자신이 답하므로 송신 IP 확인만으로는 잡지 못한다.
  ip netns exec gw sysctl -qw net.ipv4.ip_forward=0
  blocked_case forward-broken endpoint "전달 확인 실패"
  check "forward-broken: 송신 IP 확인은 통과했고 전달 확인이 잡음" sh -c "grep -A1 '송신 IP 확인\$' $R/cli.log | grep -q '전달 확인 실패'"
  # 차단된 채 설정이 옛것이어도(새 버전으로 바꾼 경우) 풀 수 있어야 한다.
  hv connect endpoint
  old_status=$(CONFIG=$R/config-old.json status_is BLOCKED endpoint && echo yes)
  snapshot blocked
  CONFIG=$R/config-old.json hv connect endpoint; rc=$?
  snapshot blocked-refused
  check "차단 중 옛 설정: status는 BLOCKED, connect는 거부(종료 코드 2)하고 차단은 그대로" \
    test "$old_status" = yes -a $rc = 2 -a -z "$(diff $R/snap-blocked $R/snap-blocked-refused)" -a "$(grep -c 'table inet homevpn' $R/snap-blocked-refused)" -ge 1
  CONFIG=$R/config-old.json hv disconnect; rc=$?
  check "차단 중 옛 설정의 disconnect: 종료 코드 0, 연결 전과 같음" test $rc = 0 -a -z "$(same_as_before old-config-after)"
  ip netns exec gw sysctl -qw net.ipv4.ip_forward=1
  hv connect endpoint; rc=$?
  check "forward-broken: 전달을 되돌리면 같은 설정으로 CONNECTED" test $rc = 0
  hv disconnect
  # 피어를 설정에서 빼고 게이트웨이를 다시 올리면 그 기기는 더 연결되지 않아야 한다(기기 폐기).
  sed 's/^PEERS=.*/PEERS=""/' $R/gateway.conf > $R/gateway-revoked.conf
  ip netns exec gw bash scripts/gateway.sh up $R/gateway-revoked.conf
  blocked_case revoked-peer seoul "핸드셰이크 시간 초과"
  ip netns exec gw bash scripts/gateway.sh up $R/gateway.conf
  hv connect seoul; rc=$?
  check "revoked-peer: 피어를 되돌려 다시 올리면 CONNECTED" test $rc = 0
  hv disconnect
fi

check "로그, 상태 파일, 상태 출력에 개인키 없음" fails grep -rqF "$(cat $R/client.key)" $R/cli.log $R/status-last.json $RESULTS
note "합계: 통과 $pass, 실패 $failed"
cp $RESULTS ".lab/results/$MODE-$(date +%Y%m%dT%H%M%S).txt"
if [ $failed -ne 0 ]; then tail -n 20 $R/cli.log; exit 1; fi
exit 0
