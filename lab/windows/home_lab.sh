#!/bin/bash
# Windows 집 출구 시험의 집 쪽. Linux PC의 격리된 네임스페이스 안에서 제어 서버, STUN, 중계 서버, Home Agent를 띄우고
# 유닉스 소켓(.lab/w/*.sock)으로만 밖과 잇는다. 호스트의 네트워크와 실제 Agent는 건드리지 않는다.
# 개발 PC의 lab/windows/home_lab.py가 ssh로 실행하고, 그 ssh가 끊기면 네임스페이스와 함께 모두 끝난다.
#
#   pub(10.0.2.2 제어·STUN·중계, 1.1.1.1 인터넷 역할) - home(203.0.113.20 Home Agent)
#
# 10.0.2.2는 VirtualBox NAT 안의 게스트가 보는 호스트 주소다. 게스트와 Agent가 같은 주소로 제어 서버를 부르게 한다.
# 입력(.lab/w): windows.csr, windows.fingerprint, windows.pub. 출력: windows.pem, ca.pem, home.pub
set -eu
W=$PWD/.lab/w
if [ -z "${HV_INNER:-}" ]; then
  exec env HV_INNER=1 unshare -rnmpf --mount-proc --kill-child bash "$0"
fi
read -r _ outside _ < /proc/self/uid_map
if [ $$ -ne 1 ] || [ "$outside" = 0 ] || [ "$(ip -o link show | wc -l)" -ne 1 ]; then echo "격리된 네임스페이스 밖이라 중단" >&2; exit 1; fi
umask 077
R=/run/hv C=$R/control BIN=$PWD/client/target/release/homevpn SERVER=10.0.2.2
mount -t tmpfs tmpfs /run
mkdir -p /run/netns $R
rm -f "$W"/*.sock "$W/ready"
for n in pub home; do ip netns add $n; ip -n $n link set lo up; done
ip -n pub link add wan type veth peer name eth0 netns home
ip -n pub addr add 203.0.113.1/24 dev wan
ip -n pub addr add $SERVER/32 dev lo
ip -n pub addr add 1.1.1.1/32 dev lo
ip -n pub link set wan up
ip -n home addr add 203.0.113.20/24 dev eth0
ip -n home link set eth0 up
ip -n home route add default via 203.0.113.1

key() { # key <이름>  WireGuard 키
  openssl genpkey -algorithm X25519 -out $R/$1.pem
  openssl pkey -in $R/$1.pem -outform DER | tail -c 32 | base64 > $R/$1.key
  openssl pkey -in $R/$1.pem -pubout -outform DER | tail -c 32 | base64
}
key home > "$W/home.pub"
admin() { ip netns exec pub python3 -m control.admin --dir $C "$@"; }
admin init --server-name $SERVER
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout $R/home-control.key -out $R/home.csr -subj /CN=home 2> /dev/null
admin sign home $R/home.csr --expect "$(openssl pkey -in $R/home-control.key -pubout -outform DER | sha256sum | cut -d' ' -f1)" --out $R/home-control.pem > /dev/null
admin register home home $R/home-control.pem "$(cat "$W/home.pub")" > /dev/null
admin sign windows "$W/windows.csr" --expect "$(cat "$W/windows.fingerprint")" --out "$W/windows.pem" > /dev/null
admin register windows client "$W/windows.pem" "$(cat "$W/windows.pub")" > /dev/null
admin pair windows home > /dev/null
cp $C/ca.pem "$W/ca.pem"
mkdir $R/relay
ip netns exec pub python3 -m control.server --dir $C --port 8443 --relay $SERVER:3479 \
  --relay-grants $R/relay/grants.json --relay-usage $R/relay/usage.json 2> "$W/control.log" &
"$BIN" relay init $R/relay/usage.json
cat > $R/turn.sh << EOF
while :; do
  "$BIN" relay --public $SERVER:3479 --listen $SERVER:3479 --grants $R/relay/grants.json --usage $R/relay/usage.json \$(cat $R/limit 2> /dev/null) 2>> "$W/turn.log" &
  echo \$! > $R/turn.pid
  wait
done
EOF
cat > $R/quota.sh << EOF
echo "--limit-bytes 1" > $R/limit  # 한 번이라도 썼으면 다시 뜰 때 소진으로 기록한다
kill \$(cat $R/turn.pid)
for i in \$(seq 50); do grep -q '"exhausted":true' $R/relay/usage.json && echo ok && break; sleep 0.1; done
EOF
: > "$W/turn.log"
ip netns exec pub bash $R/turn.sh &
ip netns exec pub python3 lab/exit_servers.py http 80 "$W/http.log" &
ip netns exec pub python3 lab/exit_servers.py http 443 "$W/https.log" &
ip netns exec pub python3 lab/exit_servers.py dns 1.1.1.1 example.com 192.0.2.80 "$W/dns.log" &
ip netns exec pub env HV_REVOKE="python3 -m control.admin --dir $C revoke windows" HV_QUOTA="bash $R/quota.sh" python3 lab/windows/home_lab.py remote "$W" 2> "$W/relay.log" &
for i in $(seq 50); do [ -S "$W/udp.sock" ] && grep -q op=listen "$W/control.log" && break; sleep 0.1; done
cat > $R/agent.json << EOF
{"peer": "windows", "peer_public_key": "$(cat "$W/windows.pub")", "peer_tunnel_address": "10.99.0.1",
 "private_key_file": "$R/home.key", "interface": "hvlab0", "tunnel_address": "10.99.0.2/24", "listen_port": 51820,
 "wan_interface": "eth0", "blocked_destinations": [],
 "control_server": "$SERVER:8443", "control_certificate": "$R/home-control.pem",
 "control_key": "$R/home-control.key", "control_ca": "$C/ca.pem",
 "stun_server": "$SERVER:3478", "diagnostic_port": 8080, "status_file": "$R/status.json"}
EOF
ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$BIN" agent 2> "$W/agent.log" &
touch "$W/ready"
cat > /dev/null || true  # ssh가 끊길 때까지
