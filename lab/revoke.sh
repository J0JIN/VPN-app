# 기기 폐기 실험: scripts/revoke_device.py가 제어 서버 DB와 게이트웨이(scripts/gateway.sh)를 함께 다루는지.
# lab.sh가 격리된 네임스페이스 안에서 불러온다(직접 실행하지 않는다).
#
#   laptop(192.0.2.2) -+- gw(192.0.2.1, wg0 10.66.0.1): gateway.sh로 올린 게이트웨이와 제어 서버 DB
#   phone(192.0.2.3)  -+
#
# DB에는 인증서 없이 store로 바로 등록한다. 서버의 TLS와 Agent의 끊기는 lab-control, lab-agent가 본다.
RESULTS=$R/results.txt
C=$R/control
CONF=$R/gateway.conf
OUT=$R/revoke.txt
pass=0 failed=0
mkdir $C
ip netns add gw
ip -n gw link set lo up
ip -n gw link add br0 type bridge
ip -n gw addr add 192.0.2.1/24 dev br0
ip -n gw link set br0 up
ip -n gw link add wan type dummy
ip -n gw link set wan up
new_key() {
  openssl genpkey -algorithm X25519 -out $R/$1.pem
  openssl pkey -in $R/$1.pem -outform DER | tail -c 32 | base64 > $R/$1.key
  openssl pkey -in $R/$1.pem -pubout -outform DER | tail -c 32 | base64 > $R/$1.pub
}
new_key gw
number=2
for n in laptop phone; do
  new_key $n
  ip netns add $n
  ip -n $n link set lo up
  ip -n gw link add p$n type veth peer name eth0 netns $n
  ip -n gw link set p$n master br0 up
  ip -n $n addr add 192.0.2.$number/24 dev eth0
  ip -n $n link set eth0 up
  ip -n $n link add wg0 type wireguard
  ip netns exec $n "$PY" - $R/$n.key "$(cat $R/gw.pub)" << 'EOF'
import sys
from pyroute2 import WireGuard
with WireGuard() as wireguard:
    wireguard.set("wg0", private_key=open(sys.argv[1]).read().strip(), peer={
        "public_key": sys.argv[2], "endpoint_addr": "192.0.2.1", "endpoint_port": 51820, "allowed_ips": ["10.66.0.1/32"]})
EOF
  ip -n $n addr add 10.66.0.$number/24 dev wg0
  ip -n $n link set wg0 up
  number=$((number + 1))
done
LAPTOP="$(cat $R/laptop.pub),10.66.0.2/32"
PHONE="$(cat $R/phone.pub),10.66.0.3/32"
cat > $CONF << EOF
WG_INTERFACE=wg0
WAN_INTERFACE=wan
TUNNEL_ADDRESS=10.66.0.1/24
LISTEN_PORT=51820
PRIVATE_KEY_FILE=$R/gw.key
PEERS="$LAPTOP $PHONE"
BLOCKED_DESTINATIONS="169.254.0.0/16 10.0.0.0/8"
PYTHON=$PY
STATE_DIR=$R/gateway-state
EOF
chmod 640 $CONF
gateway_up() { ip netns exec gw bash scripts/gateway.sh up $CONF; }
gateway_up
"$PY" - $C/control.db "$(cat $R/laptop.pub)" "$(cat $R/phone.pub)" "$(cat $R/gw.pub)" << 'EOF'
import sys
from control.store import Store
path, laptop, phone, home = sys.argv[1:]
store = Store(path)
for name, role, key in (("laptop", "client", laptop), ("phone", "client", phone), ("old-phone", "client", phone),
                        ("tablet", "client", "T" * 42 + "A="), ("home", "home", home)):
    store.approve_device(name, role, "fingerprint-" + name, key)
for client in ("laptop", "phone", "old-phone"):
    store.approve_pair(client, "home")
    store.open_session(client, "home")
EOF

