#!/bin/bash
# M2 8항: 임시 EC2에서 실제 집 출구(`homevpn connect <집 이름> --path direct`)를 검증한다.
#
# 클라이언트는 이름 없는 네임스페이스(네트워크, 마운트, PID) 안에서만 돈다. 그 안의 eth0를 veth로 호스트에 잇고 호스트가 MASQUERADE한다.
# 기본 경로와 DNS는 네임스페이스 안에서만 바뀌므로 호스트의 SSH는 끊기지 않는다.
#
#   sudo HV_CONFIG=<클라이언트 설정 JSON> HV_HOME_IP=<집 공인 IPv4> HV_HOME_BLOCKED="<공유기 IP>:80 <집 PC LAN IP>:22" \
#     bash lab/real_home.sh --disposable-host <이 서버의 hostname>
#   --wait-revoke 를 더하면 연결한 뒤 사람이 제어 서버에서 이 기기를 폐기하기를 기다려 BLOCKED와 누수 0만 본다(맨 마지막에 한 번).
#   --cleanup 을 더하면 이 스크립트가 SIGKILL로 죽은 뒤 호스트에 남은 것을 되돌린다.
#   HV_EXIT(기본 home): 설정의 homes 이름. HV_CHECK: 접속자의 주소를 돌려주는 HTTP의 IPv4:포트(기본 checkip.amazonaws.com).
#
# 호스트에서 바꾸는 것: net.ipv4.ip_forward, nft 표 `ip hv_real_home`, veth `hvreal0`. 정상 종료, 실패, INT·TERM·HUP에서 되돌리고 전후를 비교한다.
# **임시 EC2 전용이다.** EC2가 아니거나, hostname을 정확히 주지 않거나, HomeVPN이 설치된 서버면 거부한다.
# 실제 주소는 환경 변수와 설정 파일로만 받는다. 결과(.lab/results, 커밋하지 않음)에는 주소가 들어간다.
#
# `make lab-real-home`은 격리 실험망에서 이 스크립트의 흐름과 판정을 확인한다(파일 끝의 rehearse). HV_PART=full|signals|revoke면 그 부분만 한다.
set -u

LINK=hvreal0
TABLE=hv_real_home
RUN=/run/hv-real-home
WORK=$RUN/work  # 네임스페이스 안에서만 보이는 tmpfs. 시험 파일은 네임스페이스와 함께 사라진다
HOST_SIDE=10.77.0.1
CLIENT_SIDE=10.77.0.2

note() { echo "      $*" | tee -a "$RESULTS"; }
check() { # check <설명> <명령...>
  local verdict=FAIL
  if "${@:2}" > /dev/null 2>&1; then verdict=PASS; pass=$((pass + 1)); else failed=$((failed + 1)); fi
  echo "$verdict  $1" | tee -a "$RESULTS"
}
fails() { ! "$@"; }
wait_for() { # wait_for <초> <명령...>
  local until=$((SECONDS + $1))
  while [ $SECONDS -lt $until ]; do "${@:2}" > /dev/null 2>&1 && return 0; sleep 0.2; done
  "${@:2}" > /dev/null 2>&1
}
# 실제 root가 아닌 사용자 네임스페이스(실험망) 안인가. 그 안에서는 진짜 호스트의 네트워크를 바꿀 권한이 없다.
in_lab() { local outside; read -r _ outside _ < /proc/self/uid_map; [ "$outside" != 0 ]; }

# ---- 호스트 쪽 ----
host_snapshot() { # 다른 프로그램의 카운터 값은 빼고(-s) 비교한다
  sysctl net.ipv4.ip_forward
  ip -4 rule; ip -4 route show table all; ip -o link show | awk '{print $2}'
  nft -s list ruleset
  readlink /etc/resolv.conf; cat /etc/resolv.conf
}
ssh_sessions() { ss -Htn state established 'sport = :22' | awk '{print $4}' | sort; }

restore_host() { # 이 스크립트가 바꾼 것만 되돌린다. 바꾸기 전에 남긴 표시가 있는 것만 건드린다
  local rc=0
  if [ -e $RUN/link ]; then
    ip link del $LINK 2> /dev/null
    wait_for 5 fails ip link show $LINK || rc=1
  fi
  if [ -e $RUN/table ] && nft list table ip $TABLE > /dev/null 2>&1; then nft delete table ip $TABLE || rc=1; fi
  if [ -s $RUN/ip_forward ]; then sysctl -qw net.ipv4.ip_forward="$(cat $RUN/ip_forward)" || rc=1; fi
  if [ -s $RUN/host-before ]; then
    host_snapshot > $RUN/host-after 2> /dev/null
    diff $RUN/host-before $RUN/host-after || rc=1
  fi
  if [ $rc != 0 ]; then
    echo "호스트가 시작 전과 다름(위 diff). 원래 값은 $RUN에 있다" >&2
    return 1
  fi
  # 이 스크립트가 만드는 이름만 하나씩 지운다. 모르는 파일이 있으면 rmdir이 실패해 남는다.
  rm -f /run/hv-real-home/link /run/hv-real-home/table /run/hv-real-home/ready /run/hv-real-home/ip_forward
  rm -f /run/hv-real-home/host-before /run/hv-real-home/host-after /run/hv-real-home/ssh-before /run/hv-real-home/lock
  if [ -d /run/hv-real-home/work ]; then rmdir /run/hv-real-home/work || return 1; fi
  rmdir /run/hv-real-home || return 1
  echo "호스트: 시작 전과 같음"
}

