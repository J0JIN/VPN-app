# Home Agent 설치 (집 PC)

집 PC에 Home Agent(`homevpn agent`)를 systemd 서비스로 설치하는 절차다. 설치는 sudo가 필요하다. 2026-12-23에 이 절차로 실제 집 PC에 설치했다. 확인한 범위는 아래 "확인한 것과 하지 않은 것"에 있다.

집 PC는 원격 관리(SSH)로 쓰는 기기다. 설치 중 접속을 잃지 않게 다음 두 가지를 지킨다.

- 설치 스크립트는 Agent를 시작만 하고 자동 시작은 켜지 않는다. 그리고 10분 뒤 자동 되돌림(Agent 멈춤)을 예약한다. 확인을 마치기 전에 접속을 잃어도 10분 뒤, 또는 재부팅하면 Agent가 멈춰 있다. Agent가 멈추면 nft 표, 터널 인터페이스, `ip_forward`가 설치 전으로 돌아간다. firewalld의 `trusted` 영역과 모듈 설정(`/etc/modules-load.d/homevpn.conf`)은 되돌림이 건드리지 않는다(제거 때 지운다). 확인을 마치면 `--confirm`으로 되돌림을 취소하고 자동 시작을 켠다.
- 설치하는 SSH 세션과 별도로 손대지 않는 예비 세션을 하나 열어 두고, 설치 직후 새 SSH 접속이 되는지 본다. 집 PC에 모니터와 키보드를 연결할 수 있는지도 미리 확인한다.

접속을 잃으면 12분 기다린 뒤 다시 접속한다(되돌림 10분에 타이머 오차가 최대 1분이다). 그동안 `systemctl daemon-reload`나 패키지 설치를 하지 않는다. 10분을 처음부터 다시 셀 수 있다. 콘솔에서는 `sudo systemctl stop homevpn-agent` → `install-agent.sh --remove` → 6장 순서로 시도한다. 재부팅은 마지막 수단이다. `--confirm` 전이면 재부팅 뒤 Agent는 뜨지 않지만, 컨테이너 같은 다른 서비스가 저절로 다시 뜨는지는 미리 확인해 둔다.

## 1. Agent가 호스트에서 바꾸는 것

| 항목 | 내용 | 되돌림 |
|---|---|---|
| nft 표 `inet homevpn_agent` | input·forward 체인의 정책은 accept다. 규칙은 터널 인터페이스나 WireGuard 포트(`listen_port`)에만 걸린다. SSH와 다른 통신에는 걸리는 규칙이 없다(단위 시험 `ruleset_leaves_other_host_traffic_alone`) | Agent 종료, `homevpn agent cleanup` |
| 터널 인터페이스(`interface`, 예 `hvagent0`) | Agent가 새로 만든다. 같은 이름이 이미 있으면 거부하고 건드리지 않는다 | 같음 |
| `net.ipv4.ip_forward` | 1로 켠다. 원래 값은 상태 디렉터리의 `ip_forward.original`에 남긴다 | 원래 값으로 |
| firewalld(있을 때) | 터널 인터페이스를 `trusted` 영역에 넣는다(설치 스크립트, 실행 중과 영구 설정 둘 다). `--reload`는 쓰지 않는다. 영구 설정에 없는 실행 중 규칙까지 지우기 때문이다 | `--remove` |
| 기본 경로, 정책 규칙, `/etc/resolv.conf` | 바꾸지 않는다(실험망 판정) | - |

