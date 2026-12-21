# HomeVPN 포팅 매뉴얼(설치·배포 안내서)

기준: `main` `f0fdf8a`(2026-12-21). 이 저장소를 새 환경에 처음 올리는 사람이 빈 기기에서 순서대로 따라 하도록 쓴다. 설치한 뒤의 사용법은 [usage.md](usage.md)에 있다.

**검증 범위.** 이 문서의 절차 중 실제로 실행해 확인한 것은 개발 환경 준비, 빌드, 격리 실험망 검증, 제어 서버 관리 명령(격리 네임스페이스 안)뿐이다. 실서버(AWS 서울 리전)의 게이트웨이와 제어 서버 설치, 실제 노트북의 클라이언트 설치는 코드에서 옮긴 절차이고 실행하지 않았다. 각 절에 **[실행 확인]**, **[코드로만 확인]**, **[준비 중]**으로 표시한다.

## 1. 구성

```mermaid
flowchart LR
  laptop["외부 클라이언트<br/>노트북, homevpn CLI"]
  seoul["서울 서버<br/>AWS 서울 리전<br/>게이트웨이(gateway.sh)<br/>제어 서버(control.server)"]
  home["집 PC<br/>Home Agent(준비 중)"]
  internet(("인터넷"))
  laptop -- "WireGuard UDP 51820<br/>(서울 출구)" --> seoul
  seoul -- "masquerade" --> internet
  laptop -. "TLS 1.3 상호 인증 TCP 8443<br/>(후보 교환, 집 출구용)" .-> seoul
  home -. "TLS 1.3 상호 인증 TCP 8443" .-> seoul
  laptop -. "WireGuard 직접 경로(준비 중)" .-> home
  home -. "집 출구(준비 중)" .-> internet
```

| 기기 | 역할 | 지금 있는 코드 |
|---|---|---|
| 외부 클라이언트(노트북, Linux) | 출구를 골라 연결. 터널 밖 트래픽 차단 | `client/`(Rust CLI `homevpn`) |
| 서울 서버 | ① 클라우드 출구 게이트웨이: WireGuard 종단, 인터넷 방향 전달과 송신 주소 변환 ② 제어 서버: 기기 승인·폐기, 세션 발급, 후보 교환. 계획서는 한 대에 함께 두는 것을 허용한다 | `scripts/gateway.sh`, `control/` |
| 집 PC(Linux) | 집 출구(Home Agent). 개발 중에는 Linux 검증 기기(Target PC)도 겸한다 | 준비 중 |
| 개발 PC | 저장소 편집. Linux 전용 검증은 SSH로 Linux 기기에서 한다 | - |

서울 출구는 지금 제어 서버 없이 설정 파일만으로 동작한다. 제어 서버는 집 직접 연결의 후보 교환에 쓰인다(집 쪽은 준비 중).

## 2. 기기별 요구 사항

값은 `scripts/doctor.sh`, `pyproject.toml`, `client/Cargo.toml`, 코드가 부르는 명령, 결과 문서의 검증 환경에서 확인했다.

### 공통 검증 환경(Linux 실험 기기)

| 항목 | 요구 | 검증 환경에서 확인한 값 |
|---|---|---|
| OS | Linux | Rocky Linux 9.5, 커널 5.14.0-503.23.1.el9_5 |
| WireGuard | 커널 모듈(`wg` 명령은 필요 없다) | 모듈 있음 |
| 사용자 네임스페이스 | 비특권 사용자 네임스페이스(`unshare -rnmpf`) | 가능 |
| Python | 3.9 이상(`requires-python = ">=3.9"`) | 3.9.21 |
| Python 패키지 | `aioice==0.10.2`, `pyroute2==0.9.8`(`uv.lock` 고정) | - |
| uv | `uv sync --locked`가 되는 버전 | 0.14.0 |
| Rust | `cargo`, edition 2021 | rustc·cargo 1.100.1 |
| 명령 | `ip`, `nft`, `ping`, `python3`, `make`, `bash`, `openssl`, `unshare`, `bc`, `uv`, `curl`, `dig`, `cargo` | nftables 1.0.9, iproute2 6.2.0, curl 7.76.1, dig 9.16.23 |
| openssl | 제어 서버 관리 CLI와 루프백 TLS 시험은 3.0 이상(`-noenc`, `x509 -req -subj`) | 3.5.5 |
| 권한 | 일반 사용자. root와 sudo 필요 없음 | - |

