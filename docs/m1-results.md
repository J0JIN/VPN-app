# M1 결과: 서울 서버 출구(격리 실험망)

실행일: 2026-12-21. 아래 수치는 이 날 Target PC의 격리 실험망에서 실제로 관측한 값이다. 실서버(AWS 서울 리전) 결과는 2026-12-21~22에 따로 얻었고 아래 "실서버" 절에 있다. 실제 노트북에는 연결하지 않았다.

## 결론

**격리 실험망 범위의 완료 기준을 모두 실행으로 확인했다.** Rust CLI `homevpn`이 설정에 적힌 출구(`seoul`)로 연결하면 확인 서버가 본 출발지가 게이트웨이의 송신 IP가 되고, DNS는 터널 안으로만 가며, 바깥 인터페이스로는 게이트웨이로 가는 WireGuard UDP 말고 아무것도 나가지 않았다. 게이트웨이에 닿지 못하거나 게이트웨이 키나 송신 IP가 틀리면 제한 시간 안에 BLOCKED가 되고 평문은 나가지 않았다. `disconnect`, connect 강제 종료 뒤의 `disconnect`, 앱 없는 손 복구 모두 연결 전과 같은 경로·규칙·nft·DNS로 돌아갔다.

실제 노트북에 쓰기 전에는 아래 "실제 호스트 적용 전에 남은 일"(DHCP 예외, DNS 관리자 연동, 재부팅 뒤 정리 등)을 먼저 해야 한다. 실험망은 이 부분을 드러내지 못한다.

## 환경

| 항목 | 값 |
|---|---|
| 실행 기기 | Target PC(집 PC). 일반 사용자, 비특권 사용자 네임스페이스, sudo 없음 |
| OS, 커널 | Rocky Linux 9.5, 5.14.0-503.23.1.el9_5.x86_64 |
| Rust | rustc 1.100.1, cargo 1.100.1(홈 디렉터리에 rustup으로 설치, 사용자 승인) |
| 크레이트 | wireguard-uapi 3.0.1, serde 1.0.230, serde_json 1.0.157, base64 0.23.1(`client/Cargo.lock` 고정, 전이 의존성 포함 33개) |
| 도구 | nftables 1.0.9, iproute2 6.2.0, curl 7.76.1, dig 9.16.23, Python 3.9.21 |
| WireGuard | 커널 모듈. 클라이언트는 netlink(wireguard-uapi), 실험망 게이트웨이는 pyroute2 0.9.8. `wg` 명령 없음 |

### 크레이트와 이유

| 크레이트 | 이유 |
|---|---|
| `wireguard-uapi` | `wg` 명령 없이 커널 WireGuard에 키·피어·fwmark를 설정하고 핸드셰이크 시각을 읽는다. 동기 API라 비동기 런타임이 필요 없다 |
| `serde`, `serde_json` | 설정 파일, 상태 파일, `status --json` |
| `base64` | WireGuard 키(base64) 해석 |

인자 해석, HTTP 확인 요청, 시각 표기는 표준 라이브러리로 했다. 경로·규칙·nft·주소는 `ip`, `nft` 명령을 부른다.

## 구성

```
cli(eth0 198.51.100.2, 2001:db8:1::2) - isp(라우터) -+- gw(wan 203.0.113.10, wg0 10.66.0.1)
                                                    +- web(확인 서버 192.0.2.10, 공용 DNS 192.0.2.53, 2001:db8:2::10)
isp: ISP DNS 198.51.100.1, 터널로 닿으면 안 되는 주소(169.254.169.254, 172.16.0.1)의 HTTP
gw: 게이트웨이 SSH 자리(22/tcp)의 확인용 TCP 서버
```

- 실험망 주소는 문서용 대역(198.51.100.0/24, 203.0.113.0/24, 192.0.2.0/24, 2001:db8::/32)이다. 사설 대역이 아니어서 게이트웨이 차단 대역은 실서버 기본값을 그대로 쓴다.
- cli의 `/etc/resolv.conf`는 실험망 마운트 네임스페이스 안에서만 실험용 파일로 가린다(바인드 마운트). 호스트 파일은 그대로다.
- 앱과 무관한 기존 설정을 cli에 미리 넣었다: nft 표 `inet lab_existing`, `blackhole 192.0.2.251` 경로, `from 198.51.100.99 lookup 100` 규칙.
- 출구는 넷이다. `seoul`(정상), `backup`(없는 게이트웨이 203.0.113.20, 넘어가지 않는지 보려고 둠), `wrongkey`(틀린 게이트웨이 공개키), `wrongegress`(틀린 기대 송신 IP).

### 클라이언트 동작

| 단계 | 내용 |
|---|---|
| 1. 상태 기록 | `state_dir/state.json`에 출구, 게이트웨이 주소, CONNECTING을 먼저 쓴다(임시 파일 → fsync → 이름 바꾸기) |
| 2. 차단표 | nft `table inet homevpn`, 출력 훅 `policy drop`. 허용: `lo`, `hv0`의 IPv4, fwmark 18518이 붙은 게이트웨이 UDP(WireGuard 소켓). 전달 훅도 `policy drop`: `hv0`로 나가는 IPv4와 그 응답만 허용(컨테이너·VM처럼 이 기기가 전달하는 트래픽). 같은 이름의 표를 한 트랜잭션에서 지우고 다시 만든다 |
| 3. 터널 | `hv0`(커널 WireGuard). 개인키, fwmark 18518, 피어(게이트웨이 공개키, endpoint, 0.0.0.0/0, keepalive 25초) |
| 4. 정책 라우팅 | 경로표 18518에 `default dev hv0`. 규칙 31999 `to <게이트웨이> table main`, 32000 `table main suppress_prefixlength 0`, 32001 `not fwmark 18518 table 18518` |
| 5. DNS | 원본을 `state_dir/resolv.conf.original`에 처음 한 번만 저장한 뒤 `/etc/resolv.conf`를 제자리에 덮어쓴다. 첫 줄에 앱 표시를 둔다 |
| 6. 검증 | 핸드셰이크(피어 인증) → 터널 내부 ping(`tunnel_check_ip`) → 확인 서버가 본 송신 IP = `expected_egress_ip`. 모두 제한 시간(`connect_timeout_seconds`) 안 |
| 결과 | 통과하면 CONNECTED(종료 코드 0). 실패하면 BLOCKED(종료 코드 1): 터널을 내리고 차단표는 남긴다. 다른 출구로 넘기지 않는다. 차단표가 없으면 보호되지 않음(종료 코드 2) |