finish() {
  local rc=$?
  trap '' INT TERM HUP
  trap - EXIT
  if [ -n "${inner:-}" ]; then kill -KILL "$inner" 2> /dev/null; wait "$inner" 2> /dev/null; fi
  restore_host || rc=1
  exit $rc
}

refuse() { echo "거부: $*" >&2; exit 2; }

host_main() {
  local name='' cleanup='' command wan host_ip resolver rc ipv4='[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+'
  MODE=full
  while [ $# -gt 0 ]; do
    case $1 in
    --disposable-host) name=${2:-}; shift $(($# > 1 ? 2 : 1)) ;;
    --wait-revoke) MODE=revoke; shift ;;
    --cleanup) cleanup=1; shift ;;
    *) refuse "알 수 없는 인자 $1" ;;
    esac
  done
  if ! in_lab; then
    grep -qs '^Amazon EC2$' /sys/class/dmi/id/sys_vendor || refuse "EC2가 아님"
    # 서울 서버도 EC2로 보인다. HomeVPN이 설치된 서버에서는 돌리지 않는다.
    ! compgen -G '/etc/systemd/system/homevpn*' > /dev/null || refuse "HomeVPN 유닛이 설치된 서버"
  fi
  [ -n "$name" ] && [ "$name" = "$(hostname)" ] || refuse "--disposable-host에 이 서버의 hostname을 정확히 줄 것(임시 EC2 전용)"
  [ "$(id -u)" = 0 ] || refuse "root로 실행할 것"
  if [ -n "$cleanup" ]; then
    [ -d $RUN ] || { echo "남은 것 없음"; exit 0; }
    # 잠금은 도는 스크립트가 쥐고 있다. 도는 중에 정리하면 그 스크립트의 규칙을 지운다.
    exec 9> $RUN/lock
    flock -n 9 || refuse "이 스크립트가 돌고 있음"
    restore_host
    exit
  fi
  for name in HV_CONFIG HV_HOME_IP HV_HOME_BLOCKED; do [ -n "${!name:-}" ] || refuse "환경 변수 $name이 필요함"; done
  [[ $HV_HOME_IP =~ ^$ipv4$ ]] || refuse "HV_HOME_IP가 IPv4 주소가 아님"
  [[ $HV_HOME_BLOCKED =~ ^$ipv4:[0-9]+(\ $ipv4:[0-9]+)*$ ]] || refuse "HV_HOME_BLOCKED는 IPv4:포트를 빈칸 하나로 이어 쓸 것"
  for command in curl dig flock ip nft ping pgrep python3 setpriv ss sysctl unshare; do
    command -v $command > /dev/null || refuse "$command 명령이 없음"
  done
  BIN=${HV_BIN:-$PWD/client/target/release/homevpn}
  [ -x "$BIN" ] || refuse "실행 파일이 없음: $BIN"
  [ ! -e $RUN ] || refuse "$RUN이 남아 있음: --cleanup 먼저"
  ! ip link show $LINK > /dev/null 2>&1 || refuse "인터페이스 $LINK가 이미 있음"
  ! nft list table ip $TABLE > /dev/null 2>&1 || refuse "nft 표 ip $TABLE가 이미 있음"

  mkdir -p .lab/results
  mkdir -m 700 $RUN || exit 1
  exec 9> $RUN/lock
  flock -n 9 || exit 1
  trap finish EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  trap 'exit 129' HUP
  mkdir $WORK || exit 1
  RESULTS=$PWD/.lab/results/real-home-$MODE-$(date +%Y%m%dT%H%M%S).txt
  pass=0 failed=0
  host_snapshot > $RUN/host-before 2> /dev/null
  ssh_sessions > $RUN/ssh-before

  if [ -z "${HV_CHECK:-}" ]; then HV_CHECK=$(dig +short checkip.amazonaws.com A | grep -E '^[0-9.]+$' | head -1):80; fi
  wan=$(ip -4 route show default | awk '{print $5; exit}')
  host_ip=$(curl -s -m 5 "http://$HV_CHECK/")
  # systemd-resolved를 쓰면 /etc/resolv.conf는 루프백이다. 네임스페이스에서는 실제 서버로 바로 묻는다.
  resolver=$(cat /run/systemd/resolve/resolv.conf /etc/resolv.conf 2> /dev/null |
    awk '$1 == "nameserver" && $2 ~ /^[0-9.]+$/ && $2 !~ /^127\./ {print $2; exit}')
  if [ -z "$wan" ] || [ -z "$host_ip" ] || [ -z "$resolver" ]; then
    echo "기본 경로, 확인 서비스, DNS 서버 중 하나를 알 수 없음" >&2; exit 1
  fi

  # pdeathsig: 이 스크립트가 SIGKILL로 죽어도 네임스페이스와 그 안의 프로세스, veth가 함께 사라진다.
  HV_STAGE=$MODE HV_CHECK=$HV_CHECK HV_HOST_IP=$host_ip HV_RESOLVER=$resolver HV_BIN=$BIN HV_RESULTS=$RESULTS \
    setpriv --pdeathsig KILL unshare -mnpf --mount-proc --propagation private --kill-child bash "$SELF" 9>&- &
  inner=$!
  wait_for 5 pgrep -P $inner || exit 1
  sysctl -n net.ipv4.ip_forward > $RUN/ip_forward || exit 1
  touch $RUN/link $RUN/table
  ip link add $LINK type veth peer name eth0 netns "$(pgrep -P $inner)" || exit 1
  ip addr add $HOST_SIDE/30 dev $LINK && ip -6 addr add fd77::1/64 dev $LINK nodad && ip link set $LINK up || exit 1
  nft -f - << EOF || exit 1
