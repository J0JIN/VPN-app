# HomeVPN

외부 노트북에서 집 회선 또는 도쿄 서버를 출구로 골라 쓰는 개인용 VPN. 설계와 단계별 계획은 [HomeVPN-Plan.md](HomeVPN-Plan.md)에 있다.

현재 상태: **M0(기술 실험) 완료.** 결과는 [docs/m0-results.md](docs/m0-results.md). 실사용 기능(출구 전환, 누수 방지, 중계)은 아직 없다.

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