`disconnect`는 규칙 → 터널 → DNS → 차단표 → 상태 파일 순서로 지운다. 앞 단계가 실패하면 차단표를 남긴 채 멈추고, 다시 부르면 이어서 정리한다. 상태 파일이 없어도 앱이 만드는 항목(차단표, `hv0`, 규칙 32000·32001)은 지운다. 상태 파일이 없는데 `/etc/resolv.conf`가 앱이 쓴 내용이면(다른 `state_dir` 설정으로 부른 경우) DNS 원본을 찾을 수 없으므로 `connect`와 `disconnect` 모두 아무것도 바꾸지 않고 종료 코드 2로 멈춘다. 연결 중 resolv.conf가 심볼릭 링크로 바뀌었거나 지워졌으면 그대로 두고 정리를 계속한다. 상태 파일이 깨졌으면 어느 게이트웨이였는지 모르므로 설정에 있는 모든 출구 주소의 규칙 31999를 지운다. 그 사이 설정에서 뺀 출구의 규칙은 남는다(평문은 나가지 않는다).

`status`는 CONNECTED일 때 핸드셰이크와 터널 응답을 다시 확인해 마지막 확인 시각을 갱신한다(상주 서비스가 없으므로 조회 시점에 확인한다). 응답이 없으면 그 조회 결과만 BLOCKED로 보고하고 터널은 건드리지 않는다. 차단표가 평문을 막고 있고, 일시적 손실이면 다음 조회에서 CONNECTED로 돌아온다. `status`는 앱의 차단표가 실제로 있는지(`killswitch_active`)도 확인한다. 재부팅이나 외부의 `nft flush ruleset`으로 차단표가 없으면 상태와 관계없이 오류에 "보호되지 않음"을 적는다. `connect` 중 차단표 적용 자체가 실패하면 BLOCKED 대신 보호되지 않음을 알리고 종료 코드 2로 끝난다. 개인키 읽기는 차단표 뒤에 한다.

### 게이트웨이(`scripts/gateway.sh`)

실험망과 실서버가 같은 스크립트를 쓴다. 인터페이스 이름, 주소, 키, 피어, 차단 대역은 설정 파일에서 받는다. `up`은 nft 표(필터, NAT)를 먼저 걸고, WireGuard 인터페이스를 지우고 다시 만들어 `PEERS`에 있는 피어만 남긴 뒤, `ip_forward`를 마지막에 켠다. 중간에 실패해도 필터 없는 전달이 남지 않고, 설정에서 뺀 피어(폐기한 기기)는 다시 `up`하면 연결되지 않는다(대가로 다시 올릴 때 연결이 잠깐 끊긴다). `up`은 반복 실행해도 같은 상태가 되고, `down`은 만든 인터페이스와 nft 표를 지우고 `ip_forward`를 처음 값으로 되돌린다. 같은 이름이라도 WireGuard가 아닌 인터페이스는 지우지 않고, `up`은 그런 인터페이스가 있으면 아무것도 바꾸지 않고 멈춘다.

| 방향 | 규칙(nft `table inet homevpn_gateway`) |
|---|---|
| 터널 → 게이트웨이 자신 | ICMP echo만 허용(터널 확인용). SSH 등 나머지 차단 |
| 터널 → 밖 | IPv6 전부 차단, 차단 대역(기본 169.254.0.0/16, 10/8, 172.16/12, 192.168/16, 100.64/10) 차단, 바깥 인터페이스로 가는 IPv4만 허용하고 masquerade |
| 밖 → 터널 | 응답(established, related)만 허용 |
| 게이트웨이 자신의 송신 | 건드리지 않음 |

터널 MTU는 1420으로 고정한다. 터널 DNS는 게이트웨이에 resolver를 두지 않고, 클라이언트 설정의 공용 resolver로 터널 안에서 질의한다(나가는 주소는 게이트웨이 송신 IP). 실서버의 VPC DNS는 사설 대역이라 터널에서 막히기 때문이다.

## 재현 명령

```
make doctor
make client-check
make test
make lab-exit
make lab-exit-blocked
make lab-fixed lab-direct lab-blocked   # M0 회귀
make lab-clean
```

## 관측값

### `make lab-exit` (53개 항목 모두 통과)

