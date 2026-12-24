# HomeVPN

집 밖의 노트북이 인터넷에 나갈 때 **집 회선** 또는 **AWS 서울 서버** 중 하나를 골라 그 주소로만 나가게 하는 개인용 VPN입니다. 고른 출구에 연결하지 못하면 다른 경로로 몰래 넘어가지 않고 트래픽을 막습니다.

집 공유기의 포트를 열지 않고 집에 직접 연결하는 것이 목표입니다. WireGuard와 ICE 같은 검증된 프로토콜을 쓰고, 연결 절차, 누수 차단, 기기 승인과 폐기, 자동 검증을 직접 만들었습니다.

> **지금 상태(2026-12-24): 개발 중이며 아직 일상용으로 쓰지 않습니다.** 서울 출구와 집 출구 모두 실제 회선에서 확인했고, 실제 Windows 노트북에서도 연결했습니다(항목마다 1~3회). 실제 Linux 노트북에서는 아직 쓰지 않았습니다. Windows의 서비스와 화면은 아직 없습니다.

## 구조

```mermaid
flowchart LR
  client["외부 노트북<br/>Rust CLI"]
  seoul["서울 서버<br/>WireGuard 게이트웨이<br/>제어 서버 · STUN"]
  home["집 PC<br/>Home Agent"]
  internet(("인터넷"))
  client == "서울 출구: WireGuard" ==> seoul ==> internet
  client == "집 출구: ICE로 찾은 직접 경로 위의 WireGuard" ==> home ==> internet
  client -. "기기 인증, 후보 주소 교환" .-> seoul
  home -. "기기 인증, 후보 주소 교환" .-> seoul
```

집 출구를 쓸 때 서울 서버는 양쪽이 서로를 찾는 일만 돕습니다. 인터넷 트래픽은 서울 서버를 지나지 않습니다.

| 구성 요소 | 하는 일 | 구현 |
|---|---|---|
| 클라이언트, Home Agent | 터널, 정책 라우팅, 차단표, NAT 통과 | Rust(`client/`), 커널 WireGuard, nftables |
| 제어 서버 | 기기 승인·폐기, 세션 발급, 후보 교환 | Python 표준 라이브러리(`control/`), SQLite |
| 게이트웨이, STUN 응답기 | 서울 출구, 공인 주소 확인 | 셸과 Python(`scripts/`), systemd |
| 실험망 | 두 NAT, 인터넷, 집 LAN을 흉내 내고 자동 판정 | 네트워크 네임스페이스(`lab/`) |

## 핵심 설계 판단

| 판단 | 이유 |
|---|---|
| 실패하면 다른 출구로 넘기지 않고 차단 | 사용자가 모르는 사이에 다른 IP로 나가는 것이 끊기는 것보다 나쁩니다. 차단표를 가장 먼저 걸고 가장 나중에 지웁니다 |
| 핸드셰이크만으로 "연결됨"이라고 하지 않음 | 터널 응답과 출구가 알려 준 송신 IP를 확인한 뒤에만 CONNECTED가 됩니다. 터널을 거친 트래픽이 실제로 밖에 닿는지도 두 출구 모두 확인합니다 |
| 암호화와 NAT 통과를 새로 만들지 않음 | WireGuard와 ICE 라이브러리를 쓰고, 둘을 잇는 UDP 어댑터만 만들었습니다 |
| 어댑터를 Python에서 Rust로 바꿈 | 먼저 측정해 보니 Python 어댑터가 대량 전송의 병목이었습니다(아래 측정값) |
| TLS 1.3 상호 인증과 등록 지문 대조 | CA가 서명한 인증서라도 등록되지 않았거나 폐기된 기기면 요청마다 거부합니다 |
| 집 LAN과 공유기 관리 화면 접근 차단 | 집 출구는 인터넷으로 나가는 길만 줍니다. 노트북을 잃어버려도 집 내부망이 열리지 않게 합니다 |

## 검증

네트워크 설정을 바꾸는 프로그램이라, 먼저 비특권 네임스페이스 안의 실험망에서 시험합니다. root 권한이 필요 없고 호스트의 경로, DNS, 방화벽을 바꾸지 않습니다. 정상 연결뿐 아니라 잘못된 키, 게이트웨이 불통, 강제 종료, 기기 폐기 때 바깥 인터페이스의 패킷을 잡아 새는 것이 있는지 판정합니다.

| 확인한 것 | 결과 | 조건 |
|---|---|---|
| 서울 출구의 송신 IP, DNS, 누수, 해제 뒤 복원 | 32개 항목 통과 | **실제 서울 서버.** 클라이언트는 Linux 기기의 격리 네임스페이스이고, 실제 노트북이 아님 |
| 집 출구의 연결, 송신 IP, DNS, 누수, 집 내부망 차단, 해제 뒤 복원 | 40개 항목 통과, 연결까지 1.5~3.4초(3회) | **실제 집 PC와 실제 회선.** 클라이언트는 임시 EC2의 격리 네임스페이스이고, 실제 노트북이나 이동통신망이 아님 |
| 실제 Windows 노트북에서 집 출구 연결 | 3회 중 3회 직접 경로로 연결, 2~7초 | **실제 집 PC, 휴대폰 핫스팟(통신사 한 곳).** 패킷 캡처는 하지 않음 |
| 실제 Windows 노트북에서 강제 종료(집 출구), 네트워크 전환과 재부팅(서울 출구) | 강제 종료와 재부팅 뒤 차단 유지, 전환 중 86번 확인해 모두 서울 서버 주소 | 각 1회. 웹 요청과 이름 풀이로만 확인했고 패킷 캡처는 하지 않음 |
| 집 출구에 연결된 기기를 폐기 | 10개 항목 통과. 약 1.6초 뒤 집 쪽에서 끊고, 새는 패킷 없이 차단 유지 | 실제 집 PC와 임시 EC2(1회). 두 기기의 시계 차이는 재지 않음 |
| 두 NAT 뒤에서 집에 직접 연결 | 36개 항목 통과, 연결까지 1.8~2.3초(4회) | 실험망 |
| 집 연결 실패 때 차단(직접 경로 차단, 전달 고장, 잘못된 키) | 30개 항목 통과 | 실험망 |
| 기기 폐기 → 집 쪽에서 터널을 끊기까지 | 1.98~2.08초(3회) | 실험망, 확인 간격 2초 |
| 어댑터의 TCP 처리량 | Rust 1,044~1,072Mbit/s, Python 185~193Mbit/s, 어댑터 없음 2,818~2,839Mbit/s(각 3회) | 한 기기 안의 가상 링크. 실제 회선 속도가 아님 |
| 집 PC와 외부 회선의 UDP 직접 통신 | 임시 EC2와 6회 중 6회, 휴대폰 핫스팟과 1회 중 1회 성공 | 실제 회선. **WireGuard와 Home Agent를 거치지 않은 사전 시험** |

