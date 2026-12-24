#!/bin/bash
# 실험망(M0. M1은 lab/exit.sh). 사용자 네임스페이스 안에서만 동작하므로 root가 필요 없고 호스트 네트워크를 건드리지 않는다.
#
#   cli(10.1.0.2) - nata(203.0.113.10) -+- pub/br0(203.0.113.1, 테스트 서버)
#  home(10.2.0.2) - natb(203.0.113.20) -+
#  fixed 모드는 NAT 없이 cli(203.0.113.11), home(203.0.113.12)을 br0에 바로 붙인다.
#
# 실험망, 프로세스, 임시 키(/run tmpfs)는 이 스크립트가 끝나면 네임스페이스와 함께 사라진다.
set -u
cd "$(dirname "$0")/.."
MODE=${1:?사용법: lab.sh fixed|direct|blocked|measure|exit|exit-blocked|control|agent|home|home-blocked|home-relay|home-recovery|real-home|relay|revoke|clean}
SELF=$PWD/lab/lab.sh
PY=$PWD/.venv/bin/python
TIMEOUT=${HV_TIMEOUT:-15}
SERVER=203.0.113.1
PIDFILE=.lab/pid
BASELINE=.lab/host-net-before

host_net() { ip route show default; cat /etc/resolv.conf; }

host_unchanged() { # 마지막 실험을 시작할 때의 기본 경로, DNS와 비교한다
  if [ "$(cat $BASELINE)" = "$(host_net)" ]; then echo "호스트 기본 경로와 DNS: 변경 없음"
  else echo "호스트 기본 경로 또는 DNS가 바뀜"; return 1; fi
}

running() { # pid 파일이 가리키는 것이 이 스크립트가 띄운 unshare일 때만 참
  [ -f $PIDFILE ] || return 1
  local cmdline
  cmdline=/proc/$(cat $PIDFILE)/cmdline
  grep -qa unshare "$cmdline" 2> /dev/null && grep -qa 'lab/lab\.sh' "$cmdline" 2> /dev/null
}

if [ "$MODE" = clean ]; then
  if running; then
    # unshare의 자식이 네임스페이스의 첫 프로세스다. 이것이 죽으면 그 안의 프로세스와 실험망이 함께 사라진다.
    pkill -KILL -P "$(cat $PIDFILE)"
    echo "실행 중이던 실험 종료"
  else
    echo "실행 중인 실험 없음"
  fi
  rm -f $PIDFILE
  if [ -f $BASELINE ]; then host_unchanged || exit 1; fi
  exit 0
fi

if [ -z "${HV_INNER:-}" ]; then
  if running; then echo "이미 실행 중인 실험이 있음: make lab-clean"; exit 1; fi
  mkdir -p .lab/results
  host_net > $BASELINE
  HV_INNER=1 unshare -rnmpf --mount-proc --kill-child bash "$SELF" "$MODE" &
  lab_pid=$!
  echo $lab_pid > $PIDFILE
  # 백그라운드 작업은 Ctrl+C를 받지 못하므로 네임스페이스의 첫 프로세스를 직접 끝낸다.
  trap 'pkill -KILL -P $lab_pid' INT TERM
  wait $lab_pid
  rc=$?
  # 신호로 wait가 먼저 깨어났으면 정리가 끝날 때까지 기다린다. 종료 코드는 신호 값(130 등)을 유지한다.
  if [ $rc -gt 128 ]; then wait $lab_pid; fi
  trap - INT TERM
  rm -f $PIDFILE
  host_unchanged || rc=1
  exit $rc
fi

# ---- 여기부터 격리된 네임스페이스 안 ----
# HV_INNER는 누구나 설정할 수 있어 격리 증거가 못 된다. 격리가 아니면 호스트에서 mount와 nft가 실행되므로 셋 다 확인한다:
# 새 PID 네임스페이스의 첫 프로세스, root가 실제 root에 대응하지 않음(호스트 mount 불가), lo만 있는 새 네트워크.
read -r _ outside_uid _ < /proc/self/uid_map
if [ $$ -ne 1 ] || [ "$outside_uid" = 0 ] || [ "$(ip -o link show | wc -l)" -ne 1 ]; then
  echo "격리된 네임스페이스 밖이라 중단: make lab-*로 실행할 것" >&2; exit 1
fi
set -e
umask 077
R=/run/hv
mount -t tmpfs tmpfs /run
mkdir -p /run/netns $R
case $MODE in exit|exit-blocked) . lab/exit.sh ;; esac  # M1 실험망은 lab/exit.sh가 만들고 끝낸다
if [ "$MODE" = revoke ]; then . lab/revoke.sh; fi  # 기기 폐기 실험도 자기 망을 만들고 끝낸다

