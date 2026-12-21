# M1 결과: 서울 서버 출구(격리 실험망)

실행일: 2026-12-21. 아래 수치는 모두 이 날 Target PC의 격리 실험망에서 실제로 관측한 값이다. 실서버(AWS 서울 리전)와 실제 노트북에는 연결하지 않았다.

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
| 2. 차단표 | nft `table inet homevpn`, 출력 훅 `policy drop`. 허용: `lo`, `hv0`의 IPv4, fwmark 18518이 붙은 게이트웨이 UDP(WireGuard 소켓). 같은 이름의 표를 한 트랜잭션에서 지우고 다시 만든다 |
| 3. 터널 | `hv0`(커널 WireGuard). 개인키, fwmark 18518, 피어(게이트웨이 공개키, endpoint, 0.0.0.0/0, keepalive 25초) |
| 4. 정책 라우팅 | 경로표 18518에 `default dev hv0`. 규칙 31999 `to <게이트웨이> table main`, 32000 `table main suppress_prefixlength 0`, 32001 `not fwmark 18518 table 18518` |
| 5. DNS | 원본을 `state_dir/resolv.conf.original`에 처음 한 번만 저장한 뒤 `/etc/resolv.conf`를 제자리에 덮어쓴다. 첫 줄에 앱 표시를 둔다 |
| 6. 검증 | 핸드셰이크(피어 인증) → 터널 내부 ping(`tunnel_check_ip`) → 확인 서버가 본 송신 IP = `expected_egress_ip`. 모두 제한 시간(`connect_timeout_seconds`) 안 |
| 결과 | 통과하면 CONNECTED(종료 코드 0). 실패하면 BLOCKED(종료 코드 1): 터널을 내리고 차단표는 남긴다. 다른 출구로 넘기지 않는다 |

`disconnect`는 규칙 → 터널 → DNS → 차단표 → 상태 파일 순서로 지운다. 앞 단계가 실패하면 차단표를 남긴 채 멈추고, 다시 부르면 이어서 정리한다. 상태 파일이 없어도 앱이 만드는 항목(차단표, `hv0`, 규칙 32000·32001)은 지운다. `status`는 CONNECTED일 때 핸드셰이크와 터널 응답을 다시 확인해 마지막 확인 시각을 갱신하고, 실패하면 BLOCKED로 바꾼다(상주 서비스가 없으므로 조회 시점에 확인한다).

### 게이트웨이(`scripts/gateway.sh`)

실험망과 실서버가 같은 스크립트를 쓴다. 인터페이스 이름, 주소, 키, 피어, 차단 대역은 설정 파일에서 받는다. `up`은 반복 실행해도 같은 상태가 되고, `down`은 만든 인터페이스와 nft 표를 지우고 `ip_forward`를 처음 값으로 되돌린다.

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

### `make lab-exit` (39개 항목 모두 통과)