| 항목 | 관측 |
|---|---|
| 연결 전 | 확인 서버가 본 출발지 198.51.100.2. cli가 전달하는 네임스페이스(box, 컨테이너 역할)도 IPv4·IPv6로 확인 서버에 닿음. IPv6로 확인 서버에 닿음. ISP DNS 응답. eth0에 IPv6 주소를 붙였다 떼면 MLD 보고(ff02::16)가 나감 |
| connect seoul | 종료 코드 0, status CONNECTED, 경로 direct, 확인 시각 있음, 오류·RTT·지터·손실률·중계는 null |
| 송신 IP | 확인 서버가 본 출발지 203.0.113.10(게이트웨이). box의 전달 트래픽도 203.0.113.10 |
| DNS | 시스템 리졸버로 check.lab 응답. 공용 DNS가 받은 질의의 출발지는 203.0.113.10(터널을 지남), cli 주소에서 직접 온 질의 0개. ISP DNS 직접 질의는 막힘, 연결 중 ISP DNS가 받은 cli 질의 0개 |
| 터널 밖 차단 | IPv6 접속 막힘(box의 전달 IPv6 포함). 같은 대역(198.51.100.1) ping 막힘. 연결 중 eth0 주소 변경으로 생긴 MLD 보고도 나가지 않음 |
| 게이트웨이 제한 | 터널로 169.254.169.254, 172.16.0.1, 10.66.0.1:22 모두 막힘. 같은 곳에 게이트웨이 자신(앞의 둘)과 바깥(SSH 자리)에서는 닿음 |
| 바깥 인터페이스 캡처(연결 중) | 나간 패킷 22개 = 게이트웨이 WireGuard UDP 21개 + ARP 1개. 그 밖의 패킷 0개 |
| status 재확인 | 게이트웨이 UDP를 막으면 status가 BLOCKED로 보고하고 `hv0`는 남음. 막은 것을 풀면 다시 CONNECTED |
| 차단표 외부 삭제 | 연결 중 `nft delete table inet homevpn` 뒤 status의 `killswitch_active`가 false, 오류에 보호되지 않음. 이후 disconnect로 연결 전과 같음 |
| 다른 상태 디렉터리 설정 | 그 설정으로 부른 connect·disconnect는 종료 코드 2로 거부, 경로·규칙·링크·nft·DNS 변화 없음 |
| 반복 호출 | connect seoul 다시 호출: 종료 코드 0, 경로·규칙·nft·DNS 변화 없음. 연결 중 `connect backup`: 종료 코드 2로 거부, seoul CONNECTED 유지 |
| disconnect | 종료 코드 0, 연결 전과 같음(경로표 전부, v4·v6 규칙, 링크와 주소, nft 전체, resolv.conf). 기존 nft 표·blackhole 경로·규칙 보존. 두 번째 호출도 종료 코드 0, 같음. status DISCONNECTED. 출발지가 다시 198.51.100.2 |
| 강제 종료(세 경우 공통) | 멈출 지점에 도달했고 상태가 CONNECTING인 것을 판정한 뒤 KILL |
| 강제 종료: 차단표 직후 | 남은 것: 차단표만(터널·규칙 없음, resolv.conf 그대로). 캡처: 나간 패킷 0개. 이후 disconnect로 연결 전과 같음 |
| 강제 종료: 정책 라우팅 중 | 남은 것: 차단표, 터널, 규칙 2개(31999, 32000). 캡처: 나간 패킷 0개. 이후 disconnect로 연결 전과 같음 |
| 강제 종료: 검증 중(게이트웨이 막음) | 남은 것: 차단표, 터널, 규칙 3개, resolv.conf 바뀜. 캡처: 게이트웨이 WireGuard UDP 1개, 그 밖의 패킷 0개. 이후 disconnect로 연결 전과 같음 |
| 손 복구 | CONNECTED 상태에서 README의 명령만으로 연결 전과 같음 |
| 게이트웨이 스크립트 | `up` 두 번 뒤 규칙 한 벌. `down` 뒤 wg0·nft 표 없음, ip_forward 처음 값(0). `WG_INTERFACE`에 바깥 인터페이스 이름을 주면 `up`·`down` 모두 거부, 바깥 인터페이스·wg0·nft 표·ip_forward 그대로 |
| 비밀값 | cli 로그, 상태 출력, 결과 파일에 개인키 문자열 없음. 연결 중 상태 디렉터리(state.json, resolv.conf 원본)에도 없음 |

리뷰 반영 전에 같은 판정을 3회 연속 돌려 3회 모두 통과했다(당시 38개 항목). 캡처의 WireGuard 패킷 수는 회차마다 21~26개였다.

### `make lab-exit-blocked` (37개 항목 모두 통과)

| 경우 | connect 소요(제한 5초) | 종료 코드, 상태 | 오류 원인 | 캡처(바깥 인터페이스) |
|---|---|---|---|---|
| 게이트웨이 불가(isp에서 게이트웨이 UDP 51820 차단) | 5.090초 | 1, BLOCKED, 출구 seoul 유지 | 게이트웨이 핸드셰이크 시간 초과 | 2개: WireGuard UDP 1, ARP 1 |
| 틀린 게이트웨이 공개키 | 5.100초 | 1, BLOCKED, 출구 wrongkey 유지 | 게이트웨이 핸드셰이크 시간 초과 | 1개: WireGuard UDP 1 |
| 폐기한 피어(게이트웨이 `PEERS`에서 빼고 `up` 다시 실행) | 5.090초 | 1, BLOCKED, 출구 seoul 유지 | 게이트웨이 핸드셰이크 시간 초과 | 1개: WireGuard UDP 1 |
| 틀린 기대 송신 IP(203.0.113.99) | 0.085초 | 1, BLOCKED, 출구 wrongegress 유지 | 송신 IP 불일치: 확인 서버가 본 주소 203.0.113.10 | 10개: WireGuard UDP 9, ARP 1 |

네 경우 모두: BLOCKED 상태에서 `hv0`가 없음, 차단 중 시도(확인 서버 HTTP, DNS, ISP DNS 직접, IPv6, LAN ping)에서 확인 서버가 받은 cli 평문 접속 0개, 캡처에 게이트웨이 WireGuard UDP와 ARP 말고는 없음(없는 게이트웨이 203.0.113.20으로 간 패킷도, box의 전달 트래픽도 없음), 이후 `disconnect`로 연결 전과 같음. 핸드셰이크가 시도되지 않은 채 실패한 것이 아님을 보려고 게이트웨이 불가 경우에 WireGuard UDP가 실제로 나간 것도 판정에 넣었다.

### 그 밖의 명령

| 명령 | 결과 |
|---|---|
| `make doctor` | 통과 |
| `make client-check` | fmt, clippy(`-D warnings`) 통과, 단위 테스트 11개 통과 |
| `make test` | 9개 통과(M0) |
| `make lab-fixed`, `make lab-direct`(3회), `make lab-blocked` | 모두 합격(M0 회귀) |
| 호스트 설정 | 전체 실행 전후로 `ip route show default`와 `/etc/resolv.conf`가 같음. 이 작업의 실험 프로세스는 남지 않음 |

## 완료 기준별 결과

