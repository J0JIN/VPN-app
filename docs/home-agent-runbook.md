# 집 PC Home Agent 설치 실행 순서 (사용자용)

작성일: 2026-12-22. 집 PC에서 사용자가 직접 칠 sudo 명령을 순서대로 적었다. 각 항목의 이유와 설정 설명은 [home-agent-install.md](home-agent-install.md)에 있다. **아직 아무것도 설치하지 않았다.** sudo가 필요한 명령은 모두 실행 전이고, 기대 출력은 코드와 문서에서 옮긴 것이다.

## 0. 먼저: SSH가 끊길 때

- SSH 창을 두 개 연다. 하나는 설치용, 하나는 손대지 않는 예비다. 집 PC에 모니터와 키보드가 연결되는지도 미리 본다.
- **10분 자동 되돌림**: 4-1의 설치 스크립트가 서비스를 켜기 직전에 예약한다. 접속을 잃으면 12분 기다린 뒤 다시 접속한다(타이머 오차가 최대 1분이다). 그동안 패키지 설치나 `systemctl daemon-reload`를 하지 않는다. 10분을 처음부터 다시 셀 수 있다. 되돌리는 것은 Agent(nft 표, 터널 인터페이스, `ip_forward`)뿐이다. 1~3단계에서 바꾼 것과 바이너리, 유닛, 모듈 설정, firewalld의 `trusted` 등록은 남지만, 이것들은 SSH 규칙을 바꾸지 않는다.
- **집 PC 앞에서 할 수 있는 복구**(콘솔에 로그인한 뒤 차례로, 되면 멈춘다):
  1. `sudo systemctl stop homevpn-agent`
  2. `cd ~/VPN-app-m2-home-direct && sudo bash scripts/install-agent.sh --remove`
  3. [home-agent-install.md](home-agent-install.md) 6장 "손으로 정리"
- **재부팅은 마지막 수단이다.** `--confirm` 전이면 재부팅 뒤 Agent는 뜨지 않는다. 그러나 이 PC는 `podman-restart`가 꺼져 있어 컨테이너가 저절로 다시 뜨지 않을 수 있다. 지난 부팅 때도 부팅 11~14분 뒤에 시작됐다. 누가 어떻게 켰는지는 확인하지 못했다.

## 정할 값

| 항목 | 제안 | 근거 |
|---|---|---|
| 집 PC 기기 이름(home) | `home-pc-1` | 폐기된 이름과 겹치지 않는다. 영문·숫자·`_`·`-` 32자까지. 폐기하면 다시 못 쓰므로 번호를 붙인다 |
| 외부 기기 이름(client) | `ec2-test-1`(**사용자 확정 전**) | 같음. 아래 권장안 C(임시 EC2) 기준. 시험 뒤 폐기하므로 다시 시험할 때는 `ec2-test-2`로 새로 등록한다 |
| 집 터널 대역 | `10.99.0.0/24` | 서울 `10.66.0.0/24`, 집 LAN, 집 PC의 컨테이너 대역과 겹치지 않는다. 문서 예시와 같다 |
| Agent / 외부 기기 터널 주소 | `10.99.0.2/24` / `10.99.0.1` | 문서 예시와 같다 |
| `interface` | `hvagent0` | 집 PC에 없는 이름(확인함) |
| `listen_port`(UDP) | `51821` | 비어 있음(확인함) |
| `diagnostic_port`(TCP) | **`18080`** | 예시의 8080은 **쓸 수 없다**. 집 PC의 웹 서버가 모든 주소의 8080을 쓰고 있어 Agent가 `진단 포트 바인드 실패`로 끝난다. 18080은 비어 있음(확인함). 외부 기기 설정도 같은 값으로 |
| `wan_interface` | `ip route show default`의 dev | 유선 하나뿐이다 |
| `control_server`, `stun_server` | `<서울 서버>:8443`, `<서울 서버>:3478` | 배포됨 |
| 외부 기기의 `reach_check` | `<서울 서버>:8443` | 이미 열린 우리 서버라 외부 서비스에 기대지 않는다 |
| 외부 기기의 `dns` | 공용 DNS 하나(예: `1.1.1.1`) | 사설 대역의 DNS는 Agent가 막는다 |
| `ip_forward` 고정 | 한다(1-5) | 아래 1-5 |