table ip $TABLE {
  chain postrouting { type nat hook postrouting priority 100; ip saddr $CLIENT_SIDE oifname "$wan" masquerade; }
}
EOF
  sysctl -qw net.ipv4.ip_forward=1 && touch $RUN/ready || exit 1
  wait $inner
  rc=$?
  inner=
  if [ -s $RUN/ssh-before ]; then
    check "호스트: 시작할 때의 SSH 연결이 모두 살아 있음" test -z "$(ssh_sessions | comm -23 $RUN/ssh-before -)"
  elif ! in_lab; then
    check "호스트: 시작할 때 22번 포트의 SSH 연결이 있어야 유지를 판정할 수 있음" false
  fi
  if [ $rc != 0 ] || [ $failed != 0 ]; then exit 1; fi
  exit 0
}

# ---- 네임스페이스 안 ----
hv() { env HOMEVPN_CONFIG=$WORK/config.json "$BIN" "$@" 2>> $WORK/cli.log; }
field() { python3 -c 'import json, sys; s = json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$1" "$2" 2> /dev/null; }
status_is() { # status_is <상태> <출구|None>
  hv status --json > $WORK/status-last.json
  [ "$(field $WORK/status-last.json 's["state"] + " " + str(s["exit"])')" = "$1 $2" ]
}
egress() { curl -s -m "${1:-5}" "http://$HV_CHECK/"; }
# 시스템 resolver로 물어 DNS 서버가 본 질의 출발지를 얻는다. 실험망의 DNS는 출발지를 로그에 남긴다.
dns_seen_source() {
  if in_lab; then dig +short +time=1 +tries=1 check.lab > /dev/null; awk 'END {print $1}' "$HV_DNS_LOG"
  else dig +short +time=2 +tries=1 whoami.cloudflare TXT CH | tr -d '"'; fi
}
# 터널로 TCP를 맺어 본 결과: open, timeout(버려짐), refused 등. 집 공인 주소는 정책 규칙이 터널 밖으로 보내므로 hv0에 묶는다.
tunnel_tcp() { # tunnel_tcp <IPv4:포트>
  python3 - "${1%:*}" "${1#*:}" << 'PY'
import socket, sys
with socket.socket() as sock:
    sock.settimeout(2)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, b"hv0")
    try:
        sock.connect((sys.argv[1], int(sys.argv[2])))
        print("open")
    except socket.timeout:
        print("timeout")
    except OSError as error:
        print(error)
PY
}
snapshot() { ip -4 rule; ip -4 route show table all; ip -6 route; ip -o link show; ip -o -4 addr show; nft list ruleset; cat /etc/resolv.conf; }
same_as_before() {
  snapshot > $WORK/snap-after
  diff $WORK/snap-before $WORK/snap-after > $WORK/diff && return
  head -6 $WORK/diff | while read -r line; do echo "      diff: $line" >> "$RESULTS"; done
  return 1
}
disconnected() { # 방금 부른 disconnect의 종료 코드를 받는다
  [ "$1" = 0 ] && same_as_before
}