- `ip_forward`는 전역 설정이다. Agent가 켜 있는 동안 집 PC는 다른 인터페이스 사이의 전달도 한다. 종료 때는 시작 때 값으로 되돌리므로, 그 사이 다른 프로그램(rootful podman, Docker)이 켰다면 그것까지 끈다. 유닛에서는 자동 재시작, 되돌림, 제거 때마다 이 일이 생긴다. 설치 전에 `sysctl net.ipv4.ip_forward`를 보고, 컨테이너가 전달을 쓰는데 값이 0이거나, 1이어도 `/run/sysctl.d`에서 온 것(podman의 netavark)이면 먼저 `/etc/sysctl.d`로 1을 고정한다(그러면 Agent의 원래 값도 1이다). `/run`의 값은 재부팅하면 사라져, Agent가 컨테이너보다 먼저 뜨면 원래 값을 0으로 남긴다.
- 다른 프로그램이 Agent의 표를 지우면(`systemctl reload nftables`, `nft flush ruleset`) Agent가 2초 안에 알아차리고 정리한 뒤 실패로 끝난다. 유닛이 5초 뒤 다시 시작해 표를 다시 건다(실험망 판정). 알아차리기까지의 최대 2초 동안은 표가 없고 터널 인터페이스는 `trusted`이므로, 연결 중인 승인된 피어가 집 PC와 집 LAN에 닿을 수 있다.
- 표가 계속 지워지거나 `nft` 실행이 계속 실패하면 60초에 5번 다시 시작한 뒤 유닛이 `failed`로 멈춘다(닫힌 쪽으로 실패). 원인을 고친 뒤 `sudo systemctl reset-failed homevpn-agent && sudo systemctl start homevpn-agent`.
- firewalld: 꺼 두면 firewalld가 터널에서 오는 진단 포트 연결과 전달을 거부할 것으로 본다(추정, 기본 영역 설정 기준). 패킷은 모든 nft 표가 받아야 지나가므로 `trusted`에 넣어도 범위 제한은 Agent의 표가 그대로 한다.

## 2. 준비

### 키와 인증서

```bash
sudo install -d -m 0700 /etc/homevpn   # 설치 스크립트가 root 소유, 0600/0700으로 맞춘다
# WireGuard 키(실행할 때마다 새로 만든다. 공개키는 관리자와 외부 기기 설정에 넣는다)
(umask 077; openssl genpkey -algorithm X25519 -out /tmp/agent.pem)
openssl pkey -in /tmp/agent.pem -outform DER | tail -c 32 | base64 | sudo tee /etc/homevpn/agent.key > /dev/null
openssl pkey -in /tmp/agent.pem -pubout -outform DER | tail -c 32 | base64   # 공개키
shred -u /tmp/agent.pem
sudo chmod 0600 /etc/homevpn/agent.key
# 제어 서버 기기 인증서: 키와 CSR을 만들고 지문을 관리자에게 알린다
sudo openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc \
  -keyout /etc/homevpn/agent-control.key -out /tmp/agent-control.csr -subj /CN=<집 PC 기기 이름>
sudo openssl pkey -in /etc/homevpn/agent-control.key -pubout -outform DER | sha256sum
```

관리자는 `docs/ca-offline.md`대로 CA 키가 있는 곳에서 `sign`하고, 제어 서버에서 `register <이름> home <인증서> <WireGuard 공개키>`와 `pair <외부 기기 이름> <집 PC 이름>`을 한다. 받은 인증서는 `/etc/homevpn/agent-control.pem`, CA 인증서는 `/etc/homevpn/ca.pem`에 둔다.

설치는 외부 기기의 키가 정해진 뒤에 한다. 가짜 키를 넣어도 `agent check`는 통과하지만, 쌍이 승인되지 않아 `BLOCKED`(`pair_not_approved`)에 머문다. 등록한 이름과 공개키는 고칠 수 없고 폐기한 이름은 다시 쓸 수 없으므로, 등록한 뒤에는 키를 다시 만들지 않는다.

### 바이너리

사용자 계정의 rustup으로 저장소 사본에서 빌드한다: `(cd client && cargo build --release --locked)`.

### 설치 전 확인

```bash
ip route show default; ip -4 rule; cat /etc/resolv.conf > /tmp/before-resolv.conf   # 설치 뒤와 비교
ip -o link show                       # interface에 쓸 이름이 없는지
ss -ulpn | grep ':51821 '             # listen_port가 비어 있는지(아무것도 안 나와야 한다)
ss -tlpn | grep ':8080 '              # diagnostic_port(예시 값 8080)가 비어 있는지(아무것도 안 나와야 한다)
sysctl net.ipv4.ip_forward            # 1장의 ip_forward 설명
grep -rs ip_forward /etc/sysctl.conf /etc/sysctl.d /run/sysctl.d   # /run에만 있으면 재부팅 때 사라진다
getenforce                            # Enforcing이면 설치 뒤 확인 2번에서 SELinux 거부도 본다
ls -l /usr/local/bin/homevpn          # 없어야 한다(제거 때 지운다)
systemctl is-active firewalld nftables docker podman
sudo nft list ruleset | grep -B2 -A6 'hook forward'   # 다른 표의 forward 정책이 drop이면 Agent의 전달이 막힌다
```