## 1. 확인과 준비 (외부 기기가 없어도 할 수 있다)

1-1~1-4는 읽기만 한다. 출력에 주소가 들어 있으니 저장소에 붙이지 않는다.

**1-1. 방화벽 규칙 저장**

```bash
(umask 077; sudo nft list ruleset > ~/homevpn-before-nft.txt); grep -A2 'hook forward' ~/homevpn-before-nft.txt
```

- 바뀌는 것: 없음(홈에 사본 파일 하나).
- 기대: `hook forward` 줄마다 `policy accept`.
- 이상하면: `policy drop`이 있으면 멈추고 출력을 알려 준다. 터널 트래픽이 그 표에서 막힐 수 있다.

**1-2. firewalld 영역**

```bash
sudo firewall-cmd --get-active-zones; sudo firewall-cmd --zone=trusted --list-all
```

- 바뀌는 것: 없음.
- 기대: 유선 인터페이스가 `public` 같은 일반 영역에 있고, `trusted`에 `hvagent0`가 없다.
- 이상하면: 유선 인터페이스가 `trusted`에 있거나 `hvagent0`가 이미 있으면 멈추고 알려 준다.

**1-3. 컨테이너와 다시 시작 정책**

```bash
sudo podman ps -a --format '{{.Names}} {{.Status}} {{.Ports}}'
sudo podman inspect $(sudo podman ps -aq) --format '{{.Name}} {{.HostConfig.RestartPolicy.Name}}'
```

- 바뀌는 것: 없음.
- 기대: 컨테이너 목록과 각각의 다시 시작 정책. 4단계 뒤에 같은 목록인지 비교한다.
- 이상하면: 돌고 있어야 할 컨테이너가 `Exited`면 설치와 무관한 문제이므로 먼저 해결한다.

**1-4. 설치 전 상태 저장**(sudo 없음)

```bash
(ip route show default; ip -4 rule; cat /etc/resolv.conf; sysctl net.ipv4.ip_forward) > ~/homevpn-before.txt; cat ~/homevpn-before.txt
```

- 바뀌는 것: 없음(홈에 파일 하나).
- 기대: 기본 경로 하나, 규칙 셋(0, 32766, 32767), `ip_forward = 1`.
- 이상하면: `ip_forward`가 0이면 1-5를 하기 전에 알려 준다(컨테이너 상태가 조사 때와 다르다).

**1-5. `ip_forward` 고정**

```bash
echo 'net.ipv4.ip_forward = 1' | sudo tee /etc/sysctl.d/90-homevpn-ip-forward.conf
```

- 바뀌는 것: 다음 부팅부터 IP 전달이 처음부터 켜진다. 지금 값은 이미 1이라 당장은 그대로다.
- 이유: 지금의 1은 podman이 `/run`에 적은 것이라 재부팅하면 사라진다. 재부팅 뒤 Agent가 컨테이너보다 먼저 뜨면 원래 값을 0으로 기억하고, Agent가 멈출 때 0으로 되돌려 컨테이너 통신을 끊는다.
- 기대: `net.ipv4.ip_forward = 1` 한 줄.
- 되돌리기: `sudo rm /etc/sysctl.d/90-homevpn-ip-forward.conf`. `--remove`는 이 파일을 지우지 않는다.

**1-6. 바이너리 빌드**(sudo 없음. 세션이 이 폴더에 `main`의 최신 코드를 동기화하고 빌드해 두었다. 그 뒤 코드가 바뀌었으면 세션이 다시 동기화한 다음 실행한다)

```bash
(cd ~/VPN-app-m2-home-direct/client && cargo build --release --locked)
```

- 바뀌는 것: 홈의 빌드 폴더뿐이다.
- 기대: `Finished`로 시작하는 줄.
- 이상하면: 설치로 넘어가지 말고 출력을 알려 준다.

## 2. 키와 등록 (외부 기기가 정해진 뒤)

**2-1. 설정 폴더**

