# HomeVPN 포팅 매뉴얼(설치·배포 안내서)

기준: `main` `e6c3665`(2026-12-22). 이 저장소를 새 환경에 처음 올리는 사람이 빈 기기에서 순서대로 따라 하도록 쓴다. 설치한 뒤의 사용법은 [usage.md](usage.md)에 있다.

**검증 범위.** 실제로 실행해 확인한 것: 개발 환경 준비, 빌드, 격리 실험망 검증, 제어 서버 관리 명령(격리 네임스페이스 안), 서울 서버의 게이트웨이 설치·재부팅 유지·폐기와 실서버 검증(클라이언트는 Linux 검증 기기의 비특권 네임스페이스), 서울 서버의 제어 서버 설치·재부팅 유지와 인터넷 경유 검증(`lab/real_control.sh`), 실험망의 Rust 피어 직접 연결(`make lab-rust`), Home Agent(`make lab-agent`), 집 출구 연결(`make lab-home`, `make lab-home-blocked`), STUN 응답기(`make lab-stun`), 서울 서버의 STUN 응답기 설치와 인터넷 경유 응답, 실제 집 PC의 Home Agent 설치와 실제 회선의 집 출구 연결(2026-12-23, 상대는 임시 EC2의 격리 네임스페이스), 실제 Windows 노트북의 두 출구 연결과 집 PC 재부팅 뒤 Agent 자동 시작(2026-12-23~24). 실행하지 않은 것: 실제 Linux 노트북의 클라이언트 설치. 각 절에 **[실행 확인]**, **[코드로만 확인]**, **[준비 중]**으로 표시한다.

## 1. 구성

```mermaid
flowchart LR
  laptop["외부 클라이언트<br/>노트북, homevpn CLI"]
  seoul["서울 서버<br/>AWS 서울 리전<br/>게이트웨이(gateway.sh)<br/>제어 서버(control.server)<br/>STUN 응답기(stun_responder.py)"]
  home["집 PC<br/>Home Agent(homevpn agent)"]
  internet(("인터넷"))
  laptop -- "WireGuard UDP 51820<br/>(서울 출구)" --> seoul
  seoul -- "masquerade" --> internet
  laptop -. "TLS 1.3 상호 인증 TCP 8443<br/>(후보 교환, 집 출구용)" .-> seoul
  home -. "TLS 1.3 상호 인증 TCP 8443" .-> seoul
  laptop -- "WireGuard 직접 경로<br/>(집 출구)" --> home
  home -- "masquerade" --> internet
```

| 기기 | 역할 | 지금 있는 코드 |
|---|---|---|
| 외부 클라이언트(노트북, Linux) | 출구를 골라 연결. 터널 밖 트래픽 차단 | `client/`(Rust CLI `homevpn`). 집 출구 연결은 `home.rs`(ICE·어댑터·제어 서버 클라이언트는 `ice.rs`, `control.rs`). Linux 전용 |
| 서울 서버 | ① 클라우드 출구 게이트웨이: WireGuard 종단, 인터넷 방향 전달과 송신 주소 변환 ② 제어 서버: 기기 승인·폐기, 세션 발급, 후보 교환. 계획서는 한 대에 함께 두는 것을 허용한다 | `scripts/gateway.sh`, `control/` |
| 집 PC(Linux) | 집 출구(Home Agent). 개발 중에는 Linux 검증 기기(Target PC)도 겸한다 | `homevpn agent`(`client/src/agent.rs`). 실험망과 실제 집 PC에서 실행했다(7장) |
| Windows 클라이언트 | 외부 클라이언트의 Windows판 | 서울 출구와 집 출구, 가상 머신에서만 확인(5.1, [m5-results.md](m5-results.md)) |
| 개발 PC | 저장소 편집. Linux 전용 검증은 SSH로 Linux 기기에서 한다 | - |

서울 출구는 지금 제어 서버 없이 설정 파일만으로 동작한다. 제어 서버는 서울 서버에 배포되어 있고(6장), 집 직접 연결의 후보 교환과 Home Agent의 승인 조회에 쓰인다. 클라이언트의 `homevpn connect <집 이름> --path direct`는 실험망과 실제 회선(집 PC와 임시 EC2)에서 확인했다. 실제 노트북에서는 아직 실행하지 않았다.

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

`make doctor`가 위 명령, 사용자 네임스페이스, WireGuard 모듈, 가상환경을 확인한다. 실서버 검증(4.10)에만 쓰는 `slirp4netns`는 없으면 FAIL이 아니라 WARN으로 알린다.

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
| OS | Linux, WireGuard 커널 모듈. 검증에 쓴 서버는 Lightsail 서울, Ubuntu 24.04 LTS, 메모리 1GB, vCPU 2, SSD 40GB(4.1) |
| 게이트웨이 | root, systemd. `bash`, `ip`, `nft`, `sysctl`, pyroute2가 있는 파이썬(`PYTHON` 변수, 실서버는 apt `python3-pyroute2` 0.7.11). `wg` 명령은 필요 없다 |
| 제어 서버 | Python 3.9 이상(표준 라이브러리만), openssl 3.0 이상 |

### 열어야 하는 포트

| 기기 | 방향 | 포트 | 용도 |
|---|---|---|---|
| 서울 서버 | 인바운드 | UDP `LISTEN_PORT`(51820) | WireGuard(서울 출구). 모든 IPv4에 연다 |
| 서울 서버 | 인바운드 | TCP 22 | 관리 SSH. 관리 PC의 공인 IP만 |
| 서울 서버 | 인바운드 | TCP 8443(`control.server --port`의 기본값) | 제어 서버(6장). 모든 IPv4. 출발지별 새 연결은 nft가 분당 120개로 제한한다 |
| 서울 서버 | 인바운드 | UDP 3478 | STUN 응답기(6.10). 모든 IPv4에 연다. 출발지마다 초당 5개로 nft가 제한한다 |
| 서울 서버 | 터널 안에서만 | TCP `EGRESS_CHECK_PORT`(8080) | 송신 IP 확인 엔드포인트(4.8). 터널 주소에만 바인드하고 nft가 터널에서 온 것만 받는다. Lightsail 방화벽에는 열지 않는다 |
| 외부 클라이언트, 집 PC | 인바운드 | 없음 | 집 공유기 포트를 열지 않는 것이 목표다(계획서 2장) |

중계 서버(6.11)는 UDP 3479를 더 쓴다. 2026-12-25에 설치했다.

## 3. 개발 환경 준비와 빌드 **[실행 확인]**

Linux 실험 기기에서 일반 사용자로 한다. Target PC에서 2026-12-21에 아래 순서로 실행해 모두 통과했다.

1. 저장소를 받는다.

   ```
   git clone <저장소 주소>
   cd <저장소 폴더>
   ```

   여러 작업을 한 기기에서 돌릴 때는 작업마다 폴더를 따로 둔다.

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
   make client-check   # cargo fmt --check, cargo clippy -D warnings, cargo test(2026-12-22 실행: 25개 통과)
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
| `make lab-exit` | 서울 출구(엔드포인트 + `reach_check` 설정): 연결, 송신 IP, 전달 확인, DNS 경로, 터널 밖 IPv6·LAN 차단, 게이트웨이 접근 제한, 바깥 인터페이스 캡처, 반복 호출, 해제 전후 비교, 강제 종료 뒤 정리, 손 복구, `gateway.sh` 반복 실행과 `down`. 2026-12-23 실행: 55개 항목 통과 |
| `make lab-exit-blocked` | 게이트웨이 불가, 잘못된 키, 폐기한 피어, 송신 IP 불일치, 게이트웨이 전달 고장이 기대대로 BLOCKED로 끝나고 평문이 나가지 않는지, `reach_check` 없는 옛 설정을 `connect`가 거부하고 `status`와 `disconnect`는 되는지. 2026-12-23 실행: 52개 항목 통과 |
| `make lab-control` | `lab-direct`의 망에서 후보 교환을 제어 서버로 하고, 폐기 뒤 활성 세션이 거부되기까지의 시간. 3회 |
| `make lab-rust` | `lab/peer.py` 대신 Rust 피어(`homevpn peer`)로 `lab-fixed` 1회, `lab-control` 3회, `lab-blocked` 1회와 같은 판정. 후보 교환은 모두 제어 서버로 한다. 2026-12-22 실행: 5개 모두 합격, 47초 |
| `make lab-agent` | home에 Home Agent를 띄우고 전달·NAT, 집 LAN·공인 주소·관리 포트 차단, 재연결, 제어 서버 불통 유예, 쌍 취소와 폐기 뒤 끊기까지의 시간, 다시 승인한 뒤의 재연결, SIGKILL 뒤 다시 시작과 `agent cleanup`·`agent check`, 집 PC의 관리 포트·인터넷·기본 경로·DNS 보존. 3회. 2026-12-23 실행: 회차마다 77개 항목 통과. 결과 `.lab/results/agent-*.txt`, `agent-*.json` |
| `make lab-home` | cli에서 `homevpn connect home --path direct`, home에서 Home Agent. 연결, 송신 IP, 중계 0, DNS, 단계별 누수 캡처, Ctrl+C·강제 종료 뒤, 해제, 폐기. 1회. 2026-12-22 실행: 36개 항목 통과, 76초 |
| `make lab-home-blocked` | 직접 UDP 차단, 집 PC의 전달 고장, 잘못된 Home Agent 공개키가 BLOCKED로 끝나는지, 검증 중 해제. 2026-12-22 실행: 30개 항목 통과, 59초 |
| `make lab-stun` | 실험망의 STUN을 서울 서버용 응답기(`scripts/stun_responder.py`)와 nft 규칙(`stun-firewall.nft`)으로 바꿔 `lab-rust`, `lab-agent`(3회), `lab-home`을 돌린다. 후보 교환은 `lab/server.py --no-stun`이 맡는다. 2026-12-22 실행: lab-rust 5개 모두 합격, lab-agent 3회와 lab-home 모두 통과 36·실패 0, 222초 |
| `make lab-revoke` | 기기 폐기 스크립트(`scripts/revoke_device.py`)가 제어 서버와 게이트웨이를 함께 다루는지. 정상, 재실행, 한쪽 고장, 같은 키, 동시 폐기, 빈 `PEERS`로 다시 올리기, 다른 기기의 터널 유지. 1회. 2026-12-23 실행: 35개 항목 통과 |
| `make lab-relay` | 집 중계 서버(`homevpn relay`, 6.11): 두 NAT 뒤의 중계, 다른 쌍·주소·포트 거부, 잘못된 패킷, 인증 전 응답 제한, 월 한도와 재시작, 쌍 취소와 폐기 뒤 끊기까지의 시간, 제어 서버 불통. 3회. 2026-12-24 실행: 회차마다 41개 항목 통과 |
| `make lab-home-relay` | 집 연결의 중계: `auto`(직접 가능, 직접 차단 3회), `relay`, 중계 차단, 둘 다 차단, 쓰는 중 한도 소진, 강제 종료 뒤 다시 연결, 중계를 켜지 않은 제어 서버. `HV_OLD=<중계가 없던 판의 저장소 폴더(빌드됨)>`를 주면 옛 제어 서버·클라이언트·Agent와의 조합도 본다. `HV_HOLD=<초>`를 주면 중계 연결을 그만큼 유지한다. 1회. 2026-12-25 실행(옛 판 조합 포함): 3회 모두 92개 항목 통과. 780초 유지에서 ping 780개 손실 0(할당 수명 600초) |
| `make lab-home-recovery` | 집 연결의 복구: 주소·NAT 교체, 20초 회선 단절, 짧은 끊김과 손실, 잇단 주소 교체, 직접과 중계의 전환, Agent 재시작, 5분 한도, 복구 중 해제와 강제 종료, 쌍 취소, 폐기, 다른 공개키, 쓰는 중 한도 소진. 끊는 순간부터 끝까지 평문을 시도하며 캡처한다. `HV_OLD`는 위와 같다. 1회, 약 20분. 2026-12-25 실행(옛 판 조합 포함): 157개 항목 통과. 끊은 뒤 다시 연결되기까지 주소 교체는 약 4~5초(중계에서는 10.2초), 직접에서 중계로는 약 19초(그중 10~12초는 끊긴 것을 아는 시간) |
| `make lab-real-home` | 임시 EC2에서 돌릴 실제 회선 시험(`lab/real_home.sh`)의 흐름, 누수 판정, 호스트 되돌리기를 실험망에서 미리 확인한다 |
| `make lab-measure-rust` | `lab-measure`와 같은 방법으로 Rust 어댑터 비용(루프백 시나리오 제외). 3회, 회차당 약 3분. 결과 `.lab/results/measure-rust-*.json` |
| `make lab-clean` | 실행 중인 실험을 끝내고, 시작 때와 호스트의 기본 경로·DNS가 같은지 비교. 여러 번 실행해도 된다 |

각 명령의 관측값은 [m0-results.md](m0-results.md), [m1-results.md](m1-results.md), [m2-control-results.md](m2-control-results.md), [m2-home-results.md](m2-home-results.md), [adapter-measure-results.md](adapter-measure-results.md)에 있다. CPU·처리량 측정(`lab-measure`, `lab-measure-rust`)은 다른 빌드와 겹치면 흔들린다. 실행 전에 `uptime`으로 부하를 본다.

## 4. 게이트웨이 서버 설치

서울 서버에 게이트웨이를 올리는 절차다. 2026-12-21~22에 Lightsail 서울 서버에서 아래 순서로 실행했다(결과: [m1-results.md](m1-results.md)의 "실서버" 절). `<서버>`는 SSH 접속 대상, `<공인 IPv4>`는 서버의 고정 IP다.

### 4.1 인스턴스와 방화벽 **[실서버 실행 확인]**

검증에 쓴 서버:

| 항목 | 값 |
|---|---|
| 서비스 | AWS Lightsail, 서울 리전 |
| OS | Ubuntu 24.04 LTS(커널 7.0.0-1021-aws에서 확인) |
| 사양 | 메모리 1GB, vCPU 2, SSD 40GB, 월 전송 2TB 묶음 |
| 주소 | 고정 IP. 인스턴스에는 VPC 사설 주소만 있고 AWS가 공인 IPv4와 1:1로 변환한다 |
| 바깥 인터페이스 | `ens5`, MTU 9001 |
| 그 밖 | 커널 WireGuard 모듈 있음, `wg` 명령 없음 |