- `listen_port`: Agent의 WireGuard는 루프백의 어댑터로만 받으므로 바깥에 열 필요가 없다. 다만 Agent의 표가 바깥에서 그 포트로 오는 UDP를 모두 버리므로, 집 PC의 다른 WireGuard가 쓰는 포트(흔히 51820)와 겹치지 않게 한다.
- 다른 표(Docker의 iptables-nft 등)의 forward 정책이 drop이면 터널 트래픽이 거기서 막힌다. 그 경우 그 방화벽에 `터널 인터페이스 → wan_interface` 전달 허용을 더한다(설치 뒤 확인 5번에서 드러난다).

### 설정 `/etc/homevpn/agent.json`

`scripts/agent.json.example`을 복사해 채운다. 예시는 채우기 전에는 `homevpn agent check`에서 거부된다.

| 항목 | 값 |
|---|---|
| `peer`, `peer_public_key`, `peer_tunnel_address` | 외부 기기의 제어 서버 기기 이름, WireGuard 공개키, 터널 주소 |
| `private_key_file` | `/etc/homevpn/agent.key`. 키와 인증서는 `/etc/homevpn` 아래에 둔다. 유닛은 `/home`을 못 읽는다(`ProtectHome`). `agent check`는 유닛 밖에서 돌아 이것을 거르지 못한다 |
| `interface` | 새로 만들 터널 인터페이스 이름(없는 이름). Agent가 만든 인터페이스가 남은 채 이름을 바꾸면 `agent check`가 거부한다. `sudo systemctl stop homevpn-agent`(돌고 있지 않으면 `homevpn agent cleanup`, 표시 파일에 적힌 이름을 지운다) 뒤 다시 설치한다 |
| `tunnel_address` | Agent의 터널 주소/길이. 외부 기기 주소가 이 대역 안 |
| `listen_port` | 다른 프로그램이 쓰지 않는 UDP 포트 |
| `wan_interface` | 집 PC가 공유기로 나가는 인터페이스(`ip route show default`의 dev). 기본 경로가 다른 인터페이스(와이파이 등)로 바뀌면 전달이 끊긴다 |
| `blocked_destinations` | 늘 막는 대역(사설, 링크 로컬, CGNAT, 멀티캐스트)에 더할 것. 집 LAN이 사설 대역이면 비워 둔다 |
| `control_*`, `stun_server` | 실서버 제어 서버와 STUN |
| `diagnostic_port` | 외부 기기 설정의 `diagnostic_port`와 같게. 집 PC에서 비어 있는 TCP 포트. 다른 프로그램이 모든 주소(`0.0.0.0`)에서 듣는 포트면 터널 주소에도 바인드하지 못해 Agent가 시작에 실패한다. `agent check`는 거르지 않는다 |
| `status_file` | `/var/lib/homevpn-agent/status.json`. 유닛에서 쓸 수 있는 곳은 이 상태 디렉터리뿐이다(`ProtectSystem=strict`). `agent check`는 이것을 확인하지 않는다 |
| 선택 | `connect_timeout_seconds`(15), `revocation_check_seconds`(2), `control_unreachable_grace_seconds`(60) |

## 3. 설치

```bash
cd <저장소 사본>
sudo bash scripts/install-agent.sh
```

스크립트가 하는 일:

1. `/etc/homevpn`을 root 소유로 맞춘다.
2. `agent check`로 설정, 키, 인증서, 터널 인터페이스 이름(이미 있는 인터페이스면 거부)을 확인한다. 여기서 실패하면 시스템은 바뀌지 않는다.
3. 바이너리(`/usr/local/bin/homevpn`)와 유닛을 설치하고, wireguard 모듈을 올린다(부팅 때도).
4. firewalld가 있으면 터널 인터페이스를 `trusted`에 넣는다.
5. 10분 뒤 자동 되돌림을 예약하고 서비스를 시작한다. 자동 시작은 켜지 않는다.

10분이 지나 Agent가 멈췄으면 `systemctl start`로 켜지 말고 설치 명령을 다시 실행한다. `start`로 켜면 되돌림 예약이 없다.

### 갱신

갱신도 같은 명령이다. 갱신 때도 자동 시작을 끄고 되돌림을 예약하므로, 확인 뒤 다시 `--confirm`을 한다.

유닛과 설정이 그대로면 실행 파일만 바꿔도 된다. 2026-12-25에 중계를 아는 판으로 바꿀 때 이렇게 했다. 중계에 필요한 설정 항목은 없다. 중계 주소와 자격 증명은 세션마다 제어 서버가 준다.