```bash
sudo install -d -m 0700 /etc/homevpn
```

- 바뀌는 것: root만 들어가는 폴더가 생긴다.
- 기대: 출력 없음.
- 되돌리기: `sudo rmdir /etc/homevpn`(비어 있을 때).

**2-2. WireGuard 키**

```bash
sudo -v &&
(umask 077; openssl genpkey -algorithm X25519 -out ~/agent.pem) &&
openssl pkey -in ~/agent.pem -outform DER | tail -c 32 | base64 | sudo tee /etc/homevpn/agent.key > /dev/null &&
sudo chmod 0600 /etc/homevpn/agent.key &&
openssl pkey -in ~/agent.pem -pubout -outform DER | tail -c 32 | base64 &&
shred -u ~/agent.pem
```

- 바뀌는 것: `/etc/homevpn/agent.key`가 생긴다.
- 기대: `=`로 끝나는 44자 한 줄. 이것이 공개키이고, 알려 줘도 되는 값이다.
- 이상하면: 공개키가 나오지 않으면 중간에 실패한 것이다. 처음부터 다시 실행한다(새 키로 바뀐다). 등록한 뒤에는 다시 실행하지 않는다. 등록한 공개키는 고칠 수 없어 새 이름으로 다시 등록해야 한다.

**2-3. 제어 서버용 키와 CSR**

```bash
sudo openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout /etc/homevpn/agent-control.key -out /etc/homevpn/agent-control.csr -subj /CN=<집 PC 기기 이름>
sudo cat /etc/homevpn/agent-control.csr
sudo openssl pkey -in /etc/homevpn/agent-control.key -pubout -outform DER | sha256sum
```

- 바뀌는 것: 키와 CSR 파일이 생긴다.
- 기대: `CERTIFICATE REQUEST` 블록과 64자 지문. 이 둘과 2-2의 공개키를 관리자(마스터 세션)에게 준다. `.key` 파일은 주지 않는다.
- 이상하면: 등록 전에는 다시 실행해도 된다.

**2-4. 외부 기기와 등록**: 외부 기기에서도 2-1~2-3과 같은 방법으로 WireGuard 키와 CSR을 만든다(파일 이름과 설정은 [usage.md](usage.md)의 "설정 파일" 중 `homes`). 그다음 관리자가 [ca-offline.md](ca-offline.md)의 "기기 등록"대로 두 기기를 서명·등록하고 쌍을 승인한다. 집 PC용 인증서와 `ca.pem`을 홈에 받는다.

**2-5. 인증서 넣기**

```bash
sudo install -m 0600 ~/<집 PC 기기 이름>.pem /etc/homevpn/agent-control.pem
sudo install -m 0600 ~/ca.pem /etc/homevpn/ca.pem
sudo openssl verify -CAfile /etc/homevpn/ca.pem /etc/homevpn/agent-control.pem
```

- 바뀌는 것: 인증서 두 개가 들어간다.
- 기대: `/etc/homevpn/agent-control.pem: OK`.
- 이상하면: OK가 아니면 멈추고 파일을 다시 받는다.

## 3. 설정

**3-1. 설정 파일**(`<...>`를 모두 바꿔서 붙인다)

```bash
sudo tee /etc/homevpn/agent.json > /dev/null <<'JSON'
{
  "peer": "<외부 기기 이름>",
  "peer_public_key": "<외부 기기 WireGuard 공개키>",
  "peer_tunnel_address": "10.99.0.1",
  "private_key_file": "/etc/homevpn/agent.key",
  "interface": "hvagent0",
  "tunnel_address": "10.99.0.2/24",
  "listen_port": 51821,
  "wan_interface": "<기본 경로의 dev>",
  "blocked_destinations": [],
  "control_server": "<서울 서버>:8443",
  "control_certificate": "/etc/homevpn/agent-control.pem",
  "control_key": "/etc/homevpn/agent-control.key",
  "control_ca": "/etc/homevpn/ca.pem",
  "stun_server": "<서울 서버>:3478",
  "diagnostic_port": 18080,
  "status_file": "/var/lib/homevpn-agent/status.json"
}
JSON
```