| 항목 | 관측 |
|---|---|
| 연결 전 | 확인 서버가 본 출발지 198.51.100.2. IPv6로 확인 서버에 닿음. ISP DNS 응답. eth0에 IPv6 주소를 붙였다 떼면 MLD 보고(ff02::16)가 나감 |
| connect seoul | 종료 코드 0, status CONNECTED, 경로 direct, 확인 시각 있음, 오류·RTT·지터·손실률·중계는 null |
| 송신 IP | 확인 서버가 본 출발지 203.0.113.10(게이트웨이) |
| DNS | 시스템 리졸버로 check.lab 응답. 공용 DNS가 받은 질의의 출발지는 203.0.113.10(터널을 지남), cli 주소에서 직접 온 질의 0개. ISP DNS 직접 질의는 막힘, 연결 중 ISP DNS가 받은 cli 질의 0개 |
| 터널 밖 차단 | IPv6 접속 막힘. 같은 대역(198.51.100.1) ping 막힘. 연결 중 eth0 주소 변경으로 생긴 MLD 보고도 나가지 않음 |
| 게이트웨이 제한 | 터널로 169.254.169.254, 172.16.0.1, 10.66.0.1:22 모두 막힘. 같은 곳에 게이트웨이 자신(앞의 둘)과 바깥(SSH 자리)에서는 닿음 |
| 바깥 인터페이스 캡처(연결 중) | 나간 패킷 22개 = 게이트웨이 WireGuard UDP 21개 + ARP 1개. 그 밖의 패킷 0개 |
| 반복 호출 | connect seoul 다시 호출: 종료 코드 0, 경로·규칙·nft·DNS 변화 없음. 연결 중 `connect backup`: 종료 코드 2로 거부, seoul CONNECTED 유지 |
| disconnect | 종료 코드 0, 연결 전과 같음(경로표 전부, v4·v6 규칙, 링크와 주소, nft 전체, resolv.conf). 기존 nft 표·blackhole 경로·규칙 보존. 두 번째 호출도 종료 코드 0, 같음. status DISCONNECTED. 출발지가 다시 198.51.100.2 |
| 강제 종료: 차단표 직후 | 남은 것: 차단표만(터널·규칙 없음, resolv.conf 그대로). 캡처: 나간 패킷 0개. 이후 disconnect로 연결 전과 같음 |
| 강제 종료: 정책 라우팅 중 | 남은 것: 차단표, 터널, 규칙 2개(31999, 32000). 캡처: 나간 패킷 0개. 이후 disconnect로 연결 전과 같음 |
| 강제 종료: 검증 중(게이트웨이 막음) | 남은 것: 차단표, 터널, 규칙 3개, resolv.conf 바뀜. 캡처: 게이트웨이 WireGuard UDP 1개, 그 밖의 패킷 0개. 이후 disconnect로 연결 전과 같음 |
| 손 복구 | CONNECTED 상태에서 README의 명령만으로 연결 전과 같음 |
| 게이트웨이 스크립트 | `up` 두 번 뒤 규칙 한 벌. `down` 뒤 wg0·nft 표 없음, ip_forward 처음 값(0) |
| 비밀값 | cli 로그, 상태 출력, 결과 파일, 상태 디렉터리에 개인키 문자열 없음 |

같은 판정을 3회 연속 돌려 3회 모두 통과했다(MLD 시험 추가 전, 당시 38개 항목). 캡처의 WireGuard 패킷 수는 회차마다 21~22개였다.

### `make lab-exit-blocked` (28개 항목 모두 통과)

| 경우 | connect 소요(제한 5초) | 종료 코드, 상태 | 오류 원인 | 캡처(바깥 인터페이스) |
|---|---|---|---|---|
| 게이트웨이 불가(isp에서 게이트웨이 UDP 51820 차단) | 5.090초 | 1, BLOCKED, 출구 seoul 유지 | 게이트웨이 핸드셰이크 시간 초과 | 2개: WireGuard UDP 1, ARP 1 |
| 틀린 게이트웨이 공개키 | 5.100초 | 1, BLOCKED, 출구 wrongkey 유지 | 게이트웨이 핸드셰이크 시간 초과 | 1개: WireGuard UDP 1 |
| 틀린 기대 송신 IP(203.0.113.99) | 0.085초 | 1, BLOCKED, 출구 wrongegress 유지 | 송신 IP 불일치: 확인 서버가 본 주소 203.0.113.10 | 10개: WireGuard UDP 9, ARP 1 |