| 기준 | 결과 | 확인 방법 |
|---|---|---|
| 연결 후 확인 서버가 본 출발지가 게이트웨이 송신 IP | 충족 | 실행 |
| DNS 질의가 터널 안으로만 감 | 충족 | 실행(공용 DNS의 질의 출발지, ISP DNS 기록, 캡처) |
| 터널 밖 일반 IPv6 송신 차단 | 충족 | 실행(접속 실패, MLD 포함 캡처) |
| 바깥 인터페이스로 게이트웨이 WireGuard UDP 말고 나가지 않음 | 충족 | 실행(연결 중, 강제 종료 뒤, BLOCKED 상태 캡처) |
| 보호 정책을 먼저 적용하고 피어 인증·터널 응답·송신 IP 검증 뒤 CONNECTED | 충족 | 실행(차단표 직후 강제 종료에서 차단표만 남음, 틀린 키·틀린 송신 IP는 BLOCKED), 순서는 코드로도 확인 |
| 게이트웨이 불가 시 제한 시간 안에 BLOCKED, 평문 없음, 다른 출구로 안 넘김 | 충족 | 실행 |
| disconnect는 앱이 만든 것만 되돌림, 기존 규칙 보존 | 충족 | 실행 |
| connect·disconnect 반복 호출 안전 | 충족 | 실행 |
| connect 도중 강제 종료 뒤 disconnect로 원상 복구, 그 사이 평문 없음 | 충족 | 실행(세 단계) |
| status --json 필드와 미측정 값 null | 충족 | 실행, 단위 테스트 |
| 로그·상태에 개인키, 토큰, 패킷 본문 없음 | 충족 | 실행(로그, 출력, 연결 중 상태 디렉터리의 개인키 문자열 검색). 패킷 본문은 코드로 확인(캡처는 헤더 요약만 기록) |
| 잠겼을 때 손 복구 절차 | 충족 | 실행 |
| 게이트웨이 접근 제한(메타데이터, 사설망, 게이트웨이 SSH) | 충족 | 실행 |
| 게이트웨이의 터널 IPv6 전달 차단 | 코드로만 확인 | 클라이언트가 터널에 IPv6를 싣지 않아(차단표와 AllowedIPs가 IPv4만) 실험망에서 시험할 수 없었다 |
| 연결 중 게이트웨이가 응답하지 않으면 status가 BLOCKED로 보고 | 충족 | 실행(터널 유지, 회복 뒤 CONNECTED) |
| BLOCKED 상태에서 전달 트래픽(컨테이너·VM)도 평문으로 나가지 않음 | 충족 | 실행(box 네임스페이스). forward 체인을 뺀 코드로 돌리면 6개 항목이 실패하는 것도 확인 |
| 연결 중 resolv.conf가 심볼릭 링크로 바뀌어도 disconnect가 끝남 | 코드로만 확인 | 실험망의 resolv.conf는 바인드 마운트라 링크로 바꿀 수 없다 |

## 설계 판단

- **정책 라우팅(wg-quick 방식).** 네임스페이스 분리 대신 fwmark와 경로표를 썼다. 실제 노트북에 그대로 쓸 수 있기 때문이다. fwmark·경로표 번호는 wg-quick 기본값(51820)과 겹치지 않게 18518로 했다. 다른 VPN이 같은 번호를 쓰면 충돌한다.
- **게이트웨이 주소 규칙(31999).** 처음 구현에서는 핸드셰이크는 됐지만 터널 응답이 없었다. cli의 eth0 `rp_filter`가 strict(1)라 게이트웨이에서 오는 WireGuard UDP의 역경로가 터널 경로표로 계산돼 버려졌다(`TcpExtIPReversePathFilter` 5). wg-quick은 sysctl(`src_valid_mark`)과 conntrack 표시로 푸는데, 호스트 sysctl을 바꾸지 않으려고 게이트웨이 주소만 main을 보게 했다. 그 결과 연결 중에는 게이트웨이 공인 주소의 WireGuard 외 포트(예: SSH)에 닿지 못한다(차단표가 막음).
- **BLOCKED에서는 터널을 내린다.** 송신 IP 검증에 실패한 터널로 트래픽이 나가면 안 되기 때문이다. 차단표는 남아 평문도 막힌다. 다시 `connect`하면 처음부터 올린다(RECOVERING은 M3). 다만 `status`가 연결 중 응답 없음을 보는 경우에는 터널을 내리지 않는다. 조회 한 번의 일시적 손실로 영구 차단이 되면 안 되고, 차단표가 평문을 막고 있기 때문이다.
- **DNS는 resolv.conf를 제자리에 덮어쓴다.** 원본은 바꾸기 전에 디스크에 먼저 남기고, 앱이 쓴 파일인지는 첫 줄 표시로 알아본다. 해제 때 그 사이 다른 프로그램이 바꿨으면 덮어쓰지 않는다. `/etc/resolv.conf`가 심볼릭 링크(systemd-resolved 등)면 바꾸지 않고 BLOCKED로 끝낸다.
- **상태 위치.** `state_dir`는 필수 설정값이다. 예시와 권장 값은 `/var/lib/homevpn`(재부팅 뒤에도 남는 디스크)이다. 재부팅하면 nft 표와 터널은 사라지지만 resolv.conf는 바뀐 채 남을 수 있는데, 원본과 상태가 디스크에 있으므로 `homevpn disconnect`가 되돌린다. 실험망은 `/run/hv/state`(tmpfs)를 쓴다. 재부팅 시험은 하지 않았다.
- **상주 서비스는 만들지 않았다.** 커널 WireGuard, 규칙, 차단표만으로 연결이 유지된다. 대가로 끊긴 터널은 `status`를 부를 때에야 BLOCKED로 보고된다. 자동 감지와 재협상은 M3의 서비스에서 한다.
- **캡처는 표준 라이브러리 AF_PACKET으로 했다.** tcpdump는 사용자 네임스페이스에서 권한 내려놓기(initgroups)가 막혀 실행되지 않았다. 캡처는 나가는 패킷의 헤더 요약만 기록하고, 캡처가 정상 종료됐을 때만 누수 판정이 통과한다(처음 구현에서 tcpdump가 죽은 채 빈 결과가 "누수 없음"으로 읽힌 것을 고쳤다).
- **강제 종료 지점 맞추기.** 실험에서만 PATH 앞에 `ip` 대기 래퍼를 둬서 특정 `ip` 호출에서 멈춘 순간에 connect를 KILL한다. 앱 코드는 바꾸지 않았다.

## 실험에서 찾은 문제와 조치

구현 도중 실제로 재현됐고 고친 것만 적는다.

1. **rp_filter가 게이트웨이 응답을 버림.** 위 "게이트웨이 주소 규칙" 참고. 조치 뒤 터널 응답과 송신 IP 확인 통과.
2. **tcpdump가 사용자 네임스페이스에서 바로 종료됨.** `Couldn't change to 'root' uid=0 gid=0: Operation not permitted`. AF_PACKET 캡처로 바꾸고 캡처 정상 종료를 판정 조건에 넣었다.
3. **연결 중 캡처에 MLD 보고 1개.** 커널은 링크가 올라온 뒤 MLD 보고를 1초 간격으로 다시 보내는데, connect 직전에 시작한 캡처와 차단표 적용 사이에 섞였다. 실험망의 재전송 간격을 10ms로 줄인 뒤 3회 연속 0개. 차단표가 MLD를 막는다는 것은 연결 전·연결 중에 같은 조작(eth0 IPv6 주소 추가·삭제)을 해서 따로 확인했다.
4. **"연결 전" 기준을 링크가 올라오기 전에 찍음.** eth0가 NO-CARRIER이고 링크 로컬 주소가 없을 때 찍혀 해제 뒤 비교가 실패했다. 링크가 올라오고 주소가 붙을 때까지 기다린 뒤 찍는다.
5. **새 네임스페이스가 호스트의 `ip_forward=1`을 물려받음.** 게이트웨이 `down`이 되돌릴 값이 실서버(0)와 달라 실험 전에 0으로 맞춘다.