- 바뀌는 것: 설정 파일 하나.
- 기대: 출력 없음.
- 되돌리기: `sudo rm /etc/homevpn/agent.json`.

**3-2. 설정 검사와 포트 재확인**

```bash
cd ~/VPN-app-m2-home-direct
sudo env HOMEVPN_AGENT_CONFIG=/etc/homevpn/agent.json client/target/release/homevpn agent check
sudo ss -tulpn | grep -E ':(51821|18080) '
```

- 바뀌는 것: 없음.
- 기대: `설정 확인: 이상 없음`과 `hvagent0`. `ss` 줄은 아무것도 나오지 않는다.
- 이상하면: 메시지가 가리키는 항목을 고친다. 포트가 나오면 다른 번호를 고르고 외부 기기 설정도 맞춘다.

## 4. 설치 (여기서부터 10분)

시간은 4-1부터 센다. 10분이 지나면 Agent가 멈춘다. 그때는 `systemctl start`로 켜지 말고 4-1을 다시 실행한다. `start`로 켜면 되돌림 예약이 없다. 4-1을 다시 실행하면 10분이 새로 걸린다.

**4-1. 설치와 시작**

```bash
cd ~/VPN-app-m2-home-direct
sudo bash scripts/install-agent.sh
```

- 바뀌는 것: `/usr/local/bin/homevpn`, systemd 유닛, wireguard 모듈 자동 적재, firewalld `trusted`에 `hvagent0`, 10분 되돌림 예약, 서비스 시작.
- 기대: `firewalld: hvagent0를 trusted 영역에 넣음`, `10분 뒤 Agent를 멈춘다. ...`, 마지막 줄 `active`.
- 이상하면: `sudo systemctl stop homevpn-agent`로 멈추고 `sudo journalctl -u homevpn-agent -n 50 --no-pager`를 알려 준다. 고친 뒤에는 `sudo systemctl reset-failed homevpn-agent`를 하고 4-1을 다시 실행한다. `was already loaded`로 실패하면 되돌림이 실행 중인 것이니 30초 뒤 다시 한다.

**4-2. 새 SSH 창으로 접속**

- 기대: 새 접속이 된다.
- 이상하면: 살아 있는 창에서 `sudo systemctl stop homevpn-agent`. 살아 있는 창도 없으면 12분 기다린다.

**4-3. 되돌림 예약과 상태**

```bash
systemctl list-timers homevpn-agent-revert.timer --no-pager
sudo cat /var/lib/homevpn-agent/status.json; date +%s
sudo journalctl -u homevpn-agent -n 30 --no-pager
sudo ausearch -m avc -ts recent | grep -iE 'homevpn|comm="(nft|ip)"'
```

- 바뀌는 것: 없음.
- 기대: 타이머 하나, `"state": "WAITING"`, `last_check_unix`가 `date` 값과 몇 초 차이, `last_check_error`가 `null`, 로그에 오류 없음. 마지막 명령은 출력이 없거나 `<no matches>`.
- 주의: 시작 뒤 60초까지는 제어 서버에 닿지 않아도 `WAITING`이다. `last_check_unix`가 `null`이면 아직 닿지 않은 것이다.
- 이상하면: `BLOCKED`의 `reason`이 `pair_not_approved`면 2-4의 쌍 승인을, `unregistered_device`면 집 PC 등록을, `상대 공개키가 등록값과 다름`이면 3-1의 `peer_public_key`를, `제어 서버 확인 실패`면 `control_server` 주소와 인증서를 본다. `Operation not permitted`나 SELinux 거부가 있으면 멈추고 알려 준다. 이 유닛은 실제 기기에서 처음 도는 것이다.

**4-4. 설치 전과 비교**

```bash
(ip route show default; ip -4 rule; cat /etc/resolv.conf; sysctl net.ipv4.ip_forward) | diff ~/homevpn-before.txt - && echo 같음
sudo nft list table inet homevpn_agent | grep hook
sudo firewall-cmd --get-zone-of-interface=hvagent0
sudo podman ps -a --format '{{.Names}} {{.Status}}'
```

