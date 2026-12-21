# HomeVPN 포팅 매뉴얼(설치·배포 안내서)

기준: `main` `5420013`(2026-12-22). 이 저장소를 새 환경에 처음 올리는 사람이 빈 기기에서 순서대로 따라 하도록 쓴다. 설치한 뒤의 사용법은 [usage.md](usage.md)에 있다.

**검증 범위.** 실제로 실행해 확인한 것: 개발 환경 준비, 빌드, 격리 실험망 검증, 제어 서버 관리 명령(격리 네임스페이스 안), 서울 서버의 게이트웨이 설치·재부팅 유지·폐기와 실서버 검증(클라이언트는 Linux 검증 기기의 비특권 네임스페이스), 실험망의 Rust 피어 직접 연결(`make lab-rust`). 실행하지 않은 것: 제어 서버의 실서버 설치, 실제 노트북의 클라이언트 설치. 각 절에 **[실행 확인]**, **[코드로만 확인]**, **[준비 중]**으로 표시한다.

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
| 외부 클라이언트(노트북, Linux) | 출구를 골라 연결. 터널 밖 트래픽 차단 | `client/`(Rust CLI `homevpn`). 집 직접 연결용 ICE·어댑터·제어 서버 클라이언트(`ice.rs`, `control.rs`)는 실험 전용 `homevpn peer`에서만 쓴다 |
| 서울 서버 | ① 클라우드 출구 게이트웨이: WireGuard 종단, 인터넷 방향 전달과 송신 주소 변환 ② 제어 서버: 기기 승인·폐기, 세션 발급, 후보 교환. 계획서는 한 대에 함께 두는 것을 허용한다 | `scripts/gateway.sh`, `control/` |
| 집 PC(Linux) | 집 출구(Home Agent). 개발 중에는 Linux 검증 기기(Target PC)도 겸한다 | 준비 중(`homevpn agent`, 다음 PR) |
| Windows 클라이언트 | 외부 클라이언트의 Windows판 | 준비 중(개발 중, 아직 병합된 것 없음) |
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
| C 컴파일러 | `cc`. 클라이언트 의존성 ring을 빌드한다 | GCC 11.5.0 |
| 명령 | `ip`, `nft`, `ping`, `python3`, `make`, `bash`, `openssl`, `unshare`, `bc`, `uv`, `curl`, `dig`, `cargo` | nftables 1.0.9, iproute2 6.2.0, curl 7.76.1, dig 9.16.23 |
| openssl | 제어 서버 관리 CLI와 루프백 TLS 시험은 3.0 이상(`-noenc`, `x509 -req -subj`) | 3.5.5 |
| 권한 | 일반 사용자. root와 sudo 필요 없음 | - |

`make doctor`가 위 명령, 사용자 네임스페이스, WireGuard 모듈, 가상환경을 확인한다. 실서버 검증(4.9)에만 쓰는 `slirp4netns`는 없으면 FAIL이 아니라 WARN으로 알린다.

### 외부 클라이언트

| 항목 | 요구 |
|---|---|
| OS | Linux. WireGuard 커널 모듈 |
| 실행 권한 | root(nft, `ip rule`, WireGuard netlink, `/etc/resolv.conf` 쓰기) |
| 명령 | `nft`, `ip`, `ping`(코드가 직접 부른다) |
| DNS | `/etc/resolv.conf`가 일반 파일이어야 한다. 심볼릭 링크(systemd-resolved)면 연결을 거부한다 |
| 빌드 | Rust(`cargo`), C 컴파일러(ring 빌드). 다른 기기에서 빌드해 실행 파일만 옮겨도 된다(같은 아키텍처) |

### 서울 서버

| 항목 | 요구 |
|---|---|
| OS | Linux, WireGuard 커널 모듈. 만들어 둔 서버는 Lightsail 서울, Ubuntu 24.04 LTS, 메모리 1GB, vCPU 2, SSD 40GB(4.1) |
| 게이트웨이 | root, systemd. `bash`, `ip`, `nft`, `sysctl`, pyroute2가 있는 파이썬(`PYTHON` 변수, 실서버는 apt `python3-pyroute2` 0.7.11). `wg` 명령은 필요 없다 |
| 제어 서버 | Python 3.9 이상(표준 라이브러리만), openssl 3.0 이상 |