1. 클라이언트를 `disconnect`한다. 상태가 `WAITING`이고 `last_check_unix`가 최근인지 본다.
2. 새 실행 파일을 `/usr/local/bin/homevpn.new`로 설치하고(`install -m 0755`) 해시를 비교한 뒤, 그 파일로 `agent check`를 돌린다. 여기까지는 돌고 있는 Agent에 영향이 없다.
3. 지금 실행 파일, 유닛, 설정을 root만 읽는 폴더에 백업한다.
4. `systemctl stop homevpn-agent` → `mv -f /usr/local/bin/homevpn.new /usr/local/bin/homevpn` → `systemctl start homevpn-agent`.
5. `WAITING`이 되고 `last_check_unix`가 시작한 뒤의 시각인지, 돌고 있는 프로세스의 실행 파일이 새 해시인지 본다.

되돌리기는 백업한 실행 파일로 2번(해시 비교까지), 4번, 5번을 다시 한다. 시작 실패가 되풀이된 뒤면 `systemctl start` 앞에 `systemctl reset-failed homevpn-agent`를 한다. 이전 판 Agent도 새 제어 서버, 새 클라이언트와 직접 경로로 연결된다(실험망). `--path relay`는 되지 않는다.

## 4. 설치 직후 확인 목록 (사용자와 함께, 10분 안에)

1. 새 터미널에서 집 PC로 SSH 새 접속이 된다. 설치에 쓴 세션도 살아 있다.
2. `systemctl is-active homevpn-agent`가 active, `journalctl -u homevpn-agent -n 30`에 오류가 없다.
3. `sudo cat /var/lib/homevpn-agent/status.json`의 `state`가 `WAITING`이고 `last_check_unix`가 최근이다(제어 서버에 닿음). 시작 뒤 60초까지는 닿지 않아도 `WAITING`이므로, `last_check_unix`가 `null`이면 아직 닿지 않은 것이다. `BLOCKED`면 `reason`을 본다:
   - `pair_not_approved`: 쌍 승인이 없거나, 상대 기기가 등록되지 않았거나 폐기됐다.
   - `unregistered_device`: 집 PC가 등록되지 않았다.
   - `상대 공개키가 등록값과 다름`: 설정의 `peer_public_key`를 고친다.
   - `제어 서버 확인 실패`: `control_server` 주소와 인증서를 본다.
4. `ip route show default`, `ip -4 rule`, `/etc/resolv.conf`(`diff /tmp/before-resolv.conf /etc/resolv.conf`)가 설치 전과 같다.
5. `sudo nft list table inet homevpn_agent`의 두 filter 체인이 `policy accept`이다. `sysctl net.ipv4.ip_forward`가 1, `ip_forward.original`이 설치 전 값이다.
6. 집 PC의 다른 서비스(컨테이너 등)와 집 LAN의 다른 기기에서 집 PC로의 접속이 그대로 된다.
7. 유닛 동작:
   - `sudo systemctl kill -s KILL homevpn-agent` → 5초 뒤 다시 active. `WAITING`은 최대 30초 기다린다(직전 세션을 다시 시도하고, 상대가 없으면 약 15초 뒤 그만둔다). 그 사이 ExecStopPost가 정리하고 다시 시작한다.
   - `sudo systemctl stop homevpn-agent` → `nft list table inet homevpn_agent`가 없음, 터널 인터페이스 없음, `ip_forward`가 원래 값. 되돌림 예약이 남아 있을 때만(`systemctl is-active homevpn-agent-revert.timer`) `sudo systemctl start homevpn-agent`로 다시 켠다. 없으면 설치 명령을 다시 실행한다.
   - `systemd-analyze security homevpn-agent`의 노출 점수를 기록한다.
8. `systemctl list-timers homevpn-agent-revert.timer`로 남은 시간을 본다. 2분 아래거나 이미 멈췄으면 설치 명령을 다시 실행해 10분을 새로 얻는다. 그다음 `sudo bash scripts/install-agent.sh --confirm`: 되돌림을 취소하고 자동 시작을 켠다. 20초 뒤 `systemctl is-active homevpn-agent`가 `inactive`면 확정과 되돌림이 겹친 것이니 설치부터 다시 한다. 그 뒤 재부팅을 할 수 있으면 재부팅 뒤 1~5번을 다시 본다.
9. 외부 기기에서 연결 시험(7장).