- 바뀌는 것: 없음.
- 기대: `같음`, filter 체인 둘이 `policy accept`, `trusted`, 컨테이너 목록이 1-3과 같다. 다른 기기에서 집 PC의 웹 서비스도 열어 본다.
- 이상하면: `sudo systemctl stop homevpn-agent` 뒤 다시 비교한다.

**4-5. 강제 종료 뒤 복구**

```bash
sudo systemctl kill -s KILL homevpn-agent; sleep 10; systemctl is-active homevpn-agent
```

- 바뀌는 것: Agent가 죽었다 5초 뒤 다시 뜬다.
- 기대: `active`.
- 이상하면: `sudo systemctl stop homevpn-agent`로 멈추고 로그를 알려 준다.

**4-6. 멈추면 원래대로 돌아오는지**

```bash
sudo systemctl stop homevpn-agent
sudo nft list table inet homevpn_agent; ip link show hvagent0; sysctl net.ipv4.ip_forward
systemctl is-active --quiet homevpn-agent-revert.timer && sudo systemctl start homevpn-agent || echo '예약이 없거나 시작 실패: 4-1부터 다시'
sleep 5; systemctl is-active homevpn-agent
```

- 바뀌는 것: Agent를 껐다 켠다. 되돌림 예약이 남아 있을 때만 켠다. 남은 시간은 4-1부터 센 그대로다.
- 기대: 표와 인터페이스는 없다는 오류, `ip_forward = 1`(Agent를 켜기 전 값), 마지막 줄 `active`.
- 이상하면: 표나 인터페이스가 남으면 [home-agent-install.md](home-agent-install.md) 6장 "손으로 정리".

## 5. 확정 또는 제거

**5-1. 확정**(4단계가 모두 기대대로일 때만. `systemctl list-timers homevpn-agent-revert.timer`의 남은 시간이 2분 아래거나 이미 멈췄으면 4-1을 다시 실행해 10분을 새로 얻는다)

```bash
cd ~/VPN-app-m2-home-direct
sudo bash scripts/install-agent.sh --confirm
sleep 20; systemctl is-active homevpn-agent; systemctl is-enabled homevpn-agent; systemctl list-timers homevpn-agent-revert.timer --no-pager
```

- 바뀌는 것: 되돌림 예약을 취소하고, 부팅 때 자동 시작을 켠다.
- 기대: `되돌림을 취소하고 자동 시작을 켰다.`, `active`, `enabled`, 타이머 0개.
- 이상하면: `inactive`면 확정과 되돌림이 겹쳐 Agent는 꺼지고 자동 시작만 켜진 것이다. 4-1부터 다시 한다.
- 되돌리기: `sudo systemctl disable --now homevpn-agent`. Agent를 멈추고 자동 시작만 끈다. firewalld `trusted`의 `hvagent0`, `/etc/modules-load.d/homevpn.conf`, `/usr/local/bin/homevpn`, 유닛 파일은 남는다. 모두 지우려면 5-2.

재부팅 시험은 컨테이너를 다시 켜는 방법을 확인한 뒤 따로 한다.

**5-2. 제거**

```bash
cd ~/VPN-app-m2-home-direct
sudo bash scripts/install-agent.sh --remove
```

- 바뀌는 것: 서비스, 유닛, 바이너리, 모듈 설정, firewalld 등록, 상태 폴더를 지운다. `/etc/homevpn`과 1-5의 파일은 남는다.
- 기대: `제거함. ...`
- 이상하면: `정리가 끝나지 않음`이 나오면 "손으로 정리" 뒤 다시 실행한다.
- 완전히 그만 쓸 때는 관리자가 제어 서버에서 이 기기를 `revoke`한다. 폐기한 이름은 다시 쓸 수 없다.

## 외부 기기: 집 밖 회선 시험을 무엇으로 할까

`connect home`은 Linux에서만 된다. Windows판은 서울 출구까지의 코드만 있고 가상 머신 검증 전이며, 집 연결은 범위에 없다. 집 LAN 안의 기기로는 시험이 되지 않는다(사설 주소 후보를 거르고, 집 공인 주소로 돌아오는 경로는 공유기에 달렸다).

