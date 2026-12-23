#!/bin/bash
# 제어 서버 설치와 코드 갱신. 서버에 올린 저장소 사본(control/, scripts/)에서 root로 실행한다.
#
#   scripts/install-control.sh                         코드·nft·유닛을 바꾸고 서비스를 다시 시작한다(갱신)
#   scripts/install-control.sh --init <서버 공인 IP 또는 도메인>   처음 한 번: 위에 더해 CA와 서버 인증서, DB를 만든다
#
# 데이터(/var/lib/homevpn-control)는 갱신 때 건드리지 않는다. --init이 만든 ca.key는 root 0600이고 서비스 계정이 읽지 못한다.
# 그 뒤 ca.key는 서버 밖으로 옮긴다(docs/ca-offline.md).
set -eu
cd "$(dirname "$0")/.."
CODE=/opt/homevpn-control
DATA=/var/lib/homevpn-control
ACCOUNT=homevpn-control

# admin init은 ca.key만 보고 재실행을 막는다. CA를 서버 밖으로 옮긴 뒤에도 기존 서버 키와 DB를 덮지 않게, 무엇도 바꾸기 전에 거부한다.
if [ "${1:-}" = --init ] && { [ -e $DATA/control.db ] || [ -e $DATA/server.key ]; }; then
  echo "이미 초기화됨: $DATA" >&2; exit 1
fi
id $ACCOUNT > /dev/null 2>&1 || useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin $ACCOUNT
install -d -m 0755 $CODE $CODE/control
# 원본이 없는 곳에서 실행해 설치된 코드만 지우는 일을 막는다.
[ -f control/server.py ] && [ -f scripts/control-firewall.nft ] && [ -f scripts/revoke_device.py ] || { echo "저장소 사본의 최상위가 아님" >&2; exit 1; }
# 저장소에서 지운 모듈이 남지 않게 비우고 다시 넣는다.
rm -f $CODE/control/*.py
install -m 0644 control/*.py $CODE/control/
install -m 0644 scripts/control-firewall.nft scripts/revoke_device.py $CODE/
install -m 0644 scripts/homevpn-control.service /etc/systemd/system/
if [ "${1:-}" = --init ]; then
  (cd $CODE && PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir $DATA init --server-name "${2:?서버 이름이 필요하다}")
  chown $ACCOUNT:$ACCOUNT $DATA $DATA/server.key $DATA/server.pem $DATA/ca.pem $DATA/control.db
fi
systemctl daemon-reload
systemctl enable homevpn-control
systemctl restart homevpn-control
sleep 2  # 시작 직후 죽는 경우도 바로는 active로 보인다
systemctl is-active homevpn-control
