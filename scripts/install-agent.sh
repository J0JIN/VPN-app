#!/bin/bash
# Home Agent 설치·갱신과 제거. 집 PC의 저장소 사본 최상위에서 root로 실행한다. 설명은 docs/home-agent-install.md.
# 바이너리는 먼저 사용자 계정으로 빌드한다: (cd client && cargo build --release --locked)
#
#   sudo bash scripts/install-agent.sh            설치·갱신. 서비스를 시작만 하고(자동 시작은 켜지 않음) 10분 뒤 자동 되돌림을 예약한다
#   sudo bash scripts/install-agent.sh --confirm  확인을 마친 뒤: 되돌림을 취소하고 자동 시작을 켠다
#   sudo bash scripts/install-agent.sh --remove   서비스와 설치한 파일을 지운다. 설정과 키(/etc/homevpn)는 남긴다
#
# 자동 되돌림: 원격(SSH)으로 설치하다 접속을 잃어도 정해진 시간 뒤 Agent를 멈춘다. 확인 전에는 자동 시작을 켜지 않으므로
# 그 사이 재부팅해도 Agent는 뜨지 않는다. Agent가 멈추면 nft 표, 인터페이스, ip_forward가 설치 전으로 돌아간다.
set -eu
cd "$(dirname "$0")/.."
BIN=/usr/local/bin/homevpn
UNIT=/etc/systemd/system/homevpn-agent.service
CONFIG=/etc/homevpn/agent.json
STATE=/var/lib/homevpn-agent
# firewalld의 trusted 영역에 넣은 인터페이스 이름. 설정이 바뀌어도 넣은 것을 정확히 뺀다.
TRUSTED=/etc/homevpn/firewalld-trusted-interface
REVERT=homevpn-agent-revert
REVERT_MINUTES=10

[ -f scripts/homevpn-agent.service ] && [ -f client/Cargo.toml ] || { echo "저장소 사본의 최상위가 아님" >&2; exit 1; }
cancel_revert() {
  systemctl stop $REVERT.timer 2> /dev/null || true
  systemctl reset-failed $REVERT.timer $REVERT.service 2> /dev/null || true
}
firewalld_installed() { command -v firewall-cmd > /dev/null; }
# --reload는 쓰지 않는다. 영구 설정에 없는 실행 중 규칙(다른 포트의 SSH 등)까지 지운다.
# firewalld가 꺼져 있으면 영구 설정만 바꾼다(켜질 때 적용된다).
firewalld_trust() { # firewalld_trust add|remove <인터페이스>
  if systemctl is-active --quiet firewalld; then
    firewall-cmd --quiet --zone=trusted --$1-interface="$2" &&
      firewall-cmd --quiet --permanent --zone=trusted --$1-interface="$2"
  else
    firewall-offline-cmd --quiet --zone=trusted --$1-interface="$2"
  fi
}
permanent_zone_of() {
  if systemctl is-active --quiet firewalld; then firewall-cmd --permanent --get-zone-of-interface="$1"
  else firewall-offline-cmd --get-zone-of-interface="$1"; fi 2> /dev/null || true
}
untrust_previous() {
  if [ -s $TRUSTED ] && firewalld_installed; then
    firewalld_trust remove "$(cat $TRUSTED)" || { echo "firewalld에서 $(cat $TRUSTED) 빼기 실패: 손으로 확인" >&2; return 0; }
  fi
  rm -f $TRUSTED
}

case "${1:-}" in
--confirm)
  systemctl is-active --quiet homevpn-agent || { echo "homevpn-agent가 돌고 있지 않음: 확인 목록부터" >&2; exit 1; }
  cancel_revert
  systemctl enable homevpn-agent
  echo "되돌림을 취소하고 자동 시작을 켰다."
  exit 0
  ;;
--remove)
  cancel_revert
  # 멈추면 Agent가(이미 죽어 있었으면 ExecStopPost가) 표, 인터페이스, ip_forward를 되돌린다.
  systemctl disable --now homevpn-agent 2> /dev/null || true
  if nft list table inet homevpn_agent > /dev/null 2>&1 || [ -e $STATE/ip_forward.original ] || [ -e $STATE/interface.created ]; then
    echo "정리가 끝나지 않음: docs/home-agent-install.md의 '손으로 정리'를 한 뒤 다시 실행" >&2; exit 1
  fi
  untrust_previous
  rm -f $UNIT /etc/modules-load.d/homevpn.conf $BIN
  systemctl daemon-reload
  rm -rf $STATE
  echo "제거함. 설정과 키(/etc/homevpn)는 남겼다. 필요 없으면 직접 지운다."
  exit 0
  ;;
"") ;;
*) echo "알 수 없는 인자: $1" >&2; exit 2 ;;
esac

[ -x client/target/release/homevpn ] || { echo "client/target/release/homevpn이 없음: 먼저 빌드할 것" >&2; exit 1; }
install -d -m 0700 /etc/homevpn
install -m 0600 scripts/agent.json.example $CONFIG.example
[ -e $CONFIG ] || { echo "설정이 없음: $CONFIG.example을 $CONFIG로 복사해 채운 뒤 다시 실행" >&2; exit 1; }
# 유닛의 root는 CAP_NET_ADMIN 말고는 권한이 없어 다른 사용자 소유의 0600 파일을 못 읽는다.
chown -R root:root /etc/homevpn
chmod -R go-rwx /etc/homevpn
# 시스템을 바꾸기 전에 설정, 키, 인증서, 인터페이스 이름을 확인한다.
trap 'rm -f $BIN.new' EXIT
install -m 0755 client/target/release/homevpn $BIN.new
interface=$(HOMEVPN_AGENT_CONFIG=$CONFIG $BIN.new agent check)
mv $BIN.new $BIN
# 유닛은 커널 모듈을 올릴 권한이 없으므로(ProtectKernelModules) 여기서 올리고 부팅 때도 올리게 한다.
modprobe wireguard
echo wireguard > /etc/modules-load.d/homevpn.conf
install -m 0644 scripts/homevpn-agent.service $UNIT
systemctl daemon-reload
if [ "$(cat $TRUSTED 2> /dev/null)" != "$interface" ]; then untrust_previous; fi
if firewalld_installed; then
  # 다른 영역에 이미 묶인 이름이면 실패한다. 서비스를 켜기 전에 멈춘다.
  firewalld_trust add "$interface" || [ "$(permanent_zone_of "$interface")" = trusted ] || {
    firewalld_trust remove "$interface" || true  # 실행 중 설정에만 들어간 것을 남기지 않는다
    echo "firewalld: $interface를 trusted 영역에 넣지 못함(다른 영역에 묶였는지 확인)" >&2; exit 1; }
  echo "$interface" > $TRUSTED
  echo "firewalld: $interface를 trusted 영역에 넣음"
fi
cancel_revert
systemctl disable homevpn-agent 2> /dev/null || true
systemd-run --quiet --collect --unit=$REVERT --on-active=${REVERT_MINUTES}min /bin/systemctl stop homevpn-agent
echo "${REVERT_MINUTES}분 뒤 Agent를 멈춘다. 새 SSH 접속과 확인 목록을 마친 뒤: sudo bash scripts/install-agent.sh --confirm"
systemctl restart homevpn-agent
sleep 3  # 시작 직후 죽는 경우도 바로는 active로 보인다
systemctl is-active homevpn-agent || { echo "시작 실패: journalctl -u homevpn-agent -n 50" >&2; exit 1; }