사용자의 Windows PC는 데스크톱이고 Wi-Fi 어댑터가 없다(확인함). 휴대폰 회선은 USB 테더링으로만 붙일 수 있다. 따로 Windows 노트북과 휴대폰 핫스팟이 있고, 이 둘로 집 PC와의 UDP 직접 연결을 한 번 확인했다([m2-home-results.md](m2-home-results.md) ⑥).

| 선택지 | 필요한 것 | 장점 | 문제 |
|---|---|---|---|
| A. Windows PC의 VirtualBox에 작은 Linux 가상 머신 + 휴대폰 USB 테더링 | Debian 12 이상 ISO와 VM 하나, 테더링 되는 휴대폰, `nftables`·`iproute2`·`openssl` | 새 기기와 비용이 없다. 차단표와 DNS 변경이 VM 안에만 머문다. VirtualBox는 이미 설치됨 | USB 테더링이 되는지는 확인하지 않았다. VirtualBox NAT가 한 겹 더 있어 직접 연결이 실패할 수 있다(미확인). 실패하면 집 공유기 탓인지 가려지지 않는다. 시험 동안 PC가 테더링으로 나가야 한다 |
| **B. 노트북 + Linux 라이브 USB + 휴대폰 핫스팟 (두 번째)** | USB 메모리(노트북과 핫스팟은 있다) | 실제 사용과 가장 가깝다. 이 회선에서 UDP 직접 연결을 한 번 확인했다 | 노트북을 USB로 부팅해야 한다. 다른 기기이므로 이름과 키를 새로 등록하고 Agent의 `peer`를 바꿔야 한다. `/etc/resolv.conf`가 심볼릭 링크인 배포판(Ubuntu 등)은 연결을 거부한다. 차단표가 DHCP 갱신을 막아 오래 쓰지 못한다 |
| **C. 임시 EC2 Linux 서버, 시험 뒤 삭제 (먼저)** | 비용 승인. 아래 "C를 쓸 때" | 회선이 확실히 다르다. 집 PC와의 UDP 직접 연결은 Agent 없이 이미 확인했다([m2-home-results.md](m2-home-results.md) ⑥) | 1:1 NAT라 **이동통신망의 NAT는 확인하지 못한다**. 기본 경로를 바꾸면 SSH가 끊기므로 `connect`를 격리 네임스페이스에서 돌린다(`lab/real_home.sh`. 실험망에서만 확인했다) |
| D. Windows판의 집 연결을 기다림 | 개발 | 최종 사용 형태 | 아직 시작하지 않았다 |

- 순서: C에서 `lab/real_home.sh`로 집 출구와 누수를 자동 판정하고, 그다음 B로 짧게 연결만 확인한다. 이동통신망은 한 회선에서 UDP 직접 연결을 1회 확인했고, WireGuard와 Agent를 거친 연결은 미확인이다. B에서 ICE 연결성 검사가 실패하면 M3(중계)로 넘긴다.
- C는 서버를 지우면 키도 사라진다. 폐기는 아래 "C를 쓸 때"의 3번에서 한다. Agent는 외부 기기를 하나만 받으므로, 다음 기기를 쓸 때 `agent.json`의 `peer`와 `peer_public_key`를 바꾸고 4단계를 다시 한다.
- 빌드한 바이너리는 glibc 2.34 이상이 필요하다(확인함). Debian 12는 2.36이라 맞을 것으로 본다(실행하지 않음).

### C를 쓸 때: `lab/real_home.sh` 실행 순서

실제 EC2에서는 아직 돌리지 않았다. 실험망의 예행은 `make lab-real-home`이다.