세 경우 모두: BLOCKED 상태에서 `hv0`가 없음, 차단 중 시도(확인 서버 HTTP, DNS, ISP DNS 직접, IPv6, LAN ping)에서 확인 서버가 받은 cli 평문 접속 0개, 캡처에 게이트웨이 WireGuard UDP와 ARP 말고는 없음(없는 게이트웨이 203.0.113.20으로 간 패킷도 없음), 이후 `disconnect`로 연결 전과 같음. 핸드셰이크가 시도되지 않은 채 실패한 것이 아님을 보려고 게이트웨이 불가 경우에 WireGuard UDP가 실제로 나간 것도 판정에 넣었다.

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
| 로그·상태에 개인키, 토큰, 패킷 본문 없음 | 충족 | 실행(개인키 문자열 검색). 패킷 본문은 코드로 확인(캡처는 헤더 요약만 기록) |
| 잠겼을 때 손 복구 절차 | 충족 | 실행 |
| 게이트웨이 접근 제한(메타데이터, 사설망, 게이트웨이 SSH) | 충족 | 실행 |
| 게이트웨이의 터널 IPv6 전달 차단 | 코드로만 확인 | 클라이언트가 터널에 IPv6를 싣지 않아(차단표와 AllowedIPs가 IPv4만) 실험망에서 시험할 수 없었다 |
| `connected` 상태에서 게이트웨이가 죽으면 status가 BLOCKED로 바꿈 | 코드로만 확인 | 실행하지 않았다 |

## 설계 판단

- **정책 라우팅(wg-quick 방식).** 네임스페이스 분리 대신 fwmark와 경로표를 썼다. 실제 노트북에 그대로 쓸 수 있기 때문이다. fwmark·경로표 번호는 wg-quick 기본값(51820)과 겹치지 않게 18518로 했다. 다른 VPN이 같은 번호를 쓰면 충돌한다.
- **게이트웨이 주소 규칙(31999).** 처음 구현에서는 핸드셰이크는 됐지만 터널 응답이 없었다. cli의 eth0 `rp_filter`가 strict(1)라 게이트웨이에서 오는 WireGuard UDP의 역경로가 터널 경로표로 계산돼 버려졌다(`TcpExtIPReversePathFilter` 5). wg-quick은 sysctl(`src_valid_mark`)과 conntrack 표시로 푸는데, 호스트 sysctl을 바꾸지 않으려고 게이트웨이 주소만 main을 보게 했다. 그 결과 연결 중에는 게이트웨이 공인 주소의 WireGuard 외 포트(예: SSH)에 닿지 못한다(차단표가 막음).
- **BLOCKED에서는 터널을 내린다.** 송신 IP 검증에 실패한 터널로 트래픽이 나가면 안 되기 때문이다. 차단표는 남아 평문도 막힌다. 다시 `connect`하면 처음부터 올린다(RECOVERING은 M3).
- **DNS는 resolv.conf를 제자리에 덮어쓴다.** 원본은 바꾸기 전에 디스크에 먼저 남기고, 앱이 쓴 파일인지는 첫 줄 표시로 알아본다. 해제 때 그 사이 다른 프로그램이 바꿨으면 덮어쓰지 않는다. `/etc/resolv.conf`가 심볼릭 링크(systemd-resolved 등)면 바꾸지 않고 BLOCKED로 끝낸다.
- **상태 위치.** `state_dir`는 설정값이고 기본은 `/var/lib/homevpn`(재부팅 뒤에도 남는 디스크)이다. 재부팅하면 nft 표와 터널은 사라지지만 resolv.conf는 바뀐 채 남을 수 있는데, 원본과 상태가 디스크에 있으므로 `homevpn disconnect`가 되돌린다. 실험망은 `/run/hv/state`(tmpfs)를 쓴다. 재부팅 시험은 하지 않았다.
- **상주 서비스는 만들지 않았다.** 커널 WireGuard, 규칙, 차단표만으로 연결이 유지된다. 대가로 끊긴 터널은 `status`를 부를 때에야 BLOCKED로 바뀐다. 자동 감지와 재협상은 M3의 서비스에서 한다.
- **캡처는 표준 라이브러리 AF_PACKET으로 했다.** tcpdump는 사용자 네임스페이스에서 권한 내려놓기(initgroups)가 막혀 실행되지 않았다. 캡처는 나가는 패킷의 헤더 요약만 기록하고, 캡처가 정상 종료됐을 때만 누수 판정이 통과한다(처음 구현에서 tcpdump가 죽은 채 빈 결과가 "누수 없음"으로 읽힌 것을 고쳤다).
- **강제 종료 지점 맞추기.** 실험에서만 PATH 앞에 `ip` 대기 래퍼를 둬서 특정 `ip` 호출에서 멈춘 순간에 connect를 KILL한다. 앱 코드는 바꾸지 않았다.