- 요금(공인 IPv4, 월 기본료, 전송 포함량, 초과 단가)은 만들기 전에 확인하고 사용자 승인을 받는다. Lightsail은 송수신 모두 전송 포함량을 쓴다.
- Lightsail 방화벽(인바운드): UDP 51820은 모든 IPv4, TCP 22는 관리 PC의 공인 IP만. ping은 막아도 된다(터널 확인 ping은 터널 안으로 간다). 제어 서버를 같은 서버에 두면 TCP 8443을 모든 IPv4에 연다(6.2).
- `nftables.service`가 켜져 있어도 된다. 게이트웨이 유닛이 그 뒤에 올라가고 그 재시작을 따라간다(4.7).

### 4.2 스크립트 옮기기 **[실서버 실행 확인]**

저장소 전체를 서버에 받을 필요는 없다. 스크립트, 유닛(4.7), 설정(4.5), 송신 IP 확인 엔드포인트(4.8)만 옮긴다. 개발 PC의 저장소 루트에서:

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
EGRESS_CHECK_PORT=8080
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
| `EGRESS_CHECK_PORT` | 선택. 송신 IP 확인 엔드포인트의 TCP 포트(4.8). 비우거나 빼면 엔드포인트용 nft 규칙이 생기지 않는다. systemd도 이 파일을 읽으므로 값 뒤에 주석을 붙이지 않는다 |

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

끝으로 클라이언트에서 연결해 본다(5장, 또는 4.10의 실서버 검증).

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

### 4.8 송신 IP 확인 엔드포인트 **[실서버 실행 확인]**

게이트웨이가 자기 송신 공인 IPv4를 터널 안 클라이언트에게 알려 주는 작은 HTTP 서버다(`scripts/egress_check.py`, 표준 라이브러리만). 클라이언트 설정의 `egress_check`를 `"10.66.0.1:8080"`으로 두면 공용 확인 서비스 없이 송신 IP를 확인한다. 서울 서버에는 2026-12-22에 올려 포트 8080으로 가동 중이다(결과: [egress-check-results.md](egress-check-results.md)).

동작:

- 공인 IP는 인스턴스 메타데이터(IMDSv2, `169.254.169.254`)에서 읽어 60초 동안 쓴다. 다시 읽다가 실패하면 옛 값 대신 503 `unknown`으로 답하고, 클라이언트는 BLOCKED가 된다.
- 게이트웨이 터널 주소(`TUNNEL_ADDRESS`의 주소 부분)에만 바인드한다. `EGRESS_CHECK_PORT`가 있으면 `gateway.sh`가 nft `input`에 두 규칙을 더한다: 터널에서 터널 주소의 그 포트로 오는 TCP는 받고, 터널이 아닌 인터페이스에서 터널 주소로 오는 것은 포트와 상관없이 막는다. Lightsail 방화벽은 8080을 열지 않는다.
- 응답 본문은 공인 IPv4 한 줄뿐이다. 요청자 주소는 응답에도 로그에도 남기지 않는다.

**확인하는 것과 못 하는 것.** 이 엔드포인트는 "연결한 게이트웨이(WireGuard 피어 인증으로 확인)가 아는 자기 송신 공인 IP가 기대값이다"를 확인한다. 다른 서버의 키·주소를 넣었거나 고정 IP가 바뀐 경우를 잡는다. **"내 트래픽이 실제로 전달되어 그 주소로 나간다"는 확인하지 못한다.** 게이트웨이 자신이 답하므로 `ip_forward`가 꺼졌거나 forward 규칙이 막아도 이 확인은 통과한다. 공용 확인 서비스는 클라이언트 트래픽의 실제 출발지를 보므로 전달 고장도 잡지만 주소가 바뀌고 평문이다. 사용자 결정(2026-12-22): 기본은 이 엔드포인트이고, 클라이언트 설정의 `reach_check`(연결 전 전달 확인, 터널을 거친 TCP 연결)로 전달 고장을 잡는다. 그래서 `reach_check`는 필수다. 실험망에서 `ip_forward=0`이면 전달 확인이 잡아 BLOCKED가 된다(`make lab-exit-blocked`).

설치(개발 PC에서 두 파일을 서버 `/tmp`로 옮긴 뒤, 4.2와 같은 방법):

```
sudo install -m 644 -o root -g root /tmp/egress_check.py /usr/local/lib/homevpn-gateway/egress_check.py
sudo install -m 644 /tmp/homevpn-egress.service /etc/systemd/system/homevpn-egress.service
rm /tmp/egress_check.py /tmp/homevpn-egress.service
sudoedit /etc/homevpn-gateway/gateway.conf      # EGRESS_CHECK_PORT=8080 (값 뒤에 주석을 붙이지 않는다)
sudo systemctl daemon-reload
sudo systemctl enable homevpn-egress
sudo systemctl restart homevpn-gateway          # nft 규칙을 더하고 엔드포인트도 함께 올린다. 터널이 약 1초 끊긴다
```

`scripts/homevpn-egress.service`:

| 항목 | 값 |
|---|---|
| 실행 | `/usr/bin/python3 /usr/local/lib/homevpn-gateway/egress_check.py ${TUNNEL_ADDRESS} ${EGRESS_CHECK_PORT}`. 두 값은 `EnvironmentFile=/etc/homevpn-gateway/gateway.conf`에서 읽는다. 그래서 `gateway.conf`의 값 뒤에 주석을 붙이지 않는다(systemd와 셸의 해석이 다르다) |
| 순서 | `After=`·`BindsTo=homevpn-gateway.service`, `WantedBy=homevpn-gateway.service`. 게이트웨이를 멈추거나 다시 시작하면 같이 멈추고 다시 올라온다 |
| 권한 | `DynamicUser=yes`(실행마다 임시 계정), 권한 없음, `ProtectSystem=strict` 등 샌드박스, `MemoryMax=64M` |
| 네트워크 | `RestrictAddressFamilies=AF_INET`, `IPAddressDeny=any`, `IPAddressAllow=169.254.169.254 10.66.0.0/24`(메타데이터와 터널 피어만) |

**터널 대역을 바꾸면(`TUNNEL_ADDRESS`, `PEERS`) 유닛의 `IPAddressAllow`도 바꾼다.** 안 바꾸면 응답이 막혀 모든 클라이언트가 BLOCKED가 된다.

확인:

```
systemctl is-active homevpn-egress                # active
sudo nft list chain inet homevpn_gateway input     # tcp dport 8080 accept 규칙과 터널 주소 drop 규칙
journalctl -u homevpn-egress                       # 메타데이터 조회 실패만 찍힌다(정상이면 거의 비어 있다)
```

클라이언트에서는 연결 뒤 `curl -s http://10.66.0.1:8080/`이 게이트웨이 공인 IPv4를 돌려준다. 실서버 검증은 `HV_EGRESS_CHECK=10.66.0.1:8080`을 더해 `lab/real_exit.sh`를 돌린다(4.10).

엔드포인트만 되돌릴 때:

```
sudo systemctl disable --now homevpn-egress
sudo rm /etc/systemd/system/homevpn-egress.service /usr/local/lib/homevpn-gateway/egress_check.py
sudo systemctl daemon-reload
sudoedit /etc/homevpn-gateway/gateway.conf      # EGRESS_CHECK_PORT 줄을 지운다
sudo systemctl restart homevpn-gateway          # nft에서 엔드포인트 규칙이 빠진다
```

클라이언트 설정의 `egress_check`는 공용 확인 서비스 주소로 되돌린다.

### 4.9 운영 중 확인과 조치

| 확인 | 명령 | 정상 |
|---|---|---|
| 유닛 상태 | `systemctl status homevpn-gateway` | `active (exited)` |
| 터널과 피어 | `ip -d link show wg0` | wireguard, UP |
| 필터 | `sudo nft list table inet homevpn_gateway` | 표가 있음 |
| 확인 엔드포인트 | `systemctl is-active homevpn-egress`, `journalctl -u homevpn-egress` | active. 로그에는 메타데이터 조회 실패만 찍힌다 |
| 차단 카운터 | 위 출력의 `ip daddr @blocked_destinations counter packets N bytes M drop` | 터널에서 차단 대역(메타데이터, 사설망, 서버 공인 IP)으로 가려다 막힌 패킷 수. 늘었다면 기기가 그쪽으로 보내려 했다는 뜻이다 |
| 전달 | `sysctl net.ipv4.ip_forward` | 1 |

- **손으로 `nft flush ruleset`을 했을 때:** 게이트웨이 필터와 주소 변환만 사라지고 wg0와 `ip_forward=1`은 남는다. 터널 트래픽이 필터 없이 전달될 수 있으므로 바로 `sudo systemctl restart homevpn-gateway`를 부른다.
- **유닛이 failed일 때:** `journalctl -u homevpn-gateway`로 원인을 보고, 고친 뒤 `sudo systemctl restart homevpn-gateway`.
- **기기 추가:** `/etc/homevpn-gateway/gateway.conf`의 `PEERS`를 고치고 `sudo systemctl restart homevpn-gateway`. **폐기:** 9장 폐기 절차.

### 4.10 실서버 검증(`lab/real_exit.sh`) **[실행 확인]**

실제 게이트웨이에 클라이언트를 붙여 송신 IP, DNS, 터널 밖 차단, 게이트웨이 접근 제한, 바깥 캡처, 해제 뒤 복원, BLOCKED 경우를 확인한다. 클라이언트는 Linux 검증 기기의 비특권 네임스페이스이고, slirp4netns가 사용자 공간에서 인터넷으로 내보낸다. 호스트의 경로·DNS·방화벽은 바꾸지 않는다. 2026-12-21~22에 공용 확인 서비스로 30개 항목이 연속 3회와 서버 재부팅 뒤 1회 통과했다. 확인 엔드포인트(`HV_EGRESS_CHECK`)로는 32개 항목이 통과했다([egress-check-results.md](egress-check-results.md)).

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
- `HV_EGRESS_CHECK=10.66.0.1:8080`을 더하면 클라이언트 설정의 `egress_check`를 게이트웨이의 확인 엔드포인트(4.8)로 한다. 없으면 공용 확인 서비스다. 어느 쪽이든 "송신 IP" 항목은 공용 확인 서비스가 본 실제 출발지로 따로 본다. 엔드포인트를 쓰면 "엔드포인트가 게이트웨이 공인 IP를 답함"과 "터널 밖에서 그 포트에 닿지 않음" 항목이 더해진다.
- `HV_REVOKED=1`을 더하면 게이트웨이 `PEERS`에서 이 기기를 뺀 상태(폐기)에서 연결이 BLOCKED로 끝나는지만 본다. 다른 이유로 BLOCKED를 기대할 때(엔드포인트가 송신 IP를 모름 등)도 `HV_REVOKED=1`을 주고, 결과에 적을 설명을 `HV_BLOCKED_LABEL`에, 기대하는 오류 문구를 `HV_BLOCKED_REASON`에 준다(기본은 `핸드셰이크 시간 초과`).
- 확인 서비스는 `checkip.amazonaws.com`(평문 HTTP, 실행 때 DNS로 얻은 IPv4), DNS 확인은 터널 안 `1.1.1.1`의 `whoami.cloudflare`다. 인터넷이 필요하다.
- "게이트웨이 제한" 항목은 연결이 안 되는 것만 본다. 게이트웨이 nft가 막았는지는 서버의 차단 카운터(4.9)로 따로 확인한다.
- 강제 종료 뒤 정리, 손 복구, 전달 트래픽 등 서버와 무관한 클라이언트 동작은 격리 실험망(`make lab-exit`)에서 본다.

### 4.11 되돌리기 **[실서버 실행 확인: `down`]**

게이트웨이만 내릴 때:

```
sudo systemctl disable --now homevpn-gateway
```

`down`이 이 스크립트가 만든 WireGuard 인터페이스와 nft 표만 지우고 `ip_forward`를 처음 값으로 되돌린다(실서버에서 `down` 뒤 wg0 없음, `nft list ruleset` 0줄, `ip_forward` 0 확인). 키와 설정은 남는다. 유닛을 설치하기 전이면 `sudo /usr/local/lib/homevpn-gateway/gateway.sh down /etc/homevpn-gateway/gateway.conf`.

서버에서 모두 지울 때(코드로만 확인):

```
sudo systemctl disable --now homevpn-egress homevpn-gateway
sudo rm /etc/systemd/system/homevpn-egress.service /etc/systemd/system/homevpn-gateway.service && sudo systemctl daemon-reload
sudo rm -r /usr/local/lib/homevpn-gateway /var/lib/homevpn-gateway
sudo rm -r /etc/homevpn-gateway        # 게이트웨이 키도 지워진다
sudo apt-get remove -y python3-pyroute2
```

## 5. 클라이언트 설치 **[코드로만 확인. 실제 노트북 미실행]**

실제 노트북에 쓰기 전에 [m1-results.md](m1-results.md)의 "실제 호스트 적용 전에 남은 일"(DHCP 예외, DNS 관리자 연동, 재부팅 뒤 정리)을 먼저 처리해야 한다. 이 작업은 **준비 중**이다(실제 기기 적용 작업이 병합되면 채운다). 아래는 지금 코드 기준의 설치 절차다.

