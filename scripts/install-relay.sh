#!/bin/bash
# 집 중계 서버 설치·갱신과 제거. 제어 서버가 설치된 서버에서, 올린 저장소 사본의 최상위에서 root로 실행한다.
# 제어 서버가 한 번 다시 시작된다. Lightsail 방화벽의 UDP 3479는 따로 연다.
#
#   scripts/install-relay.sh <서버 공인 IPv4> <homevpn 바이너리>
#   scripts/install-relay.sh --remove    중계를 끈다. 이번 달 사용량(/var/lib/homevpn-relay)은 남긴다
set -eu
cd "$(dirname "$0")/.."
CODE=/opt/homevpn-relay
STATE=/var/lib/homevpn-relay
CONFIG=/etc/homevpn-relay.conf
TMPFILES=/etc/tmpfiles.d/homevpn-relay.conf
DROP_IN=/etc/systemd/system/homevpn-control.service.d/relay.conf
UNIT=/etc/systemd/system/homevpn-relay.service
ACCOUNT=homevpn-relay

if [ "${1:-}" = --remove ]; then
  systemctl disable --now homevpn-relay 2> /dev/null || true
  rm -f $DROP_IN $UNIT $TMPFILES $CONFIG
  systemctl daemon-reload
  systemctl restart homevpn-control
  rm -rf $CODE /run/homevpn-relay
  sleep 2
  systemctl is-active homevpn-control
  exit 0
fi

ADDRESS=${1:?서버 공인 IPv4가 필요하다}
BINARY=${2:?homevpn 바이너리가 필요하다}
# 무엇도 바꾸기 전에 확인한다.
[ -f scripts/homevpn-relay.service ] && [ -f scripts/homevpn-control-relay.conf ] || { echo "저장소 사본의 최상위가 아님" >&2; exit 1; }
python3 -c 'import ipaddress, sys; ipaddress.IPv4Address(sys.argv[1])' "$ADDRESS" 2> /dev/null || { echo "IPv4가 아님: $ADDRESS" >&2; exit 1; }
trial=$(mktemp -d)
trap 'rm -rf "$trial"' EXIT
"$BINARY" relay init "$trial/usage.json" || { echo "이 서버에서 실행되지 않거나 relay가 없는 바이너리: $BINARY" >&2; exit 1; }
grep -q relay-usage /opt/homevpn-control/control/server.py 2> /dev/null || { echo "제어 서버가 없거나 중계를 모르는 판: 먼저 scripts/install-control.sh" >&2; exit 1; }

id $ACCOUNT > /dev/null 2>&1 || useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin $ACCOUNT
install -d -m 0755 $CODE $(dirname $DROP_IN)
install -m 0755 "$BINARY" $CODE/homevpn.new
mv $CODE/homevpn.new $CODE/homevpn  # 실행 중인 파일은 덮어쓸 수 없으므로 바꿔 치운다
echo "RELAY=$ADDRESS:3479" > $CONFIG
install -m 0644 scripts/homevpn-relay.tmpfiles $TMPFILES
systemd-tmpfiles --create $TMPFILES
install -d -m 0750 -o $ACCOUNT -g $ACCOUNT $STATE
# 있는 사용량은 건드리지 않는다. 없을 때만 0부터 시작한다.
[ -e $STATE/usage.json ] || { $CODE/homevpn relay init $STATE/usage.json; chown $ACCOUNT:$ACCOUNT $STATE/usage.json; }
install -m 0644 scripts/homevpn-control-relay.conf $DROP_IN
install -m 0644 scripts/homevpn-relay.service $UNIT
systemctl daemon-reload
systemctl restart homevpn-control
systemctl enable homevpn-relay
systemctl restart homevpn-relay
sleep 2  # 시작 직후 죽는 경우도 바로는 active로 보인다
# is-active에 둘을 함께 주면 하나만 살아 있어도 성공이다.
for unit in homevpn-control homevpn-relay; do
  systemctl is-active $unit || { echo "시작 실패: journalctl -u $unit -n 50" >&2; exit 1; }
done