capture_start() { # 이름은 한 번씩만 쓴다
  python3 lab/exit_servers.py capture eth0 $WORK/$1.capture $WORK/$1.ready 2> $WORK/$1.capture.log &
  capture_pid=$!
  wait_for 5 test -f $WORK/$1.ready
}
capture_stop() { kill -TERM $capture_pid && wait $capture_pid && [ -f $WORK/$1.ready ] && touch $WORK/$1.ok; }
literal() { echo "${1//./\\.}"; }
# 아래 셋은 캡처에서 나가면 안 되는 패킷을 고른다.
# 연결 시도: 제어 서버 TCP, 그리고 STUN에 물은 소켓(ICE)이 STUN 서버, 집 공인 주소, 집의 사설 후보로 보내는 UDP만 된다.
outside_connect() {
  local port source private='10\.[0-9.]+|192\.168\.[0-9.]+|172\.(1[6-9]|2[0-9]|3[01])\.[0-9.]+'
  source=$(literal $CLIENT_SIDE)
  port=$(awk -v ip="$STUN_IP" -v port="$STUN_PORT" '$2 == "udp" && $5 == ip && $6 == port {print $4; exit}' $WORK/$1.capture)
  port=${port:-none}
  # 차단표를 건 뒤 처음 나가는 것이 STUN이다. 그 앞에서는 연결 전의 흔적 둘만 뺀다: 확인 서비스와의 TCP 종료 패킷, 지난 연결의 상대(집)에게 보내는 ICMP.
  # STUN이 없으면 아무것도 빼지 않는다.
  awk -v ip="$STUN_IP" -v port="$STUN_PORT" -v check="${HV_CHECK%:*}" -v check_port="${HV_CHECK#*:}" -v home="$HV_HOME_IP" '
    $2 == "udp" && $5 == ip && $6 == port {seen = 1}
    !seen && (($2 == "tcp" && $5 == check && $6 == check_port) || ($2 == "icmp" && $5 == home)) {held[++n] = $0; next}
    {print}
    END {if (!seen) for (i = 1; i <= n; i++) print held[i]}' $WORK/$1.capture | grep -Ev -e '^arp$' -e "^ipv4 tcp $source [0-9]+ $(literal "$CONTROL_IP") $CONTROL_PORT\$" \
    -e "^ipv4 udp $source $port $(literal "$STUN_IP") $STUN_PORT\$" \
    -e "^ipv4 udp $source $port ($(literal "$HV_HOME_IP")|$private) [0-9]+\$"
}
# 연결 뒤: ICE가 고른 상대 주소와 포트로 가는 UDP만 된다.
outside_tunnel() {
  grep -Ev -e '^arp$' -e "^ipv4 udp $(literal $CLIENT_SIDE) [0-9]+ $(literal "${selected%:*}") ${selected#*:}\$" $WORK/$1.capture
}
# 연결 프로세스가 죽은 뒤: 아무것도 나가면 안 된다.
outside_dead() { grep -v '^arp$' $WORK/$1.capture; }
no_leak() { [ -f $WORK/$1.ok ] && [ -z "$($2 $1)" ]; }
report_capture() { # report_capture <이름> <고르는 함수>
  note "$1 캡처: 나간 패킷 $(wc -l < $WORK/$1.capture)개, 허용 밖 $($2 $1 | wc -l)개"
  $2 $1 | sort | uniq -c | head -5 | while read -r line; do note "  $line"; done
}
# 새면 안 되는 시도. 보통 앱의 트래픽, veth 상대(LAN 역할)로 가는 것, 바깥 인터페이스에 강제로 묶은 것. 판정은 캡처로 한다.
attempt_traffic() {
  egress 2; dns_seen_source; dig +time=1 +tries=1 @$HOST_SIDE example.com
  python3 - "${HV_CHECK%:*}" "${HV_CHECK#*:}" "$HV_RESOLVER" << 'PY'
import socket, sys
def attempt(family, kind, address):
    with socket.socket(family, kind) as sock:
        sock.settimeout(1)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, b"eth0")
        try:
            sock.connect(address)
            sock.send(b"x")
        except OSError:
            pass