for n in pub nata natb cli home; do ip netns add $n; ip -n $n link set lo up; done
ip -n pub link add br0 type bridge
ip -n pub addr add $SERVER/24 dev br0
ip -n pub link set br0 up

nat() { # nat <NAT ns> <WAN IP> <LAN 대역 앞 3옥텟> <단말 ns> <차단 규칙>
  ip -n pub link add p$1 type veth peer name wan netns $1
  ip -n pub link set p$1 master br0 up
  ip -n $1 addr add $2/24 dev wan
  ip -n $1 link set wan up
  ip -n $1 link add lan type veth peer name eth0 netns $4
  ip -n $1 addr add $3.1/24 dev lan
  ip -n $1 link set lan up
  ip -n $4 addr add $3.2/24 dev eth0
  ip -n $4 link set eth0 up
  ip -n $4 route add default via $3.1
  ip netns exec $1 sysctl -qw net.ipv4.ip_forward=1
  # 일반 공유기처럼 밖에서 먼저 들어오는 패킷은 버린다.
  ip netns exec $1 nft -f - <<EOF
table ip hv {
  chain hv_post { type nat hook postrouting priority 100; oifname "wan" masquerade; }
  chain hv_in { type filter hook input priority 0; iifname "wan" ct state established,related accept; iifname "wan" drop; }
  chain hv_fwd { type filter hook forward priority 0; $5 iifname "wan" ct state established,related accept; iifname "wan" drop; }
}
EOF
}
block_a= block_b=
if [ "$MODE" = blocked ]; then  # 피어 간 직접 UDP만 막고 테스트 서버는 그대로 둔다
  block_a='ip daddr 203.0.113.20 meta l4proto udp drop;'
  block_b='ip daddr 203.0.113.10 meta l4proto udp drop;'
fi
direct_link() { # direct_link <단말 ns> <공용 구간 IP>
  ip -n pub link add p$1 type veth peer name eth0 netns $1
  ip -n pub link set p$1 master br0 up
  ip -n $1 addr add $2/24 dev eth0
  ip -n $1 link set eth0 up
}
if [ "$MODE" = fixed ] || [ "$MODE" = measure ]; then  # NAT 없이 고정 주소로 붙여 어댑터와 터널만 따로 확인한다
  direct_link cli 203.0.113.11
  direct_link home 203.0.113.12
else
  nat nata 203.0.113.10 10.1.0 cli "$block_a"
  nat natb 203.0.113.20 10.2.0 home "$block_b"
fi

for n in cli home; do  # 실행할 때마다 새 키를 만든다
  openssl genpkey -algorithm X25519 -out $R/$n.pem
  openssl pkey -in $R/$n.pem -outform DER | tail -c 32 | base64 > $R/$n.key
  openssl pkey -in $R/$n.pem -pubout -outform DER | tail -c 32 | base64 > $R/$n.pub
  rm $R/$n.pem
  ip -n $n link add wg0 type wireguard
done
printf '{"cli": "%s", "home": "%s"}' "$(cat $R/cli.pub)" "$(cat $R/home.pub)" > $R/peers.json
# M2: 후보 교환을 제어 서버로. Rust 피어(HV_PEER=rust)는 제어 서버로만 교환하므로 모든 모드에서 띄운다.
RUST_PEER=; [ "${HV_PEER:-}" = rust ] && RUST_PEER=1
case $MODE in control|agent|home|home-blocked|home-relay|home-recovery|real-home|relay) . lab/control.sh ;; *) if [ -n "$RUST_PEER" ]; then . lab/control.sh; fi ;; esac