2번에서 함께 본다: SELinux가 Enforcing이면 `sudo ausearch -m avc -ts recent | grep -i homevpn`에 거부가 없다. 시스템 호출 필터에 걸린 호출은 `EPERM`으로 실패하므로 로그의 "Operation not permitted"도 본다.

하나라도 이상하면 타이머를 두고 기다리거나(10분 뒤 자동 되돌림) 바로 `sudo systemctl stop homevpn-agent`.

## 5. 제거

```bash
sudo bash scripts/install-agent.sh --remove
```

서비스를 멈추고(정리), 표와 정리 표시 파일이 남지 않았는지 본다. 남았으면 멈추고 "손으로 정리"를 가리킨다. 그다음 firewalld의 `trusted` 영역에서 설치 때 넣은 인터페이스를 빼고, 자동 시작·유닛·바이너리(`/usr/local/bin/homevpn`, 같은 경로에 클라이언트를 따로 두었다면 그것도)·모듈 설정·상태 디렉터리를 지운다. `/etc/homevpn`(설정, 키, 인증서)은 남기므로 필요 없으면 직접 지운다. 제어 서버에서 이 기기를 폐기한다(`revoke`).

## 6. 손으로 정리 (Agent와 유닛 없이)

```bash
sudo nft delete table inet homevpn_agent
sudo ip link del $(sudo cat /var/lib/homevpn-agent/interface.created)   # 표시 파일이 있을 때만: Agent가 만든 인터페이스의 이름
sudo sysctl -w net.ipv4.ip_forward=$(sudo cat /var/lib/homevpn-agent/ip_forward.original)
sudo rm -f /var/lib/homevpn-agent/ip_forward.original /var/lib/homevpn-agent/interface.created
```

`homevpn agent cleanup`이 같은 일을 한다(Agent가 돌고 있지 않을 때만 쓴다).

## 7. 실제 회선 시험

집 밖 회선에 있는 Linux 기기에서 한다. 집 LAN 안의 기기로는 시험이 되지 않는다(사설 주소 후보를 거르고, 집 공인 주소로 돌아오는 경로는 공유기에 달렸다). 2026-12-23에 임시 EC2로 1~3번을 실행했다([m2-home-results.md](m2-home-results.md)의 ⑧). 실험망의 예행은 `make lab-real-home`이다.

먼저 시험 뒤 지울 임시 EC2에서 `lab/real_home.sh`로 자동 판정한다. 기본 경로를 바꾸면 SSH가 끊기므로 스크립트는 `connect`를 격리 네임스페이스에서 돌린다. EC2는 1:1 NAT라 이동통신망의 NAT는 확인하지 못한다. 그래서 다음으로 휴대폰 핫스팟에 붙인 노트북에서 연결을 확인한다(2026-12-23~24에 Windows 노트북으로 3회 연결했다. Linux 노트북에서는 하지 않았다). Agent는 외부 기기를 하나만 받으므로, 기기를 바꿀 때 `peer`와 `peer_public_key`를 바꾸고 다시 설치한다.

1. 준비. 인스턴스는 Nitro 계열로 한다. 스크립트가 EC2인지 확인하는데 Xen 계열은 거부될 수 있다(미확인). 보안 그룹은 SSH만 열고 UDP 인바운드는 열지 않는다. SSH는 22번 포트로 붙는다(스크립트가 이 연결이 유지되는지 판정한다). 클라이언트 설정의 `dns`는 `1.1.1.1`이어야 한다(질의 출발지를 답해 주는 서버로 판정한다). 집 PC에서 `<공유기 IP>:80`과 `<집 PC LAN IP>:22`에 연결되는지 먼저 본다. 원래 닫힌 곳이면 접근 제한을 확인한 것이 아니다.
2. 기본 시험. 저장소와 빌드한 바이너리(`client/target/release/homevpn`)가 있는 폴더에서 실행한다.

   ```bash
   sudo HV_CONFIG=<클라이언트 설정 JSON> HV_HOME_IP=<집 공인 IP> HV_HOME_BLOCKED="<공유기 IP>:80 <집 PC LAN IP>:22" \
     bash lab/real_home.sh --disposable-host <임시 EC2의 hostname>
   ```

   hostname은 직접 적는다. `$(hostname)`으로 쓰면 다른 서버에서도 항상 맞아 확인이 되지 않는다. 끝나면 집 PC의 `status.json`에서 `pair`의 `remote`가 EC2의 공인 주소인지 본다.