`make doctor`가 위 명령, 사용자 네임스페이스, WireGuard 모듈, 가상환경을 확인한다.

### 외부 클라이언트

| 항목 | 요구 |
|---|---|
| OS | Linux. WireGuard 커널 모듈 |
| 실행 권한 | root(nft, `ip rule`, WireGuard netlink, `/etc/resolv.conf` 쓰기) |
| 명령 | `nft`, `ip`, `ping`(코드가 직접 부른다) |
| DNS | `/etc/resolv.conf`가 일반 파일이어야 한다. 심볼릭 링크(systemd-resolved)면 연결을 거부한다 |
| 빌드 | Rust(`cargo`). 다른 기기에서 빌드해 실행 파일만 옮겨도 된다(같은 아키텍처) |

### 서울 서버

| 항목 | 요구 |
|---|---|
| OS | Linux, WireGuard 커널 모듈. 만들어 둔 서버는 Lightsail, Ubuntu 24.04(`docs/steps.md`) |
| 게이트웨이 | root. `bash`, `ip`, `nft`, `sysctl`, pyroute2가 있는 파이썬(`PYTHON` 변수). `wg` 명령은 필요 없다 |
| 제어 서버 | Python 3.9 이상(표준 라이브러리만), openssl 3.0 이상 |

### 열어야 하는 포트

| 기기 | 방향 | 포트 | 용도 |
|---|---|---|---|
| 서울 서버 | 인바운드 | UDP `LISTEN_PORT`(예: 51820) | WireGuard(서울 출구) |
| 서울 서버 | 인바운드 | TCP 8443(`control.server --port`의 기본값) | 제어 서버. 제어 서버를 띄울 때만 |
| 서울 서버 | 인바운드 | TCP 22 | 관리 SSH. 관리하는 주소로만 연다 |
| 외부 클라이언트, 집 PC | 인바운드 | 없음 | 집 공유기 포트를 열지 않는 것이 목표다(계획서 2장) |

STUN/TURN 포트는 아직 없다(M3).

## 3. 개발 환경 준비와 빌드 **[실행 확인]**

Linux 실험 기기에서 일반 사용자로 한다. Target PC에서 2026-12-21에 아래 순서로 실행해 모두 통과했다.

1. 저장소를 받는다.

   ```
   git clone <저장소 주소>
   cd <저장소 폴더>
   ```

   여러 작업을 한 기기에서 돌릴 때는 작업마다 폴더를 따로 둔다(`~/VPN-app-<worktree 이름>`). 개발 PC에서 동기화하는 명령은 `CLAUDE.md`의 "환경"에 있다.

2. 진단한다. 읽기 전용이다.

   ```
   make doctor
   ```

   마지막 줄이 `결과: lab 실행 가능`이어야 한다. 가상환경이 아직 없으면 `WARN 가상환경 없음`이 나오는데, 다음 단계에서 만든다. Rust를 rustup으로 홈 디렉터리에 설치했다면 비대화형 SSH 셸에는 `cargo`가 PATH에 없어 `FAIL 명령 cargo 없음`이 나올 수 있다. `export PATH=$HOME/.cargo/bin:$PATH` 뒤에 다시 실행한다.

3. Python 의존성을 설치한다. `requirements.txt`는 쓰지 않는다.

   ```
   uv sync --locked
   ```

   `make lab-*`도 첫 실행 때 이 명령을 부른다(인터넷 필요).

4. Rust를 설치한다(없을 때). sudo 없이 홈 디렉터리에 rustup으로 설치한다. 설치 방법은 rustup 공식 안내를 따른다.

5. 단위 테스트와 클라이언트 검사를 돌린다. 권한이 필요 없다.

   ```
   make test           # Python 단위 테스트 37개(2026-12-21 실행: Ran 37 tests ... OK)
   make client-check   # cargo fmt --check, cargo clippy -D warnings, cargo test(11개 통과)
   ```

