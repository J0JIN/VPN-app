#!/bin/bash
# 제어 서버 설치와 코드 갱신. 서버에 올린 저장소 사본(control/, scripts/)에서 root로 실행한다.
#
#   scripts/install-control.sh                         코드·nft·유닛을 바꾸고 서비스를 다시 시작한다(갱신)
#   scripts/install-control.sh --init <서버 공인 IP 또는 도메인>   처음 한 번: 위에 더해 CA와 서버 인증서, DB를 만든다
#
# 데이터(/var/lib/homevpn-control)는 갱신 때 건드리지 않는다. ca.key는 root 0600으로 남겨 서비스 계정이 읽지 못한다.
set -eu
cd "$(dirname "$0")/.."
CODE=/opt/homevpn-control
DATA=/var/lib/homevpn-control
ACCOUNT=homevpn-control

id $ACCOUNT > /dev/null 2>&1 || useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin $ACCOUNT
install -d -m 0755 $CODE $CODE/control
# 저장소에서 지운 모듈이 남지 않게 비우고 다시 넣는다.
rm -f $CODE/control/*.py
install -m 0644 control/*.py $CODE/control/
install -m 0644 scripts/control-firewall.nft $CODE/
install -m 0644 scripts/homevpn-control.service /etc/systemd/system/
if [ "${1:-}" = --init ]; then
  (cd $CODE && PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir $DATA init --server-name "${2:?서버 이름이 필요하다}")
  chown $ACCOUNT:$ACCOUNT $DATA $DATA/server.key $DATA/server.pem $DATA/ca.pem $DATA/control.db
fi
systemctl daemon-reload
systemctl enable homevpn-control
systemctl restart homevpn-control
systemctl is-active homevpn-control