1. 빌드한다(3장 6단계). 실행 파일 `client/target/release/homevpn`을 root만 쓸 수 있는 경로에 둔다(예: `/usr/local/bin/homevpn`).
2. 클라이언트 키를 만든다. 4.3과 같은 명령으로 `/etc/homevpn/private.key`(0600, root 소유)와 공개키를 만든다. 앱은 키 파일 권한을 검사하지 않으므로 직접 맞춘다.
3. 서버의 `/etc/homevpn-gateway/gateway.conf`의 `PEERS`에 `<클라이언트 공개키>,<터널 주소>/32`를 더하고 `sudo systemctl restart homevpn-gateway`. 기기마다 터널 주소를 다르게 준다.
4. 설정 파일 `/etc/homevpn/config.json`을 만든다. 항목은 [usage.md](usage.md#설정-파일). `endpoint`와 `expected_egress_ip`는 서버의 고정 공인 IPv4다. 권장 구성(사용자 결정, 2026-12-22): `egress_check`는 게이트웨이의 확인 엔드포인트(`"10.66.0.1:8080"`, 4.8), 그리고 `reach_check`(전달 확인, 필수)를 넣는다. `reach_check`는 애니캐스트로 운영되는 큰 공용 서비스의 `IPv4:443` 같은 바깥 대상이다. 그 대상이 막히면 BLOCKED가 된다. 두 확인 방식의 비교는 usage.md의 "설정 파일".
5. `/etc/resolv.conf`가 일반 파일인지 확인한다(`ls -l /etc/resolv.conf`). 심볼릭 링크면 지금은 지원하지 않는다.
6. root로 연결하고 확인한다.

   ```
   homevpn connect seoul
   homevpn status --json
   homevpn disconnect
   ```

문제가 생기면 [usage.md](usage.md#문제-해결)의 확인 순서와 잠겼을 때의 복구 절차를 따른다.

**집 출구를 더할 때(Linux).** 실험망과 실제 회선(임시 EC2의 격리 네임스페이스)에서 확인했다. 실제 노트북에서는 아직 실행하지 않았다. 기기 등록과 쌍 승인(6.4), 집 PC의 Agent 설치(7장)가 먼저 필요하다.

1. 이 기기를 제어 서버에 client 역할로 등록하고 Home Agent와 쌍을 승인한다(6.4, 7.5). 제어 서버용 키·인증서·`ca.pem`을 root 0600으로 둔다(예: `/etc/homevpn/control/`).
2. 설정에 `homes.<이름>`을 더한다(항목은 usage.md의 "설정 파일"). 값은 Home Agent 설정과 짝을 맞춘다:

   | 클라이언트 `homes.<이름>` | Home Agent 설정(7.3) |
   |---|---|
   | `peer` | 제어 서버에 등록한 Agent 기기 이름 |
   | `public_key` | Agent의 WireGuard 공개키(`private_key_file`의 공개키) |
   | `tunnel_address`(예: `10.99.0.1/32`) | `peer_tunnel_address`(예: `10.99.0.1`) |
   | `tunnel_check_ip`(예: `10.99.0.2`) | `tunnel_address`의 주소 부분(예: `10.99.0.2/24`) |
   | `diagnostic_port` | `diagnostic_port` |
   | 이 기기의 WireGuard 공개키(`private_key_file`의 공개키) | `peer_public_key` |
   | `control_server`, `stun_server` | `control_server`, `stun_server`(같은 서버) |

3. `reach_check`는 필수다. 기본값이 없다. 권장안(사용자 확정 전)은 `<서울 서버 공인 IPv4>:8443`(제어 서버 포트), `dns`는 공용 DNS다(집 공유기 DNS는 사설 대역이라 Agent가 막는다).
4. 연결은 `homevpn connect <집 이름> --path direct`. 명령이 앞에서 계속 돈다. 끝낼 때는 다른 터미널에서 `homevpn disconnect`(Ctrl+C는 해제가 아니라 BLOCKED). 상주시킬 systemd 유닛은 아직 없다.

### 5.1 Windows 클라이언트 **[가상 머신에서 실행 확인]**

서울 출구와 집 출구의 `connect`, `status`, `disconnect`가 된다. 2026-12-23~24에 실제 노트북 한 대에서도 확인했다. 설치, 폴더 권한, 한계는 [usage.md](usage.md#windows-클라이언트), 시험 결과는 [m5-results.md](m5-results.md).

빌드에 쓴 도구(m5-results 기준, Windows 11): rustup의 `stable-x86_64-pc-windows-msvc`(rustc 1.100.1), Visual Studio Build Tools 2022의 C++ 워크로드(Windows SDK 10.0.26100 포함). `client` 폴더 안에서 `cargo build`, `cargo test`(다른 폴더에서 `--manifest-path`로 빌드하면 `client/.cargo/config.toml`이 적용되지 않아 C 런타임이 정적으로 링크되지 않는다). 저장소가 동기화 폴더 아래에 있으면 빌드 산출물을 `CARGO_TARGET_DIR`로 그 밖에 둔다.

## 6. 제어 서버 설치

서울 서버에 상주 서비스로 배포되어 있다(2026-12-22, PR #17. 결과: [control-deploy-results.md](control-deploy-results.md)). 6.1~6.5는 그 배포를 실제로 한 절차다. 6.6~6.7은 개발 PC나 실험망에서 손으로 띄울 때 쓴다.

**CA 개인키에 대해 정확히:** 코드는 승인을 "CA 키가 있는 곳의 서명(`sign`)"과 "서버의 등록(`register`)"으로 나눴다(PR #19). 실서버는 아직 옮기는 중이라 `ca.key`가 서버에도 있다. 지울 때까지는 서버가 뚫리면 CA 키도 넘어간다. 서버의 것은 root 전용 파일(0600)이다. 서비스에서는 가려 두어 서비스 계정은 읽지 못한다. 지울 때까지 실서버에서는 6.4의 두 절차가 모두 된다.

### 6.1 배포 형태 **[실서버 실행 확인]**

| 항목 | 값 |
|---|---|
| 계정 | `homevpn-control`(시스템 계정, 로그인 셸·홈 없음). `install-control.sh`가 없으면 만든다 |
| 코드 | `/opt/homevpn-control/control/*.py`(root 소유, 0644). 서버의 시스템 `python3`으로 돈다(표준 라이브러리만 쓴다. 가상환경 없음). `admin`은 `openssl` 3.0 이상이 필요하다 |
| 데이터 | `/var/lib/homevpn-control`(서비스 계정, 0700). `server.key`·`server.pem`·`ca.pem`·`control.db`는 서비스 계정 0600. `ca.key`는 root 0600(서버 밖으로 옮기기 전까지) |
| 유닛 | `scripts/homevpn-control.service`. `ExecStart=/usr/bin/python3 -m control.server --dir /var/lib/homevpn-control --port 8443`, `Restart=always`. 샌드박스: `ProtectSystem=strict`, 쓰기는 데이터 디렉터리만(`ReadWritePaths`), `InaccessiblePaths=-…/ca.key`, `CapabilityBoundingSet=` 비움, `SystemCallFilter=@system-service`, `MemoryMax=256M`, `TasksMax=128` |
| 앞단 방화벽 | `scripts/control-firewall.nft`(별도 표 `inet homevpn_control`). TCP 8443의 새 연결을 출발지별로 분당 120개(몰아서 20개)까지만 받고 넘치면 버린다(카운터). 출발지 집합은 65536개까지다(PR #24). 가득 차면 새 출발지는 제한 없이 통과한다(인증과 서버의 기기별 제한은 그대로). 이 크기 제한은 2026-12-22에 서버에 반영했다(6.3). 유닛의 `ExecStartPre=+`와 `ExecReload=+`가 root로 건다 |
| nftables와의 관계 | `PartOf=nftables.service`, `ReloadPropagatedFrom=nftables.service`. `nftables.service`가 다시 시작하거나 다시 읽어 ruleset을 비우면 연결 제한을 다시 건다 |
| 설정 | 별도 설정 파일이 없다. 유닛의 `ExecStart` 인자가 설정이다. 세션 만료는 기본 600초 |
| 포트 | Lightsail 방화벽에서 TCP 8443을 모든 IPv4에 연다(2장) |

동시 연결 수 제한(nft `ct count`)은 쓰지 않는다. 서버 시험에서 한 번 막힌 출발지가 풀리지 않았다. 동시 연결은 서버의 64개 한도와 연결마다 10초 마감으로 묶는다.

### 6.2 처음 설치 **[실서버 실행 확인]**

개발 PC의 저장소 루트에서 한 명령으로 필요한 파일만 서버의 새 임시 디렉터리에 보내고 `install-control.sh`를 돌린다. 처음 한 번만 `--init <서버 공인 IP 또는 도메인>`을 붙인다.

```bash
tar cf - control/*.py scripts/install-control.sh scripts/control-firewall.nft scripts/homevpn-control.service scripts/revoke_device.py |
  ssh <서버> 'source=$(mktemp -d) && tar xf - -C "$source" && (cd "$source" && sudo bash scripts/install-control.sh --init <서버 공인 IPv4>); status=$?; rm -rf "$source"; exit $status'
```

`install-control.sh --init`이 하는 일(스크립트와 대조):

1. 데이터 디렉터리에 `control.db`나 `server.key`가 이미 있으면 `이미 초기화됨`으로 종료 코드 1. 무엇도 바꾸기 전에 거부한다.
2. `homevpn-control` 계정이 없으면 만든다.
3. 저장소 사본의 최상위가 아니면 멈춘다. `/opt/homevpn-control/control/*.py`를 비우고 다시 넣는다. nft 파일과 유닛을 설치한다.
4. `control.admin init --server-name <주소>`로 CA, 서버 인증서, DB를 만든다(파일은 6.6의 표). `ca.key`만 root에 남기고 나머지는 서비스 계정 소유로 바꾼다. 그 뒤 `ca.key`는 서버 밖으로 옮긴다(9장 "CA 키 보관").
5. `systemctl enable`과 `restart` 뒤 2초 기다려 `systemctl is-active`를 출력한다(`active`가 정상).

이어서 Lightsail 콘솔에서 TCP 8443을 연다. `--server-name`은 기기가 접속할 주소다. IP면 IP SAN으로 들어가므로, 고정 IP를 바꾸면 서버 인증서를 새로 만들어야 한다.

nft를 바꾸기 전에는 4.6처럼 `systemd-run` 자동 되돌림을 걸고 새 SSH로 확인한 뒤 취소한다(배포 때 그렇게 했다).

### 6.3 코드 갱신 **[실서버 실행 확인]**

6.2의 명령에서 `--init <…>`만 뺀다. 코드, nft 파일, 유닛을 바꾸고 서비스를 다시 시작한다. 데이터 디렉터리는 건드리지 않는다(4회 실행해 소유자와 권한이 그대로인 것을 확인).

- DB 스키마가 바뀌는 갱신은 이 방법만으로는 안 된다. `CREATE TABLE IF NOT EXISTS`는 기존 표에 열을 더하지 않으므로, 그때는 이전 명령을 따로 만든다. 지금까지의 갱신(`fresh`, `GET /peers`)은 스키마를 바꾸지 않았다. M3의 `relay_credentials`는 새 표라 서비스가 시작할 때 만들어진다.
- Home Agent가 붙으려면 PR #15 이후의 `control/`이어야 한다(7.6). 서울 서버는 2026-12-22에 `main` 60d5785의 코드로 갱신했다(`sign`·`register`·`sign-server`, 연결 제한의 집합 크기 65536).
- 연결 제한만 다시 걸 때: `sudo systemctl reload homevpn-control`.
- nft가 바뀌는 갱신은 먼저 `/opt/homevpn-control`과 유닛을 root 전용 폴더에 백업하고, 그 백업을 복원한 뒤 서비스를 다시 시작하는 스크립트를 `systemd-run --on-active=5min`으로 예약한다. 데이터 디렉터리는 백업에 넣지 않는다(`ca.key`가 있다). 새 SSH 접속, 서비스, nft 표, 데이터 디렉터리의 권한, 등록 기기 수를 확인한 뒤 예약을 취소한다.

### 6.4 기기 등록

승인은 두 단계다(PR #19, `control/admin.py`). 서명은 CA 키가 있는 곳에서 하고, 등록은 서버에서 CA 키 없이 한다. **실서버의 `ca.key`는 아직 지우지 않았다**(절차: [ca-offline.md](ca-offline.md)의 "이전 절차"). 그래서 실서버에서는 당분간 아래 두 절차가 모두 된다. 이전이 끝나면 "이전 뒤"만 남는다.

| 명령 | 어디서 | `--dir`에 필요한 것 | 하는 일 |
|---|---|---|---|
| `sign NAME CSR --expect 지문 --out 인증서` | CA 키가 있는 곳 | `ca.key`, `ca.pem` | CSR 자체 서명과 공개키 지문을 확인하고, 주체가 정확히 `CN=NAME`일 때만 기기 인증서(clientAuth, 825일)를 서명한다. DB를 만들지 않는다 |
| `register NAME ROLE 인증서 WG_PUBKEY` | 서버, 서비스 계정 | `ca.pem`, `control.db` | `openssl verify -purpose sslclient`로 이 CA의 기기 인증서인지, 주체가 `CN=NAME`인지, 이름이 새것인지 확인하고 인증서 SHA-256을 등록한다 |
| `sign-server CSR --server-name 주소 --out 인증서` | CA 키가 있는 곳 | `ca.key`, `ca.pem` | 주체가 `CN=control`인 CSR에 serverAuth와 SAN(IP 또는 DNS)을 넣어 서명한다(9장의 서버 인증서 갱신) |
| `approve NAME ROLE CSR WG_PUBKEY --expect 지문 --out 인증서` | CA 키와 DB가 한곳에 있을 때 | 전부 | `sign` 뒤 `register`. 실험망과 이전 전의 실서버용. CA 키가 없으면 `CA 키 없음: … 서버에서는 register를 쓴다`로 멈춘다 |

- 거부(코드와 단위 시험으로 확인): `sign`은 지문이 다르거나 주체가 `CN=NAME`이 아닌 CSR을 거부하고 인증서 파일을 만들지 않는다. `register`는 다른 CA의 인증서, 기기용이 아닌 인증서(서버 인증서 등), 이름이 다른 인증서, 이미 있는 이름을 거부하고 DB에 넣지 않는다. 모두 한 줄 메시지로 끝난다.
- openssl: `init`은 3.0 이상, `sign`·`sign-server`·`register`는 1.1.1에서도 된다(Windows의 Git 동봉 openssl로 확인).
- **CSR의 주체는 정확히 `CN=<이름>`이어야 한다.** 예전 `approve`는 주체를 덮어썼지만 지금은 대조만 한다. 기기 쪽 명령은 원래 `-subj /CN=<이름>`이라 그대로다.

**1단계, 기기(모든 경우 같다).** 키와 CSR을 만들고 공개키 지문을 본다. 개인키는 기기 밖으로 보내지 않는다. 지문은 기기 화면에서 읽어 CSR과 다른 경로로 전한다.

```bash
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout device.key -out device.csr -subj /CN=<이름>
openssl pkey -in device.key -pubout -outform DER | sha256sum
```

**Git Bash 주의.** Windows의 Git Bash는 `/CN=…` 같은 인자를 Windows 경로로 바꾼다. Git Bash에서 `-subj`를 쓰는 openssl 명령에는 `MSYS_NO_PATHCONV=1`을 앞에 붙인다(예: `MSYS_NO_PATHCONV=1 openssl req … -subj /CN=<이름>`). openssl 1.1.1에는 `-noenc`가 없으므로 `-nodes`로 바꾼다.

#### 이전 전(지금 실서버): 서버에서 `approve` **[실서버 실행 확인]**

| 명령 | 계정 | 이유 |
|---|---|---|
| `approve` | root(`sudo`) | `ca.key`가 root 0600이다 |
| `register`, `pair`, `unpair`, `pairs`, `revoke`, `list`, `stats` | 서비스 계정(`sudo -u homevpn-control`) | 서비스 계정 소유 디렉터리의 SQLite를 root가 다루는 일을 줄인다 |

```bash
work=$(mktemp -d)   # CSR을 여기에 올리고 인증서도 여기에 받는다
cd /opt/homevpn-control
sudo PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control approve <이름> client|home $work/device.csr <WireGuard 공개키> --expect <지문> --out $work/device.pem
sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control pair <client 이름> <home 이름>
```

남은 우려: `approve`는 root로 서비스 계정 소유 디렉터리의 SQLite를 다룬다. 이전 뒤에는 서버의 관리 명령이 모두 서비스 계정으로 돌아 없어진다(배포 결과 문서, 추정이며 재현하지 않음).

#### 이전 뒤: 서버 밖에서 `sign`, 서버에서 `register` **[실험망·Target PC 실행 확인 / 실서버 미실행]**

```bash
# CA 키가 있는 곳(저장소 최상위): CSR만 받아 서명한다
python -m control.admin --dir <CA 보관 폴더> sign <이름> device.csr --expect <지문> --out <이름>.pem

# CA 키가 있는 곳 → 서버: 인증서를 서비스 계정이 읽을 수 있는 곳에 둔다(인증서는 공개 정보다)
cat <이름>.pem | ssh <서버> 'sudo -u homevpn-control tee /var/lib/homevpn-control/<이름>.pem > /dev/null'

# 서버(서비스 계정): 확인해 등록하고 쌍을 승인한 뒤 올린 인증서를 지운다
cd /opt/homevpn-control
sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control register <이름> client|home /var/lib/homevpn-control/<이름>.pem <WireGuard 공개키>
sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control pair <client 이름> <home 이름>
sudo -u homevpn-control rm /var/lib/homevpn-control/<이름>.pem
```

- `<CA 보관 폴더>`에는 `ca.key`와 `ca.pem`만 있다. 보관 기준은 9장의 "CA 키 보관".
- `make lab-control`과 `make lab-agent`가 이 흐름(CA 키를 서버 디렉터리 밖으로 옮긴 뒤 `sign` + `register`)으로 돈다. Windows PC의 `sign`과 Target PC의 `register`도 따로 확인됐다. 위 셸 명령 전체를 실서버에서 이 순서로 돌리지는 않았다. 이전할 때 시험 기기로 함께 확인한다.
- `register`를 쓰려면 서버의 `control/`이 PR #19 이후여야 한다(6.3의 코드 갱신).

**공통 마무리.** 인증서(`device.pem` 또는 `<이름>.pem`)와 `ca.pem`을 기기로 돌려준다. Rust 클라이언트(rustls)는 `openssl req -newkey ec ... -noenc`가 만든 PKCS#8 PEM 키와 PEM 인증서를 그대로 읽는다(`make lab-rust`로 확인).

- 폐기한 기기의 행은 DB에 남아 그 이름은 다시 쓸 수 없다.

### 6.5 실서버 검증(`lab/real_control.sh`) **[실행 확인]**

Linux 검증 기기의 비특권 네임스페이스를 slirp4netns로 인터넷에 붙여 실제 제어 서버에 닿는다. 호스트의 경로·DNS·방화벽은 건드리지 않는다. 필요한 명령: `unshare`, `slirp4netns`, `python3`, `openssl`.

```bash
HV_CONTROL=<제어 서버 공인 IPv4> HV_CONTROL_DIR=<디렉터리> bash lab/real_control.sh
```

- `<디렉터리>`에는 `ca.pem`과, 쌍으로 승인된 두 기기의 `cli.pem`·`cli.key`(client)와 `home.pem`·`home.key`(home)를 둔다. 기기 키는 검증 기기에서 만들고 서버에서는 CSR만 승인한다(6.4). 기기 이름은 인증서의 CN에서 읽는다.
- 항목(10개): 세션 발급과 상대의 같은 세션, 후보를 그대로 읽음, 집계 조회, `GET /peers/<이름>`, `fresh` 발급과 이전 세션의 `session_expired`, 인증서 없이 TLS 거부, 다른 CA로는 서버 인증서를 받지 않음, 빠른 새 연결 40회 중 일부가 막힘, 65초 뒤 정상 요청 통과.
- 마지막 두 항목은 연결 제한을 일부러 넘기고 약 70초 기다린다. **그동안 같은 공인 IP(같은 NAT) 뒤의 실제 기기도 제어 서버에 새 연결을 잠깐 맺지 못한다.**
- 결과: `.lab/results/real-control-*.txt`. 배포 때 통과 10·실패 0(재부팅 전후 각 1회와 리뷰 반영 뒤 1회). 시험이 끝나면 시험 기기를 폐기한다.

### 6.6 초기화(손으로) **[실행 확인: 격리 네임스페이스]**

실서버에서는 6.2의 `install-control.sh --init`이 이 명령을 부른다. 개발 PC나 실험망에서는 저장소 루트에 `uv sync --locked`를 한 뒤 실행한다. `--server-name`은 클라이언트가 접속할 주소다. IP면 IP SAN, 아니면 DNS SAN으로 서버 인증서에 들어간다.

```
.venv/bin/python -m control.admin --dir <디렉터리> init --server-name <서버 공인 IP 또는 도메인>
```

`<디렉터리>`에 만들어지는 파일:

| 파일 | 내용 | 권한(실행해 확인) |
|---|---|---|
| `ca.key` | 사설 CA 개인키(EC P-256, 3650일). 기기 인증서를 서명한다 | 0600 |
| `ca.pem` | CA 인증서. 모든 기기에 나눠 준다 | 0600(umask 077) |
| `server.key` | 서버 TLS 개인키 | 0600 |
| `server.pem` | 서버 인증서(`serverAuth`, 825일) | 0600 |
| `control.db` | SQLite: 기기, 쌍, 세션, 후보 | 0600 |

디렉터리는 0700이다. 이미 `ca.key`가 있으면 `이미 초기화됨`으로 멈춘다.

### 6.7 서버 실행(손으로) **[실행 확인: 격리 네임스페이스의 루프백]**

실서버에서는 유닛이 띄운다(6.1).

```
.venv/bin/python -m control.server --dir <디렉터리> [--listen 0.0.0.0] [--port 8443] [--session-ttl 600]
```

| 인자 | 기본값 | 뜻 |
|---|---|---|
| `--dir` | (필수) | `init`이 만든 디렉터리 |
| `--listen` | `0.0.0.0` | 들을 주소 |
| `--port` | `8443` | TCP 포트 |
| `--session-ttl` | `600` | 세션 만료(초) |

듣기 시작하면 표준 오류에 `op=listen port=8443` 줄이 나온다. TLS 1.3만, 클라이언트 인증서 필수다. 인증서 없는 접속은 TLS 단계에서 끊긴다(`op=tls status=rejected`).

### 6.8 남은 일

- 6.4의 "이전 뒤" 절차를 실서버에서 먼저 확인하고, 그 뒤에 서버의 `ca.key`를 지운다. 9장의 서버 인증서 갱신도 실서버에서 확인한다.
- 집 직접 연결에 쓸 실제 클라이언트 기기의 등록과 쌍 승인(6.4). 2026-12-23의 시험에 쓴 클라이언트는 폐기했다.
- 미정: journald 보관 기간(전역 설정이라 사용자 결정), DB 자동 백업. 지금은 9장의 수동 절차를 쓴다.
- 서버의 수신 대기열은 `socketserver` 기본값 5다. 정상 요청이 한꺼번에 몰리면 SYN 재전송이 생길 수 있다(관측하지 않음).

### 6.9 되돌리기 **[코드로만 확인]**

```bash
sudo systemctl disable --now homevpn-control
sudo nft delete table inet homevpn_control
sudo rm /etc/systemd/system/homevpn-control.service && sudo systemctl daemon-reload
sudo rm -r /opt/homevpn-control
sudo rm -r /var/lib/homevpn-control   # CA와 기기 등록이 사라진다. 남기려면 먼저 서버 밖으로 옮긴다
sudo userdel homevpn-control
```

이어서 Lightsail 방화벽에서 TCP 8443 규칙을 지운다.

### 6.10 STUN 응답기 **[실서버 실행 확인. 되돌리기는 미실행]**

집 직접 연결에서 클라이언트와 Home Agent가 자기 바깥 주소(srflx 후보)를 알려면 STUN 서버가 필요하다. 제어 서버와 같은 서울 서버에 두는 별도 서비스다. **2026-12-22에 서버에 설치했다.** 인터넷을 거쳐 응답과 출발지별 제한을 확인했다. 이 STUN을 쓰는 집 출구는 2026-12-23에 실제 회선에서 확인했다(7장). 결과: [stun-results.md](stun-results.md), 권장 근거: [ca-offline.md](ca-offline.md)의 부록.

| 항목 | 값(스크립트·유닛과 대조) |
|---|---|
| 응답기 | `scripts/stun_responder.py`(표준 라이브러리만). 유닛이 `python3 -I /opt/homevpn-stun/stun_responder.py --listen 0.0.0.0:3478`로 띄운다. 전체 상한 `--per-second`는 기본 200. IPv4만, 상태와 로그 없음 |
| 응답 조건 | RFC 5389 Binding 요청(유형 0x0001, 매직 쿠키 0x2112A442, 헤더 길이 필드가 실제 길이와 같고 4의 배수)에만 답한다. 그 밖(짧음, 응답·지시 메시지, 옛 RFC 3489 형식, STUN 아님, 548바이트 초과)은 버린다 |
| 응답 | Binding Success + 요청의 트랜잭션 ID + `XOR-MAPPED-ADDRESS` 하나, 32바이트. 요청이 온 주소와 포트로만 보낸다 |
| 앞단 방화벽 | `scripts/stun-firewall.nft`, 별도 표 `inet homevpn_stun`. UDP 3478에 출발지마다 초당 5개, 몰아서 10개. 넘으면 버리고 센다. 출발지 집합은 65536개까지 |
| 유닛 | `scripts/homevpn-stun.service`. `DynamicUser`, `ExecStartPre=+`·`ExecReload=+`로 nft 파일을 건다, `PartOf`·`ReloadPropagatedFrom=nftables.service`, `Restart=always`, 샌드박스(제어 서버 유닛과 같은 항목, `RestrictAddressFamilies=AF_INET`, `MemoryMax=64M`, `TasksMax=4`), `IPAddressDeny=169.254.0.0/16 10.66.0.0/24`(메타데이터와 게이트웨이 터널 대역) |
| 설치 위치 | `/opt/homevpn-stun/`(코드와 nft 파일), `/etc/systemd/system/homevpn-stun.service`. 데이터는 남기지 않는다 |
| 포트 | Lightsail 방화벽에서 UDP 3478을 모든 IPv4에 연다. 외부 기기는 이동망·공용 Wi-Fi에서 묻는다 |

**반사(증폭) 공격 방지.** 출발지를 속인 요청에서 "출발지"는 피해자다.

- 응답을 키우지 않는다: 32바이트로, 가장 작은 요청 20바이트의 1.6배다. `SOFTWARE`, `MAPPED-ADDRESS` 같은 속성을 넣지 않는다.
- 올바른 Binding 요청에만 답한다(위 응답 조건).
- 출발지별 nft 제한으로 피해자 한 곳이 받는 응답은 초당 5개 × 32바이트(몰아서 10개)로 묶인다.
- 여러 피해자로 나눠 쏘면 응답기의 전체 상한(초당 200개, 약 6.4KB/s)이 최대다. 출발지 집합이 가득 차면 새 출발지는 nft 제한 없이 통과하고 이 전체 상한만 남는다.
- 정상 클라이언트는 연결 시도마다 소켓당 요청을 3개 이하로 보낸다(0.5초씩 3회).

**설치와 갱신.** 제어 서버와 같은 방식으로, 개발 PC의 저장소 최상위에서 실행한다. 설치와 갱신이 같은 명령이다.

1. nft 되돌리기 예약을 건다.

   ```bash
   ssh <서버> 'sudo systemd-run --on-active=5min --unit=homevpn-stun-revert sh -c "systemctl disable --now homevpn-stun; nft delete table inet homevpn_stun"'
   ```

2. 설치한다. `install-stun.sh`는 저장소 사본의 최상위인지 확인하고, 코드·nft 파일·유닛을 넣고, `enable`·`restart` 뒤 2초 기다려 `systemctl is-active`를 출력한다. 끝에 `active`가 나와야 한다.

   ```bash
   tar cf - scripts/stun_responder.py scripts/stun-firewall.nft scripts/homevpn-stun.service scripts/install-stun.sh |
     ssh <서버> 'source=$(mktemp -d) && tar xf - -C "$source" && (cd "$source" && sudo bash scripts/install-stun.sh); status=$?; rm -rf "$source"; exit $status'
   ```

3. 새 SSH 접속이 되는지, `systemctl is-active homevpn-stun`이 active인지, `sudo nft list table inet homevpn_stun`에 표가 있는지, 기존 서비스와 nft 표가 그대로인지 확인한 뒤 예약을 취소한다. 하나라도 이상하면 취소하지 않고 되돌아가게 둔다. 예약된 되돌리기는 서비스와 nft 표만 없앤다. 파일까지 지우려면 아래 "되돌리기"를 실행한다. 취소: `ssh <서버> 'sudo systemctl stop homevpn-stun-revert.timer'`.
4. 사용자가 Lightsail 방화벽에서 UDP 3478(모든 IPv4)을 연다.
5. 확인: 터널 밖의 기기에서 Binding 요청을 보내 자기 공인 주소가 돌아오는지 본다. 같은 출발지에서 몰아서 보낸 요청은 10개까지만 응답해야 한다. 서울 출구 터널에 연결된 기기는 이 서버의 공인 IP에 닿지 못한다.
6. 설치 뒤 `systemd-analyze security homevpn-stun`을 본다(2026-12-22 실서버: 1.5 OK).

**점검.**

| 확인 | 명령 | 정상 |
|---|---|---|
| 유닛 | `systemctl is-active homevpn-stun` | active |
| 출발지별 제한 | `sudo nft list table inet homevpn_stun` | 표가 있음. `counter packets N`은 출발지별 제한으로 버린 수 |
| 표가 없을 때 | `sudo systemctl reload homevpn-stun` | 누가 `nftables.service`를 시작해 ruleset이 비워진 경우다(`PartOf`는 start를 전파하지 않는다) |

**되돌리기.**

```bash
ssh <서버> 'sudo systemctl disable --now homevpn-stun; sudo nft delete table inet homevpn_stun;
  sudo rm -f /etc/systemd/system/homevpn-stun.service && sudo rm -rf /opt/homevpn-stun && sudo systemctl daemon-reload'
```

Lightsail 방화벽의 UDP 3478도 닫는다.

**실험망 검증 [실행 확인].** `make lab-stun`이 실험망의 STUN을 이 응답기와 nft 규칙으로 바꿔 `lab-rust`, `lab-agent`, `lab-home`을 돌린다(3장). 출발지별 제한은 격리 네임스페이스에서 쟀다: 한 출발지가 50개를 몰아 보내면 10개에 응답했다.

**설정.** Home Agent(7.3)와 클라이언트 `homes.<이름>`의 `stun_server`에 `<서울 서버 공인 IPv4>:3478`을 넣는다. 실험용 `homevpn peer`는 STUN 설정이 없고 `--server` 주소의 3478 고정이다.

### 6.11 중계 서버(M3) **[실험망과 실서버 실행 확인. 실제 회선은 `--path relay` 1회]**

직접 연결이 안 되는 클라이언트와 Home Agent를 잇는 별도 서비스 `homevpn relay`다. 프로토콜과 인증은 `rtc-turn` 0.21.4의 서버 모듈이 맡고, 소켓, 권한 판단, 집계는 `client/src/relay.rs`와 `quota.rs`가 한다. 클라이언트와 Agent는 `connect --path auto|relay`에서 이 서버를 쓴다([usage.md](usage.md), 실험망은 `make lab-home-relay`).

| 항목 | 값(코드와 대조) |
|---|---|
| 포트 | UDP 3479 하나. 중계 주소는 `공인 주소:가상 포트(49152~65535)`이고 실제로 열지 않는다 |
| 듣는 주소 | `--listen`. 주소가 여럿인 서버에서는 들을 주소를 지정한다. `0.0.0.0`으로 들으면 요청이 온 주소와 다른 주소에서 답해 할당이 실패할 수 있다(실험망에서 확인). 공인 IP가 NAT 뒤에 있는 클라우드에서는 `--public`에 공인 주소를, `--listen`에 서버가 가진 사설 주소를 적는다 |
| 전달 | 같은 세션의 두 할당 사이에서만, 프로세스 안에서 넘긴다. WireGuard 형식과 STUN만 넘긴다 |
| 권한 | `/run/homevpn-relay/grants.json`을 0.5초마다 읽는다(7.6). 목록에서 빠지면 맺은 할당도 닫는다. 만료된 세션으로는 새로 할당하지 않는다. 해석할 수 없는 목록이면 바로, 60초 넘게 갱신되지 않으면 그때 모두 닫는다 |
| 할당 | 기기(자격 증명)마다 1개, 전체 64개, 수명 600초 |
| 속도 | 전체 50Mbit/s(`--rate-mbit`). 넘치면 버린다 |
| 인증 전 응답 | 출발지마다 초당 5개(몰아서 10개), 전체 초당 50개. 할당을 가진 상대는 전체 상한을 받지 않는다. 28바이트 요청에 144바이트로 답한다 |
| 월 한도 | 100,000,000,000바이트(`--limit-bytes`), UTC 달 기준, 송수신 합(IP·UDP 헤더 포함). 할당이 없는 곳에서 온 것과 인증 전 응답은 세지 않고 로그에만 따로 남긴다 |
| 사용량 파일 | `/var/lib/homevpn-relay/usage.json`. 한 단위(한도의 1/100, 100GB면 1GB)를 먼저 기록하고 쓴다. 강제 종료되면 최대 한 단위를 더 센다. 중계를 하다가 강제 종료되는 일이 한 달에 약 100번이면 실제로 쓰지 않아도 한도가 막힌다. 중계한 데이터가 없는 재시작은 세지 않는다 |

**한도와 고장.** 한도를 다 쓰면 모든 할당을 닫고 새 할당을 거부한다. 다음 달(UTC)이 되거나 `--limit-bytes`를 올려 다시 시작하면 풀린다. 사용량 파일이 없거나, 깨졌거나, 쓰지 못하거나, 시계가 기록된 달보다 과거면 중계를 막고 10초마다 다시 확인한다. 제어 서버는 이 파일의 소진 표시를 읽어 `relay_quota_exhausted`로 답한다. 집 직접 연결과 서울 출구는 별도 프로세스라 영향이 없다.

**설치.** 2026-12-25에 서울 서버에 설치했다([control-deploy-results.md](control-deploy-results.md)의 "2026-12-25 갱신"). 제어 서버를 먼저 새 코드로 갱신한다(6.3). 바이너리는 다른 기기에서 빌드해 저장소 사본과 함께 올린다.

```bash
sudo bash scripts/install-relay.sh <서버 공인 IPv4> <homevpn 바이너리>
```

계정 `homevpn-relay`, 디렉터리(`/run/homevpn-relay`는 tmpfiles, setgid), 사용량 파일, 유닛, 제어 서버 유닛에 덧붙이는 설정(`homevpn-control.service.d/relay.conf`)을 만든다. 제어 서버가 한 번 다시 시작된다. 그다음 Lightsail 방화벽에서 UDP 3479를 연다.

중계 서버는 제어 서버의 DB와 키, 게이트웨이 설정을 읽지 못한다. 제어 서버는 `homevpn-relay` 그룹으로 사용량 파일을 읽기만 한다.

**점검.** `systemctl is-active homevpn-relay`, `journalctl -u homevpn-relay`. `sudo systemctl kill -s USR1 homevpn-relay`를 하면 할당 수, 이번 달 사용량, 버린 수를 로그에 남긴다. 로그에는 기기 이름과 할당 수만 있고 주소, 자격 증명은 없다.

**되돌리기.** `sudo bash scripts/install-relay.sh --remove`. 사용량 파일은 남긴다(지우면 이번 달에 쓴 양을 잊는다). UDP 3479도 닫는다. **제어 서버를 중계가 없던 코드로 되돌리려면 이것을 먼저 한다.** 덧붙인 설정이 남아 있으면 옛 코드가 모르는 옵션이라 시작하지 못한다.

**실험망 검증 [실행 확인].** `make lab-relay`(3장). 두 NAT 뒤의 기기가 제어 서버에서 받은 자격 증명으로 주고받고, 대상 제한, 잘못된 패킷, 응답 제한, 한도, 쌍 취소와 폐기, 제어 서버 불통을 본다. 기기 쪽은 `rtc-turn`과 따로 만든 `lab/turn_client.py`다.

**한계.**

- 전체 상한(초당 50개)을 외부인이 채우면 새 중계 연결은 첫 응답을 받지 못해 실패할 수 있다. 맺은 중계의 데이터와 갱신은 이 상한을 받지 않는다. 다만 출발지별 제한은 IP 단위라, 같은 공인 IP에서 폭주하면 약 10분마다 한 번 있는 재인증이 밀릴 수 있다.
- 한도에 넣지 않는 양도 서버의 전송량에는 들어간다. 인증 전 응답은 상한을 한 달 내내 채우면 약 22GB다(계산값). 하루에 한 번, 그리고 종료할 때 로그에 `unsigned_reply_bytes`와 `outside_received_bytes`로 남긴다. 시작한 뒤의 누계라 재시작하면 0부터이고, 강제 종료되면 마지막 기록 뒤의 것은 잃는다.
- 할당을 가진 기기의 공인 IP와 포트를 속여 보낸 것은 구별하지 못해 한도에 들어간다.
- 한도를 다 썼거나 사용량을 모르면 기기의 할당 요청에 이유를 답하지 않는다. 한도 소진은 제어 서버가 알려 주지만, 사용량 파일의 고장은 중계 서버 로그에만 남고 기기에는 시간 초과로 보인다.
- 서버의 벽시계가 60초 넘게 뛰면 맺은 중계가 끊긴다. 목록이 새로 써지면 다시 할당할 수 있다. 시계가 미래 달로 갔다 돌아오면 그 달이 될 때까지 막힌다. 이때는 서비스를 멈추고 `usage.json`의 `month`를 이번 달로, `used`를 로그의 마지막 값으로 고친다.

**측정(2026-12-24, 집 PC의 격리 네임스페이스 루프백, 한 방향 48Mbit/s, 1452바이트, 60초씩).** 사용량을 디스크에 내리는(fsync) 동안 받기가 멈춰 패킷을 조금 잃는다.

| 조건 | 횟수 | 기록 간격 | 손실(243243개 중) | 가장 긴 지연 |
|---|---|---|---|---|
| 고치기 전(받는 버퍼 기본값) | 3 | 약 5초 | 620, 413, 43개 | 62.8, 57.9, 30.1ms |
| 받는 버퍼를 키움(적용값 425984바이트) | 3 | 약 5초(시험용으로 한도를 6.4GB로 낮춤) | 358, 236, 284개 | 71.4, 62.2, 65.8ms |
| 위와 같고 사용량 파일만 메모리(tmpfs)에 둠 | 3 | 약 5초 | 0, 0, 0개 | 2.7, 6.5, 0.5ms |

손실은 모두 중계 소켓의 받는 버퍼 넘침이었고 CPU는 코어 하나의 3.9~4.2%였다. 시작 전 1분 평균 부하는 첫 줄이 0.10, 나머지가 0.79(직전 빌드의 영향)였다. 한도 100GB에서는 한 단위가 1GB라 같은 속도에서 약 80초마다 한 번 기록한다. 기록 한 번의 손실이 위와 같다면(약 21~33개) 0.01% 정도로 계산되지만, 이 간격으로 재지는 않았다. 디스크가 더 느린 서버에서는 더 잃을 수 있다. 넘친 패킷은 한도에도 세지 못한다. 적용된 버퍼 크기는 시작 로그에 남는다.

**확인하지 못한 것.** 서울 서버에서의 처리량과 손실, 양방향 부하, 실제 회선, systemd 격리 아래의 실행, 설치 스크립트.

## 7. 집 PC(Home Agent) **[실험망·실제 집 PC 실행 확인. 재부팅 뒤 자동 시작 1회 확인]**

`homevpn agent`(Home Agent)는 집 PC에서 승인된 클라이언트 하나의 터널을 받아 인터넷으로만 전달하고 NAT한다. 격리 실험망의 두 NAT 뒤에서 `make lab-agent`가 3회 합격했다(결과: [m2-home-results.md](m2-home-results.md)의 ②절). systemd 유닛, 설치·제거 스크립트, 설정 예시, 설치 문서([home-agent-install.md](home-agent-install.md))가 있다(PR #26). 클라이언트 쪽 `homevpn connect <집 이름> --path direct`와 함께 실험망에서 확인했다(`make lab-home`, `make lab-home-blocked`). **2026-12-23에 실제 집 PC에 설치하고, 임시 EC2와의 실제 회선에서 연결, 집 접근 제한, 폐기를 확인했다**(⑧절). 휴대폰 핫스팟의 Windows 노트북에서도 3회 연결했고, 집 PC 재부팅 뒤 자동 시작을 1회 확인했다(2026-12-23~24). 하지 않은 것은 처리량, 장시간 유지, 다른 통신사, 실제 Linux 노트북 클라이언트이다.

### 7.1 동작 **[실험망 실행 확인]**

- 클라이언트가 연결 시도마다 제어 서버에 새 세션을 연다. Agent는 세션을 만들지 않고, 2초마다 `GET /peers/<클라이언트>`로 쌍 승인과 활성 세션을 조회한다. 처음 보는 활성 세션이 생기면 후보를 교환하고 ICE와 어댑터로 터널을 잇는다.
- 세션 만료는 후보 교환의 유효 기간일 뿐 터널 수명이 아니다. 터널은 같은 조회가 승인을 확인하는 동안 유지된다.
- 끊는 조건: 조회가 거부(403, 폐기 또는 쌍 해제)되면 바로. 제어 서버에 닿지 않으면 마지막 확인 성공부터 유예(`control_unreachable_grace_seconds`, 기본 60초)가 지난 뒤. 끊으면 WireGuard 피어를 지우고 다음 시도를 기다린다.
- 실험망 관측: 폐기 뒤 1.975~2.075초에 끊김, 유예 6초(실험값)에서 마지막 확인 성공 뒤 6.014~6.020초에 끊김. 쌍 취소 뒤 1.86~1.97초에 끊김, 다시 승인한 뒤 28.5~28.7초에 다시 연결을 받음(2026-12-23, 6회. 거부된 동안의 확인 간격이 30초다).
- 거부된 동안은 30초마다 조회한다.

### 7.2 요구 사항

| 항목 | 요구 |
|---|---|
| OS | Linux, WireGuard 커널 모듈, systemd(유닛). 유닛은 systemd 252에서 실행했다 |
| 권한 | 설치는 sudo. Agent는 root로 돌되 유닛에서 `CAP_NET_ADMIN`만 남긴다(7.7) |
| 명령 | `nft`, `ip`(코드가 부른다) |
| 빌드 | 클라이언트와 같은 실행 파일. 집 PC의 사용자 계정 rustup으로 `(cd client && cargo build --release --locked)`. 설치 스크립트가 `/usr/local/bin/homevpn`으로 넣는다. `agent`는 Linux에서만 빌드되는 하위 명령이다 |
| 제어 서버 | PR #15 이후의 `control/`(아래 7.6). 서울 서버의 제어 서버는 이 버전으로 배포되어 있다(6장) |
| STUN 서버 | srflx 후보(집 공인 주소)를 얻는 UDP STUN 서버. 실험망은 `lab/server.py`(또는 `make lab-stun`에서는 응답기)를 쓴다. 실서버는 `scripts/stun_responder.py`이고 서울 서버에 설치했다(6.10) |
| 확인 서버 | 필요 없다. 진단 포트는 STUN으로 얻은 집 주소를 답한다(7.4. PR #28에서 Agent의 `egress_check`를 없앴다) |
| 집 공유기 | 포트를 열 필요가 없다 |

Agent가 쓰는 서버 쪽 서비스(제어 서버, STUN 응답기)는 모두 배포했다(6.2, 6.10). 클라이언트 기기를 새로 쓸 때마다 **등록과 쌍 승인**(6.4)이 필요하다. 이와 별개로 서버의 `ca.key` 삭제가 남아 있다(6.8).

### 7.3 설정 파일 **[코드로 확인, 실험망에서 사용]**

`HOMEVPN_AGENT_CONFIG`(기본 `/etc/homevpn/agent.json`)의 JSON이다. 모르는 항목이 있으면 거부한다. **PR #28 이전 설정의 `egress_check`는 지워야 한다**(남아 있으면 모르는 항목으로 거부된다). 시작점은 `scripts/agent.json.example`이다(아래는 그와 같은 구성). 값을 고르는 기준은 [home-agent-install.md](home-agent-install.md)의 2장 "설정".

```json
{
  "peer": "<클라이언트 기기 이름>",
  "peer_public_key": "<클라이언트 WireGuard 공개키>",
  "peer_tunnel_address": "10.99.0.1",
  "private_key_file": "/etc/homevpn/agent.key",
  "interface": "hvagent0",
  "tunnel_address": "10.99.0.2/24",
  "listen_port": 51821,
  "wan_interface": "<인터넷 방향 인터페이스>",
  "blocked_destinations": [],
  "control_server": "<제어 서버 IPv4>:8443",
  "control_certificate": "/etc/homevpn/agent-control.pem",
  "control_key": "/etc/homevpn/agent-control.key",
  "control_ca": "/etc/homevpn/ca.pem",
  "stun_server": "<STUN 서버 IPv4>:3478",
  "diagnostic_port": 8080,
  "status_file": "/var/lib/homevpn-agent/status.json"
}
```

주소 대역, 인터페이스 이름, 포트, 경로는 예시다. 터널 대역과 인터페이스 이름은 실험망(`lab/home.sh`)과 같다. `listen_port`는 집 PC의 다른 WireGuard(흔히 51820)와 겹치지 않게 한다. Agent의 표가 바깥에서 그 포트로 오는 UDP를 모두 버리기 때문이다. 유닛 아래에서는 키·인증서를 `/etc/homevpn`에, `status_file`을 `/var/lib/homevpn-agent` 안에 둔다. 클라이언트 설정과의 짝(`peer_tunnel_address` ↔ 클라이언트 `tunnel_address`, `tunnel_address` ↔ 클라이언트 `tunnel_check_ip`, 키 둘)은 5장의 "집 출구를 더할 때" 표.

| 항목 | 뜻 | 형식과 검사 |
|---|---|---|
| `peer` | 제어 서버에 등록된 클라이언트 기기 이름 | 영문, 숫자, `_.-` 64자 이하 |
| `peer_public_key` | 관리자가 확인해 둔 클라이언트 WireGuard 공개키. 제어 서버가 다른 값을 주면 연결하지 않는다 | base64 32바이트 |
| `peer_tunnel_address` | 클라이언트의 터널 주소 | IPv4. `tunnel_address` 대역 안의 다른 주소 |
| `private_key_file` | Agent의 WireGuard 개인키 | base64 32바이트 한 줄 |
| `interface` | Agent가 **새로 만들** WireGuard 인터페이스 이름. 같은 이름이 이미 있거나(다른 VPN, 랜카드일 수 있음), Agent가 만든 다른 이름이 남아 있으면 시작과 `agent check`를 거부한다 | 영문, 숫자, `_.-` 15자 이하 |
| `tunnel_address` | Agent의 터널 주소와 대역 | `IPv4/길이` |
| `listen_port` | 로컬 WireGuard 포트. 바깥에서 바로 오는 UDP는 nft가 버리고 어댑터(루프백)로만 받는다 | 포트 |
| `wan_interface` | 인터넷 방향 인터페이스. 터널에서 온 것은 이쪽으로만 나간다 | 15자 이하 |
| `blocked_destinations` | 늘 막는 대역에 **더할** 대역. 집 LAN이 사설 대역이 아니면 여기에 적는다 | IPv4 대역 목록(비어도 된다) |
| `control_server` | 제어 서버 | `IPv4:포트` |
| `control_certificate`, `control_key`, `control_ca` | 제어 서버용 기기 인증서, 키, CA 인증서(6.4) | PEM 경로 |
| `stun_server` | STUN 서버. 여기서 얻은 주소를 진단 포트가 답한다 | `IPv4:포트` |
| `diagnostic_port` | 진단 포트(TCP). `tunnel_address`에만 열린다 | 포트 |
| `status_file` | 상태 JSON. 같은 디렉터리에 `ip_forward.original`, `interface.created`도 둔다. 디렉터리는 0700으로 만든다 | 경로 |
| `connect_timeout_seconds` | 선택. 후보 교환과 연결 시한 | 기본 15, 1 이상 |
| `revocation_check_seconds` | 선택. 승인 조회 간격 | 기본 2(사용자 결정), 1 이상 |
| `control_unreachable_grace_seconds` | 선택. 제어 서버에 닿지 않아도 터널을 유지하는 시간 | 기본 60(사용자 결정), 1 이상 |

**늘 막는 대역**(설정과 무관, 코드의 `ALWAYS_BLOCKED`): `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16`, `100.64.0.0/10`, `224.0.0.0/4`. 연결 시도마다 Agent 자신의 srflx 주소(집 공인 주소)도 더한다. 터널에서 공인 주소로 가면 공유기에 LAN 쪽 접속으로 닿아 관리 화면에 들어갈 수 있기 때문이다.

### 7.4 접근 제한(nft `table inet homevpn_agent`) **[실험망 실행 확인]**

| 체인 | 규칙 |
|---|---|
| input | `lo`가 아닌 곳에서 `listen_port`로 오는 UDP는 버린다(카운터). 터널에서 Agent 자신으로는 피어 터널 주소의 ping과 진단 포트만 받고 나머지는 버린다(카운터). SSH 등 관리 포트는 터널에서 닿지 않는다 |
| forward | 터널에서 온 IPv6, 피어 터널 주소가 아닌 출발지는 버린다. 막힌 대역은 버린다(카운터). 나머지는 `wan_interface`로만 나가고 masquerade된다. 터널 방향은 응답만 받는다(집 LAN에서 클라이언트로 먼저 연결할 수 없다) |

막힌 시도 보기: `sudo nft list table inet homevpn_agent`의 `counter`. 상대 후보도 같은 선으로 거른다: 클라이언트가 올린 후보 중 막힌 대역, 터널 대역, 링크 로컬, 루프백, 멀티캐스트, 브로드캐스트, IPv6 주소로는 STUN을 보내지 않는다.

**진단 포트.** `tunnel_address:diagnostic_port`의 HTTP다. 피어 터널 주소에서 온 요청에만, 이번 연결 시도에서 STUN으로 얻은 집의 공인 주소를 본문 한 줄로 돌려준다(PR #28, 코드와 단위 시험으로 확인). 별도의 확인 서버에는 묻지 않는다.

| 경우 | 응답 |
|---|---|
| 서로 다른 srflx 주소가 하나 | 그 주소 |
| srflx 없음(STUN 무응답, 집 PC가 공인 IP를 직접 가짐) | host 주소 중 막힌 대역(늘 막는 대역과 `blocked_destinations`), 터널 대역, 링크 로컬, 루프백, 예약 대역(0/8, 192.0.0.0/24, 198.18/15, 240/4)을 뺀 것이 하나면 그 주소 |
| 서로 다른 srflx가 여러 개 | 502. 클라이언트는 `진단 포트 확인 실패`로 BLOCKED |
| 그 밖(STUN 무응답인데 공인 host 주소도 하나가 아님) | 응답할 터널이 없다. 집 공인 주소를 몰라 막을 수 없으므로 Agent가 터널을 열지 않는다(PR #38). 클라이언트는 후보 교환 시간 초과로 BLOCKED이고, 이유는 Agent 상태의 `last_cut`에 있다 |

- 주소는 시도마다 정하고 시도가 끝나면 비운다. 상태 파일의 `home_address`로도 볼 수 있다. 실험망에서 진단 포트 응답(srflx 203.0.113.20)이 클라이언트가 터널을 거쳐 본 송신 IP와 같았다(`make lab-agent`). 502 경로는 단위 시험으로만 확인했다.
- 잃은 것: 이전 방식은 집 PC 자신이 바깥 확인 서버에 TCP로 닿는지도 봤다. 지금은 보지 않는다. 전달 경로의 TCP는 클라이언트의 `reach_check`가 확인한다.
- 한계(집 공인 주소 차단): Agent는 연결을 시작할 때 본 집 공인 주소를 터널에서 막는다. 연결 중에 집 공인 주소가 바뀌면 새 주소는 다음 연결부터 막힌다. 그동안은 승인된 기기가 새 주소로 공유기에 닿을 여지가 있다. 업링크가 둘인 집 PC에서는 한쪽 공인 주소를 막지 못할 수 있다. 코드로 본 것이고 시험하지 않았다.
- 한계(RFC 근거, 실제 회선에서 측정하지 않음): 같은 내부 주소를 같은 공인 주소로 묶지 않는 NAT(RFC 4787의 paired 풀링을 따르지 않는 공유기나 CGN)에서는 STUN이 본 주소와 터널 트래픽의 송신 주소가 다를 수 있다. 업링크가 둘이면(유선과 무선이 다른 공유기) srflx가 `wan_interface`가 아닌 쪽에서 올 수 있다. 서로 다른 srflx가 둘 나오면 502가 되고, 하나만 나오면 그것을 답한다.
- 진단 포트는 Agent 자신이 답하므로 집 PC의 전달 고장은 잡지 못한다. 그래서 클라이언트의 `reach_check`(전달 확인)가 집 출구에서는 필수다.

### 7.5 기기 등록 **[실험망 실행 확인]**

1. 집 PC에서 WireGuard 키와 제어 서버용 키·CSR을 `/etc/homevpn` 아래에 만든다(명령은 [home-agent-install.md](home-agent-install.md)의 2장 "키와 인증서". 파일 이름은 `agent.key`, `agent-control.key`, 인증서는 `agent-control.pem`, `ca.pem`).
2. home 역할로 승인한다(6.4). 이전 전에는 서버에서 `approve <집 PC 이름> home <CSR> <집 PC WireGuard 공개키> --expect <지문> --out <인증서>`(root), 이전 뒤에는 CA 키가 있는 곳에서 `sign` 뒤 서버에서 `register <집 PC 이름> home <인증서> <집 PC WireGuard 공개키>`(서비스 계정).
3. 클라이언트와 쌍을 승인한다(6.4의 `pair`, 서비스 계정): `pair <클라이언트 이름> <집 PC 이름>`.
4. Agent 설정의 `peer_public_key`에는 클라이언트를 승인할 때 등록한 WireGuard 공개키를 적는다.

클라이언트를 폐기하면(`revoke <클라이언트 이름>`) Agent가 다음 조회(2초 안팎)에서 터널을 끊는다.

### 7.6 제어 서버 API 변경(PR #15) **[실험망 실행 확인]**

| 요청 | 하는 일 |
|---|---|
| `POST /sessions {"peer", "fresh": true}` | `fresh`가 참이면 그 쌍의 활성 세션을 만료시키고 새로 발급한다. 없거나 거짓이면 이전과 같다(활성 세션 반환). `fresh`가 불리언이 아니면 `bad_request` |
| `GET /peers/<이름>` | 세션을 만들지 않고 쌍 승인을 확인한다. 응답: 상대 이름, 관리자가 등록한 상대 공개키, 활성 세션 ID(없으면 null). 거부: `revoked_device`, `pair_not_approved`. 성공은 서버 로그에 남기지 않는다(2초마다 불리므로) |

**실서버 제어 서버도 이 변경을 포함해야 Agent가 붙는다.** 이전 서버에서는 `GET /peers`가 404라 Agent가 확인 실패로 보고 연결하지 않으며, 유예가 지나면 BLOCKED가 된다. 이전 API는 그대로 지원하므로 기존 클라이언트에는 영향이 없다.

#### 중계 권한(M3) **[실험망과 실서버 실행 확인. 실서버의 폐기와 쌍 취소는 미확인]**

제어 서버를 `--relay <공인 IPv4:포트> --relay-grants <파일>`로 띄우면 `GET /sessions/<id>/relay`가 중계(TURN) 자격 증명을 주고, 지금 중계해도 되는 세션의 목록을 1초마다 파일로 바꿔 쓴다. 두 옵션이 없으면 중계를 쓰지 않고, 요청은 `relay_unavailable`로 거부된다. 제어 서버 유닛은 이 옵션을 켜지 않고, 중계 서버를 설치할 때(6.11) 덧붙인다. `--relay-usage <파일>`을 주면 이번 달 한도를 다 썼을 때 자격 증명 대신 `relay_quota_exhausted`로 답한다.

- 파일에는 비밀번호 대신 TURN 키가 들어간다. 비밀번호와 같은 힘을 가지므로 0640이고, 그룹은 파일을 둘 디렉터리의 setgid로 정한다.
- 폐기, 쌍 취소, 같은 쌍의 새 세션이면 다음 쓰기에서 빠진다. 세션이 만료만 됐으면 남는다. 만료 뒤의 새 할당은 중계 서버가 `expires_at`을 보고 막는다.
- 쓰지 못하면 이전 목록이 남고 `written_at`이 멈춘다. 오래된 목록을 거부하는 일은 중계 서버가 맡는다.
- 중계 비밀번호는 DB에 평문으로 있다. 쌍마다 마지막 세션의 것만 남고, 폐기, 쌍 취소, 새 세션이면 지운다(DB 파일에서도 덮어쓴다). 쌍을 더 쓰지 않으면 기한 없이 남지만, 세션이 만료된 뒤에는 새 할당에 쓸 수 없다(중계 서버가 막는다).
- 이 기능이 없는 이전 코드로 되돌렸다가 다시 올릴 때는 서비스를 멈춘 채 `DELETE FROM relay_credentials`를 먼저 한다. 이전 코드는 이 표를 지우지 않아, 그동안 취소했다가 다시 승인한 쌍의 옛 자격 증명이 목록에 나타날 수 있다.

### 7.7 실행, 상주, 설치 **[실제 집 PC 실행과 재부팅 1회 확인. 제거, 되돌림 발동은 미확인]**

세부 명령과 확인 목록의 기준 문서는 [home-agent-install.md](home-agent-install.md)다. 이 절에는 흐름과 판단 기준만 둔다.

**Agent 자체의 동작 [실험망 실행 확인].**

- 시작 순서: `ip_forward` 원래 값을 `ip_forward.original`에 처음 한 번만 남김 → nft 표 → 인터페이스(만들면 `interface.created`에 그 이름을 적음) → 마지막에 `ip_forward=1`. 중간에 실패해도 필터 없는 전달이 남지 않는다.
- SIGTERM(또는 SIGINT)으로 끝내면 거꾸로 되돌린다(`ip_forward`를 시작 때 값으로, 만든 인터페이스와 nft 표 삭제). 종료 코드 0. 주 스레드가 panic해도 같은 정리를 한다. SIGUSR1은 어댑터 통계를 상태 파일에 남긴다.
- 다른 프로그램이 Agent의 nft 표를 지우면(`nft flush ruleset`, `systemctl reload nftables`) Agent가 2초 안에 알아채고 정리한 뒤 실패로 끝난다(실험망 1.45초).
- 상태: `status_file`의 JSON. `state`(WAITING, CONNECTING, CONNECTED, BLOCKED, STOPPED), `reason`, `last_check_unix`, `last_check_error`, `session`(앞 8자), `pair`, `refused_candidates`, `blocked_public_addresses`, `last_cut`, `adapter`. 키와 패킷 내용은 넣지 않는다.

**보조 명령 [실험망 실행 확인].** 둘 다 `HOMEVPN_AGENT_CONFIG`의 설정을 읽는다.

| 명령 | 하는 일 |
|---|---|
| `homevpn agent check` | 설정, 개인키, 제어 서버 인증서·키·CA를 읽어 보고, 인터페이스 이름이 쓸 수 있는지(이미 있는 인터페이스, 남은 표시 파일과 다른 이름이면 거부) 본다. 통과하면 표준 출력에 인터페이스 이름을 낸다. 시스템은 바꾸지 않는다. 설치 스크립트가 서비스를 켜기 전에 부른다. 유닛 샌드박스 안에서만 드러나는 문제(`/home`의 키, 쓸 수 없는 `status_file` 경로)와 `listen_port` 겹침은 거르지 못한다 |
| `homevpn agent cleanup` | 정리 없이 죽은 뒤 남은 nft 표, 표시 파일에 적힌 인터페이스, `ip_forward`를 되돌린다. 반복해도 된다. **Agent가 돌고 있지 않을 때만** 쓴다. 유닛의 `ExecStopPost`가 부른다 |

**systemd 유닛(`scripts/homevpn-agent.service`).**

| 항목 | 값 | 판단 기준 |
|---|---|---|
| 실행 | `ExecStart=/usr/local/bin/homevpn agent`, `HOMEVPN_AGENT_CONFIG=/etc/homevpn/agent.json` | 키·인증서·설정은 `/etc/homevpn` 아래에 둔다(`ProtectHome`이라 `/home`은 못 읽는다) |
| 정리 | `ExecStopPost=homevpn agent cleanup` | 자동 재시작 사이에도 돌아 매번 깨끗한 상태에서 시작한다 |
| 재시작 | `Restart=always`, 5초. 60초에 5번을 넘으면 `failed`로 멈춘다 | 닫힌 쪽으로 실패한다. 원인을 고친 뒤 `systemctl reset-failed homevpn-agent` 후 `start` |
| nftables | `PartOf=nftables.service` | nftables가 멈추거나 다시 시작하면 Agent도 다시 시작해 표를 다시 건다. 다시 읽기는 Agent의 2초 확인이 잡는다 |
| 권한 | root, `CapabilityBoundingSet=CAP_NET_ADMIN`만, `ProtectSystem=strict`(쓰기는 상태 디렉터리 `/var/lib/homevpn-agent` 0700뿐), `ProtectKernelModules`, `SystemCallFilter=@system-service`, `SystemCallErrorNumber=EPERM`, `MemoryMax=128M` | `status_file`은 상태 디렉터리 안이어야 한다. `ip_forward`를 쓰므로 `ProtectKernelTunables`는 켜지 않는다. 이 샌드박스에서 nft·netlink·`ip_forward` 쓰기가 되는 것을 실제 설치에서 확인했다 |

**설치 흐름(`scripts/install-agent.sh`, 저장소 사본 최상위에서 root).** 집 PC는 SSH로 관리하는 기기라 접속을 잃지 않는 것이 기준이다.

1. 준비: 키·인증서를 만들어 등록하고(7.5, 설치 문서 2장), 사용자 계정의 rustup으로 `client`를 `--release --locked` 빌드한다. 설치 전 확인(기본 경로·규칙·`resolv.conf` 기록, 인터페이스 이름과 `listen_port`가 비었는지, `ip_forward`, SELinux, firewalld·nftables·docker·podman, 다른 표의 forward 정책)을 한다. `scripts/agent.json.example`을 `/etc/homevpn/agent.json`으로 복사해 채운다(채우지 않으면 `agent check`가 거부한다).
2. `sudo bash scripts/install-agent.sh`:
   1. `/etc/homevpn`을 root 소유로 맞춘다.
   2. 새 바이너리로 `agent check`를 한다(여기서 실패하면 시스템은 바뀌지 않는다).
   3. `/usr/local/bin/homevpn`과 유닛을 넣고 wireguard 모듈을 올린다(부팅 때도: `/etc/modules-load.d/homevpn.conf`).
   4. firewalld가 있으면 터널 인터페이스를 `trusted` 영역에 넣는다.
   5. **10분 뒤 Agent를 멈추는 되돌림을 예약하고, 자동 시작은 켜지 않은 채** 서비스를 시작한다.
3. 10분 안에 설치 문서 4장의 확인 목록을 사용자와 함께 본다. 새 SSH 접속, active와 `WAITING`, 기본 경로·규칙·DNS 무변경, nft 체인 정책 accept, 다른 서비스와 집 LAN 접속, SIGKILL 뒤 5초 재시작, stop 뒤 원상 복구, SELinux 거부 여부를 본다. 다시 시작한 뒤 `WAITING`은 최대 30초 기다린다(직전 세션을 다시 시도하고 약 15초 뒤 그만둔다). 하나라도 이상하면 기다리거나(10분 뒤 자동 멈춤) 바로 `systemctl stop homevpn-agent`.
4. `sudo bash scripts/install-agent.sh --confirm`: 되돌림을 취소하고 자동 시작을 켠다. 갱신도 1~4를 같은 명령으로 반복한다.
5. 제거: `sudo bash scripts/install-agent.sh --remove`. 서비스를 멈춰 정리시키고, 표나 표시 파일이 남았으면 멈추고 손 정리를 가리킨다. 그다음 firewalld의 `trusted`에서 넣은 인터페이스를 빼고, 유닛·바이너리·모듈 설정·상태 디렉터리를 지운다. `/etc/homevpn`(설정, 키, 인증서)은 남긴다. 제어 서버에서 이 기기를 `revoke`한다.

**firewalld.** 설치 스크립트가 터널 인터페이스를 `trusted` 영역에 넣는다(firewalld가 진단 포트 연결과 전달을 거부할 것이라는 추정에 따른 조치). 범위 제한은 Agent의 nft 표가 그대로 한다(패킷은 모든 nft 표를 지나야 한다). `--reload`는 쓰지 않는다(영구 설정에 없는 실행 중 규칙까지 지운다). 실행 중 설정과 영구 설정에 각각 넣고, firewalld가 꺼져 있으면 `firewall-offline-cmd`로 영구 설정만 바꾼다. 넣은 이름은 `/etc/homevpn/firewalld-trusted-interface`에 적어 두고 제거·이름 변경 때 정확히 뺀다. 이미 다른 영역에 묶인 이름이면 서비스를 켜기 전에 멈춘다.

**정리 없이 죽었을 때.** nft 표, 인터페이스(피어 포함), `ip_forward=1`이 남는다. 어댑터가 없으므로 터널로 데이터는 흐르지 않는다. 유닛 아래에서는 `ExecStopPost`가 바로 정리하고 다시 시작한다. 유닛 없이 다시 시작하면 표시 파일로 이어서 쓴다. Agent와 유닛 없이 되돌릴 때는 `homevpn agent cleanup`이나 설치 문서 6장의 손 정리(nft 표 삭제 → `interface.created`에 적힌 인터페이스 삭제 → `ip_forward.original` 값으로 되돌림 → 표시 파일 삭제)를 한다. 정전처럼 `ExecStopPost`도 못 돈 경우에는 다음 시작 때 이전 `ip_forward` 원래 값을 그대로 쓴다.

**손으로 한 번 띄울 때(실험·문제 확인용):** `sudo HOMEVPN_AGENT_CONFIG=/etc/homevpn/agent.json homevpn agent`. 유닛이 돌고 있을 때는 하지 않는다.

### 7.8 제약

- **같은 집 LAN 안에서는 공유기의 헤어핀 NAT가 없으면 연결되지 않는다.** 외부 노트북이 집 와이파이에 있으면 클라이언트의 host 후보가 막힌 대역이라 걸러지고, srflx(집 공인 주소)로만 시도한다. 시험하지 않았다.
- `ip_forward`는 전역 설정이다. Agent가 켜 있는 동안 집 PC는 다른 인터페이스 사이의 전달도 한다. 종료 때 시작 때 값으로 되돌리므로, 그 사이 rootful podman이나 Docker가 켰다면 그것까지 끈다. 유닛에서는 자동 재시작, 되돌림, 제거 때마다 이 일이 생긴다. 컨테이너가 전달을 쓰는데 값이 0이면 설치 전에 `/etc/sysctl.d`로 1을 고정한다.
- firewalld는 설치 스크립트가 처리한다(7.7). 다른 방화벽(ufw, Docker의 iptables-nft 등)의 input·forward 정책이 drop이면 진단 포트나 전달이 막힐 수 있다. 설치 전 확인과 설치 직후 확인 목록에서 드러난다.
- Agent의 표가 지워진 뒤 Agent가 알아채기까지 최대 2초 동안은 표가 없고 터널 인터페이스는 `trusted`라, 연결 중인 승인된 피어가 집 PC와 집 LAN에 닿을 수 있다.
- `listen_port`가 다른 프로그램과 겹쳐도 `agent check`는 거르지 못한다(설치 전 `ss -ulpn`으로 본다).
- 클라이언트는 하나다(설정의 `peer`). 기기를 바꾸면 새 기기를 등록해 쌍을 승인하고 `peer`와 `peer_public_key`를 바꾼 뒤 7.7의 설치를 다시 한다.
- 실제 공유기가 WAN 주소로 관리 화면을 내주는지는 기종마다 다르다. 막는 규칙은 실험망에서 대조까지 확인했고, 실제 회선에서는 터널로 공유기와 집 공인 주소에 연결되지 않는 것을 봤다. 대칭 NAT, prflx 경로도 시험하지 않았다.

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
| 확인 서버 | `10.66.0.1:8080`(게이트웨이 엔드포인트, 권장), `checkip.amazonaws.com`의 IPv4:80(공용), `192.0.2.10:80`(실험망) | 클라우드 출구의 `exits.<이름>.egress_check`만. Home Agent에는 없다 |
| 전달 확인 대상(클라우드 출구) | 큰 공용 서비스의 `IPv4:443`(예시값 없음, 고른다). 서울 서버 자신은 안 된다(터널로 들어가도 게이트웨이가 자기 공인 주소로 가는 것을 막는다) | `exits.<이름>.reach_check`(필수) |
| 전달 확인 대상(집 출구) | 권장안(사용자 확정 전): `<서울 서버 공인 IPv4>:8443`(제어 서버 포트) | `homes.<이름>.reach_check`(필수) |
| 집 출구 DNS | 권장안(사용자 확정 전): 공용 DNS. 집 공유기 DNS는 사설 대역이라 Agent가 막는다 | `homes.<이름>.dns` |
| 확인 엔드포인트 포트 | `8080` | 게이트웨이 `EGRESS_CHECK_PORT`, 클라이언트 `egress_check`의 포트 |
| 확인 엔드포인트가 받는 대역 | `169.254.169.254 10.66.0.0/24` | `homevpn-egress.service`의 `IPAddressAllow`. 터널 대역을 바꾸면 같이 바꾼다 |
| 키 경로 | `/etc/homevpn/private.key`, `/etc/homevpn-gateway/private.key` | 클라이언트 `private_key_file`, 게이트웨이 `PRIVATE_KEY_FILE` |
| 클라이언트 상태 디렉터리 | `/var/lib/homevpn` | 클라이언트 `state_dir` |
| 클라이언트 설정 경로 | `/etc/homevpn/config.json` | 환경 변수 `HOMEVPN_CONFIG` |
| 게이트웨이 상태 디렉터리 | `/var/lib/homevpn-gateway` | 게이트웨이 `STATE_DIR` |
| pyroute2 파이썬 | `/usr/bin/python3`(실서버, apt), `.venv/bin/python`(실험망) | 게이트웨이 `PYTHON` |
| 게이트웨이 설정·스크립트 경로 | `/etc/homevpn-gateway/gateway.conf`, `/usr/local/lib/homevpn-gateway/gateway.sh` | `homevpn-gateway.service`의 `ExecStart`·`ExecStop`(다른 경로를 쓰면 유닛도 고친다) |
| 제어 서버 이름 | 서버 공인 IP 또는 도메인 | `control.admin init --server-name` |
| 제어 서버 포트와 디렉터리 | `8443`, `/var/lib/homevpn-control` | 유닛 `ExecStart`의 `--port`, `--dir`(6.1) |
| 제어 서버 공인 주소 | 서버의 고정 공인 IPv4 | `install-control.sh --init`의 인자(서버 인증서 IP SAN), 기기의 `control_server` |
| 연결 제한 | 분당 120개, 몰아서 20개 | `scripts/control-firewall.nft` |
| STUN 서버 | `<서울 서버 공인 IPv4>:3478` | Agent·클라이언트 `homes`의 `stun_server`. 출발지별 제한 초당 5개(몰아서 10개)는 `scripts/stun-firewall.nft`, 전체 상한 200개는 `--per-second` |
| 연결 제한 시간 | `15` | 클라이언트 `connect_timeout_seconds` |
| Agent 터널 인터페이스와 대역 | 예: `hvagent0`, Agent `10.99.0.2/24`, 클라이언트 `10.99.0.1` | Agent `interface`, `tunnel_address`, `peer_tunnel_address`(7.3) |
| Agent 인터넷 방향 인터페이스 | 집 PC마다 다름 | Agent `wan_interface` |
| 집 LAN이 사설 대역이 아닐 때 그 대역 | - | Agent `blocked_destinations` |
| Agent 승인 조회 간격과 유예 | `2`, `60` | Agent `revocation_check_seconds`, `control_unreachable_grace_seconds` |
| Agent 진단 포트 | `8080` | Agent `diagnostic_port` |
| Agent 설정 경로 | `/etc/homevpn/agent.json` | 환경 변수 `HOMEVPN_AGENT_CONFIG`(유닛의 `Environment=`) |
| Agent WireGuard 포트 | 예: `51821`(다른 WireGuard와 겹치지 않게) | Agent `listen_port` |
| 설치 확인 시간 | 10분 | `scripts/install-agent.sh`의 `REVERT_MINUTES` |

코드에 고정된 값(바꾸려면 코드 수정): 클라이언트 인터페이스 `hv0`, fwmark·경로표 `18518`, 규칙 우선순위 `31999`~`32001`과 규칙 표시 protocol `86`(해제할 때 우선순위 31999, 경로표 main, 이 표시가 모두 맞는 IPv4 규칙을 지운다), nft 표 `inet homevpn`(클라이언트)·`inet homevpn_gateway`(게이트웨이), 게이트웨이 터널 MTU `1420`, keepalive 25초. 같은 값을 쓰는 다른 프로그램이 있으면 충돌하는지 먼저 본다.

## 9. 보안 점검 목록

### 저장소에 넣지 않는 것

- [ ] WireGuard 개인키(클라이언트, 게이트웨이), 제어 서버의 `ca.key`, `server.key`, 기기 TLS 키. CA 보관 폴더는 저장소와 동기화 폴더 밖에 둔다
- [ ] 인증서와 `control.db`(기기 목록, 후보 주소가 있다)
- [ ] 서버·집 PC의 실제 주소, 계정, `.env`, 실제 값이 든 `config.json`·`gateway.conf`·`agent.json`
- [ ] 커밋 전에 `git diff --cached`로 위 내용이 없는지 본다. 파일은 `git add <파일>`로 지정해 올린다

### 키 파일 권한

- [ ] 클라이언트 `private_key_file`: 0600, root 소유(앱이 검사하지 않는다)
- [ ] 게이트웨이 `PRIVATE_KEY_FILE`과 `gateway.conf`: 0600, root 소유(`gateway.conf`는 root가 셸로 실행한다)
- [ ] 제어 서버 디렉터리 0700, 모든 파일 0600. `ca.key`만 root 소유, 나머지와 디렉터리는 `homevpn-control` 소유(`install-control.sh --init`이 맞춘다). `ca.key`는 지금 서버 안에 있고 서비스에서 가려져 있다(`InaccessiblePaths`, 파일이 없으면 무시된다). 서버 밖으로 옮긴 뒤에는 서버에 `ca.key`가 없어야 한다(아래 "CA 키 보관")
- [ ] Agent `/etc/homevpn`: root 소유, 그룹·기타 권한 없음(설치 스크립트가 맞춘다). 상태 디렉터리 `/var/lib/homevpn-agent`는 유닛(유닛 없이 띄우면 Agent)이 0700으로 만든다. 상태 파일에는 키가 들어가지 않는다(`make lab-agent`가 확인)
- [ ] 클라이언트 `state_dir` 0700(앱이 만든다). 상태 파일에는 키가 들어가지 않는다(`make lab-exit`가 확인)

### 열어 둔 포트

- [ ] 서울 서버 인바운드는 UDP 51820(모든 IPv4), TCP 8443(모든 IPv4), UDP 3478(모든 IPv4), 관리 PC 공인 IP로 제한한 TCP 22
- [ ] 게이트웨이 nft가 터널에서 게이트웨이 자신으로는 ICMP echo와 확인 엔드포인트 포트(`EGRESS_CHECK_PORT`)만 받고, 다른 인터페이스에서 터널 주소로 오는 것은 막는지(`sudo nft list table inet homevpn_gateway`)
- [ ] Lightsail 방화벽에 8080을 열지 않았는지. `homevpn-egress.service`의 `IPAddressAllow`가 지금 터널 대역과 맞는지
- [ ] `homevpn-gateway` 유닛이 enabled이고 active인지. 손으로 `nft flush ruleset`을 했다면 바로 `sudo systemctl restart homevpn-gateway`(4.9)
- [ ] `BLOCKED_DESTINATIONS`에 게이트웨이 공인 IPv4(/32)가 있는지
- [ ] `homevpn-control` 유닛이 enabled이고 active인지. 연결 제한 표가 있는지: `sudo nft list table inet homevpn_control`. `counter packets N`은 제한에 걸려 버린 새 연결 수다. 표가 없으면 `sudo systemctl reload homevpn-control`
- [ ] `homevpn-stun` 유닛이 enabled이고 active이며 `sudo nft list table inet homevpn_stun`이 있는지. 표가 없으면 `sudo systemctl reload homevpn-stun`(6.10)

### 제어 서버 운영 **[실서버 실행 확인. 인증서 갱신 절차는 실서버 미실행]**

명령은 서버 안에서 `cd /opt/homevpn-control` 뒤에 부른다. 아래 `admin`은 `sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control`의 줄임이다(이전 전의 `approve`만 root, 6.4).

| 확인 | 명령 | 정상 |
|---|---|---|
| 유닛 | `systemctl status homevpn-control` | `active (running)`, enabled. 재부팅 뒤 1분 안에 올라왔다 |
| 로그 | `journalctl -u homevpn-control` | 요청마다 기기 이름, 동작, 세션 앞 8자, 상태만. IP는 없다. Home Agent의 성공한 조회(`peer_status`)는 남지 않는다 |
| 연결 제한 카운터 | `sudo nft list table inet homevpn_control` | `counter packets N`은 제한에 걸려 버린 새 연결 수 |
| 거부 수 | 등록 기기의 인증서로 `GET /stats`([usage.md](usage.md#쌍-승인-폐기-목록-집계)) | 서버 메모리 값. 서비스를 다시 시작하면 0부터 |
| 등록 기기 | `admin list` | |
| 쌍의 승인·취소 이력 | `admin pairs` | `approved`가 참인 줄이 지금 승인된 쌍 |

**인증서 만료.** 서버 인증서와 기기 인증서는 825일, CA는 3650일이다. 만료일은 `openssl x509 -in <인증서> -noout -enddate`로 본다.

**기기 인증서 갱신.** 이름은 다시 쓸 수 없으므로 새 이름으로 등록한다.

1. 기기가 새 키와 CSR을 만든다(6.4).
2. 새 이름(예: `<이름>-2`)으로 6.4의 절차(이전 전 `approve`, 이전 뒤 `sign` + `register`), 이어서 `pair`.
3. 새 인증서로 동작을 확인한다.
4. 옛 이름을 `admin revoke`. WireGuard 키가 그대로면 게이트웨이의 피어는 새 이름의 기기가 계속 쓰므로 지우지 않는다. 키도 바꿨으면 아래 폐기 절차로 옛 이름을 폐기한다.

**서버 인증서 갱신.** 만료 전이나 고정 IP가 바뀔 때 한다. 새 키는 서버에서 서비스 계정으로 만들고, CSR만 CA 키가 있는 곳으로 가져가 `sign-server`로 서명한다. 서버는 새 인증서가 CA로 확인되고 새 키와 짝이 맞을 때만 옛 파일을 `.old`로 남기고 바꾼 뒤 다시 시작한다. 명령 블록은 [ca-offline.md](ca-offline.md)의 "서버 인증서 갱신"에 있다. Target PC에서 `ssh`와 `sudo -u`만 빼고 그대로 실행해 확인했다(실서버 미실행). 이 절차는 CA 키가 서버 밖에 있는 것을 전제로 한다. 되돌리기는 서비스 계정으로 `server.key.old`, `server.pem.old`를 원래 이름으로 되돌리고 다시 시작한다. 기기는 CA만 믿으므로 서버 인증서를 바꿔도 기기 설정은 그대로다.

**CA 자체의 만료.** 새 CA를 만들고 모든 기기의 인증서를 다시 발급해야 한다. 절차는 아직 없다.

**CA 키 보관.** 서버 밖에 둔다. 실서버는 아직 옮기는 중이다. 서버의 `ca.key`(root 0600, 서비스에서 가림)를 지우지 않았으므로, 그때까지는 서버가 뚫리면 CA 키도 넘어간다. 절차는 [ca-offline.md](ca-offline.md)의 "이전 절차".

- 저장소와 동기화 폴더 밖에 두고 본인만 읽게 권한을 좁힌다(Windows는 `icacls`로 상속을 끊는다). 디스크 암호화를 켠 기기를 권한다. 사본은 다른 매체에 같은 권한으로 둔다.
- 이렇게 하면 서버만 뚫린 경우에는 CA가 넘어가지 않는다.
- 지금의 보관 방식은 위 권장 기준을 모두 채우지는 않는다. 남은 위험으로 알고 있다.
- `shred`는 SSD와 저널링 파일 시스템에서 완전 삭제를 보장하지 않는다. 서버 스냅숏이 있으면 그 안에도 키가 남으니 함께 지운다.
- 서버에 다시 둘 때: `[ -s <CA 보관 폴더>/ca.key ] && cat <CA 보관 폴더>/ca.key | ssh <서버> 'sudo install -m 0600 -o root -g root /dev/stdin /var/lib/homevpn-control/ca.key'`.

**DB 백업.** 자동 백업은 없다(미정). `control.db`를 잃으면 모든 기기를 다시 승인해야 한다. 수동 백업:

```bash
sudo -u homevpn-control python3 -c "import sqlite3; sqlite3.connect('/var/lib/homevpn-control/control.db').backup(sqlite3.connect('/var/lib/homevpn-control/backup.db'))"
```

만든 `backup.db`는 서버 밖으로 옮기고 서버에서 지운다. DB에는 활성 세션 동안 후보 주소가 들어 있다. 중계(M3)를 켰으면 중계 비밀번호도 평문으로 들어 있다.

**로그 보관.** journald다. 보관 기간은 전역 설정이라 사용자가 정한다(미정).

**쌍 승인 취소.** `admin unpair <client 이름> <home 이름>`. 기기는 등록된 채로 두고 그 쌍의 승인, 활성 세션, 후보만 없앤다. Home Agent는 다음 조회에서 터널을 끊는다. 다시 승인하려면 `admin pair`. 이력은 `admin pairs`로 본다.

**쌍 이력으로 DB 옮기기.** 새 코드가 DB를 처음 열 때(서비스 시작이나 관리 명령) 이력 표 `pair_history`를 만들고 이미 승인된 쌍을 넣는다. **새 코드의 관리 명령을 한 번 부르기만 해도 옮겨진다**(`list`처럼 읽는 명령도). 그래서 배포 순서는 이렇다.

1. 이전 코드가 설치된 상태에서 위의 "DB 백업"을 한다.
2. 6.2의 명령으로 새 코드를 설치한다(`--init` 없이). 서비스가 다시 시작하면서 옮긴다.
3. `admin list`가 갱신 전과 같은 기기를, `admin pairs`가 승인된 쌍을 보이는지 확인한다.

- 한 쓰기 트랜잭션에서 하고, 여러 번 열어도 결과가 같다. 기존 표의 모양은 바꾸지 않는다.
- 이미 승인된 쌍의 승인 시각은 `null`(모름)이다.
- 되돌리기: 이전 코드로 `install-control.sh`를 다시 돌린다. DB는 그대로 쓴다. 이전 코드는 `pairs` 표만 보는데 취소한 쌍은 그 표에서 지워져 있어, 되돌려도 다시 연결되지 않는다. **코드만 되돌리면 되고 DB 백업을 복원할 필요는 없다.**
- DB 백업은 `control.db`가 깨졌거나 잃어버렸을 때만 복원한다. **백업 뒤에 폐기한 기기와 취소한 쌍이 되살아나고**, 그 뒤에 등록한 기기는 사라진다. 복원하면 서비스를 열기 전에 그동안의 폐기와 취소를 다시 한다.
- 이전 코드로 돌아간 동안 승인한 쌍은 다시 새 코드로 올 때 승인 시각이 `null`이 된다.
- 이전 코드에는 `list`의 공개키가 없어 폐기 스크립트가 아무것도 바꾸지 않고 실패한다. 그때는 아래의 손 절차로 폐기한다.

**nftables와의 관계.** `nftables.service`를 켜거나 다시 읽게 하면 `/etc/nftables.conf`의 `flush ruleset`이 모든 표를 지운다. 제어 서버 유닛은 같이 다시 시작하거나 다시 읽으므로 연결 제한이 다시 걸린다. 게이트웨이 유닛은 다시 시작만 따라간다. 다시 읽기 뒤에는 `sudo systemctl restart homevpn-gateway`를 부른다.

### 폐기 절차

1. 서울 서버에서 `sudo python3 /opt/homevpn-control/revoke_device.py <이름>`. 제어 서버의 폐기와 서울 게이트웨이의 피어 제거를 함께 하고 두 쪽의 상태를 다시 읽는다. `결과: 모두 확인됨`(종료 코드 0)이어야 끝난 것이다. 출력의 뜻과 실패했을 때 할 일은 [usage.md](usage.md#기기-폐기서울-서버). 2026-12-23에 서울 서버에 설치했다. 게이트웨이에 피어가 있는 실제 기기를 이 명령으로 폐기한 적은 아직 없다(확인한 범위: [control-deploy-results.md](control-deploy-results.md)의 "2026-12-23 갱신").
   - 바꾸기 전 설정은 `/etc/homevpn-gateway/gateway.conf.before-revoke-<이름>`에 남는다. 게이트웨이 설정을 되돌리려면 이 파일을 `gateway.conf`로 복사하고 `sudo systemctl restart homevpn-gateway`. 그 뒤에 한 다른 변경도 함께 되돌아간다. 제어 서버의 폐기는 되돌릴 수 없고, 다시 쓰려면 새 이름으로 등록한다.
2. 손 절차(스크립트가 없거나, 게이트웨이에만 있고 제어 서버에 등록되지 않은 피어일 때): 등록된 기기면 `admin revoke <이름>`(위 줄임, 서비스 계정). 새 세션과 기존 세션 요청이 바로 거부된다. **이것만으로는 게이트웨이의 피어가 남는다.** 서버의 `/etc/homevpn-gateway/gateway.conf`에서 `PEERS`의 그 기기 항목을 지우고 `sudo systemctl restart homevpn-gateway`. 인터페이스를 다시 만들어 남은 피어만 두므로 폐기한 기기의 핸드셰이크는 거부되고, 다른 기기는 잠깐 끊겼다가 다시 붙는다. 실서버에서 확인했다(`HV_REVOKED=1 lab/real_exit.sh`가 BLOCKED로 끝남).
3. 기기를 잃어버렸다면 그 기기의 WireGuard 키와 TLS 키는 다시 쓰지 않는다. 새 기기는 새 키로 다시 승인한다.
4. 집 출구: 제어 서버에서 클라이언트를 폐기하면 Home Agent가 다음 승인 조회(기본 2초 간격)에서 터널을 끊는다(실험망에서 1.975~2.075초). 집 PC 자체를 폐기하면 그 Agent의 조회가 `revoked_device`로 거부되어 BLOCKED가 된다.