### 열어야 하는 포트

| 기기 | 방향 | 포트 | 용도 |
|---|---|---|---|
| 서울 서버 | 인바운드 | UDP `LISTEN_PORT`(51820) | WireGuard(서울 출구). 모든 IPv4에 연다 |
| 서울 서버 | 인바운드 | TCP 22 | 관리 SSH. 관리 PC의 공인 IP만 |
| 서울 서버 | 인바운드 | TCP 8443(`control.server --port`의 기본값) | 제어 서버. 제어 서버를 띄울 때만(지금은 닫혀 있다) |
| 외부 클라이언트, 집 PC | 인바운드 | 없음 | 집 공유기 포트를 열지 않는 것이 목표다(계획서 2장) |

지금 서울 서버(Lightsail 방화벽)에 열린 것은 UDP 51820과 TCP 22뿐이다. STUN/TURN 포트는 아직 없다(M3).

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
   make test           # Python 단위 테스트(2026-12-22 실행: Ran 38 tests ... OK)
   make client-check   # cargo fmt --check, cargo clippy -D warnings, cargo test(2026-12-22 실행: 15개 통과)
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
| `make lab-rust` | `lab/peer.py` 대신 Rust 피어(`homevpn peer`)로 `lab-fixed` 1회, `lab-control` 3회, `lab-blocked` 1회와 같은 판정. 후보 교환은 모두 제어 서버로 한다. 2026-12-22 실행: 5개 모두 합격, 47초 |
| `make lab-measure-rust` | `lab-measure`와 같은 방법으로 Rust 어댑터 비용(루프백 시나리오 제외). 3회, 회차당 약 3분. 결과 `.lab/results/measure-rust-*.json` |
| `make lab-clean` | 실행 중인 실험을 끝내고, 시작 때와 호스트의 기본 경로·DNS가 같은지 비교. 여러 번 실행해도 된다 |

각 명령의 관측값은 [m0-results.md](m0-results.md), [m1-results.md](m1-results.md), [m2-control-results.md](m2-control-results.md), [m2-home-results.md](m2-home-results.md), [adapter-measure-results.md](adapter-measure-results.md)에 있다. CPU·처리량 측정(`lab-measure`, `lab-measure-rust`)은 다른 빌드와 겹치면 흔들린다. 실행 전에 `uptime`으로 부하를 본다.

## 4. 게이트웨이 서버 설치

서울 서버에 게이트웨이를 올리는 절차다. 2026-12-21~22에 Lightsail 서울 서버에서 아래 순서로 실행했다(결과: [m1-results.md](m1-results.md)의 "실서버" 절). `<서버>`는 SSH 접속 대상, `<공인 IPv4>`는 서버의 고정 IP다.

### 4.1 인스턴스와 방화벽 **[실서버 실행 확인]**

만들어 둔 서버:

| 항목 | 값 |
|---|---|
| 서비스 | AWS Lightsail, 서울 리전 |
| OS | Ubuntu 24.04 LTS(커널 7.0.0-1021-aws에서 확인) |
| 사양 | 메모리 1GB, vCPU 2, SSD 40GB, 월 전송 2TB 묶음 |
| 주소 | 고정 IP. 인스턴스에는 VPC 사설 주소만 있고 AWS가 공인 IPv4와 1:1로 변환한다 |
| 바깥 인터페이스 | `ens5`, MTU 9001 |
| 그 밖 | 커널 WireGuard 모듈 있음, `wg` 명령 없음, ufw 꺼짐, `nftables.service` 꺼짐 |

- 요금(공인 IPv4, 월 기본료, 전송 포함량, 초과 단가)은 만들기 전에 확인하고 사용자 승인을 받는다. Lightsail은 송수신 모두 전송 포함량을 쓴다.
- Lightsail 방화벽(인바운드): UDP 51820은 모든 IPv4, TCP 22는 관리 PC의 공인 IP만. ping은 막아도 된다(터널 확인 ping은 터널 안으로 간다). 제어 서버를 같은 서버에 둘 때만 TCP 8443을 연다(아직 열지 않았다).
- `nftables.service`가 켜져 있어도 된다. 게이트웨이 유닛이 그 뒤에 올라가고 그 재시작을 따라간다(4.7).