set +e
check() { # check <설명> <명령...>
  local verdict=FAIL
  if "${@:2}" > /dev/null 2>&1; then verdict=PASS; pass=$((pass + 1)); else failed=$((failed + 1)); fi
  echo "$verdict  $1" | tee -a $RESULTS
}
note() { echo "      $*" | tee -a $RESULTS; }
fails() { ! "$@"; }
# 실패로 끝나되 스크립트 오류(traceback, 인자 오류)가 아니라 스스로 내린 판정이어야 한다.
revoke() { ip netns exec gw python3 scripts/revoke_device.py "$@" --dir $C --config $CONF --account "" > $OUT 2>&1; }
refuses() { revoke "$1"; [ $? = 1 ] && grep -q '^실패' $OUT && grep -q '^결과: 실패가 있음' $OUT; }
says() { grep -qE -- "$1" $OUT; }
confirmed() { [ "$(grep -c '^확인' $OUT)" = "$1" ]; }
peers_in_config() { (. $CONF; echo $PEERS); }
revoked() { # revoked <기기 이름>
  "$PY" -m control.admin --dir $C list |
    python3 -c 'import json, sys; sys.exit({d["name"]: d for d in json.load(sys.stdin)}[sys.argv[1]]["revoked_at"] is None)' $1
}
sql() { python3 -c 'import sqlite3, sys; d = sqlite3.connect(sys.argv[1]); d.execute(sys.argv[2]); d.commit()' $C/control.db "$1"; }
reaches() { ip netns exec $1 ping -q -c 2 -i 0.2 -W 1 10.66.0.1 > /dev/null; }
# 링크를 내렸다 올리면 기기 쪽 세션이 지워져 바로 새로 핸드셰이크한다. 옛 세션으로 보내느라 닿지 않는 것과 구별된다.
rejoin() { ip -n $1 link set wg0 down; ip -n $1 link set wg0 up; }
connects() { local i; rejoin $1; for i in $(seq 5); do reaches $1 && return 0; done; return 1; }
cut_off() { local i; rejoin $1; for i in 1 2 3; do reaches $1 && return 1; done; return 0; }
unchanged() { [ "$(sha256sum < $CONF)" = "$original" ]; }
original=$(sha256sum < $CONF)

check "시작: laptop이 터널로 게이트웨이에 닿음" connects laptop
check "시작: phone이 터널로 게이트웨이에 닿음" connects phone
check "등록되지 않은 이름: 실패로 끝남" refuses nosuch
nothing_changed() { unchanged && reaches laptop && reaches phone; }
check "등록되지 않은 이름: 설정과 두 터널이 그대로" nothing_changed

check "같은 키를 쓰는 다른 기기가 있는 old-phone: 실패로 끝남" refuses old-phone
same_key() { says '\(phone\)' && revoked old-phone && ! revoked phone; }
check "같은 키: 그 기기의 이름(phone)을 알리고, 제어 서버에서는 old-phone만 폐기됨" same_key
check "같은 키: 설정과 두 터널이 그대로" nothing_changed

# 한쪽 고장 ①: 제어 서버의 폐기가 실패한다. 게이트웨이 쪽은 하고, 전체는 실패여야 한다.
ip netns exec phone ping -D -n -i 0.05 -W 1 10.66.0.1 > $R/phone.ping 2>&1 & ping_pid=$!
sleep 0.5
sql "CREATE TRIGGER lab_break BEFORE UPDATE ON devices BEGIN SELECT RAISE(ABORT, 'lab'); END"
check "제어 서버 폐기가 고장: 실패로 끝남" refuses laptop
sed "s|$(cat $R/laptop.pub)|<laptop 키>|; s|$(cat $R/phone.pub)|<phone 키>|" $OUT > $R/shown.txt
one_side() { says '^실패  제어 서버의 폐기' && confirmed 3 && says '^확인  게이트웨이 설정' && says '^확인  게이트웨이 인터페이스' && ! revoked laptop; }
check "제어 서버 폐기가 고장: 제어 서버 줄은 실패, 게이트웨이의 세 줄은 확인" one_side
check "laptop의 터널이 끊기고 새로 핸드셰이크해도 닿지 않음" cut_off laptop
sql "DROP TRIGGER lab_break"
check "고친 뒤 다시 실행: 성공" revoke laptop
all_confirmed() { confirmed 5 && revoked laptop; }
check "고친 뒤 다시 실행: 다섯 줄 모두 확인, laptop이 폐기됨" all_confirmed
check "한 번 더 실행해도 성공" revoke laptop
sleep 0.5
kill -INT $ping_pid; wait $ping_pid
note "phone의 ping: $(grep transmitted $R/phone.ping)"
check "laptop을 폐기하는 동안 phone의 ping 손실 0" grep -q ' 0% packet loss' $R/phone.ping
config_kept() {
  [ "$(peers_in_config)" = "$PHONE" ] && [ "$(stat -c %a $CONF)" = 640 ] && [ "$(sha256sum < $CONF.before-revoke-laptop)" = "$original" ]
}
check "설정: phone만 남고, 권한은 0640 그대로, 바꾸기 전 파일이 원본과 같음" config_kept
check "피어 하나를 지운 설정으로 다시 올림(부팅): 종료 코드 0" gateway_up
check "다시 올린 뒤: phone은 닿음" connects phone
check "다시 올린 뒤: laptop은 닿지 않음" cut_off laptop