1. 준비. 인스턴스는 Nitro 계열(t3 등)로 한다. 스크립트가 EC2인지 확인하는데, Xen 계열(t2 등)은 거부될 수 있다(미확인). 보안 그룹은 SSH만 열고 UDP 인바운드는 열지 않는다. 클라이언트 설정의 `dns`는 `1.1.1.1`이어야 한다(질의 출발지를 답해 주는 서버로 판정한다). SSH는 22번 포트로 붙는다. 집 PC에서 `<공유기 IP>:80`과 `<집 PC LAN IP>:22`에 연결되는지 먼저 본다. 원래 닫힌 곳이면 접근 제한을 확인한 것이 아니다.
2. 기본 시험. 저장소와 빌드한 바이너리(`client/target/release/homevpn`)가 있는 폴더에서 실행한다.

   ```bash
   sudo HV_CONFIG=<클라이언트 설정 JSON> HV_HOME_IP=<집 공인 IP> HV_HOME_BLOCKED="<공유기 IP>:80 <집 PC LAN IP>:22" \
     bash lab/real_home.sh --disposable-host <임시 EC2의 hostname>
   ```

   hostname은 `hostname`으로 본 값을 직접 적는다. `$(hostname)`으로 쓰면 다른 서버에서도 항상 맞아 확인이 되지 않는다. 끝나면 집 PC의 `/var/lib/homevpn-agent/status.json`에서 `pair`의 `remote`가 EC2의 공인 주소인지 본다.
3. 폐기 시험. **기본 시험이 끝난 뒤에 한다.** 폐기한 이름은 다시 쓸 수 없다. 같은 명령에 `--wait-revoke`를 더해 실행하고, `폐기 대기`가 나오면 제어 서버에서 `ec2-test-1`을 `revoke`한다.
4. 스크립트가 강제로 죽었으면 같은 명령에 `--cleanup`을 더해 호스트를 되돌린다.

### A를 쓸 때: 테더링으로 나가는지 확인하는 순서

공인 IP가 집과 다르다는 것만으로는 부족하다. PC에 VPN이 켜져 있으면 유선으로 나가도 다르게 보이고, 목적지마다 경로가 다를 수도 있다. `connect` 전에 차례로 본다.

1. 랜선이 꽂힌 상태에서 VPN을 모두 끄고, PC에서 `curl.exe -4 https://checkip.amazonaws.com`으로 집 공인 IP를 적어 둔다.
2. 휴대폰의 Wi-Fi를 끄고 USB 테더링을 켠다. 휴대폰이 집 Wi-Fi에 붙어 있으면 테더링이 집 회선으로 나갈 수 있다. **PC의 랜선을 뺀다.** 그동안 이 PC에서 집 PC로 SSH가 되지 않는다.
3. PC의 PowerShell에서 실제 상대로 가는 경로를 본다. 세 줄 모두 테더링 어댑터여야 한다. VPN 어댑터가 나오면 그 프로그램을 끝내고 다시 본다.

   ```powershell
   '<서울 서버>','<집 공인 IP>','1.1.1.1' | % { Find-NetRoute -RemoteIPAddress $_ | Where-Object NextHop | Select-Object InterfaceAlias,NextHop }
   ```

4. VM에서 `wget -4qO- https://checkip.amazonaws.com`. 1번의 집 공인 IP와 달라야 한다. 휴대폰 브라우저에서 본 주소와 같거나 같은 통신사의 주소인지도 본다.
5. `connect`한다. 확인은 연결 중 VM의 `status --json`으로 한다.
6. 끝나면 랜선을 다시 꽂고 집 PC의 `/var/lib/homevpn-agent/status.json`에서 `pair`의 `remote`가 통신사 주소인지 본다. 실제 UDP 경로의 증거다. 다음 연결을 시도하기 전까지 남는다.

### 외부 기기 키가 정해지기 전에 설치해도 되나

**4단계 설치는 외부 기기 키를 만든 뒤에 한다. 1단계만 먼저 한다.**

- 가짜 키를 넣어도 `agent check`는 통과한다. 그러나 쌍이 승인되지 않아 `WAITING`이 되지 못하고 `BLOCKED`(`pair_not_approved`)에 머문다.
- 그 상태로도 유닛 샌드박스, SELinux, firewalld, 되돌림은 확인할 수 있다. 하지만 집 PC 등록이 먼저 필요하고, 실제 키가 나오면 설정과 확인을 다시 해야 한다.
- 가짜 외부 기기를 등록하면 그 이름을 다시 쓸 수 없다.
- 외부 기기에 필요한 것은 이름과 키뿐이다. 임시 EC2를 띄우면 바로 나오므로 기다리는 이득이 더 크다.