### 4.2 스크립트 옮기기 **[실서버 실행 확인]**

저장소 전체를 서버에 받을 필요는 없다. 스크립트, 유닛(4.7), 설정(4.5)만 옮긴다. 개발 PC의 저장소 루트에서:

```
scp scripts/gateway.sh <서버>:/tmp/gateway.sh
```

서버에서 유닛이 쓰는 경로에 root 소유로 둔다.

```
sudo install -D -m 755 -o root -g root /tmp/gateway.sh /usr/local/lib/homevpn-gateway/gateway.sh && rm /tmp/gateway.sh
```

스크립트를 고쳐 다시 올릴 때는 디렉터리가 이미 있으므로 `-D` 없이 `sudo install -m 755 -o root -g root /tmp/gateway.sh /usr/local/lib/homevpn-gateway/gateway.sh`. 그 뒤 `sudo systemctl restart homevpn-gateway`로 반영한다.

### 4.3 키 생성 **[실서버 실행 확인]**

서버에서 root로 실행한다. `wg` 명령 없이 openssl로 만든다(`lab/exit.sh`와 같은 방법).

```
sudo -i
umask 077
install -d -m 700 /etc/homevpn-gateway
openssl genpkey -algorithm X25519 -out /tmp/gw.pem
openssl pkey -in /tmp/gw.pem -outform DER | tail -c 32 | base64 > /etc/homevpn-gateway/private.key
openssl pkey -in /tmp/gw.pem -pubout -outform DER | tail -c 32 | base64 > /etc/homevpn-gateway/public.key
rm /tmp/gw.pem
chmod 600 /etc/homevpn-gateway/private.key
exit
```

- `public.key`의 내용이 클라이언트 설정의 `public_key`가 된다. 개인키는 서버 밖으로 내보내지 않는다.
- 게이트웨이 키를 다시 만들면 모든 클라이언트 설정의 `public_key`를 바꿔야 한다.

### 4.4 pyroute2 설치 **[실서버 실행 확인]**

`gateway.sh`는 `wg` 명령 대신 pyroute2로 WireGuard 키와 피어를 설정한다. 시스템 패키지 설치라 사용자 승인을 받는다.

```
sudo apt-get install -y python3-pyroute2
```

Ubuntu 24.04에서 0.7.11이 설치됐고 `gateway.sh`가 그대로 동작했다(실험망은 `uv.lock`의 0.9.8). 설정의 `PYTHON`은 `/usr/bin/python3`이다. 저장소를 서버에 받았다면 `uv sync --locked`로 만든 `.venv/bin/python`을 `PYTHON`에 줘도 된다(실서버에서는 시험하지 않았다).

### 4.5 설정 파일 **[실서버 실행 확인]**

`scripts/gateway.conf.example`의 자리표시자를 개발 PC에서 바꾸고, 그 출력을 ssh 표준입력으로 넘겨 서버에 바로 쓴다. 키가 든 값이 서버의 `/tmp`나 개발 PC의 파일로 남지 않는다. `gateway.sh`가 이 파일을 셸 코드로 읽으므로(`.`) root 소유 0600으로 둔다. `/etc/homevpn-gateway`는 4.3에서 만들었다.

```
sed -e 's#<클라이언트 공개키>#<실제 클라이언트 공개키>#' \
    -e 's#<게이트웨이 공인 IPv4>#<실제 공인 IPv4>#' scripts/gateway.conf.example |
  ssh <서버> 'sudo install -m 600 /dev/stdin /etc/homevpn-gateway/gateway.conf'
```

표준입력이 설정 내용이므로 서버의 sudo가 비밀번호를 묻지 않아야 한다. 고칠 때는 서버에서 `sudoedit /etc/homevpn-gateway/gateway.conf` 뒤 `sudo systemctl restart homevpn-gateway`.