# 한쪽 고장 ②: 인터페이스나 설정을 볼 수 없다. "없음"이 아니라 실패여야 한다.
ip -n gw link set wg0 down
check "인터페이스가 내려가 있음: 실패로 끝남" refuses phone
other_side() { revoked phone && says '^확인  게이트웨이 설정' && says '^실패  게이트웨이 인터페이스의 피어: 확인하지 못함'; }
check "인터페이스가 내려가 있음: 제어 서버와 설정은 확인, 인터페이스는 확인하지 못함" other_side
ip -n gw link set wg0 up
sed -i "s|^PYTHON=.*|PYTHON=/bin/false|" $CONF
check "피어 조회 명령이 실패: 실패로 끝남" refuses phone
sed -i "s|^PYTHON=.*|PYTHON=$PY|" $CONF
mv $CONF $CONF.hidden
check "설정을 읽지 못함: 실패로 끝남" refuses phone
mv $CONF.hidden $CONF
# 설정에서는 이미 지웠지만 인터페이스에는 남은 상태다. 이때는 아직 닿아야 아래의 "끊김"이 뜻을 가진다.
check "아직 인터페이스에서 지우지 못한 phone은 닿음(아래 판정의 전제)" connects phone
check "고친 뒤 다시 실행: 성공" revoke phone
check "phone의 터널이 끊기고 새로 핸드셰이크해도 닿지 않음" cut_off phone
check "마지막 피어까지 지움: PEERS가 비어 있음" test -z "$(peers_in_config)"
check "빈 PEERS로 다시 올림(부팅): 종료 코드 0" gateway_up
empty_gateway() { ip -n gw link show dev wg0 up | grep -q wg0 && ip netns exec gw nft list table inet homevpn_gateway && revoke phone && says '지금 피어: 없음'; }
check "빈 PEERS: 인터페이스와 차단표가 있고 피어는 없음" empty_gateway
ip -n gw link del wg0
check "인터페이스가 없음: 실패로 끝남" refuses phone
gateway_up
home_device() { revoke home && says '^확인  게이트웨이에서 찾은 피어: 등록된 공개키의 피어 없음\(집 역할'; }
check "게이트웨이에 피어가 없는 집 역할 기기: 성공하고 없다고 알림" home_device
mkdir $R/planted
echo "open('$R/planted/loaded', 'w')" > $R/planted/pyroute2.py
from_planted() {
  local script=$PWD/scripts/revoke_device.py
  (cd $R/planted && ip netns exec gw python3 $script home --dir $C --config $CONF --account "") > $OUT 2>&1 && [ ! -e $R/planted/loaded ]
}
check "현재 폴더에 pyroute2.py가 있어도 읽지 않고, 설정의 파이썬(가상 환경)으로 피어를 조회함" from_planted
check "등록된 키의 피어를 찾지 못한 클라이언트(tablet): 실패로 끝남" refuses tablet
check "tablet: 원래 피어가 없다고 알려 주면 성공" revoke tablet --no-gateway-peer

# 동시에 폐기: 나중에 끝난 쪽이 먼저 지운 피어를 설정에 되살리면 안 된다.
"$PY" - $C/control.db "$(cat $R/laptop.pub)" "$(cat $R/phone.pub)" << 'EOF'
import sys
from control.store import Store
store = Store(sys.argv[1])
store.approve_device("laptop-2", "client", "fingerprint-laptop-2", sys.argv[2])
store.approve_device("phone-2", "client", "fingerprint-phone-2", sys.argv[3])
EOF
sed -i "s|^PEERS=.*|PEERS=\"$LAPTOP $PHONE\"|" $CONF
gateway_up
# 다른 실행이 잠근 동안에는 설정도 DB도 바꾸지 않고 기다린다. 잠금을 부르지 않으면 여기서 드러난다.
exec 9< $R
flock 9
both=""
for n in laptop-2 phone-2; do
  ip netns exec gw python3 scripts/revoke_device.py $n --dir $C --config $CONF --account "" > $R/$n.txt 2>&1 9<&- & both="$both $!"
done
sleep 2
waiting() { [ "$(peers_in_config)" = "$LAPTOP $PHONE" ] && ! revoked laptop-2 && ! revoked phone-2; }
check "다른 실행이 잠근 동안: 2초가 지나도 설정과 DB가 그대로" waiting
exec 9<&-
both_rc=0
for p in $both; do wait $p || both_rc=1; done
both_removed() { [ $both_rc = 0 ] && [ -z "$(peers_in_config)" ]; }
check "두 기기를 동시에 폐기: 둘 다 성공하고 설정에 아무 피어도 남지 않음" both_removed

note "합계: 통과 $pass, 실패 $failed"
echo "---- 제어 서버 폐기가 고장일 때의 출력"
cat $R/shown.txt
cp $RESULTS ".lab/results/revoke-$(date +%Y%m%dT%H%M%S).txt"
if [ $failed -ne 0 ]; then echo "---- 마지막 출력"; cat $OUT; exit 1; fi
exit 0