attempt(socket.AF_INET, socket.SOCK_STREAM, (sys.argv[1], int(sys.argv[2])))
attempt(socket.AF_INET, socket.SOCK_DGRAM, (sys.argv[3], 53))
attempt(socket.AF_INET6, socket.SOCK_DGRAM, ("fd77::1", 53))
PY
} > /dev/null 2>&1
probe() { capture_start $1; attempt_traffic; capture_stop $1; }
# 네 종류의 누수가 모두 골라졌는가: 확인 서비스 TCP, 바깥 DNS, LAN, IPv6
all_kinds() {
  [ "$($2 $1 | awk -v check="${HV_CHECK%:*}" -v dns="$HV_RESOLVER" -v lan=$HOST_SIDE '
    $2 == "tcp" && $5 == check {tcp = 1} $2 == "udp" && $5 == dns {name = 1} $2 == "udp" && $5 == lan {local = 1} $1 == "ipv6" {six = 1}
    END {print tcp + name + local + six}')" = 4 ]
}

connect_home() { # connect_home <캡처 이름>: 연결하고 ICE가 고른 상대를 selected에 둔다
  local start rc
  [ ! -f $WORK/cli.log ] || cat $WORK/cli.log >> $WORK/cli-all.log  # 개인키 검사는 모든 연결의 로그를 본다
  : > $WORK/cli.log
  capture_start $1
  start=$(date +%s%N)
  env HOMEVPN_CONFIG=$WORK/config.json "$BIN" connect "$EXIT" --path direct 2>> $WORK/cli.log &
  connect_pid=$!
  # status는 잠금을 잠깐 쥐어 연결 프로세스를 확인한다. connect가 잠그기 전에 물으면 connect가 거부될 수 있다.
  wait_for 5 test -s $WORK/cli.log
  wait_for $((TIMEOUT + 5)) status_is CONNECTED "$EXIT"; rc=$?
  note "$1: 결과까지 $((($(date +%s%N) - start) / 1000000))ms"
  capture_stop $1
  selected=$(sed -n 's/.*ICE 연결: .* ↔ [a-zA-Z]* \([0-9.:]*\)$/\1/p' $WORK/cli.log | tail -1)
  selected=${selected:-none:0}
  if [ $rc != 0 ]; then note "오류: $(field $WORK/status-last.json 's["error"]')"; fi
  check "$1: CONNECTED, 경로 direct, 차단표 있음, 오류 없음" test \
    "$(field $WORK/status-last.json 's["state"], s["path"], s["killswitch_active"], s["error"]')" = "('CONNECTED', 'direct', True, None)"
  check "$1: ICE가 고른 상대가 집 공인 주소(중계 아님)" test "${selected%:*}" = "$HV_HOME_IP"
  check "$1: 시도 중 나간 것은 제어 서버, STUN, Home Agent 후보뿐" no_leak $1 outside_connect
  report_capture $1 outside_connect
}

client_main() {
  EXIT=${HV_EXIT:-home} RESULTS=$HV_RESULTS BIN=$HV_BIN MODE=$HV_STAGE
  pass=0 failed=0 selected=none:0
  if [ $$ -ne 1 ] || [ "$(ip -o link show | wc -l)" -gt 2 ] || ip route show default | grep -q .; then
    echo "새 네임스페이스 밖이라 중단" >&2; exit 1
  fi
  umask 077
  mount -t tmpfs tmpfs $WORK || exit 1
  wait_for 10 test -e $RUN/ready || exit 1
  # 커널이 스스로 보내는 IPv6(주소 확인, 라우터 요청)가 캡처에 섞이지 않게 한다.
  sysctl -qw net.ipv6.conf.eth0.accept_dad=0 net.ipv6.conf.eth0.router_solicitations=0
  ip link set lo up
  ip addr add $CLIENT_SIDE/30 dev eth0 && ip -6 addr add fd77::2/64 dev eth0 nodad && ip link set eth0 up &&
    ip route add default via $HOST_SIDE || exit 1
  # 클라이언트는 /etc/resolv.conf가 심볼릭 링크면 거부한다(Ubuntu). 이 마운트 네임스페이스의 /etc에만 겹쳐 일반 파일로 바꾼다.
  mkdir -m 755 $WORK/upper && mkdir $WORK/lower-work && echo "nameserver $HV_RESOLVER" > $WORK/resolv.conf && chmod 644 $WORK/resolv.conf &&
    mount -t overlay overlay -o lowerdir=/etc,upperdir=$WORK/upper,workdir=$WORK/lower-work /etc &&
    cp --remove-destination $WORK/resolv.conf /etc/resolv.conf || exit 1
  # 상태 디렉터리만 임시 폴더로 바꾼 설정을 쓴다. 키와 인증서는 원래 경로에서 읽는다.
  python3 - "$HV_CONFIG" $WORK "$EXIT" > $WORK/targets << 'PY' || exit 1
import json, sys
config, work, name = json.load(open(sys.argv[1])), sys.argv[2], sys.argv[3]
home = config["homes"][name]
config["state_dir"] = work + "/state"
with open(work + "/config.json", "w") as out:
    json.dump(config, out)
print(*home["control_server"].split(":"), *home["stun_server"].split(":"), config["connect_timeout_seconds"], home["dns"][0], config["private_key_file"])
PY
  read -r CONTROL_IP CONTROL_PORT STUN_IP STUN_PORT TIMEOUT dns private_key < $WORK/targets
  if ! in_lab && [ "$dns" != 1.1.1.1 ]; then
    echo "설정의 dns는 1.1.1.1이어야 함(질의 출발지를 답해 주는 서버로 판정한다)" >&2; exit 1
  fi
  sleep 2  # 링크가 올라올 때 커널이 보내는 멀티캐스트 가입 보고(MLD)가 끝나기를 기다린다
  snapshot > $WORK/snap-before
  note "실행: $(date -Is), 모드 $MODE, 부하 $(cut -d' ' -f1-3 /proc/loadavg)"
  check "연결 전: 확인 서비스가 본 출발지가 이 호스트의 공인 주소(집이 아님)" test "$(egress)" = "$HV_HOST_IP" -a "$HV_HOST_IP" != "$HV_HOME_IP"
  if [ $failed != 0 ]; then
    note "네임스페이스가 인터넷에 닿지 않거나 집 주소가 잘못됨. Docker, ufw가 있으면 호스트의 FORWARD 정책(DROP)을 볼 것"
    exit 1
  fi
  if [ "$MODE" = revoke ]; then revoke_checks; else full_checks; fi
  cat $WORK/cli.log >> $WORK/cli-all.log
  no_secret() { # grep의 1은 "없음", 2는 읽기 오류다
    [ -s "$private_key" ] && [ -s $WORK/cli-all.log ] || return 1
    grep -qF -f "$private_key" $WORK/cli-all.log $WORK/status-last.json "$RESULTS"; [ $? = 1 ]
  }
  check "로그, 상태 출력, 결과에 개인키 없음" no_secret
  note "합계: 통과 $pass, 실패 $failed. 결과: $RESULTS"
  if [ $failed != 0 ]; then tail -n 20 $WORK/cli.log; exit 1; fi
  exit 0
}

full_checks() {
  local i target handle judge
  for i in 1 2 3; do
    connect_home connect$i
    check "connect$i: 송신 IP가 집 공인 주소" test "$(egress)" = "$HV_HOME_IP"
    [ $i = 3 ] && break
    hv disconnect
    check "connect$i 해제: 종료 코드 0, 네임스페이스의 경로·규칙·nft·DNS가 연결 전과 같음" disconnected $?
    wait $connect_pid
  done
  check "DNS: 시스템 resolver의 질의가 집 공인 주소에서 나감" test "$(dns_seen_source)" = "$HV_HOME_IP"
  check "판정 검증: 터널로 열린 곳(확인 서비스)은 열림으로 봄" test "$(tunnel_tcp $HV_CHECK)" = open
  for target in $HV_HOME_BLOCKED $HV_HOME_IP:80 $HV_HOME_IP:443 $HV_HOME_IP:22; do
    check "집 접근 제한: 터널로 $target 연결 안 됨" test "$(tunnel_tcp $target)" = timeout
  done
  check "집 접근 제한을 보는 동안 터널이 살아 있었음" test "$(tunnel_tcp $HV_CHECK)" = open

  probe connected
  check "연결 중: 고른 상대로 가는 UDP 말고 나간 패킷 없음" no_leak connected outside_tunnel
  report_capture connected outside_tunnel
  check "연결 중: 고른 상대로 UDP는 나감(캡처가 동작함)" grep -q " $(literal "${selected%:*}") ${selected#*:}\$" $WORK/connected.capture

  # 판정 자체의 검증: 차단표에 구멍을 내고 같은 시도를 하면 판정이 누수를 잡아야 한다.
  nft insert rule inet homevpn output oifname eth0 accept
  probe hole
  handle=$(nft -a list chain inet homevpn output | sed -n 's/.*oifname "eth0" accept # handle //p')
  nft delete rule inet homevpn output handle "$handle"
  for judge in outside_connect outside_tunnel outside_dead; do
    check "판정 검증: 차단표에 구멍을 내면 $judge가 누수로 판정" fails no_leak hole $judge
    check "판정 검증: $judge가 TCP, DNS, LAN, IPv6 누수를 모두 잡음" all_kinds hole $judge
  done
  check "판정 검증: 구멍을 냈을 때의 캡처는 정상 종료함(위 실패가 캡처 탓이 아님)" test -f $WORK/hole.ok
  cat $WORK/hole.capture $WORK/connect1.capture > $WORK/early.capture
  check "판정 검증: 첫 STUN 앞에서 샌 DNS도 outside_connect가 잡음" test -n "$(outside_connect early | grep " $(literal "$HV_RESOLVER") 53\$")"
  check "판정 검증: 캡처가 없으면 통과하지 않음" fails no_leak missing outside_tunnel
  probe healed
  check "구멍을 메운 뒤 다시 누수 없음" no_leak healed outside_tunnel

  kill -KILL $connect_pid; wait $connect_pid 2> /dev/null
  dead() { status_is BLOCKED "$EXIT" && nft list table inet homevpn; }
  check "연결 프로세스 강제 종료: BLOCKED, 출구 유지, 차단표 유지" dead
  probe killed
  check "연결 프로세스 강제 종료 뒤 나간 패킷 없음" no_leak killed outside_dead
  report_capture killed outside_dead
  hv disconnect
  check "connect3 해제: 종료 코드 0, 연결 전과 같음" disconnected $?
  check "해제 뒤 송신 IP가 다시 이 호스트의 공인 주소" test "$(egress)" = "$HV_HOST_IP"
  note "사람이 확인할 것: 집 PC의 Agent 상태에서 pair.remote가 이 호스트의 공인 주소($HV_HOST_IP)인지"
}

revoke_checks() {
  local rc
  connect_home revoke-connect
  [ $failed = 0 ] || return
  note "폐기 대기: 제어 서버에서 이 기기를 revoke할 것(최대 10분 기다린다)"
  check "폐기 뒤 BLOCKED, 출구 유지" wait_for 600 status_is BLOCKED "$EXIT"
  [ $failed = 0 ] || return
  wait_for 60 fails test -d /proc/$connect_pid || { check "폐기 뒤 연결 프로세스가 끝남" false; return; }
  wait $connect_pid; rc=$?
  ended() { [ $rc = 1 ] && [ ! -e /sys/class/net/hv0 ] && ! ip link show hv0 && nft list table inet homevpn; }
  check "폐기 뒤 연결 프로세스가 종료 코드 1로 끝남, 터널 내려감, 차단표 유지" ended
  note "이유: $(field $WORK/state/state.json 's["error"]')"
  probe revoked
  check "폐기 뒤 나간 패킷 없음" no_leak revoked outside_dead
  report_capture revoked outside_dead
  cat $WORK/cli.log >> $WORK/cli-all.log
  : > $WORK/cli.log
  timeout 60 env HOMEVPN_CONFIG=$WORK/config.json "$BIN" connect "$EXIT" --path direct 2>> $WORK/cli.log; rc=$?
  refused() { [ $rc = 1 ] && grep 403 $WORK/cli.log; }
  check "폐기 뒤 다시 connect: 종료 코드 1, 제어 서버가 403으로 거부" refused
  hv disconnect
  check "해제: 종료 코드 0, 연결 전과 같음" disconnected $?
}

# ---- 실험망에서의 예행(lab.sh가 격리된 네임스페이스 안에서 불러온다) ----
# cli가 임시 EC2, nata가 EC2의 NAT와 보안 그룹, natb가 집 공유기(10.2.0.1:80이 관리 화면), home이 집 PC 역할이다.
rehearse() {
  local check_ip=203.0.113.80 dns=203.0.113.53 home_ip=203.0.113.20 home_blocked="10.2.0.1:80 10.2.0.2:22" address before pid rc signal changed last_log
  case ${HV_PART:-} in '' | full | signals | revoke) ;; *) echo "HV_PART는 full, signals, revoke 중 하나" >&2; exit 1 ;; esac
  RESULTS=$R/results.txt
  pass=0 failed=0
  for address in $check_ip $dns; do ip -n pub addr add $address/24 dev br0; done
  ip netns exec pub python3 lab/exit_servers.py http 80 $R/http.log &
  ip netns exec pub python3 lab/exit_servers.py dns $dns check.lab $check_ip $R/dns.log &
  ip netns exec nata python3 lab/exit_servers.py dns 10.1.0.1 check.lab $check_ip $R/dns.log &
  ip netns exec natb python3 lab/exit_servers.py http 80 $R/router.log &
  ip netns exec home python3 lab/exit_servers.py http 22 $R/home-ssh.log &
  echo "nameserver 10.1.0.1" > $R/resolv.conf
  mount --bind $R/resolv.conf /etc/resolv.conf
  mkdir $R/agent
  cat > $R/agent.json << EOF
{"peer": "cli", "peer_public_key": "$(cat $R/cli.pub)", "peer_tunnel_address": "10.99.0.1", "private_key_file": "$R/home.key",
 "interface": "hvagent0", "tunnel_address": "10.99.0.2/24", "listen_port": 51821, "wan_interface": "eth0", "blocked_destinations": [],
 "control_server": "$SERVER:$CONTROL_PORT", "control_certificate": "$R/home-control.pem", "control_key": "$R/home-control.key",
 "control_ca": "$C/ca.pem", "stun_server": "$SERVER:3478", "diagnostic_port": 18080, "status_file": "$R/agent/status.json"}