6. 클라이언트를 빌드한다. 결과는 `client/target/release/homevpn`이다.

   ```
   cd client && cargo build --release --locked
   ```

### 격리 실험망 검증 명령

모두 비특권 사용자 네임스페이스 안에서 돈다. 호스트의 기본 경로, DNS, 방화벽을 바꾸지 않는다. 결과는 `.lab/results/`에 남는다.

| 명령 | 확인하는 것 |
|---|---|
| `make lab-fixed` | NAT 없이 두 기기를 공용 구간에 바로 붙여 ICE와 어댑터를 거친 WireGuard 터널로 양방향 ping 100개. 제3자 데이터그램을 어댑터가 버리는지 |
| `make lab-direct` | 두 NAT 뒤에서 직접 연결, 양방향 ping 100개. 3회 연속 |
| `make lab-blocked` | 피어 간 UDP만 막았을 때 제한 시간(기본 15초, `HV_TIMEOUT`) 안에 차단 상태로 끝나는지 |
| `make lab-measure` | 어댑터 비용(RTT, 지연, 처리량, CPU), MTU, 루프백 접근 제한. 3회, 회차당 약 4분 30초. 같은 기기의 빌드가 끝나기를 기다린다 |
| `make lab-exit` | 서울 출구: 연결, 송신 IP, DNS 경로, 터널 밖 IPv6·LAN 차단, 게이트웨이 접근 제한, 바깥 인터페이스 캡처, 반복 호출, 해제 전후 비교, 강제 종료 뒤 정리, 손 복구, `gateway.sh` 반복 실행과 `down`. 2026-12-21 실행: 53개 항목 통과 |
| `make lab-exit-blocked` | 게이트웨이 불가, 잘못된 키, 폐기한 피어, 송신 IP 불일치가 BLOCKED로 끝나고 평문이 나가지 않는지. 2026-12-21 실행: 37개 항목 통과 |
| `make lab-control` | `lab-direct`의 망에서 후보 교환을 제어 서버로 하고, 폐기 뒤 활성 세션이 거부되기까지의 시간. 3회 |
| `make lab-clean` | 실행 중인 실험을 끝내고, 시작 때와 호스트의 기본 경로·DNS가 같은지 비교. 여러 번 실행해도 된다 |

각 명령의 관측값은 [m0-results.md](m0-results.md), [m1-results.md](m1-results.md), [m2-control-results.md](m2-control-results.md), [adapter-measure-results.md](adapter-measure-results.md)에 있다. CPU·처리량 측정(`lab-measure`)은 다른 빌드와 겹치면 흔들린다. 실행 전에 `uptime`으로 부하를 본다.

## 4. 게이트웨이 서버 설치

### 4.1 인스턴스와 방화벽 **[코드로만 확인]**

- 클라우드 인스턴스 한 대. 만들어 둔 서버는 AWS Lightsail(서울 리전), Ubuntu 24.04다. 요금(공인 IPv4, 월 기본료, 전송 포함량, 초과 단가)은 만들기 전에 확인하고 사용자 승인을 받는다. 구체 사양은 저장소에 기록되어 있지 않다.
- 클라우드 방화벽: UDP `LISTEN_PORT`(예: 51820)를 연다. SSH(22)는 관리하는 주소로만 연다. 제어 서버를 같은 서버에 둘 때만 TCP 8443을 연다.
- Lightsail에서 확인된 특성([m1-results.md](m1-results.md)의 "실험망과 실제 호스트의 차이"): 바깥 인터페이스 이름 `ens5`, 공인 주소는 사설 주소(172.26.x.x) 뒤 1:1 변환, 바깥 MTU 9001.

### 4.2 키 생성 **[실행 확인: 실험망과 같은 명령]**

서버에서 root로 실행한다. `wg` 명령 없이 openssl로 만든다(`lab/exit.sh`가 쓰는 방법).

