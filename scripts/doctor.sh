#!/bin/sh
# make doctor: M0·M1 실험 환경 진단. 읽기 전용이며 호스트 설정을 바꾸지 않는다.
fail=0
ok()   { printf 'OK    %s\n' "$1"; }
warn() { printf 'WARN  %s\n' "$1"; }
bad()  { printf 'FAIL  %s\n' "$1"; fail=1; }

printf 'OS    %s\n' "$(uname -srm)"
[ -r /etc/os-release ] && . /etc/os-release && printf 'DIST  %s\n' "$PRETTY_NAME"
[ "$(uname -s)" = Linux ] || bad "Linux가 아님: lab-* 실행 불가"

# cc: 클라이언트 의존성 ring을 빌드한다.
for c in ip nft ping python3 make bash openssl unshare bc uv curl dig cargo cc; do
  if command -v "$c" >/dev/null 2>&1; then ok "명령 $c"; else bad "명령 $c 없음"; fi
done
# 실서버 검증(lab/real_exit.sh, lab/real_control.sh)에만 쓴다. lab-* 실행에는 필요 없다.
if command -v slirp4netns >/dev/null 2>&1; then ok "명령 slirp4netns(실서버 검증용)"
else warn "slirp4netns 없음: 실서버 검증(lab/real_exit.sh, lab/real_control.sh)만 실행할 수 없다"; fi
command -v python3 >/dev/null 2>&1 && printf 'VER   %s\n' "$(python3 --version 2>&1)"

# 실험망은 사용자 네임스페이스 안에 만들므로 root가 필요 없다.
if unshare -rnmpf --mount-proc true 2>/dev/null; then ok "비특권 사용자 네임스페이스(격리망)"
else bad "비특권 사용자 네임스페이스 불가: user.max_user_namespaces 확인"; fi

if [ -d /sys/module/wireguard ] || modinfo wireguard >/dev/null 2>&1; then
  ok "WireGuard 커널 모듈"
else
  bad "WireGuard 커널 모듈 없음"
fi

if [ -x .venv/bin/python ] && .venv/bin/python -c 'import aioice, pyroute2' 2>/dev/null; then
  ok "Python 가상환경(aioice, pyroute2)"
else
  warn "가상환경 없음: make lab-* 첫 실행 때 uv sync로 설치한다(인터넷 필요)"
fi

[ "$fail" = 0 ] && echo "결과: lab 실행 가능" || echo "결과: FAIL 항목 해결 필요"
exit "$fail"