## 리뷰에서 찾은 문제와 조치

push 전 분리된 맥락의 리뷰(2회)에서 나온 지적 가운데 반영한 것이다. 반영 뒤 위 관측값을 다시 얻었다.

1. **전달 트래픽 누수.** 차단표가 출력 훅에만 있어 컨테이너·VM처럼 이 기기가 전달하는 트래픽은 BLOCKED 상태에서 main 기본 경로로 평문으로 나갔다. 전달 훅을 더했다. 실험망에 전달 역할 네임스페이스(box)를 두고, 전달 훅을 뺀 코드로는 시험이 실패하는 것을 확인했다.
2. **차단표 없이 BLOCKED·CONNECTED 보고.** 재부팅, 외부 nft 초기화, 차단표 적용 실패 때 상태 파일만 보고 보호 중이라고 알렸다. 차단표 유무를 확인해 보고한다.
3. **게이트웨이 피어 폐기가 적용되지 않음.** `up`이 피어를 추가만 했다. 인터페이스를 다시 만든다. 설정 실수로 바깥 인터페이스 이름을 주면 `up`·`down` 모두 아무것도 바꾸지 않고 멈춘다.
4. **게이트웨이 순서.** `ip_forward`를 nft보다 먼저 켜서 nft가 실패하면 필터 없는 전달이 남을 수 있었다. 전달을 마지막에 켠다.
5. **disconnect·status.** 다른 설정으로 부른 disconnect가 DNS를 되돌리지 못한 채 차단표를 지웠고, 다른 설정으로 부른 connect는 앱이 쓴 resolv.conf를 원본으로 저장했다. 연결 중 resolv.conf가 링크로 바뀌거나 지워지거나 상태 파일이 깨지면 disconnect가 끝나지 않았다. status가 짧은 손실에도 터널을 내렸다. 모두 고쳤다(위 "클라이언트 동작").
6. **실험 판정.** 강제 종료 시험이 멈출 지점에 도달했는지 판정하지 않았고, 상태 디렉터리의 개인키 검사는 실제로 돌지 않았다. 둘 다 판정에 넣었다.

## 실험망과 실제 호스트의 차이

| 항목 | 실험망 | 실제 호스트(미검증) |
|---|---|---|
| 권한 | 사용자 네임스페이스의 root | 실제 root 필요(sudo). 사용자 승인 뒤 시험 |
| DNS | 바인드 마운트한 일반 파일 | NetworkManager가 resolv.conf를 다시 쓸 수 있다. 연결 중에 덮어쓰면 DNS는 LAN resolver로 가려다 차단표에 막혀 실패한다(누수는 아님). systemd-resolved(심볼릭 링크)면 앱이 거부한다. 연동 방식 미구현 |
| DHCP 등 필수 트래픽 | 없음 | 출력 차단표가 DHCP 갱신(UDP 67/68), IPv6 RA/ND도 막는다. 연결이 길어지면 주소 임대가 끝나 바깥 연결이 끊길 수 있다. 필요한 예외는 미정 |
| rp_filter | eth0 strict(1) | 배포판마다 다름. 규칙 31999로 strict·loose 모두 동작해야 하지만 실제 호스트에서 시험하지 않았다 |
| 게이트웨이 | Rocky, `wg` 없음, pyroute2(.venv) | Ubuntu 24.04, `wg` 없음. `PYTHON`에 pyroute2가 있는 파이썬을 줘야 한다(`apt install python3-pyroute2` 또는 uv 가상환경). 바깥 인터페이스 `ens5`, 사설 주소 뒤 1:1 변환이라 masquerade, MTU 9001이라 터널 1420 고정 |
| 게이트웨이 주소 | 문서용 대역 | 사설 대역(172.26.x.x)에서 동작. 차단 대역의 172.16/12에 게이트웨이 자신의 서브넷이 들어가므로 터널에서 VPC 안으로는 못 간다(의도) |

## 실제 호스트 적용 전에 남은 일

- 출력 차단표의 필수 예외(DHCP, 필요하면 IPv6 RA/ND)를 정하고 실제 노트북에서 장시간 시험.
- NetworkManager·systemd-resolved와의 DNS 연동 방식 결정(지금은 일반 파일만 지원).
- 재부팅 뒤 정리: 상태와 resolv.conf 원본은 디스크(`/var/lib/homevpn`)에 남지만 부팅 때 자동으로 되돌리는 장치는 없다. 재부팅 뒤 차단표가 없어진 상태에서 resolv.conf만 바뀐 채 남으므로 사용자가 `homevpn disconnect`를 불러야 한다. 이때 `status`는 보호되지 않음을 알린다. 부팅 시 정리 또는 차단 유지 정책은 M3·M5의 서비스에서 정한다.
- 동시 실행 잠금이 없다. `connect`와 `disconnect`를 동시에 부르면 결과가 섞일 수 있다.
- 개인키 파일 권한 검사(0600, root 소유)를 하지 않는다. 키는 메모리에서 지우지(zeroize) 않는다.
- 송신 IP 확인은 평문 HTTP다. 터널 밖 구간(게이트웨이 → 확인 서버)에서 위조되면 틀린 출구를 CONNECTED로 볼 수 있다. 실서버에서는 확인 서버 위치와 TLS 여부를 정해야 한다.
- 게이트웨이 영속화, 키 절차, 실서버 `up`·`down`, 게이트웨이 공인 IPv4 차단은 아래 "실서버" 절에서 처리했다.
- 클라이언트 전달 훅의 `policy drop` 때문에 연결 중에는 이 기기가 하는 브리지 사이 IP 전달도 막힌다. `br_netfilter`가 켜져 있으면(Docker 기본) 같은 브리지 안의 컨테이너끼리도 막힐 수 있다(실험망에서 확인하지 않음). 차단 쪽으로 기운 선택이며, 허용 범위는 실제 노트북 시험 때 정한다.
- `status`의 `endpoint`는 저장된 연결 정보가 아니라 현재 설정에서 읽는다. 연결 중 설정을 바꾸면 실제 연결과 다른 값을 보인다.
- 연결 중에는 게이트웨이 공인 주소의 SSH에 터널 밖으로도 닿지 못한다(규칙 31999 + 차단표). 관리 접속은 VPN을 끈 상태에서 하거나 별도 경로가 필요하다.