```
umask 077
mkdir -p /etc/homevpn-gateway
openssl genpkey -algorithm X25519 -out /tmp/gw.pem
openssl pkey -in /tmp/gw.pem -outform DER | tail -c 32 | base64 > /etc/homevpn-gateway/private.key
openssl pkey -in /tmp/gw.pem -pubout -outform DER | tail -c 32 | base64 > /etc/homevpn-gateway/public.key
rm /tmp/gw.pem
chmod 600 /etc/homevpn-gateway/private.key
```

`public.key`의 내용이 클라이언트 설정의 `public_key`가 된다. 클라이언트 키도 같은 방법으로 클라이언트에서 만든다(5장).

### 4.3 pyroute2 준비 **[코드로만 확인]**

`gateway.sh`는 `wg` 명령 대신 `PYTHON` 변수의 파이썬과 pyroute2로 키와 피어를 설정한다. 둘 중 하나를 쓴다.

- 저장소를 서버에 받고 `uv sync --locked`로 만든 `.venv/bin/python`(pyroute2 0.9.8 고정, 실험망과 같은 버전)
- 배포판 패키지 `python3-pyroute2`(m1-results에 적힌 방안. 버전 호환은 확인하지 않았다. 시스템 패키지 설치는 사용자 승인 대상이다)

### 4.4 설정 파일 **[코드로만 확인]**

`gateway.sh`가 `.`으로 읽는 셸 변수 파일이다. 예: `/etc/homevpn-gateway/gateway.conf`. 셸 코드로 실행되므로 root만 쓸 수 있게 둔다.

```
WG_INTERFACE=wg0
WAN_INTERFACE=ens5
TUNNEL_ADDRESS=10.66.0.1/24
LISTEN_PORT=51820
PRIVATE_KEY_FILE=/etc/homevpn-gateway/private.key
PEERS="<클라이언트 공개키>,10.66.0.2/32"
BLOCKED_DESTINATIONS="169.254.0.0/16 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10 <게이트웨이 공인 IPv4>/32"
PYTHON=<pyroute2가 있는 파이썬 경로>
STATE_DIR=/var/lib/homevpn-gateway
```

| 변수 | 뜻 |
|---|---|
| `WG_INTERFACE` | 만들 WireGuard 인터페이스 이름. 같은 이름의 WireGuard가 아닌 인터페이스가 있으면 아무것도 바꾸지 않고 멈춘다 |
| `WAN_INTERFACE` | 인터넷 방향 인터페이스. 서버마다 다르다(`ip -o -4 route show default`의 `dev`) |
| `TUNNEL_ADDRESS` | 게이트웨이의 터널 주소(IPv4만). 주소 부분이 클라이언트의 `tunnel_check_ip` |
| `LISTEN_PORT` | WireGuard UDP 포트. 클라이언트 `endpoint`의 포트, 클라우드 방화벽과 같아야 한다 |
| `PRIVATE_KEY_FILE` | 게이트웨이 개인키 |
| `PEERS` | 공백으로 나눈 `<공개키>,<허용 주소>[,<허용 주소>...]`. 허용 주소는 클라이언트의 `tunnel_address`. 여기에 없는 기기는 연결되지 않는다 |
| `BLOCKED_DESTINATIONS` | 터널에서 가지 못하게 막을 IPv4 대역(메타데이터, 사설망, CGNAT). 실서버는 게이트웨이 자신의 공인 IPv4(/32)도 넣는다(1:1 NAT 헤어핀으로 관리 포트에 닿는 것을 막으려고) |
| `PYTHON` | pyroute2가 있는 파이썬 |
| `STATE_DIR` | `ip_forward`의 원래 값을 남기는 디렉터리 |

### 4.5 올리기와 확인 **[실서버 미실행. 실험망에서 같은 스크립트 실행 확인]**

```
bash scripts/gateway.sh up /etc/homevpn-gateway/gateway.conf
```

`up`이 하는 일, 순서대로:

1. `STATE_DIR/ip_forward`에 원래 값을 처음 한 번만 남긴다.
2. nft `table inet homevpn_gateway`: 터널 → 게이트웨이 자신은 ICMP echo만 허용(SSH 등 차단), 터널 → 밖은 IPv6 차단·`BLOCKED_DESTINATIONS` 차단·`WAN_INTERFACE`로 가는 IPv4만 허용하고 masquerade, 밖 → 터널은 응답만. 게이트웨이 자신의 송신은 건드리지 않는다.
3. WireGuard 인터페이스를 지우고 다시 만들어 `PEERS`의 피어만 둔다(다시 올리면 연결이 잠깐 끊긴다). MTU 1420.
4. 마지막에 `net.ipv4.ip_forward=1`.

반복 실행해도 같은 상태가 된다. 확인:

```
ip -d link show wg0                       # wireguard 인터페이스, mtu 1420, UP
ip -4 addr show wg0                       # TUNNEL_ADDRESS
nft list table inet homevpn_gateway       # 위 규칙
sysctl net.ipv4.ip_forward                # 1
```

끝으로 클라이언트에서 `homevpn connect <출구 이름>`이 CONNECTED가 되는지 본다(5장).

### 4.6 되돌리기

```
bash scripts/gateway.sh down /etc/homevpn-gateway/gateway.conf
```

이 스크립트가 만든 WireGuard 인터페이스와 nft 표만 지우고 `ip_forward`를 처음 값으로 되돌린다. 같은 이름의 WireGuard가 아닌 인터페이스는 지우지 않는다. 키와 설정 파일은 남는다.

### 4.7 재부팅 뒤 유지 **[준비 중]**

`gateway.sh up`의 결과(인터페이스, nft 표, `ip_forward`)는 재부팅하면 사라진다. 자동으로 다시 올리는 systemd 유닛과 실서버 배포 절차는 서울 서버 실배포 작업(m1-server-deploy)이 병합되면 이 절에 채운다.

## 5. 클라이언트 설치 **[코드로만 확인. 실제 노트북 미실행]**

실제 노트북에 쓰기 전에 [m1-results.md](m1-results.md)의 "실제 호스트 적용 전에 남은 일"(DHCP 예외, DNS 관리자 연동, 재부팅 뒤 정리)을 먼저 처리해야 한다. 이 작업은 **준비 중**이다(실제 기기 적용 작업이 병합되면 채운다). 아래는 지금 코드 기준의 설치 절차다.

