# HomeVPN

외부 노트북에서 집 회선 또는 AWS 서울 리전의 서버(서울 서버 출구)를 출구로 골라 쓰는 개인용 VPN. 설계와 단계별 계획은 [HomeVPN-Plan.md](HomeVPN-Plan.md)에 있다.

현재 상태: **M0(기술 실험) 완료**([결과](docs/m0-results.md)). **M1(서울 서버 출구)은 격리 실험망까지 구현·검증**([결과](docs/m1-results.md)). 실서버 연결, 실제 호스트 적용, 집 모드, 중계는 아직 없다.

사용법은 [docs/usage.md](docs/usage.md), 새 환경에 설치·배포하는 순서는 [docs/porting-manual.md](docs/porting-manual.md)에 있다.

## M0 실험

서로 다른 NAT 뒤의 두 기기가 ICE로 검증한 UDP 경로 위에서 WireGuard 터널을 맺을 수 있는지 확인한다.

```
 cli(10.1.0.2) - nata(203.0.113.10) -+- pub(203.0.113.1, 테스트 서버: STUN + 후보 교환)
home(10.2.0.2) - natb(203.0.113.20) -+
```

- 실험망은 비특권 사용자 네임스페이스 안에 만든다. root와 sudo가 필요 없고 호스트의 기본 경로, DNS, 방화벽을 바꾸지 않는다.
- WireGuard 키는 실행할 때마다 네임스페이스 안의 tmpfs에 만들고, 실험이 끝나면 네임스페이스와 함께 사라진다.
- 호스트에 남는 것: `.venv/`, `.lab/results/*.json`, `.lab/host-net-before`(마지막 실행 시작 때의 기본 경로·DNS), 비정상 종료 때 `.lab/pid`(`make lab-clean`이 지운다), 그리고 WireGuard 커널 모듈이 내려가 있었다면 올라온 상태(재부팅하면 원래대로).

### 요구 사항

Linux(검증 환경: Rocky Linux 9.5, 커널 5.14), WireGuard 커널 모듈, 비특권 사용자 네임스페이스, `python3`(3.9 이상), `ip`, `nft`, `openssl`, `bc`, `make`, `uv`. `make doctor`가 확인한다. `wg` 명령은 필요 없다.

### 명령

| 명령 | 하는 일 |
|---|---|
| `make doctor` | 실행 환경 진단. 읽기 전용 |
| `make test` | 후보 만료, 시간 초과, 상태 전이, 잘못된 피어, 중복 해제 단위 테스트. 일반 권한, 의존성 없음 |
| `make lab-fixed` | NAT만 빼고(cli 203.0.113.11, home 203.0.113.12를 공용 구간에 바로 연결) 같은 절차로 연결 후 양방향 100개씩 ping. 실패가 NAT 탓인지 가르는 첫 단계. 제3자 주소에서 보낸 데이터그램을 어댑터가 버리는지도 확인 |
| `make lab-direct` | 두 NAT 뒤에서 직접 연결 후 터널 안에서 양방향 100개씩 ping. 3회 연속 실행 |
| `make lab-blocked` | 피어 간 직접 UDP만 막은 조건. 제한 시간(기본 15초, `HV_TIMEOUT`) 안에 차단 상태로 끝나야 합격 |
| `make lab-measure` | 어댑터 비용(RTT, 게임형 지연, TCP·UDP 처리량, CPU, 손실 위치), MTU, 루프백 접근 제한을 측정. 어댑터 없는 WireGuard 터널과 비교. 3회 반복, 회차당 약 4분 30초. 결과: [docs/adapter-measure-results.md](docs/adapter-measure-results.md) |
| `make lab-clean` | 실행 중인 실험을 끝내고, 마지막 실험을 시작할 때와 호스트의 기본 경로·DNS가 같은지 비교한다. 여러 번 실행해도 된다 |