```
WG_INTERFACE=wg0
WAN_INTERFACE=ens5
TUNNEL_ADDRESS=10.66.0.1/24
LISTEN_PORT=51820
PRIVATE_KEY_FILE=/etc/homevpn-gateway/private.key
PEERS="<클라이언트 공개키>,10.66.0.2/32"
BLOCKED_DESTINATIONS="169.254.0.0/16 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10 <게이트웨이 공인 IPv4>/32"
PYTHON=/usr/bin/python3
STATE_DIR=/var/lib/homevpn-gateway
```

| 변수 | 뜻 |
|---|---|
| `WG_INTERFACE` | 만들 WireGuard 인터페이스 이름. 같은 이름의 WireGuard가 아닌 인터페이스가 있으면 아무것도 바꾸지 않고 멈춘다 |
| `WAN_INTERFACE` | 인터넷 방향 인터페이스. 서버마다 다르다(`ip -o -4 route show default`의 `dev`) |
| `TUNNEL_ADDRESS` | 게이트웨이의 터널 주소(IPv4만). 주소 부분이 클라이언트의 `tunnel_check_ip` |
| `LISTEN_PORT` | WireGuard UDP 포트. 클라이언트 `endpoint`의 포트, Lightsail 방화벽과 같아야 한다 |
| `PRIVATE_KEY_FILE` | 게이트웨이 개인키 |
| `PEERS` | 기기마다 `<공개키>,<터널 주소>/32`, 공백으로 구분. 터널 주소는 클라이언트의 `tunnel_address`. 여기에 없는 기기는 연결되지 않는다 |
| `BLOCKED_DESTINATIONS` | 터널에서 가지 못하게 막을 IPv4 대역(메타데이터, 사설망, CGNAT). 마지막에 서버 자신의 공인 IPv4(/32)를 넣는다. 공인 주소가 인스턴스에 붙어 있지 않아 터널에서 오는 패킷이 input이 아니라 forward로 가기 때문이다 |
| `PYTHON` | pyroute2가 있는 파이썬 |
| `STATE_DIR` | `ip_forward`의 원래 값을 남기는 디렉터리 |

예시 파일의 `<게이트웨이 공인 IPv4>/32` 자리표시자를 그대로 두면 nft 문법 오류로 멈춘다. 전달을 켜기 전이라 필터 없는 전달은 남지 않는다.

### 4.6 처음 올리기와 확인 **[실서버 실행 확인]**

처음 올릴 때는 SSH가 끊길 때를 대비해 5분 뒤 자동 `down`을 먼저 예약한다.

```
sudo systemd-run --unit=homevpn-gateway-failsafe --on-active=5min \
  /usr/local/lib/homevpn-gateway/gateway.sh down /etc/homevpn-gateway/gateway.conf
sudo /usr/local/lib/homevpn-gateway/gateway.sh up /etc/homevpn-gateway/gateway.conf
# 새 터미널에서 SSH가 되는지 확인한 뒤 예약을 취소한다
sudo systemctl stop homevpn-gateway-failsafe.timer
```

SSH가 돌아오지 않으면 5분을 기다리거나 Lightsail 브라우저 SSH에서 `gateway.sh down`을 부른다.

`up`이 하는 일, 순서대로:

1. `STATE_DIR/ip_forward`에 원래 값을 처음 한 번만 남긴다.
2. nft `table inet homevpn_gateway`: 터널 → 게이트웨이 자신은 ICMP echo만 허용(SSH 등 차단), 터널 → 밖은 IPv6 차단·`BLOCKED_DESTINATIONS` 차단(카운터)·`WAN_INTERFACE`로 가는 IPv4만 허용하고 masquerade, 밖 → 터널은 응답만. 게이트웨이 자신의 송신은 건드리지 않는다.
3. WireGuard 인터페이스를 지우고 다시 만들어 `PEERS`의 피어만 둔다(다시 올리면 연결이 잠깐 끊긴다). MTU 1420.
4. 마지막에 `net.ipv4.ip_forward=1`.