3. 폐기 시험은 기본 시험이 끝난 뒤에 한다. 같은 명령에 `--wait-revoke`를 더해 실행하고, `폐기 대기`가 나오면 제어 서버에서 그 기기를 `revoke`한다.
4. 스크립트가 강제로 죽었으면 같은 명령에 `--cleanup`을 더해 호스트를 되돌린다.

노트북의 `/etc/resolv.conf`는 일반 파일이어야 한다. 심볼릭 링크(systemd-resolved를 쓰는 배포판 등)면 연결을 거부한다. 노트북으로 시험할 때 공인 IP가 집과 다르다는 것만으로는 부족하다. 다른 VPN이 켜져 있어도 다르게 보인다. 다른 VPN을 끄고 유선과 집 Wi-Fi를 뺀 뒤, 제어 서버와 집 공인 주소로 가는 경로가 핫스팟 인터페이스인지 본다. 연결 뒤에는 집 PC의 `pair`의 `remote`가 통신사 주소인지 확인한다.

## 확인한 것과 하지 않은 것

- 실험망(`make lab-agent`, 사용자 네임스페이스)에서 확인:
  - Agent의 표가 지워지면 Agent가 정리하고 실패로 끝난다.
  - `agent check`는 이미 있는 인터페이스 이름을 거부하고, 통과하면 인터페이스 이름을 출력한다.
  - Agent가 SIGKILL로 죽은 뒤 남은 표와 인터페이스를 다시 시작한 Agent가 이어 쓴다. 클라이언트가 다시 연결되고, `ip_forward` 원래 값도 유지된다.
  - `agent cleanup`이 모든 것을 되돌리고, 반복해도 된다.
  - 연결 중과 죽은 뒤에도 집 LAN에서 집 PC 관리 포트로의 접속과 집 PC의 인터넷이 그대로다.
  - 집 PC의 기본 경로, 정책 규칙, DNS는 바뀌지 않는다.
  - `agent check`는 실험망 설정을 통과시키고, 채우지 않은 예시는 거부한다.
- Target PC에서 sudo 없이 확인: `bash -n scripts/install-agent.sh`. `systemd-analyze verify`(systemd 252)는 설치 전이라 바이너리가 없다는 것 말고 지적이 없다.
- 실제 집 PC에서 확인(2026-12-23):
  - 설치 스크립트와 `--confirm`, firewalld 연동. 유닛의 샌드박스 안에서 nft, `ip`, WireGuard netlink, `ip_forward` 쓰기가 된다.
  - 설치 전후의 기본 경로, 규칙, DNS, `ip_forward`가 같다. 새 SSH 접속이 된다. SIGKILL 뒤 다시 뜨고, 멈추면 표와 인터페이스가 사라진다.
- 실제 집 PC 재부팅(2026-12-24, 1회): 손대지 않은 상태에서 Agent가 부팅 약 8초 뒤 자동으로 시작됐다. 기본 경로, 규칙, DNS는 설치 전과 같고 열린 포트는 재부팅 전과 같았다. 그 뒤 휴대폰 핫스팟의 Windows 노트북이 직접 경로로 연결됐다.
- 실제 집 PC의 갱신(2026-12-25, 1회): 실행 파일만 바꿨다. 멈춘 때부터 `WAITING`까지 1초였고 다시 시작한 횟수는 0이다. 기본 경로, 규칙, DNS, `ip_forward`, 열린 TCP 포트는 전후로 같았다. 갱신한 Agent로 같은 날 실제 노트북이 직접 5회, 중계 1회 연결됐다. 이전 판으로 되돌리는 것은 실행하지 않았다.
- 실행하지 않음: 되돌림 타이머가 실제로 Agent를 멈추는 것, `--remove`.
- 알려진 사항:
  - 정리 표시 파일(`interface.created`, `ip_forward.original`)은 `/var/lib`에 있어 정전·재부팅을 넘어 남는다. 유닛에서는 멈출 때마다 ExecStopPost가 지우므로, 남는 것은 Agent가 돌던 중 전원이 나간 경우뿐이다. 그 경우 다음 시작 때 이전 `ip_forward` 원래 값을 그대로 쓴다.
  - `listen_port`가 다른 프로그램과 겹쳐도 `agent check`는 거르지 않는다(Agent가 돌고 있을 때의 갱신과 구별할 수 없다). 설치 전 확인의 `ss -ulpn`으로 본다.