1. 빌드한다(3장 6단계). 실행 파일 `client/target/release/homevpn`을 root만 쓸 수 있는 경로에 둔다(예: `/usr/local/bin/homevpn`).
2. 클라이언트 키를 만든다. 4.2와 같은 명령으로 `/etc/homevpn/private.key`(0600, root 소유)와 공개키를 만든다. 앱은 키 파일 권한을 검사하지 않으므로 직접 맞춘다.
3. 공개키를 게이트웨이 `PEERS`에 `<클라이언트 공개키>,10.66.0.2/32`로 넣고 `gateway.sh up`을 다시 실행한다.
4. 설정 파일 `/etc/homevpn/config.json`을 만든다. 항목은 [usage.md](usage.md#설정-파일).
5. `/etc/resolv.conf`가 일반 파일인지 확인한다(`ls -l /etc/resolv.conf`). 심볼릭 링크면 지금은 지원하지 않는다.
6. root로 연결하고 확인한다.

   ```
   homevpn connect seoul
   homevpn status --json
   homevpn disconnect
   ```

문제가 생기면 [usage.md](usage.md#문제-해결)의 확인 순서와 잠겼을 때의 복구 절차를 따른다.

## 6. 제어 서버 설치

### 6.1 초기화 **[실행 확인: 격리 네임스페이스]**

서버에서 저장소 루트에 `uv sync --locked`를 한 뒤 실행한다. `--server-name`은 클라이언트가 접속할 주소다. IP면 IP SAN, 아니면 DNS SAN으로 서버 인증서에 들어간다.

```
.venv/bin/python -m control.admin --dir <디렉터리> init --server-name <서버 공인 IP 또는 도메인>
```

`<디렉터리>`(예: `/var/lib/homevpn-control`)에 만들어지는 파일:

| 파일 | 내용 | 권한(실행해 확인) |
|---|---|---|
| `ca.key` | 사설 CA 개인키(EC P-256, 3650일). 기기 인증서를 서명한다 | 0600 |
| `ca.pem` | CA 인증서. 모든 기기에 나눠 준다 | 0600(umask 077) |
| `server.key` | 서버 TLS 개인키 | 0600 |
| `server.pem` | 서버 인증서(`serverAuth`, 825일) | 0600 |
| `control.db` | SQLite: 기기, 쌍, 세션, 후보 | 0600 |

디렉터리는 0700이다. 이미 `ca.key`가 있으면 `이미 초기화됨`으로 멈춘다. 서버를 실행할 계정만 이 디렉터리를 읽게 둔다.

### 6.2 서버 실행 **[실행 확인: 격리 네임스페이스의 루프백]**

```
.venv/bin/python -m control.server --dir <디렉터리> [--listen 0.0.0.0] [--port 8443] [--session-ttl 600]
```

| 인자 | 기본값 | 뜻 |
|---|---|---|
| `--dir` | (필수) | `init`이 만든 디렉터리 |
| `--listen` | `0.0.0.0` | 들을 주소 |
| `--port` | `8443` | TCP 포트 |
| `--session-ttl` | `600` | 세션 만료(초). 실험값이다 |

듣기 시작하면 표준 오류에 `op=listen port=8443` 줄이 나온다. TLS 1.3만, 클라이언트 인증서 필수다. 인증서 없는 접속은 TLS 단계에서 끊긴다(`op=tls status=rejected`). 프로세스를 상주시키는 방법(systemd 등)은 **준비 중**이다(실서버 배포 작업이 병합되면 채운다).

### 6.3 기기 등록

[usage.md](usage.md#기기-승인)의 "기기 승인" → "쌍 승인" 순서로 한다. 기기에는 자기 키(`device.key`), 발급받은 인증서(`device.pem`), `ca.pem`이 있어야 한다.

### 6.4 실서버 배포 전에 남은 일

[m2-control-results.md](m2-control-results.md)의 "실서버 배포 전에 남은 일"을 먼저 정한다: CA 키 보관(오프라인), 인증 전 연결 폭주에 대한 앞단 속도 제한, 인증서 갱신 절차, 서버 인증서 이름, 세션 만료와 장애 때 유지 시간, Rust 클라이언트 호환, 로그 보관과 DB 백업, 쌍 승인 해제.

## 7. 집 PC(Home Agent) **[준비 중]**

Rust Home Agent와 `homevpn connect home`은 아직 `main`에 없다. 집 직접 연결 작업(m2-home-direct)이 병합되면 요구 사항(전달·NAT·방화벽 설정, sudo 필요 작업), 설치, 제어 서버 등록, 확인 방법을 이 절에 채운다.

## 8. 환경마다 바꿔야 하는 값

| 값 | 예시(실험망 또는 기본값) | 넣는 곳 |
|---|---|---|
| 게이트웨이 공인 IPv4 | `203.0.113.10`(실험망) | 클라이언트 `endpoint`, `expected_egress_ip`. 게이트웨이 `BLOCKED_DESTINATIONS`(/32) |
| WireGuard 포트 | `51820` | 게이트웨이 `LISTEN_PORT`, 클라이언트 `endpoint`, 클라우드 방화벽 |
| 게이트웨이 바깥 인터페이스 | `ens5`(Lightsail), `wan`(실험망) | 게이트웨이 `WAN_INTERFACE` |
| 게이트웨이 터널 인터페이스 | `wg0` | 게이트웨이 `WG_INTERFACE` |
| 터널 주소 대역 | 게이트웨이 `10.66.0.1/24`, 클라이언트 `10.66.0.2/32` | 게이트웨이 `TUNNEL_ADDRESS`·`PEERS`, 클라이언트 `tunnel_address`·`tunnel_check_ip` |
| 차단 대역 | `169.254.0.0/16 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10` | 게이트웨이 `BLOCKED_DESTINATIONS` |
| 터널 DNS | 공용 DNS IPv4 | 클라이언트 `dns` |
| 확인 서버 | `192.0.2.10:80`(실험망) | 클라이언트 `egress_check`. 실서버용은 미정 |
| 키 경로 | `/etc/homevpn/private.key`, `/etc/homevpn-gateway/private.key` | 클라이언트 `private_key_file`, 게이트웨이 `PRIVATE_KEY_FILE` |
| 클라이언트 상태 디렉터리 | `/var/lib/homevpn` | 클라이언트 `state_dir` |
| 클라이언트 설정 경로 | `/etc/homevpn/config.json` | 환경 변수 `HOMEVPN_CONFIG` |
| 게이트웨이 상태 디렉터리 | `/var/lib/homevpn-gateway` | 게이트웨이 `STATE_DIR` |
| pyroute2 파이썬 | `.venv/bin/python` | 게이트웨이 `PYTHON` |
| 제어 서버 이름 | 서버 공인 IP 또는 도메인 | `control.admin init --server-name` |
| 제어 서버 포트와 디렉터리 | `8443`, `<디렉터리>` | `control.server --port`, `--dir` |
| 연결 제한 시간 | `10` | 클라이언트 `connect_timeout_seconds` |

코드에 고정된 값(바꾸려면 코드 수정): 클라이언트 인터페이스 `hv0`, fwmark·경로표 `18518`, 규칙 우선순위 `31999`~`32001`, nft 표 `inet homevpn`(클라이언트)·`inet homevpn_gateway`(게이트웨이), 게이트웨이 터널 MTU `1420`, keepalive 25초. 같은 값을 쓰는 다른 프로그램이 있으면 충돌하는지 먼저 본다.

## 9. 보안 점검 목록

### 저장소에 넣지 않는 것

- [ ] WireGuard 개인키(클라이언트, 게이트웨이), 제어 서버의 `ca.key`, `server.key`, 기기 TLS 키
- [ ] 인증서와 `control.db`(기기 목록, 후보 주소가 있다)
- [ ] 서버·집 PC의 실제 주소, 계정, `.env`, 실제 값이 든 `config.json`·`gateway.conf`
- [ ] 커밋 전에 `git diff --cached`로 위 내용이 없는지 본다. 파일은 `git add <파일>`로 지정해 올린다

### 키 파일 권한

- [ ] 클라이언트 `private_key_file`: 0600, root 소유(앱이 검사하지 않는다)
- [ ] 게이트웨이 `PRIVATE_KEY_FILE`과 `gateway.conf`: 0600, root 소유(`gateway.conf`는 root가 셸로 실행한다)
- [ ] 제어 서버 디렉터리 0700, `ca.key`·`server.key`·`control.db` 0600(`init`이 맞춘다). CA 키는 승인 때만 필요하므로 오프라인 보관을 검토한다
- [ ] 클라이언트 `state_dir` 0700(앱이 만든다). 상태 파일에는 키가 들어가지 않는다(`make lab-exit`가 확인)

### 열어 둔 포트

- [ ] 서울 서버 인바운드는 UDP `LISTEN_PORT`, 제어 서버를 쓸 때 TCP 8443, 관리 주소로 제한한 SSH만
- [ ] 게이트웨이 nft가 터널에서 게이트웨이 자신으로는 ICMP echo만 받는지(`nft list table inet homevpn_gateway`)
- [ ] `BLOCKED_DESTINATIONS`에 게이트웨이 공인 IPv4(/32)가 있는지
- [ ] 제어 서버 앞단의 출발지별 연결 속도 제한(미정, 6.4)

### 폐기 절차

1. 제어 서버: `.venv/bin/python -m control.admin --dir <디렉터리> revoke <이름>`. 새 세션과 기존 세션 요청이 바로 거부된다.
2. 서울 게이트웨이: `PEERS`에서 그 기기의 공개키를 빼고 `bash scripts/gateway.sh up <설정 파일>`. 다시 올리면 남은 피어만 연결된다(`make lab-exit-blocked`가 폐기한 피어의 BLOCKED를 확인).
3. 기기를 잃어버렸다면 그 기기의 WireGuard 키와 TLS 키는 다시 쓰지 않는다. 새 기기는 새 키로 다시 승인한다.
4. 집 PC 쪽 폐기 반영(활성 터널 끊기)은 준비 중이다(Home Agent 병합 뒤).