반복 실행해도 같은 상태가 된다. 확인:

```
ip -d link show wg0                       # wireguard 인터페이스, mtu 1420, UP
ip -4 addr show wg0                       # TUNNEL_ADDRESS
sudo nft list table inet homevpn_gateway  # 위 규칙과 차단 대역 규칙의 counter
sysctl net.ipv4.ip_forward                # 1
```

끝으로 클라이언트에서 연결해 본다(5장, 또는 4.9의 실서버 검증).

### 4.7 재부팅 뒤 유지(systemd) **[실서버 실행 확인: 재부팅 1회]**

개발 PC에서 유닛 파일을 옮긴다.

```
scp scripts/homevpn-gateway.service <서버>:/tmp/
```

서버에서 설치하고 켠다.

```
sudo install -m 644 /tmp/homevpn-gateway.service /etc/systemd/system/ && rm /tmp/homevpn-gateway.service
sudo systemctl daemon-reload
sudo systemctl enable --now homevpn-gateway.service
```

`scripts/homevpn-gateway.service`는 oneshot 유닛이다(`RemainAfterExit=yes`).

| 동작 | 유닛이 하는 일 |
|---|---|
| 부팅, `start` | `gateway.sh up /etc/homevpn-gateway/gateway.conf`. `network-online.target`과 `nftables.service` 뒤 |
| `stop`, `disable --now` | `gateway.sh down /etc/homevpn-gateway/gateway.conf` |
| `restart` | `down` 뒤 `up`. 설정을 바꾼 뒤에 쓴다 |
| `nftables.service` 재시작 | 따라서 다시 올라간다(`PartOf`). 그 서비스가 ruleset을 비워도 게이트웨이 표가 다시 생긴다 |

- 부팅 기본값이 `ip_forward=0`이라 유닛이 올라가기 전에는 전달이 없다. 필터 → 터널 → `ip_forward` 순서는 `gateway.sh up` 안에서 지킨다.
- `up`이 중간에 실패하면 유닛은 failed로 남고 `ip_forward`는 켜지지 않는다. 남은 wg0·nft 표는 원인을 고친 뒤 `sudo systemctl restart homevpn-gateway`로 정리된다.
- 실서버에서 재부팅 1회 뒤 약 1분 만에 SSH가 돌아왔고, 유닛 active, wg0·nft 표·`ip_forward=1`이 복원됐다.

### 4.8 운영 중 확인과 조치

| 확인 | 명령 | 정상 |
|---|---|---|
| 유닛 상태 | `systemctl status homevpn-gateway` | `active (exited)` |
| 터널과 피어 | `ip -d link show wg0` | wireguard, UP |
| 필터 | `sudo nft list table inet homevpn_gateway` | 표가 있음 |
| 차단 카운터 | 위 출력의 `ip daddr @blocked_destinations counter packets N bytes M drop` | 터널에서 차단 대역(메타데이터, 사설망, 서버 공인 IP)으로 가려다 막힌 패킷 수. 늘었다면 기기가 그쪽으로 보내려 했다는 뜻이다 |
| 전달 | `sysctl net.ipv4.ip_forward` | 1 |

- **손으로 `nft flush ruleset`을 했을 때:** 게이트웨이 필터와 주소 변환만 사라지고 wg0와 `ip_forward=1`은 남는다. 터널 트래픽이 필터 없이 전달될 수 있으므로 바로 `sudo systemctl restart homevpn-gateway`를 부른다.
- **유닛이 failed일 때:** `journalctl -u homevpn-gateway`로 원인을 보고, 고친 뒤 `sudo systemctl restart homevpn-gateway`.
- **기기 추가·폐기:** `/etc/homevpn-gateway/gateway.conf`의 `PEERS`를 고치고 `sudo systemctl restart homevpn-gateway`(9장 폐기 절차).

### 4.9 실서버 검증(`lab/real_exit.sh`) **[실행 확인]**