## 실서버(AWS Lightsail 서울)

실행일: 2026-12-21~22(KST). 배포 절차는 아래 "이식 매뉴얼 4장에 넣을 내용". 주소와 키는 적지 않는다.

### 구성

| 항목 | 값 |
|---|---|
| 서버 | Lightsail 서울, Ubuntu 24.04, 커널 7.0.0-1021-aws, 메모리 909MB. 바깥 인터페이스 `ens5`(VPC 사설 주소, 고정 공인 IPv4는 AWS가 1:1 변환), MTU 9001 |
| 게이트웨이 | `scripts/gateway.sh`(저장소와 같은 파일)를 `/usr/local/lib/homevpn-gateway/`에, 설정·키를 `/etc/homevpn-gateway/`(root, 0700/0600)에. pyroute2는 apt의 `python3-pyroute2` 0.7.11(실험망은 0.9.8). 차단 대역에 게이트웨이 공인 IPv4/32 추가 |
| 부팅 | `scripts/homevpn-gateway.service`(oneshot, `up`/`down`) |
| 클라이언트 | Target PC의 비특권 네임스페이스에 slirp4netns 1.3.3(`tap0` 10.0.2.100/24, MTU 1500, IPv6 켬, 호스트 루프백 끔)을 붙여 인터넷에 나간다. 호스트 설정은 바꾸지 않는다. 실행: `lab/real_exit.sh` |
| 확인 서비스 | `checkip.amazonaws.com`(평문 HTTP, 실행 때 DNS로 얻은 IPv4 하나를 `egress_check`로). DNS 확인은 터널 안 `1.1.1.1`의 `whoami.cloudflare` CH TXT(질의 출발지를 돌려준다) |
| 시험 출구 | `seoul`(정상), `unreachable`(Lightsail 방화벽이 닫은 51821), `wrongkey`(실행마다 새로 만든 틀린 공개키). 연결 제한 시간 10초 |

### 실험망과 다른 점

| 항목 | 실험망(`lab-exit`) | 실서버(`real_exit.sh`) | 이유 |
|---|---|---|---|
| 바깥 인터페이스 | veth `eth0` | slirp4netns `tap0` | 비특권 네임스페이스에서 실제 인터넷으로 나갈 길이 사용자 공간 NAT뿐이다. 캡처는 `tap0`에서 했으므로 Target PC 호스트 바깥의 실제 패킷은 아니다(slirp4netns가 호스트 소켓으로 다시 보낸다) |
| ISP DNS, LAN | isp 네임스페이스 | slirp4netns DNS 10.0.2.3, 게이트웨이 주소 10.0.2.2 | 같은 역할. 차단 여부만 본다 |
| IPv6 | 실험망 IPv6 확인 서버 | 실제 IPv6 주소(2606:4700:4700::1111) 접속 시도 | Target PC 호스트에 IPv6 경로가 없어 연결 전 IPv6 도달은 확인하지 못했다. 연결 중 시도가 캡처에 0개인 것으로만 판정 |
| 사설망 | 172.16.0.1(가짜) | VPC DNS 172.26.0.2 | 게이트웨이 자신에서는 응답하는 실제 사설 주소 |
| 게이트웨이 불가 | isp에서 UDP 51820 차단 | 닫힌 포트(51821)로 연결 | 서버 설정을 바꾸지 않고 응답 없는 게이트웨이를 만든다 |
| 생략 | 강제 종료, 손 복구, 반복 호출, 다른 상태 디렉터리, 전달 트래픽(box), status 재확인, 폐기 피어, 송신 IP 불일치 | - | 서버와 무관한 클라이언트 동작이라 실험망 결과로 갈음한다. 폐기 피어는 서버 핸드셰이크 거부라는 점에서 틀린 키와 같은 경로 |

### 관측값

`lab/real_exit.sh` 30개 항목. 연속 3회(2026-12-21 23:53, 23:55, 23:57) 모두 통과, 서버 재부팅 뒤 1회(2026-12-22 00:00) 통과.

| 항목 | 관측 |
|---|---|
| 연결 전 | 확인 서비스와 1.1.1.1이 본 출발지가 집 회선의 공인 IP(게이트웨이 아님). slirp DNS 응답. 게이트웨이 공인 IP의 22/tcp 연결됨(Lightsail이 집 회선 주소를 허용) |
| connect seoul | 종료 코드 0, CONNECTED, 0.17초 |
| 송신 IP | 확인 서비스가 본 출발지 = 게이트웨이 고정 공인 IPv4 |
| DNS | 시스템 resolver(터널 안 1.1.1.1)가 본 질의 출발지 = 게이트웨이 공인 IPv4. slirp DNS 직접 질의 막힘 |
| 터널 밖 차단 | IPv6 접속, 10.0.2.2 ping 막힘 |
| 게이트웨이 제한(터널 경유) | 169.254.169.254:80, 172.26.0.2:53, 10.66.0.1:22, 게이트웨이 공인 IPv4:22(헤어핀, `--interface hv0`) 모두 연결 안 됨. 게이트웨이 자신에서는 메타데이터 HTTP 401(IMDSv2 토큰 요구, 연결됨), VPC DNS 응답. 서버의 차단 카운터가 3회 실행 동안 25 → 40(회당 5개)으로 올라 nft에서 막힌 것을 확인. 게이트웨이 자신에서 자기 공인 IPv4:22로도 연결되지 않았다: Lightsail 방화벽이 22/tcp를 관리 주소에만 열어 두었기 때문이며, 헤어핀은 nft와 Lightsail 방화벽 두 곳에서 막힌다 |
| 터널 밖 게이트웨이 SSH | 연결 중에는 터널 밖으로도 막힘(규칙 31999 + 차단표, 실험망과 같음) |
| 바깥 캡처(연결 중, 측정 포함) | 나간 패킷 6227~6892개 모두 게이트웨이 WireGuard UDP(51820). 그 밖의 패킷 0개 |
| 비밀값 | 로그, 상태 출력, 상태 디렉터리에 클라이언트 개인키 없음 |
| disconnect | 종료 코드 0, 연결 전과 같음(경로표 전부, v4·v6 규칙, 링크와 주소, nft, resolv.conf). 출발지가 다시 집 회선 IP |
| 게이트웨이 응답 없음 | 10.10~10.11초(제한 10초)에 종료 코드 1, BLOCKED, 출구 유지, `hv0` 없음. 오류 "게이트웨이 핸드셰이크 시간 초과". 캡처 2개 모두 게이트웨이 UDP(51821). disconnect 뒤 연결 전과 같음 |
| 틀린 게이트웨이 공개키 | 10.10~10.11초에 종료 코드 1, BLOCKED, 같은 오류. 캡처는 게이트웨이 UDP 2개(한 회차는 ARP 1개 더). disconnect 뒤 연결 전과 같음 |