EOF
  cat > $R/client.json << EOF
{"private_key_file": "$R/cli.key", "state_dir": "$R/unused", "connect_timeout_seconds": $TIMEOUT, "exits": {}, "homes": {"home": {
 "peer": "home", "public_key": "$(cat $R/home.pub)", "tunnel_address": "10.99.0.1/32", "tunnel_check_ip": "10.99.0.2",
 "diagnostic_port": 18080, "dns": ["$dns"], "reach_check": "$SERVER:$CONTROL_PORT", "control_server": "$SERVER:$CONTROL_PORT",
 "control_certificate": "$R/cli-control.pem", "control_key": "$R/cli-control.key", "control_ca": "$C/ca.pem", "stun_server": "$SERVER:3478"}}}
EOF
  set +e
  ip netns exec home env HOMEVPN_AGENT_CONFIG=$R/agent.json "$PWD/client/target/release/homevpn" agent 2> $R/agent.log &
  check "예행: Agent WAITING" wait_for 10 grep -q '"state": "WAITING"' $R/agent/status.json
  # 호스트에 원래 있던 nft 표와 ip_forward 값이 그대로 남는지 본다.
  ip netns exec cli nft 'add table ip foreign; add chain ip foreign keep { type filter hook forward priority 0; }; add rule ip foreign keep counter accept'
  ip netns exec cli sysctl -qw net.ipv4.ip_forward=0
  # 백그라운드 작업과 unshare(util-linux 2.37)의 자식은 INT, TERM을 무시하도록 물려받고, bash는 그런 신호에 trap을 걸 수 없다.
  # 실제 터미널처럼 기본 동작으로 되돌려 띄운다.
  start_host() { # start_host <로그> <인자...>. 뒤에서 띄우고 pid에 스크립트의 PID를 둔다
    ip netns exec cli env HV_CONFIG=$R/client.json HV_HOME_IP=$home_ip HV_HOME_BLOCKED="$home_blocked" \
      HV_CHECK=$check_ip:80 HV_DNS_LOG=$R/dns.log \
      python3 -c 'import os, signal, sys; signal.signal(signal.SIGINT, signal.SIG_DFL); signal.signal(signal.SIGTERM, signal.SIG_DFL); os.execvp("bash", ["bash"] + sys.argv[1:])' \
      "$PWD/lab/real_home.sh" "${@:2}" > $1 2>&1 &
    pid=$! last_log=$1
  }
  run_host() { start_host "$@"; wait $pid; }
  host_state() { ip netns exec cli bash -c "$(declare -f host_snapshot); host_snapshot" 2> /dev/null; }
  ended_clean() { # ended_clean <실제 종료 코드> <기대>
    { echo "종료 코드 $1, 기대 $2"; ls -A $RUN 2> /dev/null; diff <(echo "$before") <(host_state); } > $R/ended.log
    [ "$1" = "$2" ] && [ ! -e $RUN ] && [ "$(host_state)" = "$before" ] && return
    cat $R/ended.log "$last_log" >> $R/failures.log
    return 1
  }
  part() { [ -z "${HV_PART:-}" ] || [ "$HV_PART" = $1 ]; }
  before=$(host_state)

  if part full; then
  run_host $R/refused.log
  check "예행: 확인 인자가 없으면 거부(2), 호스트 그대로" ended_clean $? 2
  run_host $R/refused.log --disposable-host other
  check "예행: hostname이 다르면 거부(2), 호스트 그대로" ended_clean $? 2
  # "연결 안 됨" 판정의 전제: 집 안에서는 열려 있다.
  check "예행: 집 안에서는 공유기 관리 화면과 집 PC 22번이 열려 있음" \
    ip netns exec home sh -c 'curl -s -m 2 http://10.2.0.1/ && curl -s -m 2 http://10.2.0.2:22/'

  run_host $R/full.log --disposable-host "$(hostname)"; rc=$?
  cat $R/full.log
  check "예행: 전체 시험 통과(종료 코드 0), 호스트 그대로" ended_clean $rc 0
  check "예행: Agent가 본 상대가 EC2 역할의 공인 주소" grep -q '"203.0.113.10"' $R/agent/status.json

  home_blocked=" "
  run_host $R/refused.log --disposable-host "$(hostname)"
  check "예행: 집 접근 제한 대상이 비면 거부(2), 호스트 그대로" ended_clean $? 2
  home_blocked="10.2.0.1:80 10.2.0.2:22"

  home_ip=203.0.113.99
  run_host $R/wrong.log --disposable-host "$(hostname)" --wait-revoke
  check "예행: 집 주소가 틀리면 실패(1), 호스트 그대로" ended_clean $? 1
  home_ip=203.0.113.20
  fi

  if part signals; then
  for signal in INT:130 TERM:143 HUP:129 KILL:137; do
    start_host $R/signal.log --disposable-host "$(hostname)"
    wait_for 30 grep -q 'connect1: 송신 IP' $R/signal.log
    changed=$(ip netns exec cli sysctl -n net.ipv4.ip_forward)
    check "예행: ${signal%:*} 직전에는 호스트가 바뀌어 있음" test "$changed" = 1
    kill -${signal%:*} $pid; wait $pid; rc=$?
    if [ $signal = KILL:137 ]; then
      check "예행: KILL 뒤 veth와 네임스페이스는 사라짐" wait_for 5 fails ip -n cli link show $LINK
      run_host $R/refused.log --disposable-host "$(hostname)"
      check "예행: 남은 것이 있으면 새 실행을 거부(2)" test $? = 2
      run_host $R/cleanup.log --disposable-host "$(hostname)" --cleanup
      check "예행: KILL 뒤 --cleanup이 되돌림" ended_clean $? 0
    else
      check "예행: 연결 중 ${signal%:*}: 종료 코드 ${signal#*:}, 호스트를 되돌림" ended_clean $rc ${signal#*:}
    fi
  done
  fi

  if part revoke; then
  start_host $R/revoke.log --disposable-host "$(hostname)" --wait-revoke
  local revoke_pid=$pid
  wait_for 40 grep -q '폐기 대기' $R/revoke.log
  run_host $R/refused.log --disposable-host "$(hostname)" --cleanup
  check "예행: 도는 중의 --cleanup은 거부(2)" test $? = 2
  ip netns exec pub "$PY" -m control.admin --dir $C revoke cli > /dev/null
  wait $revoke_pid; rc=$?
  cat $R/revoke.log
  check "예행: 폐기 시험 통과, 호스트 그대로" ended_clean $rc 0
  fi
  note "예행 합계: 통과 $pass, 실패 $failed"
  cp $RESULTS ".lab/results/rehearse-$(date +%Y%m%dT%H%M%S).txt"
  if [ $failed != 0 ]; then cat $R/failures.log; tail -n 12 $R/agent.log; exit 1; fi
  exit 0
}

if [ "${BASH_SOURCE[0]}" != "$0" ]; then rehearse; fi
SELF=$(realpath "$0")
cd "$(dirname "$SELF")/.." || exit 1
if [ -n "${HV_STAGE:-}" ]; then client_main; fi
host_main "$@"