실제 게이트웨이에 클라이언트를 붙여 송신 IP, DNS, 터널 밖 차단, 게이트웨이 접근 제한, 바깥 캡처, 해제 뒤 복원, BLOCKED 경우를 확인한다. 클라이언트는 Linux 검증 기기의 비특권 네임스페이스이고, slirp4netns가 사용자 공간에서 인터넷으로 내보낸다. 호스트의 경로·DNS·방화벽은 바꾸지 않는다. 2026-12-21~22에 30개 항목이 연속 3회, 서버 재부팅 뒤 1회 통과했다.

필요한 것:

- 명령: `unshare`, `slirp4netns`(검증 환경 1.3.3), `curl`, `dig`, `openssl`, `ping`, `ss`, `pgrep`, `bc`, `python3`. `make doctor`가 `slirp4netns`를 확인한다(없으면 WARN).
- 빌드한 클라이언트 `client/target/release/homevpn`(3장 6단계).
- 클라이언트 개인키 파일. 공개키가 게이트웨이 `PEERS`에 `<공개키>,10.66.0.2/32`로 들어 있어야 한다. 네임스페이스 안의 `/run`은 비우므로 키는 `/run` 밖(예: 작업 폴더의 저장소 밖 경로)에 둔다.
- 저장소 밖의 서버 값: 게이트웨이 공인 IPv4, 게이트웨이 공개키. 저장소에 넣지 않는다.
- Lightsail 방화벽에서 UDP 51821은 닫혀 있어야 한다(응답 없는 게이트웨이 경우에 쓴다).

```
HV_GATEWAY=<공인 IPv4> HV_GATEWAY_KEY=<게이트웨이 공개키> HV_CLIENT_KEY=<클라이언트 개인키 파일> \
  bash lab/real_exit.sh
```

- 결과는 `.lab/results/real-exit-*.txt`, 마지막 줄이 `합계: 통과 N, 실패 0`이면 합격이다. 종료 코드도 0이다.
- `HV_REVOKED=1`을 더하면 게이트웨이 `PEERS`에서 이 기기를 뺀 상태(폐기)에서 연결이 BLOCKED로 끝나는지만 본다.
- 확인 서비스는 `checkip.amazonaws.com`(평문 HTTP, 실행 때 DNS로 얻은 IPv4), DNS 확인은 터널 안 `1.1.1.1`의 `whoami.cloudflare`다. 인터넷이 필요하다.
- "게이트웨이 제한" 항목은 연결이 안 되는 것만 본다. 게이트웨이 nft가 막았는지는 서버의 차단 카운터(4.8)로 따로 확인한다.
- 강제 종료 뒤 정리, 손 복구, 전달 트래픽 등 서버와 무관한 클라이언트 동작은 격리 실험망(`make lab-exit`)에서 본다.

### 4.10 되돌리기 **[실서버 실행 확인: `down`]**

게이트웨이만 내릴 때:

```
sudo systemctl disable --now homevpn-gateway
```

`down`이 이 스크립트가 만든 WireGuard 인터페이스와 nft 표만 지우고 `ip_forward`를 처음 값으로 되돌린다(실서버에서 `down` 뒤 wg0 없음, `nft list ruleset` 0줄, `ip_forward` 0 확인). 키와 설정은 남는다. 유닛을 설치하기 전이면 `sudo /usr/local/lib/homevpn-gateway/gateway.sh down /etc/homevpn-gateway/gateway.conf`.

서버에서 모두 지울 때(코드로만 확인):

```
sudo systemctl disable --now homevpn-gateway
sudo rm /etc/systemd/system/homevpn-gateway.service && sudo systemctl daemon-reload
sudo rm -r /usr/local/lib/homevpn-gateway /var/lib/homevpn-gateway
sudo rm -r /etc/homevpn-gateway        # 게이트웨이 키도 지워진다
sudo apt-get remove -y python3-pyroute2
```

## 5. 클라이언트 설치 **[코드로만 확인. 실제 노트북 미실행]**

실제 노트북에 쓰기 전에 [m1-results.md](m1-results.md)의 "실제 호스트 적용 전에 남은 일"(DHCP 예외, DNS 관리자 연동, 재부팅 뒤 정리)을 먼저 처리해야 한다. 이 작업은 **준비 중**이다(실제 기기 적용 작업이 병합되면 채운다). 아래는 지금 코드 기준의 설치 절차다.

