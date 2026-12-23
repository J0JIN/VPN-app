#!/bin/bash
# 클라우드 출구 게이트웨이: WireGuard 종단, 터널에서 인터넷 방향 전달과 송신 주소 변환.
# 실험망(gw 네임스페이스)과 실서버에서 같은 스크립트를 쓴다. root(또는 네임스페이스 root)로 실행한다.
#
#   gateway.sh up <설정 파일>     설정은 아래 변수를 담은 셸 파일
#   gateway.sh down <설정 파일>   이 스크립트가 만든 인터페이스와 nft 표만 지우고 ip_forward를 되돌린다
#
#   WG_INTERFACE=wg0                     터널 인터페이스
#   WAN_INTERFACE=ens5                   인터넷 방향 인터페이스(서버마다 이름이 다르다)
#   TUNNEL_ADDRESS=10.66.0.1/24          게이트웨이의 터널 주소. IPv4만 준다
#   LISTEN_PORT=51820
#   PRIVATE_KEY_FILE=/etc/homevpn-gateway/private.key
#   PEERS="<클라이언트 공개키>,10.66.0.2/32 ..."
#   BLOCKED_DESTINATIONS="169.254.0.0/16 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10"
#   PYTHON=python3                       pyroute2가 있는 파이썬(wg 명령 없이 키를 설정한다)
#   STATE_DIR=/var/lib/homevpn-gateway   ip_forward 원래 값을 남기는 곳
#   EGRESS_CHECK_PORT=8080               선택. 송신 IP 확인 엔드포인트(egress_check.py)의 TCP 포트.
#                                        터널에서 터널 주소로 오는 것만 받고, 다른 인터페이스에서 터널 주소로 오면 막는다
set -eu
ACTION=${1:?사용법: gateway.sh up|down <설정 파일>}
CONFIG=${2:?사용법: gateway.sh up|down <설정 파일>}
# 슬래시가 없는 이름을 주면 bash의 `.`은 PATH에서 먼저 찾으므로 경로로 고정한다.
case $CONFIG in */*) ;; *) CONFIG=./$CONFIG ;; esac
. "$CONFIG"
TABLE=homevpn_gateway

# 이름이 같아도 WireGuard가 아닌 인터페이스(설정 실수로 바깥 인터페이스 이름을 준 경우 등)는 지우지 않는다.
wireguard_exists() { ip -d -o link show dev "$WG_INTERFACE" 2> /dev/null | grep -q " wireguard "; }

refuse_foreign_interface() {
  if ! wireguard_exists && ip link show dev "$WG_INTERFACE" > /dev/null 2>&1; then
    echo "WireGuard가 아닌 인터페이스가 같은 이름($WG_INTERFACE)으로 이미 있어 아무것도 바꾸지 않고 중단" >&2; exit 1
  fi
}

down() {
  refuse_foreign_interface
  if wireguard_exists; then ip link del "$WG_INTERFACE"; fi
  printf 'add table inet %s\ndelete table inet %s\n' $TABLE $TABLE | nft -f -
  if [ -f "$STATE_DIR/ip_forward" ]; then
    sysctl -qw net.ipv4.ip_forward="$(cat "$STATE_DIR/ip_forward")"
    rm "$STATE_DIR/ip_forward"
  fi
}

if [ "$ACTION" = down ]; then down; exit 0; fi
[ "$ACTION" = up ] || { echo "사용법: gateway.sh up|down <설정 파일>" >&2; exit 2; }
refuse_foreign_interface

mkdir -p "$STATE_DIR"
# 원래 값은 처음 올릴 때만 남긴다. 다시 올릴 때 덮으면 우리가 켠 값을 원래 값으로 착각한다.
[ -f "$STATE_DIR/ip_forward" ] || sysctl -n net.ipv4.ip_forward > "$STATE_DIR/ip_forward"

# 필터와 주소 변환을 터널보다 먼저, 전달은 맨 마지막에 켠다. 중간에 실패해도 필터 없는 전달이 남지 않는다.
blocked=$(echo $BLOCKED_DESTINATIONS | tr ' ' ',')
egress_check_rules=
if [ -n "${EGRESS_CHECK_PORT:-}" ]; then
  # 약한 호스트 모델이라 바깥 인터페이스로 터널 주소를 겨냥해 와도 받아들이므로, 터널 주소는 터널에서 온 것만 받는다.
  egress_check_rules="iifname \"$WG_INTERFACE\" ip daddr ${TUNNEL_ADDRESS%/*} tcp dport $EGRESS_CHECK_PORT accept
    iifname != \"$WG_INTERFACE\" ip daddr ${TUNNEL_ADDRESS%/*} drop"
fi
# 같은 이름의 표를 한 트랜잭션 안에서 지우고 다시 만든다. 게이트웨이 자신이 내보내는 트래픽(output)은 건드리지 않는다.
nft -f - << EOF
add table inet $TABLE
delete table inet $TABLE
table inet $TABLE {
  set blocked_destinations { type ipv4_addr; flags interval; elements = { $blocked } }
  chain input {
    type filter hook input priority 0; policy accept;
    # 터널에서 게이트웨이 자신으로는 터널 확인용 ping과 송신 IP 확인만 받는다(SSH 등 관리 포트 차단).
    iifname "$WG_INTERFACE" icmp type echo-request accept
    $egress_check_rules
    iifname "$WG_INTERFACE" drop
  }
  chain forward {
    type filter hook forward priority 0; policy accept;
    iifname "$WG_INTERFACE" meta nfproto ipv6 drop
    # 막힌 시도가 있었는지 운영 중에 볼 수 있게 센다(nft list table inet homevpn_gateway).
    iifname "$WG_INTERFACE" ip daddr @blocked_destinations counter drop
    iifname "$WG_INTERFACE" oifname "$WAN_INTERFACE" accept
    iifname "$WG_INTERFACE" drop
    oifname "$WG_INTERFACE" ct state established,related accept
    oifname "$WG_INTERFACE" drop
  }
  chain postrouting {
    # 실서버는 사설 주소 뒤에서 1:1 변환되므로 고정 주소(snat)가 아니라 masquerade를 쓴다.
    type nat hook postrouting priority 100;
    iifname "$WG_INTERFACE" oifname "$WAN_INTERFACE" masquerade
  }
}
EOF

# 인터페이스를 새로 만들어 PEERS에 있는 피어만 남긴다. 설정에서 뺀 피어(폐기한 기기)가 남으면 안 된다.
# 대가로 다시 올릴 때 연결이 잠깐 끊긴다.
if wireguard_exists; then ip link del "$WG_INTERFACE"; fi
ip link add "$WG_INTERFACE" type wireguard
# -I: 손으로 부른 사람의 현재 폴더에 있는 pyroute2.py를 root로 읽지 않게 한다.
"$PYTHON" -I - "$WG_INTERFACE" "$PRIVATE_KEY_FILE" "$LISTEN_PORT" $PEERS << 'EOF'
import sys
from pyroute2 import WireGuard
interface, key_file, port, peers = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4:]
with WireGuard() as wireguard:
    wireguard.set(interface, private_key=open(key_file).read().strip(), listen_port=port)
    for peer in peers:
        public_key, allowed = peer.split(",", 1)
        wireguard.set(interface, peer={"public_key": public_key, "allowed_ips": allowed.split(",")})
EOF
ip -4 addr add "$TUNNEL_ADDRESS" dev "$WG_INTERFACE"
# 바깥 인터페이스 MTU가 커도(VPC 점보 프레임) 인터넷 구간은 1500이므로 터널은 1420으로 고정한다.
ip link set "$WG_INTERFACE" mtu 1420 up
sysctl -qw net.ipv4.ip_forward=1