### 측정

같은 slirp4netns 경로에서 잰 값이라 절댓값보다 터널 유무의 차이로 읽는다(slirp4netns가 사용자 공간에서 TCP를 다시 맺으므로 처리량은 slirp4netns가 상한일 수 있다). Target PC 부하(1분 평균)는 0.08~0.77. 처리량은 Cloudflare 속도 시험 주소에서 내려받기 10MB, 올리기 5MB 한 번씩.

| 회차 | 터널 없음: TCP 연결 중앙값 1.1.1.1:443 / 게이트웨이 22 | 터널: ping 10.66.0.1 평균 / TCP 연결 1.1.1.1:443 | 내려받기 없음 → 터널(Mbps) | 올리기 없음 → 터널(Mbps) |
|---|---|---|---|---|
| 1 | 3.0 / 3.8ms | 3.42 / 5.6ms | 362.0 → 308.9 | 223.5 → 209.4 |
| 2 | 5.4 / 10.5ms | 3.22 / 5.5ms | 372.1 → 306.5 | 258.1 → 205.1 |
| 3 | 3.0 / 3.6ms | 3.55 / 5.8ms | 368.7 → 306.5 | 256.4 → 242.4 |

MTU: 터널(1420)에서 DF 1420바이트 ICMP가 게이트웨이 터널 주소와 인터넷(1.1.1.1)까지 모두 통과, 1421바이트는 보내기 전에 거부(로컬 MTU). 바깥은 1420 + 80 = 1500으로 slirp4netns MTU 1500 안이다. 실제 회선의 경로 MTU가 1500보다 작은 경우는 시험하지 못했다.

### 게이트웨이 스크립트

| 시험 | 관측 |
|---|---|
| 처음 `up` | 5분 뒤 `down` 예약(systemd-run)을 건 뒤 실행, 종료 코드 0. 새 SSH 접속 확인 후 예약 취소. wg0 10.66.0.1/24, 피어 1개, UDP 51820 수신, ip_forward 1 |
| `down` | 종료 코드 0. wg0 없음, `nft list ruleset` 0줄, ip_forward 0, 상태 디렉터리 비어 있음(올리기 전과 같음) |
| 폐기 | 서버 설정의 `PEERS`에서 시험 피어를 빼고 `systemctl restart homevpn-gateway`(피어 0개 확인) 뒤 `HV_REVOKED=1 lab/real_exit.sh`: connect seoul이 10.12초에 종료 코드 1, BLOCKED, 오류 "게이트웨이 핸드셰이크 시간 초과", `hv0` 없음, 캡처 2개 모두 게이트웨이 UDP, disconnect 뒤 연결 전과 같음(8개 항목 통과). 설정을 되돌리고 다시 시작해 피어 1개로 복구 |
| 재부팅 | `systemctl enable --now` 뒤 재부팅 1회. 약 1분 뒤 SSH 복귀, 유닛 active(시작부터 완료까지 2초), wg0·nft 표·ip_forward 1 복원. 재부팅 뒤 클라이언트 검증 30개 통과 |

### 실서버에서 찾은 문제와 조치

1. **비교 기준을 IPv6 주소 확인(DAD) 중에 찍음.** slirp4netns가 RA로 주는 주소가 tentative일 때 찍혀 해제 뒤 비교가 실패했다. `tap0`가 생기기 전에 DAD를 끄고 IPv6 기본 경로까지 생긴 뒤 찍는다(실험망과 같은 조치).
2. **차단 경우 캡처에 확인 서비스로 가는 TCP 1개.** 확인 요청의 로컬 포트를 기록해 보니 캡처 시작 0.1초 전에 터널 없이 보낸 "disconnect 뒤" 확인 요청의 종료 패킷이었다(BLOCKED 중의 요청은 연결되지 않았다). 앱의 누수가 아니라 판정 순서 문제라 캡처 전에 앞선 TCP 연결이 닫히기를 기다린다.

### 서버의 현재 상태(2026-12-22)

- 게이트웨이 올라감(`homevpn-gateway.service` enabled, active). 열린 포트: UDP 51820(WireGuard, Lightsail이 모든 IPv4에 허용), TCP 22(sshd, Lightsail이 관리 주소에만 허용).
- nft: `table inet homevpn_gateway` 하나(input, forward, postrouting). ip_forward 1. IPv6 전달은 꺼져 있다.
- 피어: 시험용 클라이언트 키 1개(10.66.0.2/32). 개인키는 Target PC의 작업 폴더에만 있다(아래 남은 일).

### 서버에서 한 변경과 되돌리는 명령

아래 "이식 매뉴얼 4장에 넣을 내용"의 되돌리기와 같다. 바꾼 것: `python3-pyroute2` 설치(apt), `/etc/homevpn-gateway/`(키, 설정), `/usr/local/lib/homevpn-gateway/gateway.sh`, `/etc/systemd/system/homevpn-gateway.service`(enabled), `/var/lib/homevpn-gateway/`(ip_forward 원래 값 0), 실행 중인 wg0·nft 표·ip_forward=1. sshd, 사용자, ufw, Lightsail 방화벽은 바꾸지 않았다.

### 이식 매뉴얼 4장에 넣을 내용

`docs/porting-manual.md` 4장(다른 세션이 고친다)에 넣을 내용이다. 절 번호는 그 문서 기준. `<서버>`는 SSH 접속 대상, `<공인 IPv4>`는 고정 IP.