## 실험에서 찾은 문제와 조치

구현 도중 실제로 재현됐고 고친 것만 적는다.

1. **rp_filter가 게이트웨이 응답을 버림.** 위 "게이트웨이 주소 규칙" 참고. 조치 뒤 터널 응답과 송신 IP 확인 통과.
2. **tcpdump가 사용자 네임스페이스에서 바로 종료됨.** `Couldn't change to 'root' uid=0 gid=0: Operation not permitted`. AF_PACKET 캡처로 바꾸고 캡처 정상 종료를 판정 조건에 넣었다.
3. **연결 중 캡처에 MLD 보고 1개.** 커널은 링크가 올라온 뒤 MLD 보고를 1초 간격으로 다시 보내는데, connect 직전에 시작한 캡처와 차단표 적용 사이에 섞였다. 실험망의 재전송 간격을 10ms로 줄인 뒤 3회 연속 0개. 차단표가 MLD를 막는다는 것은 연결 전·연결 중에 같은 조작(eth0 IPv6 주소 추가·삭제)을 해서 따로 확인했다.
4. **"연결 전" 기준을 링크가 올라오기 전에 찍음.** eth0가 NO-CARRIER이고 링크 로컬 주소가 없을 때 찍혀 해제 뒤 비교가 실패했다. 링크가 올라오고 주소가 붙을 때까지 기다린 뒤 찍는다.
5. **새 네임스페이스가 호스트의 `ip_forward=1`을 물려받음.** 게이트웨이 `down`이 되돌릴 값이 실서버(0)와 달라 실험 전에 0으로 맞춘다.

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
- 재부팅 뒤 정리: 상태와 resolv.conf 원본은 디스크(`/var/lib/homevpn`)에 남지만 부팅 때 자동으로 되돌리는 장치는 없다. 재부팅 뒤 차단표가 없어진 상태에서 resolv.conf만 바뀐 채 남으므로 사용자가 `homevpn disconnect`를 불러야 한다. 부팅 시 정리 또는 차단 유지 정책은 M3·M5의 서비스에서 정한다.
- 동시 실행 잠금이 없다. `connect`와 `disconnect`를 동시에 부르면 결과가 섞일 수 있다.
- 개인키 파일 권한 검사(0600, root 소유)를 하지 않는다. 키는 메모리에서 지우지(zeroize) 않는다.
- 송신 IP 확인은 평문 HTTP다. 터널 밖 구간(게이트웨이 → 확인 서버)에서 위조되면 틀린 출구를 CONNECTED로 볼 수 있다. 실서버에서는 확인 서버 위치와 TLS 여부를 정해야 한다.
- 게이트웨이: 설정의 영속화(재부팅 뒤 자동 `up`, systemd 등), 키 생성·보관 절차, Lightsail 방화벽과의 관계. 실서버에서 `gateway.sh up`·`down` 실행 시험.
- 연결 중에는 게이트웨이 공인 주소의 SSH에 터널 밖으로도 닿지 못한다(규칙 31999 + 차단표). 관리 접속은 VPN을 끈 상태에서 하거나 별도 경로가 필요하다.

## 되돌리는 방법

- 코드: 이 PR의 병합 커밋을 되돌리면 된다(`git revert -m 1 <병합 커밋>`). 이 작업은 Target PC 호스트의 경로, DNS, 방화벽을 바꾸지 않았다. Target PC에 남은 것은 `~/VPN-app-m1`, `~/.cargo`, `~/.rustup`(Rust), `.lab/results/`뿐이다.
- 클라이언트를 실제 호스트에 쓴 뒤: `homevpn disconnect`. 앱이 동작하지 않으면 README의 "잠겼을 때의 복구 절차".
- 게이트웨이: `scripts/gateway.sh down <설정 파일>`.