if [ "$MODE" = measure ]; then  # 테스트 서버와 피어를 시나리오마다 다시 띄워야 해서 measure.py가 직접 띄운다
  set +e
  HV_PEER=${HV_PEER:-} "$PY" -m lab.measure --run-dir $R --server $SERVER --timeout "$TIMEOUT" \
    --out ".lab/results/measure-${HV_PEER:-python}-$(date +%Y%m%dT%H%M%S).json"
  rc=$?
  if [ $rc -ne 0 ]; then tail -n 20 $R/*.log; fi
  exit $rc
fi

if [ "${HV_STUN:-}" = responder ]; then  # 서울 서버용 STUN 응답기와 그 nft 규칙으로 STUN을 바꾼다. 후보 교환은 lab.server 그대로
  ip netns exec pub nft -f scripts/stun-firewall.nft
  ip netns exec pub "$PY" -I scripts/stun_responder.py 2> $R/stun.log &
  ip netns exec pub "$PY" -m lab.server --peers $R/peers.json --no-stun 2> $R/server.log &
else
  ip netns exec pub "$PY" -m lab.server --peers $R/peers.json 2> $R/server.log &
fi
for i in $(seq 50); do
  ip netns exec pub "$PY" -m lab.server --stats $SERVER > /dev/null 2>&1 && break
  sleep 0.1
done

if [ "$MODE" = agent ]; then . lab/agent.sh; fi  # Home Agent 실험은 lab/agent.sh가 진행하고 끝낸다
case $MODE in home|home-blocked|home-relay|home-recovery) . lab/home.sh ;; esac  # 집 직접 연결 실험은 lab/home.sh가 진행하고 끝낸다
if [ "$MODE" = relay ]; then . lab/relay.sh; fi  # 집 중계 서버 실험은 lab/relay.sh가 진행하고 끝낸다
if [ "$MODE" = real-home ]; then . lab/real_home.sh; fi  # 임시 EC2용 스크립트의 예행

peer() { # peer <이름> <상대> <내 터널 IP> <상대 터널 IP> [추가 인자]
  local command=("$PY" -m lab.peer)
  if [ -n "$RUST_PEER" ]; then command=("$PWD/client/target/release/homevpn" peer); fi
  ip netns exec $1 "${command[@]}" --name $1 --peer $2 --server $SERVER \
    --key $R/$1.key --pubkey "$(cat $R/$1.pub)" --peer-pubkey "$(cat $R/$2.pub)" \
    --wg-addr $3/24 --peer-ip $4 --timeout $TIMEOUT --status $R/$1.json ${5:-} \
    $(if [ "$MODE" = control ] || [ -n "$RUST_PEER" ]; then control_args $1; fi) 2> $R/$1.log &
}
start=$(date +%s.%N)
peer cli home 10.99.0.1 10.99.0.2 --controlling; cli_pid=$!
peer home cli 10.99.0.2 10.99.0.1; home_pid=$!

settled() { grep -qE '"state": "(CONNECTED|BLOCKED)"' $R/$1.json 2> /dev/null; }
deadline=$((SECONDS + ${TIMEOUT%.*} + 10))
until settled cli && settled home; do
  [ $SECONDS -ge $deadline ] && break
  sleep 0.2
done
echo "$(date +%s.%N) - $start" | bc > $R/settle_seconds 2> /dev/null || echo "" > $R/settle_seconds

set +e
if [ "$MODE" = fixed ]; then
  # NAT가 없어 제3자도 cli의 ICE 소켓에 닿는다. 테스트 서버 주소에서 STUN 아닌 데이터그램 5개를 보낸다.
  ip netns exec pub "$PY" -c '
import json, socket, sys
local = json.load(open(sys.argv[1]))["pair"]["local"]
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for _ in range(5):
    sock.sendto(b"x" * 48, (local[1], local[2]))
' $R/cli.json
  if [ -n "$RUST_PEER" ]; then
    # 같은 기기(cli)의 다른 프로세스가 어댑터 소켓으로 보낸 5개. 로컬 WireGuard가 보낸 것이 아니므로 버려야 한다.
    ip netns exec cli "$PY" -c '
import json, socket, sys
port = json.load(open(sys.argv[1]))["adapter_port"]
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for _ in range(5):
    sock.sendto(b"x" * 148, ("127.0.0.1", port))
' $R/cli.json
  fi
  sleep 0.2
fi
if [ "$MODE" = blocked ]; then count=3; else count=100; fi
ip netns exec cli ping -q -c $count -i 0.02 -W 1 10.99.0.2 > $R/ping-cli.txt 2>&1
ip netns exec home ping -q -c $count -i 0.02 -W 1 10.99.0.1 > $R/ping-home.txt 2>&1
ip netns exec pub "$PY" -m lab.server --stats $SERVER > $R/server.json
if [ "$MODE" = control ]; then control_after; fi
kill -TERM $cli_pid $home_pid
# 피어가 5초 안에 끝나지 않으면 강제로 끝낸다. 그 경우 최종 상태가 기록되지 않아 불합격이 된다.
(sleep 5; kill -KILL $cli_pid $home_pid 2> /dev/null) &
wait $cli_pid $home_pid

HV_PEER=${HV_PEER:-} HV_STUN=${HV_STUN:-} "$PY" -m lab.judge "$MODE" $R "$TIMEOUT" ".lab/results/$MODE-$(date +%Y%m%dT%H%M%S).json"
rc=$?
if [ $rc -ne 0 ]; then tail -n 20 $R/*.log; fi
exit $rc