- **4.1 인스턴스와 방화벽 → [실서버 실행 확인]**: Lightsail 방화벽은 UDP 51820(모든 IPv4), TCP 22(관리 주소만). ping은 막혀 있어도 된다(터널 확인 ping은 터널 안이다). 바깥 인터페이스 `ens5`, MTU 9001, 커널 WireGuard 모듈 있음, `wg` 명령 없음, ufw 꺼짐, `nftables.service` 꺼짐(켜져 있어도 유닛이 `After`·`PartOf`로 따라간다).
- **4.2 키 생성 → [실서버 실행 확인]**: 지금 문서의 명령 그대로 썼다(`/etc/homevpn-gateway` 0700, 키 0600, root). 개인키는 서버 밖으로 내보내지 않는다.
- **4.3 pyroute2 → [실서버 실행 확인]**: `sudo apt-get install -y python3-pyroute2`(Ubuntu 24.04에서 0.7.11). `gateway.sh`의 `WireGuard().set(...)` 호출이 그대로 동작했다. `PYTHON=/usr/bin/python3`.
- **4.4 설정 파일**: `scripts/gateway.conf.example`을 `/etc/homevpn-gateway/gateway.conf`(root, 0600)로 복사해 채운다. 스크립트는 `/usr/local/lib/homevpn-gateway/gateway.sh`(root, 0755)에 둔다(유닛이 이 경로를 쓴다). `BLOCKED_DESTINATIONS`에 `<공인 IPv4>/32`를 빼먹고 자리표시자를 그대로 두면 nft 문법 오류로 전달을 켜기 전에 멈춘다.
- **4.5 올리기 → [실서버 실행 확인]**: 처음 올릴 때는 SSH가 끊길 때를 대비해 자동 `down`을 먼저 예약한다.
  ```
  sudo systemd-run --unit=homevpn-gateway-failsafe --on-active=5min \
    /usr/local/lib/homevpn-gateway/gateway.sh down /etc/homevpn-gateway/gateway.conf
  sudo /usr/local/lib/homevpn-gateway/gateway.sh up /etc/homevpn-gateway/gateway.conf
  # 새 터미널에서 SSH가 되는지 확인한 뒤
  sudo systemctl stop homevpn-gateway-failsafe.timer
  ```
  SSH가 돌아오지 않으면 5분을 기다리거나 Lightsail 브라우저 SSH에서 `gateway.sh down`. 확인 명령에 `nft list table inet homevpn_gateway`의 차단 대역 규칙 `counter`(터널에서 막힌 패킷 수)를 더한다.
- **4.6 되돌리기**: 유닛을 쓰면 `sudo systemctl disable --now homevpn-gateway`가 `down`을 부른다. 서버에서 모두 지우려면
  ```
  sudo systemctl disable --now homevpn-gateway
  sudo rm /etc/systemd/system/homevpn-gateway.service && sudo systemctl daemon-reload
  sudo rm -r /usr/local/lib/homevpn-gateway /var/lib/homevpn-gateway
  sudo rm -r /etc/homevpn-gateway        # 게이트웨이 키도 지워진다. 다시 만들면 모든 기기 설정을 바꿔야 한다
  sudo apt-get remove -y python3-pyroute2
  ```
- **4.7 재부팅 뒤 유지 → [실서버 실행 확인: 재부팅 1회]**:
  ```
  sudo install -m 644 scripts/homevpn-gateway.service /etc/systemd/system/
  sudo systemctl daemon-reload
  sudo systemctl enable --now homevpn-gateway
  ```
  oneshot 유닛이 부팅 때 `gateway.sh up`, 멈출 때 `down`을 부른다. 필터 → 터널 → `ip_forward` 순서는 스크립트 안에서 지키고, 부팅 기본값이 `ip_forward=0`이라 유닛 전에는 전달이 없다. `up`이 중간에 실패하면 유닛은 failed로 남고 `ip_forward`는 켜지지 않는다(닫힌 쪽). 그때 남은 wg0·nft 표는 `ExecStop`이 돌지 않으므로 원인을 고친 뒤 `systemctl restart homevpn-gateway`로 정리된다. `nftables.service`를 재시작하면 유닛도 따라 다시 올라간다(`PartOf`). 손으로 `nft flush ruleset`을 했으면 필터만 사라지고 wg0와 `ip_forward=1`이 남으므로 바로 `systemctl restart homevpn-gateway`를 부른다.
- **9장 폐기 절차(서울 출구)**: 제어 서버에서 기기를 폐기해도 게이트웨이의 `PEERS`는 바뀌지 않는다(자동화하지 않았다). 서울 출구에서도 막으려면 `/etc/homevpn-gateway/gateway.conf`의 `PEERS`에서 그 기기의 공개키 항목을 지우고 `sudo systemctl restart homevpn-gateway`. 인터페이스를 다시 만들어 남은 피어만 두므로 폐기한 기기의 핸드셰이크는 거부되고, 다른 기기는 잠깐 끊겼다가 다시 붙는다. 실서버에서 확인했다(위 "게이트웨이 스크립트"의 폐기).

### 실제 기기 시험 전에 남은 일

- 위 "실제 호스트 적용 전에 남은 일"(DHCP 예외, DNS 관리자 연동, 재부팅 뒤 정리 등)은 그대로 남아 있다.
- 시험용 클라이언트 피어를 실제 기기 키로 바꾼다. 실제 기기에서 키를 만들고 공개키만 `PEERS`에 넣는다.
- 송신 IP 확인 서비스: `checkip.amazonaws.com`은 주소가 여럿이고 바뀐다(실행마다 다른 주소를 받았다). 설정에 IPv4 하나를 고정하면 언젠가 연결되지 않아 BLOCKED가 된다. 평문이라 위조 가능성도 그대로다. 게이트웨이나 별도 서버에 확인 엔드포인트를 둘지 정해야 한다.
- 터널 IPv6 전달 차단은 여전히 코드로만 확인했다.
- "게이트웨이 제한" 항목에서 `real_exit.sh`는 연결이 안 되는 것만 본다. 게이트웨이 nft가 막았다는 근거는 서버 카운터를 손으로 읽은 것이다.

## 되돌리는 방법

- 코드: 이 PR의 병합 커밋을 되돌리면 된다(`git revert -m 1 <병합 커밋>`). 이 작업은 Target PC 호스트의 경로, DNS, 방화벽을 바꾸지 않았다. Target PC에 남은 것은 `~/VPN-app-m1`, `~/.cargo`, `~/.rustup`(Rust), `.lab/results/`뿐이다.
- 클라이언트를 실제 호스트에 쓴 뒤: `homevpn disconnect`. 앱이 동작하지 않으면 README의 "잠겼을 때의 복구 절차".
- 게이트웨이: `scripts/gateway.sh down <설정 파일>`.