`lab-*`는 첫 실행 때 `uv sync --locked`로 `.venv`를 만든다. 의존성은 `pyproject.toml`과 `uv.lock`으로 관리한다. 회차별 관측값은 `.lab/results/`에 JSON으로 남는다.

### 구성

| 파일 | 역할 |
|---|---|
| `lab/core.py` | 후보 교환함(만료, 등록 피어 검사)과 연결 상태 전이. 표준 라이브러리만 사용 |
| `lab/server.py` | 테스트 서버. STUN 주소 관찰과 후보 교환만 하고 중계는 하지 않는다 |
| `lab/peer.py` | ICE 연결, 로컬 WireGuard와 ICE 소켓을 잇는 UDP 어댑터(상대 주소가 아닌 데이터그램은 버림), 터널 응답 확인, 실패 시 터널 인터페이스 내림 |
| `lab/lab.sh` | 실험망 구성과 실행 |
| `lab/judge.py` | 합격 판정과 결과 기록 |
| `lab/measure.py` | `lab-measure`의 시나리오 실행과 집계 |
| `lab/traffic.py` | `lab-measure`가 쓰는 송수신 도구(iperf3 대신). 송수신은 표준 라이브러리만, 비교용 WireGuard 설정은 pyroute2 |

## M1 서울 서버 출구(격리 실험망)

`homevpn`(Rust CLI)이 클라우드 게이트웨이에 WireGuard로 연결해 모든 IPv4를 터널로 보내고, 터널 밖 IPv4·IPv6와 DNS를 막는다. 지금은 실험망의 클라이언트 네임스페이스 안에서만 실행해 검증했다. 실제 노트북 적용 전에 남은 일은 [docs/m1-results.md](docs/m1-results.md)에 있다.

```
cli(eth0 198.51.100.2, 2001:db8:1::2) - isp(라우터, ISP DNS) -+- gw(wan 203.0.113.10, wg0 10.66.0.1)
                                                             +- web(확인 서버 192.0.2.10, 공용 DNS 192.0.2.53)
```

```
homevpn connect <출구 이름>   # 설정에 적힌 출구. 실패하면 BLOCKED로 남고 다른 출구로 넘기지 않는다
homevpn status --json         # 선택한 출구, 경로, 상태, 차단표 유무, 마지막 확인 시각, 오류. 미측정 값(RTT 등)은 null
homevpn disconnect            # 앱이 만든 차단표, 터널, 정책 규칙, DNS만 되돌린다. 반복해도 된다
```

설정은 `HOMEVPN_CONFIG`(기본 `/etc/homevpn/config.json`)에서 읽는다. 출구 이름은 코드에 없다. 실험망이 쓰는 설정은 `lab/exit.sh`가 만든다.

```json
{"private_key_file": "/etc/homevpn/private.key", "state_dir": "/var/lib/homevpn", "connect_timeout_seconds": 10,
 "exits": {"seoul": {"endpoint": "<게이트웨이 IPv4>:51820", "public_key": "<게이트웨이 공개키>",
   "tunnel_address": "10.66.0.2/32", "tunnel_check_ip": "10.66.0.1", "dns": ["<공용 DNS IPv4>"],
   "egress_check": "<확인 서버 IPv4>:80", "expected_egress_ip": "<게이트웨이 공인 IPv4>"}}}
```

`state_dir`는 필수다. 재부팅 뒤에도 남는 디스크(예: `/var/lib/homevpn`)를 쓴다. 확인 서버는 게이트웨이와 다른 IP여야 한다. 게이트웨이 주소로 가는 트래픽은 터널 밖으로 나가 차단표에 막히므로 항상 BLOCKED가 된다. 실서버 게이트웨이 설정의 `BLOCKED_DESTINATIONS`에는 게이트웨이 자신의 공인 IPv4(/32)도 넣는다.