1. 빌드한다(3장 6단계). 실행 파일 `client/target/release/homevpn`을 root만 쓸 수 있는 경로에 둔다(예: `/usr/local/bin/homevpn`).
2. 클라이언트 키를 만든다. 4.3과 같은 명령으로 `/etc/homevpn/private.key`(0600, root 소유)와 공개키를 만든다. 앱은 키 파일 권한을 검사하지 않으므로 직접 맞춘다.
3. 서버의 `/etc/homevpn-gateway/gateway.conf`의 `PEERS`에 `<클라이언트 공개키>,<터널 주소>/32`를 더하고 `sudo systemctl restart homevpn-gateway`. 기기마다 터널 주소를 다르게 준다. 지금 서버의 `PEERS`에는 시험용 클라이언트 키(10.66.0.2/32)가 있으므로 실제 기기 키로 바꾼다.
4. 설정 파일 `/etc/homevpn/config.json`을 만든다. 항목은 [usage.md](usage.md#설정-파일). `endpoint`와 `expected_egress_ip`는 서버의 고정 공인 IPv4다. `egress_check`에 쓸 확인 서비스는 아직 정하지 않았다(usage.md의 알려진 제약).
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

듣기 시작하면 표준 오류에 `op=listen port=8443` 줄이 나온다. TLS 1.3만, 클라이언트 인증서 필수다. 인증서 없는 접속은 TLS 단계에서 끊긴다(`op=tls status=rejected`). 프로세스를 상주시키는 방법(systemd 등)과 실서버 배포는 **준비 중**이다. 서울 서버 배포(PR #8)는 게이트웨이만 올렸다. 제어 서버 배포 작업이 병합되면 채운다.

### 6.3 기기 등록

[usage.md](usage.md#기기-승인)의 "기기 승인" → "쌍 승인" 순서로 한다. 기기에는 자기 키(`device.key`), 발급받은 인증서(`device.pem`), `ca.pem`이 있어야 한다. Rust 클라이언트(rustls)는 `openssl req -newkey ec ... -noenc`가 만든 PKCS#8 PEM 키와 PEM 인증서를 그대로 읽는다(`make lab-rust`로 확인).

### 6.4 실서버 배포 전에 남은 일

[m2-control-results.md](m2-control-results.md)의 "실서버 배포 전에 남은 일"을 먼저 정한다: CA 키 보관(오프라인), 인증 전 연결 폭주에 대한 앞단 속도 제한, 인증서 갱신 절차, 서버 인증서 이름, 세션 만료와 장애 때 유지 시간, 로그 보관과 DB 백업, 쌍 승인 해제. 그 목록의 "Rust 클라이언트 호환"은 실험망에서 확인됐다([m2-home-results.md](m2-home-results.md)).

## 7. 집 PC(Home Agent) **[준비 중]**

Home Agent(`homevpn agent`)와 클라이언트의 `homevpn connect home --path direct`는 아직 `main`에 없다. 지금 있는 것은 실험 전용 `homevpn peer`가 격리 실험망의 두 NAT 뒤에서 제어 서버로 후보를 교환해 직접 경로로 WireGuard 터널을 맺는 것까지다(`make lab-rust`, 결과는 [m2-home-results.md](m2-home-results.md)). `homevpn peer`는 실제 설치에 쓰지 않는다.

집 직접 연결의 다음 PR(② Home Agent, ③ `connect home`)이 병합되면 요구 사항(전달·NAT·방화벽 설정, sudo 필요 작업), 설치, 제어 서버 등록, 확인 방법을 이 절에 채운다.

## 8. 환경마다 바꿔야 하는 값

| 값 | 예시(실험망 또는 기본값) | 넣는 곳 |
|---|---|---|
| 게이트웨이 공인 IPv4 | `203.0.113.10`(실험망) | 클라이언트 `endpoint`, `expected_egress_ip`. 게이트웨이 `BLOCKED_DESTINATIONS`(/32) |
| WireGuard 포트 | `51820` | 게이트웨이 `LISTEN_PORT`, 클라이언트 `endpoint`, Lightsail 방화벽 |
| 게이트웨이 바깥 인터페이스 | `ens5`(Lightsail), `wan`(실험망) | 게이트웨이 `WAN_INTERFACE` |
| 게이트웨이 터널 인터페이스 | `wg0` | 게이트웨이 `WG_INTERFACE` |
| 터널 주소 대역 | 게이트웨이 `10.66.0.1/24`, 클라이언트 `10.66.0.2/32` | 게이트웨이 `TUNNEL_ADDRESS`·`PEERS`, 클라이언트 `tunnel_address`·`tunnel_check_ip` |
| 차단 대역 | `169.254.0.0/16 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10` | 게이트웨이 `BLOCKED_DESTINATIONS` |
| 터널 DNS | 공용 DNS IPv4 | 클라이언트 `dns` |
| 확인 서버 | `192.0.2.10:80`(실험망), `checkip.amazonaws.com`의 IPv4:80(실서버 검증) | 클라이언트 `egress_check`. 실사용 확인 서비스는 미정 |
| 키 경로 | `/etc/homevpn/private.key`, `/etc/homevpn-gateway/private.key` | 클라이언트 `private_key_file`, 게이트웨이 `PRIVATE_KEY_FILE` |
| 클라이언트 상태 디렉터리 | `/var/lib/homevpn` | 클라이언트 `state_dir` |
| 클라이언트 설정 경로 | `/etc/homevpn/config.json` | 환경 변수 `HOMEVPN_CONFIG` |
| 게이트웨이 상태 디렉터리 | `/var/lib/homevpn-gateway` | 게이트웨이 `STATE_DIR` |
| pyroute2 파이썬 | `/usr/bin/python3`(실서버, apt), `.venv/bin/python`(실험망) | 게이트웨이 `PYTHON` |
| 게이트웨이 설정·스크립트 경로 | `/etc/homevpn-gateway/gateway.conf`, `/usr/local/lib/homevpn-gateway/gateway.sh` | `homevpn-gateway.service`의 `ExecStart`·`ExecStop`(다른 경로를 쓰면 유닛도 고친다) |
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

- [ ] 서울 서버 인바운드는 UDP 51820(모든 IPv4), 관리 PC 공인 IP로 제한한 TCP 22, 제어 서버를 쓸 때만 TCP 8443
- [ ] 게이트웨이 nft가 터널에서 게이트웨이 자신으로는 ICMP echo만 받는지(`sudo nft list table inet homevpn_gateway`)
- [ ] `homevpn-gateway` 유닛이 enabled이고 active인지. 손으로 `nft flush ruleset`을 했다면 바로 `sudo systemctl restart homevpn-gateway`(4.8)
- [ ] `BLOCKED_DESTINATIONS`에 게이트웨이 공인 IPv4(/32)가 있는지
- [ ] 제어 서버 앞단의 출발지별 연결 속도 제한(미정, 6.4)

### 폐기 절차

1. 제어 서버: `.venv/bin/python -m control.admin --dir <디렉터리> revoke <이름>`. 새 세션과 기존 세션 요청이 바로 거부된다.
2. 서울 게이트웨이: **제어 서버의 폐기만으로는 게이트웨이의 피어가 남는다**(자동화하지 않았다). 서버의 `/etc/homevpn-gateway/gateway.conf`에서 `PEERS`의 그 기기 항목을 지우고 `sudo systemctl restart homevpn-gateway`. 인터페이스를 다시 만들어 남은 피어만 두므로 폐기한 기기의 핸드셰이크는 거부되고, 다른 기기는 잠깐 끊겼다가 다시 붙는다. 실서버에서 확인했다(`HV_REVOKED=1 lab/real_exit.sh`가 BLOCKED로 끝남).
3. 기기를 잃어버렸다면 그 기기의 WireGuard 키와 TLS 키는 다시 쓰지 않는다. 새 기기는 새 키로 다시 승인한다.
4. 집 PC 쪽 폐기 반영(활성 터널 끊기)은 준비 중이다(Home Agent 병합 뒤).
