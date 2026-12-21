#!/bin/bash
# STUN 응답기 설치와 갱신. 서버에 올린 저장소 사본에서 root로 실행한다. 되돌리기는 docs/stun-results.md.
# Lightsail 방화벽의 UDP 3478은 따로 연다.
set -eu
cd "$(dirname "$0")/.."
CODE=/opt/homevpn-stun
[ -f scripts/stun_responder.py ] && [ -f scripts/stun-firewall.nft ] || { echo "저장소 사본의 최상위가 아님" >&2; exit 1; }
install -d -m 0755 $CODE
install -m 0644 scripts/stun_responder.py scripts/stun-firewall.nft $CODE/
install -m 0644 scripts/homevpn-stun.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable homevpn-stun
systemctl restart homevpn-stun
sleep 2  # 시작 직후 죽는 경우도 바로는 active로 보인다
systemctl is-active homevpn-stun