## 상태와 한계

| 단계 | 상태 |
|---|---|
| 서울 출구 | 실제 서버에서 확인. 실제 Linux 노트북 적용은 남음(DHCP 갱신, NetworkManager·systemd-resolved 연동) |
| 집 출구 | 집 PC에 설치하고 실제 회선에서 확인(임시 EC2, 이동통신망의 Windows 노트북). 집 PC 재부팅 뒤 자동 시작도 1회 확인. 처리량, 장시간 유지, 다른 통신사는 남음 |
| Windows 클라이언트 | 진행 중. 두 출구의 연결과 누수 차단을 가상 머신에서 패킷 캡처로 확인했고, 실제 노트북에서 연결을 확인. 서비스와 화면은 남음. WSL2와 Hyper-V 게스트는 보호를 확인하지 못함 |
| 중계(TURN), 자동 재연결 | 진행 중. Linux 클라이언트를 실험망에서 확인. 서울 서버 설치와 Windows는 남음 |
| 품질 비교 | 예정 |

- 양쪽 NAT의 종류에 따라 직접 연결이 안 될 수 있습니다. 대칭 NAT는 시험하지 않았고, 중계가 생기기 전까지는 차단으로 끝납니다.
- **Linux에서는 재부팅하면 차단표가 사라져, 다시 연결할 때까지 트래픽이 보호되지 않습니다.** 남은 설정은 `homevpn disconnect`로 직접 정리해야 합니다.
- 연결이 끊기면 트래픽을 막습니다. Linux의 집 출구는 최대 5분 동안 같은 집으로 스스로 다시 잇고(실험망에서만 확인), 그 밖에는 직접 다시 연결해야 합니다.
- 기기 인증서를 서명하는 CA 키를 서버 밖으로 옮기는 중입니다. 끝날 때까지는 서버가 뚫리면 CA 키도 넘어갑니다.
- 자세한 목록은 [사용법의 "알려진 제약"](docs/usage.md#알려진-제약)에 있습니다.

## 실행해 보기

Linux, WireGuard 커널 모듈, 비특권 사용자 네임스페이스, Python 3.9 이상, `uv`, Rust가 필요합니다. 부족한 것은 `make doctor`가 알려 줍니다.

```bash
make doctor             # 실행 환경 진단(읽기 전용)
make test               # Python 단위 시험
make client-check       # Rust 형식, 린트, 단위 시험
make lab-exit           # 실험망에서 서울 출구
make lab-home           # 실험망의 두 NAT 뒤에서 집 출구
make lab-home-blocked   # 집 연결이 실패할 때 차단되는지
make lab-clean          # 정리하고 호스트 설정이 그대로인지 비교
```

나머지 명령은 [설치·배포 안내서 3장](docs/porting-manual.md#격리-실험망-검증-명령)에 있습니다.

## 문서

| 문서 | 내용 |
|---|---|
| [HomeVPN-Plan.md](HomeVPN-Plan.md), [steps.md](docs/steps.md) | 처음 세운 계획과 단계별 진행 |
| [usage.md](docs/usage.md) | 명령, 설정, 문제 해결, [네트워크가 잠겼을 때의 복구](docs/usage.md#네트워크가-잠겼을-때의-복구앱-없이) |
| [porting-manual.md](docs/porting-manual.md), [home-agent-install.md](docs/home-agent-install.md) | 서버와 집 PC에 설치하기 |
| [m0-results.md](docs/m0-results.md), [adapter-measure-results.md](docs/adapter-measure-results.md) | NAT 뒤 직접 연결 실험, 어댑터 비용 측정 |
| [m1-results.md](docs/m1-results.md), [egress-check-results.md](docs/egress-check-results.md) | 서울 출구 설계와 실서버 검증, 송신 IP 확인 |
| [m2-control-results.md](docs/m2-control-results.md), [control-deploy-results.md](docs/control-deploy-results.md), [ca-offline.md](docs/ca-offline.md) | 제어 서버 설계, 배포, CA 키 분리 |
| [m2-home-results.md](docs/m2-home-results.md), [stun-results.md](docs/stun-results.md) | 집 직접 연결, Home Agent, STUN 응답기 |
| [m5-results.md](docs/m5-results.md) | Windows 클라이언트 설계와 진행 |

결과 문서에는 실패한 시도, 고친 문제, 확인하지 못한 것도 함께 적었습니다. 운영 중인 서버와 집 환경에만 해당하는 정보는 공개 문서에서 뺐습니다.
