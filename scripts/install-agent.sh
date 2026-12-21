#!/bin/bash
# Home Agent 설치·갱신과 제거. 집 PC의 저장소 사본 최상위에서 root로 실행한다. 설명은 docs/home-agent-install.md.
# 바이너리는 먼저 사용자 계정으로 빌드한다: (cd client && cargo build --release --locked)
#
#   sudo scripts/install-agent.sh              설치·갱신. 서비스를 다시 시작하고 10분 뒤 자동 되돌림을 예약한다
#   sudo scripts/install-agent.sh --no-revert  자동 되돌림 없이(설치 뒤 확인을 이미 마친 갱신)
#   sudo scripts/install-agent.sh --remove     서비스와 설치한 파일을 지운다. 설정과 키(/etc/homevpn)는 남긴다
#
# 자동 되돌림: 원격(SSH)으로 설치하다 접속을 잃어도 정해진 시간 뒤 Agent를 멈추고 자동 시작을 끈다.
# Agent가 멈추면 nft 표, 인터페이스, ip_forward가 설치 전으로 돌아간다. 확인을 마치면 타이머를 취소한다.
set -eu
cd "$(dirname "$0")/.."
BIN=/usr/local/bin/homevpn
UNIT=/etc/systemd/system/homevpn-agent.service
CONFIG=/etc/homevpn/agent.json
REVERT=homevpn-agent-revert
REVERT_MINUTES=10

[ -f scripts/homevpn-agent.service ] && [ -f client/Cargo.toml ] || { echo "저장소 사본의 최상위가 아님" >&2; exit 1; }
# firewalld가 있으면 터널 인터페이스를 trusted 영역에 넣는다. 그렇지 않으면 firewalld가 터널에서 오는 진단 포트 연결과
# 전달을 거부한다. 패킷은 모든 nft 표가 받아야 지나가므로, 범위 제한은 Agent의 표(inet homevpn_agent)가 그대로 한다.
tunnel_interface() { sed -n 's/.*"interface": *"\([A-Za-z0-9_.-]*\)".*/\1/p' $CONFIG; }
firewalld_active() { systemctl is-active --quiet firewalld; }
cancel_revert() {
  systemctl stop $REVERT.timer 2> /dev/null || true
  systemctl reset-failed $REVERT.timer $REVERT.service 2> /dev/null || true
}

if [ "${1:-}" = --remove ]; then
  cancel_revert
  # 멈추면 Agent가(이미 죽어 있었으면 ExecStopPost가) 표, 인터페이스, ip_forward를 되돌린다.
  systemctl disable --now homevpn-agent 2> /dev/null || true
  if firewalld_active && [ -e $CONFIG ] && [ -n "$(tunnel_interface)" ]; then
    firewall-cmd --quiet --permanent --zone=trusted --remove-interface="$(tunnel_interface)" || true
    firewall-cmd --quiet --reload
  fi
  rm -f $UNIT /etc/modules-load.d/homevpn.conf $BIN
  systemctl daemon-reload
  rm -rf /var/lib/homevpn-agent
  echo "제거함. 설정과 키(/etc/homevpn)는 남겼다. 필요 없으면 직접 지운다."
  exit 0
fi

[ -x client/target/release/homevpn ] || { echo "client/target/release/homevpn이 없음: 먼저 빌드할 것" >&2; exit 1; }
# 유닛은 커널 모듈을 올릴 권한이 없으므로(ProtectKernelModules) 여기서 올리고 부팅 때도 올리게 한다.
modprobe wireguard
echo wireguard > /etc/modules-load.d/homevpn.conf
install -m 0755 client/target/release/homevpn $BIN
install -m 0644 scripts/homevpn-agent.service $UNIT
install -d -m 0700 /etc/homevpn
install -m 0600 scripts/agent.json.example /etc/homevpn/agent.json.example
systemctl daemon-reload
if [ ! -e $CONFIG ]; then
  echo "설정이 없음: /etc/homevpn/agent.json.example을 $CONFIG로 복사해 채운 뒤 다시 실행" >&2; exit 1
fi
HOMEVPN_AGENT_CONFIG=$CONFIG $BIN agent check
if firewalld_active; then
  firewall-cmd --quiet --permanent --zone=trusted --add-interface="$(tunnel_interface)"
  firewall-cmd --quiet --reload
  echo "firewalld: $(tunnel_interface)를 trusted 영역에 넣음"
fi
systemctl enable homevpn-agent
cancel_revert
if [ "${1:-}" != --no-revert ]; then
  systemd-run --quiet --collect --unit=$REVERT --on-active=${REVERT_MINUTES}min /bin/systemctl disable --now homevpn-agent
  echo "${REVERT_MINUTES}분 뒤 Agent를 멈추고 자동 시작을 끈다. 새 SSH 접속과 확인 목록을 마친 뒤 취소: sudo systemctl stop $REVERT.timer"
fi
systemctl restart homevpn-agent
sleep 3  # 시작 직후 죽는 경우도 바로는 active로 보인다
systemctl is-active homevpn-agent