`connect`는 ① 차단표(nft `inet homevpn`, 출력·전달 훅) ② 커널 WireGuard 인터페이스 `hv0` ③ 정책 라우팅(fwmark·경로표 18518, 규칙 31999~32001) ④ `/etc/resolv.conf` 순서로 적용하고, 핸드셰이크(피어 인증)·터널 내부 ping·확인 서버가 본 송신 IP를 모두 확인해야 CONNECTED가 된다. 상주 서비스는 없다.

### 명령

| 명령 | 하는 일 |
|---|---|
| `make client-check` | `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`(설정 해석, 상태 전이, 규칙 생성, 상태 출력). 권한 필요 없음 |
| `make lab-exit` | 연결, 송신 IP(전달 트래픽 포함), status 재확인, 차단표 외부 삭제 보고, 다른 상태 디렉터리 설정 거부, DNS 경로, 터널 밖 IPv6·LAN 차단, 게이트웨이 접근 제한, 바깥 인터페이스 캡처, 반복 호출, 다른 출구 거부, 해제 전후 비교, connect 강제 종료(세 단계) 뒤 정리, 손 복구, 게이트웨이 스크립트 반복 실행과 down |
| `make lab-exit-blocked` | 게이트웨이 불가, 잘못된 게이트웨이 키, 폐기한 피어, 송신 IP 불일치가 제한 시간 안에 BLOCKED로 끝나고 평문이 나가지 않는지 |

추가 요구 사항: Rust(`cargo`, 검증 환경 1.100.1), `curl`, `dig`. 결과는 `.lab/results/exit-*.txt`에 남는다.

| 파일 | 역할 |
|---|---|
| `client/src/main.rs` | 명령 처리, 상태 파일, 연결 검증 |
| `client/src/config.rs` | 설정 해석과 검증 |
| `client/src/plan.rs` | 부작용 없는 로직: 상태 전이, 차단표, resolv.conf 내용, 상태 출력 |
| `client/src/net.rs` | nft, ip, WireGuard netlink, resolv.conf, 확인 서버 요청 |
| `scripts/gateway.sh` | 게이트웨이 설정(실험망과 실서버 공용). `up`/`down` |
| `lab/exit.sh` | M1 실험망 구성과 판정 |
| `lab/exit_servers.py` | 실험망의 확인 서버, DNS, 바깥 인터페이스 캡처(표준 라이브러리만) |

### 잠겼을 때의 복구 절차(앱 없이)

앱이 비정상으로 끝나 네트워크가 막혔고 `homevpn disconnect`도 쓸 수 없을 때 root로 실행한다. `<state_dir>`는 설정의 값(예: `/var/lib/homevpn`), `<게이트웨이>`는 설정의 endpoint IPv4다. 없는 항목에서 나는 오류는 무시해도 된다.

```
ip -4 rule del pref 31999 to <게이트웨이> table main
ip -4 rule del pref 32000 table main suppress_prefixlength 0
ip -4 rule del pref 32001 not fwmark 18518 table 18518
ip link del hv0
cp <state_dir>/resolv.conf.original /etc/resolv.conf   # 파일이 있을 때만
rm -r <state_dir>
nft delete table inet homevpn
```

`make lab-exit`가 연결된 상태에서 이 명령만으로 연결 전 상태(경로, 규칙, nft, DNS)가 되는지 확인한다. 게이트웨이 쪽은 `scripts/gateway.sh down <설정 파일>`로 되돌린다.

## M2 제어 서버

기기 승인과 폐기, 만료 시간이 있는 세션 발급, 세션 안에서의 후보 교환을 맡는다. TLS 1.3 상호 인증을 쓴다. 사설 CA가 서명한 기기 인증서만 받고, 요청마다 인증서 지문을 등록 목록과 대조한다. 표준 라이브러리만 쓴다. 설계와 결과: [docs/m2-control-results.md](docs/m2-control-results.md).

| 명령 | 하는 일 |
|---|---|
| `make test` | 위 단위 테스트에 더해 제어 서버의 승인·세션·권한 로직과 루프백 TLS 거부 시험(A07). 루프백 시험과 관리 CLI는 openssl 3.0 이상이 필요하고, `openssl`이 없으면 루프백 시험을 건너뛴다 |
| `make lab-control` | `lab-direct`와 같은 망에서 후보 교환을 제어 서버로 하고, 연결 뒤 home을 폐기해 활성 세션이 거부되기까지의 시간을 잰다. 3회 |

| 파일 | 역할 |
|---|---|
| `control/store.py` | 승인, 폐기, 세션 발급·만료, 후보 교환 권한, 후보 형식 검사, 빈도 제한. SQLite |
| `control/server.py` | TLS 상호 인증 HTTP 서버 |
| `control/admin.py` | 서버 기기의 로컬 관리 CLI: `init`, `approve`, `pair`, `revoke`, `list`, `stats` |
| `control/client.py` | 실험용 Python 클라이언트 |
| `lab/control.sh`, `lab/control_probe.py` | `lab-control`의 실험망 절차와 폐기 지연 측정 |

## M2 집 직접 연결(진행 중)

ICE가 검증한 UDP 경로 위에 Rust 어댑터를 두고 커널 WireGuard를 올린다. ICE는 rtc-ice, 제어 서버 TLS는 rustls다. 설계와 결과: [docs/m2-home-results.md](docs/m2-home-results.md).

| 명령 | 하는 일 |
|---|---|
| `make lab-rust` | `lab/peer.py` 대신 Rust 피어(`homevpn peer`, 실험망 전용)로 `lab-fixed`(1회), `lab-control`(3회), `lab-blocked`(1회)와 같은 판정. 후보 교환은 제어 서버로만 한다 |
| `make lab-measure-rust` | `lab-measure`와 같은 방법으로 Rust 어댑터의 비용을 잰다(루프백 시나리오 제외). 3회, 회차당 약 3분. 결과: `.lab/results/measure-rust-*.json` |
| `make lab-agent` | home에 Home Agent(`homevpn agent`)를 띄우고 전달·NAT, 집 LAN·공인 주소·관리 포트 차단, 재연결, 제어 서버 불통 유예, 폐기 뒤 끊기까지의 시간, Agent가 SIGKILL로 죽은 뒤 다시 시작과 `agent cleanup`, 집 PC의 관리 포트·인터넷·기본 경로·DNS 보존을 본다. 3회. 결과: `.lab/results/agent-*.txt`, `agent-*.json` |
| `make lab-home` | cli에서 `homevpn connect home --path direct`, home에서 Home Agent. 연결, 송신 IP, 중계 0, DNS, 단계별 누수 캡처, Ctrl+C·강제 종료 뒤, 해제, 폐기 |
| `make lab-home-blocked` | 직접 UDP 차단, 집 PC의 전달 고장, 잘못된 Home Agent 공개키가 BLOCKED로 끝나는지, 검증 중 해제 |

| 파일 | 역할 |
|---|---|
| `client/src/ice.rs` | 후보 수집(터널 인터페이스 제외), rtc-ice 연결성 검사, 출처를 거르는 어댑터 |
| `client/src/control.rs` | 제어 서버 클라이언트(TLS 1.3 상호 인증) |
| `client/src/agent.rs` | Home Agent: 승인 확인(폐기·유예), 세션마다 ICE와 어댑터, nft 접근 제한, 진단 포트. `agent cleanup`(남은 상태 되돌림), `agent check`(설정 확인) |
| `scripts/homevpn-agent.service`, `scripts/install-agent.sh`, `scripts/agent.json.example` | 집 PC 설치: systemd 유닛, 설치·제거(10분 자동 되돌림), 설정 예시. 절차는 [docs/home-agent-install.md](docs/home-agent-install.md) |
| `client/src/home.rs` | 집 출구 연결: 단계별 차단표, 후보 교환, ICE 어댑터, 진단 포트와 전달 확인, 연결 프로세스(pid 파일 잠금) |
| `client/src/peer.rs` | 실험용 `homevpn peer` |
