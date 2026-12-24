# M5 Windows 클라이언트: 설계와 진행 기록

기준일: 2026-12-22. 첫 목표는 M1과 같은 기능의 Windows판이다. `homevpn connect <출구>`, `status --json`, `disconnect`로 서울 서버 출구에 연결한다. 집 모드, Tauri UI, 설치 프로그램은 이번 범위가 아니다.

표기: **[확인]** 공식 문서·소스·실행으로 확인함, **[추정]** 확인하지 않음.

## 지금 상태 (2026-12-24)

W2(차단)와 W3(터널)의 실행 검증을 가상 머신에서 마쳤다. `connect`, `status`, `disconnect`로 서울 출구를 쓸 수 있다. 같은 날 집 출구 직접 연결도 가상 머신과 격리 실험망에서 확인했다(아래 "집 출구"). 2026-12-23~24에는 실제 Windows 노트북에서 인터넷을 거쳐 두 출구에 연결했다(아래 "실제 Windows 노트북"). 서비스와 화면(W4 이후)은 없다.

## 확정된 결정 (사용자, 2026-12-22)

| 항목 | 결정 |
|---|---|
| 터널 | WireGuardNT(`wireguard.dll`)를 직접 쓴다. 공식 WireGuard 앱과 embeddable `tunnel.dll`은 쓰지 않는다 |
| 차단(누수 방지) | WFP(Windows Filtering Platform) 영구 필터. 프로세스가 죽어도, 재부팅 뒤에도 차단이 남는다. `disconnect`가 앱의 provider에 속한 필터만 지운다 |
| 차단 예외 | 앱 프로세스가 게이트웨이로 보내는 WireGuard UDP, 루프백, 터널 인터페이스의 IPv4, 터널 DNS(53), DHCPv4·DHCPv6, NDP |
| 연결 중 내부망 | 차단한다. 사설 대역은 연결 중에 닿지 않는다 |
| 프로세스 구조 | 관리자 권한의 상주 프로세스가 어댑터를 쥐고, CLI가 명령한다. 처음 결정은 이름 있는 파이프였으나, 전할 명령이 해제 하나뿐이라 W3에서는 관리자만 여는 이벤트로 구현했다. Windows 서비스 등록은 W4에서 한다 |
| 첫 시험 환경 | 이 PC 안의 Oracle VirtualBox 가상 머신. 이 PC의 방화벽·경로·DNS를 바꾸는 실행은 하지 않는다 |
| 추가 승인 | `windows-sys` 0.101, `wireguard.dll` 1.1(수정 없이 함께 배포), `windows-service` 0.8.1(W4). 이 밖의 추가는 다시 승인받는다 |

## 설계 요약

### 터널: WireGuardNT

- 배포본: `wireguard-nt-1.1.zip`(download.wireguard.com). 소스는 GPLv2다. zip 안의 서명된 `wireguard.dll`은 별도 라이선스로, `wireguard.h`의 API만 쓰는 소프트웨어와 함께라면 수정하지 않은 채 재배포할 수 있다 **[확인]**.
- 키는 `WireGuardSetConfiguration`으로 드라이버에 넘긴다. 개인키 파일은 `%ProgramData%\HomeVPN`에 SYSTEM과 Administrators만 읽을 수 있게 둔다.
- 피어별 `LastHandshake`를 읽을 수 있다 **[확인]**. M1의 "핸드셰이크 → 터널 응답 → 송신 IP" 검증 순서를 그대로 쓴다.
- `WireGuardCloseAdapter`는 `WireGuardCreateAdapter`로 만든 어댑터를 제거하고, 소켓은 어댑터 상태를 up으로 바꾼 프로세스의 소유다 **[확인]**. 그래서 어댑터를 쥘 상주 프로세스가 필요하다. 프로세스가 비정상으로 끝났을 때 어댑터가 어떻게 되는지는 문서에 없다. 시험에서는 어댑터가 사라졌다.
- 경로 루프: WireGuardNT가 경로표를 감시해 자기 자신으로 되돌아가지 않는 경로로 보낸다(`IP_PKTINFO`) **[확인: wireguard-windows `docs/netquirk.md`]**. 그래서 Linux의 게이트웨이 주소 규칙(31999)에 해당하는 항목은 두지 않는다.
- 라이브러리 바인딩: `wireguard-nt` 크레이트(0.5.0, 마지막 릴리스 2024-08, `windows-sys` 0.59 중복)는 쓰지 않는다. `wireguard.h`에서 필요한 함수만 `windows-sys`로 직접 불러 쓴다. 암호화는 드라이버가 한다.
- `wireguard.dll`은 저장소에 커밋하지 않는다. DLL을 쓰는 PR에서 스크립트가 공식 URL에서 zip을 받아, 아래의 고정 sha256과 서명자(WireGuard LLC)를 확인한 뒤 실행 파일 옆에 둔다.

### 차단: WFP 영구 필터

- Windows 방화벽 규칙으로는 "이것 말고 전부 차단"을 표현하기 어려워 WFP를 직접 쓴다.
- 공식 앱의 차단은 dynamic 세션이라(`FWPM_SESSION_FLAG_DYNAMIC`) 프로세스가 끝나면 사라진다 **[확인: wireguard-windows `tunnel/firewall/blocker.go`]**. 요구사항(죽어도 차단 유지)에 맞지 않는다.
- 앱 전용 provider·sublayer GUID 아래 `FWPM_FILTER_FLAG_PERSISTENT` 필터를 둔다. 영구 필터는 BFE를 멈췄다 다시 시작해도, 재부팅 뒤에도 남는다 **[확인: Microsoft Learn]**.
- 재부팅 직후 BFE가 뜨기 전까지는 영구 필터가 적용되지 않는다. 처음에는 이 공백을 감수하기로 했으나, 시험에서 실제로 평문이 나가 부팅용(`BOOTTIME`) 필터를 따로 두어 막았다(아래 "부팅 초기 누수").
- 허용 규칙의 모양은 공식 앱을 따른다: 서비스 자신, 루프백, 터널 인터페이스, DHCP, NDP, 지정 DNS. 나머지 IPv4·IPv6는 모두 차단한다.

### 경로와 DNS

- 터널 인터페이스에 `0.0.0.0/1`, `128.0.0.0/1`을 둔다.
- DNS는 터널 어댑터에만 `SetInterfaceDnsSettings`(Windows 10 Build 19041 이상 **[확인]**)로 넣는다. 다른 어댑터로 가는 DNS와 스마트 다중 홈 이름 확인은 WFP의 53번 포트 차단이 막는다. 다른 어댑터의 DNS 설정을 바꾸지 않으므로 Linux의 resolv.conf처럼 원본을 저장했다 되돌릴 일이 없다.
- IPv6는 터널에 싣지 않고 WFP로 전부 차단한다.

### 권한과 상태

- 어댑터 생성, WFP, 경로 변경에는 관리자 권한이 필요하다.
- 설정, 상태, 키는 `%ProgramData%\HomeVPN`에 둔다.
- `disconnect`는 상주 프로세스 없이도 앱의 provider 필터를 지울 수 있게 한다(손 복구 경로).

## 코드 구조 (W1에서 반영)

- `client/src/platform/linux.rs`(이전 `net.rs`)와 `client/src/platform/windows.rs`를 `#[cfg_attr(..., path = ...)] mod net;`으로 고른다. 모듈 이름이 `net`으로 남아 `ice.rs`, `peer.rs`의 `crate::net` 호출을 고치지 않는다.
- 상태 파일을 쓰는 부분(0700 디렉터리, 0600 파일, fsync)은 `std::os::unix`를 쓰므로 `platform/linux.rs`의 `write_private_durable`로 옮겼다.
- `plan.rs`의 nft 차단표와 Linux 상수(`INTERFACE`, `FWMARK`, `NFT_TABLE`, 규칙 우선순위)는 `cfg(target_os = "linux")`로 가렸다. 내용과 위치는 그대로다.
- 집 직접 연결 모듈(`ice`, `peer`, `control`)과 그 의존성(`bytes`, `libc`, `rtc-*`, `rustls`, `sansio`, `wireguard-uapi`)은 Linux에서만 빌드한다. 모듈 선언과 `Cargo.toml`만 바꿨고 모듈 내용은 그대로다. `Cargo.lock`은 바뀌지 않았다.
- W1의 Windows 빌드는 `connect`, `status`, `disconnect`(와 `peer`)에서 시스템을 바꾸지 않고 "아직 지원하지 않음"으로 종료 코드 2를 냈다. W2에서 이 막음을 없앴다.
- 앞으로 Windows 시스템 적용 코드는 `platform/windows/` 아래에 둔다(터널, 방화벽, 경로, DNS). OS 호출은 `platform/` 밖에 두지 않는다.

### W1 검증 (2026-12-22)

| 기기 | 명령 | 결과 |
|---|---|---|
| 이 PC | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` | 통과. 단위 테스트 8개(Linux 전용인 차단표 테스트는 빠짐) |
| 이 PC | 빌드한 실행 파일로 `connect seoul`, `disconnect`, `status --json`, `peer` | 모두 "아직 지원하지 않음", 종료 코드 2 |
| Target PC | `make client-check` | 통과. 단위 테스트 15개 |
| Target PC | `make test` | 38개 통과 |
| Target PC | `make lab-exit`, `make lab-exit-blocked` | 53개, 37개 모두 통과. 호스트 기본 경로와 DNS 변경 없음 |
| Target PC | `make lab-rust` | fixed, control 3회, blocked 모두 합격 |

## W2: WFP 차단표와 disconnect

상태: 가상 머신에서 실행 검증을 마쳤다(아래 "실행 검증 결과"). 실제 PC에서는 실행하지 않았다.

### 동작

- `connect <출구>`: 상태 파일에 CONNECTING을 쓴 뒤 차단표를 건다. W2 단독으로는 터널이 없어 BLOCKED(종료 코드 1, 차단표 유지)로 끝났다(W3에서 터널을 더함). 다른 출구로 넘어가지 않는다. 차단표를 걸지 못하면(관리자 권한 없음 등) 보호되지 않음(종료 코드 2).
- `disconnect`: 앱의 필터, sublayer, provider와 상태 파일을 지운다. 없어도 성공하고, 반복해도 안전하다.
- `status`: 차단 필터가 실제로 있는지(`killswitch_active`)를 WFP에서 확인한다.

### 차단표 (`client/src/platform/windows/rules.rs`)

| 순서 | 계층(ALE) | 동작 | 조건 |
|---|---|---|---|
| 0~3 | 나가는 연결·들어오는 연결 × IPv4·IPv6 | 차단(가중치 0) | 없음(전부) |
| 4~7 | 같은 네 계층 | 허용 | 루프백 |
| 8 | IPv4 나가는 | 허용 | UDP, 로컬 68, 원격 67, 원격 255.255.255.255(DHCPv4) |
| 9 | IPv4 들어오는 | 허용 | UDP, 로컬 68, 원격 67 |
| 10 | IPv6 나가는 | 허용 | UDP, 로컬 546, 원격 547, 원격 ff02::1:2(DHCPv6) |
| 11 | IPv6 들어오는 | 허용 | UDP, 로컬 546, 원격 547, 원격 fe80::/10 |
| 12 | IPv6 나가는 | 허용 | ICMPv6 유형 133, 135, 136, 원격 ff02::/16 또는 fe80::/10(NDP) |
| 13 | IPv6 들어오는 | 허용 | ICMPv6 유형 134, 135, 136, 137, 원격 fe80::/10(NDP) |
| 14 | IPv4 나가는 | 허용 | 이 실행 파일, UDP, 게이트웨이 주소, 게이트웨이 포트 |

- 같은 종류의 조건은 하나만 맞으면 되고(OR), 종류가 다르면 모두 맞아야 한다(AND). DHCP와 NDP는 원격 주소를 링크 안으로 묶어 인터넷으로 나가지 못하게 한다. 서버로 직접 보내는 DHCPv4 갱신은 막히고, Windows는 브로드캐스트로 다시 받는다 **[추정]**.
- 허용은 모두 가중치 10이고, 앱 전용 sublayer(가중치 최대) 안에 있다. 다른 sublayer의 차단은 그대로 효력이 있다(WFP는 차단을 우선한다).
- 0~7번(전체 차단과 루프백 허용)은 부팅용(`BOOTTIME`) 필터로도 넣는다(키 번호 32~39). BFE가 뜨기 전에는 DHCP와 NDP도 막는다. 근거와 시험은 아래 "부팅 초기 누수".
- 터널 어댑터가 생기면(W3) 그 어댑터로 나가는 IPv4를 허용하는 규칙 하나를 더한다(키 번호 63). DNS는 이 규칙으로 터널 안으로만 나간다. 이 필터만 연결 프로세스의 dynamic 세션에 두어, 프로세스가 끝나거나 죽으면 BFE가 지운다. 어댑터 번호(LUID)를 나중에 다른 어댑터가 받아도 허용이 남아 있지 않다.
- provider, sublayer, 필터 키가 고정돼 있다. 필터 키는 기준 GUID의 마지막 바이트에 순서 번호를 넣는다. 지울 때는 0~63번 키를 모두 시도한다. 차단표가 있는지는 0~3번과 32~35번(영구용과 부팅용 차단 필터)으로 확인한다.
- 이전 차단표 삭제와 새 차단표 추가를 한 트랜잭션으로 해서, 다시 걸 때도 차단에 빈틈이 없다.

### 손 복구

`homevpn disconnect`가 안 될 때 관리자 PowerShell에서:

```
powershell -ExecutionPolicy Bypass -File scripts\windows-unblock.ps1 [-StateDir <state_dir>]
```

돌고 있는 homevpn을 먼저 끝낸 뒤, 앱과 같은 키로 필터, sublayer, provider만 지운다. 키가 같은지는 `wfp.rs`의 단위 시험이 확인한다. 가상 머신에서 차단 중과 연결 중에 실행해 확인했다.

### 알려진 사항

- 차단한 채 부팅하면 부팅용 필터가 IPv6 라우터 요청도 막는다. 그래서 차단한 채 부팅한 뒤 `disconnect`하면 IPv6 주소, 경로, DNS는 다음 주기적 라우터 광고 때 돌아온다. 누수는 아니다. 시험한 NAT의 광고 간격은 6~7분이었고, 실제 공유기의 간격은 다를 수 있다. IPv6만 있는 망에서는 그때까지 인터넷이 안 될 수 있다. 그런 망은 시험하지 않았다. 바로 되돌리려면 관리자 PowerShell에서 바깥 어댑터를 껐다 켠다(`Restart-NetAdapter -Name <어댑터 이름>`). 가상 머신에서 두 번 확인했고 2~4초 만에 IPv6까지 기준과 같아졌다(`lab/windows/ipv6.ps1`).
- 연결 중에 BFE가 재시작되면 dynamic 세션의 터널 허용이 사라지고, 앱은 다시 넣지 않는다. 차단은 남아 막히는 쪽으로 실패할 것으로 본다 **[추정: 코드로 봄, 시험 안 함]**. `disconnect` 뒤 다시 `connect`한다.
- **WSL2와 Hyper-V 게스트(Windows Sandbox 등), 인터넷 연결 공유로 거쳐 가는 트래픽은 보호를 확인하지 못했다.** 앱의 필터는 이 PC의 연결(ALE 계층)만 보므로 이런 트래픽은 막지 못할 수 있다.
- `status`는 상태 파일이 있을 때만 차단표를 확인한다. 상태 파일이 없는데 필터가 남은 경우(복구 스크립트에 `-StateDir`만 준 경우 등)에는 DISCONNECTED로 보이지만 네트워크는 막혀 있다. `disconnect`가 지운다.
- 차단표 확인은 엔진을 열 수 없으면(관리자 권한 없음) 없는 것으로 본다. 틀려도 "보호되지 않음" 쪽으로 틀린다.
- 다른 프로그램이 앱의 sublayer에 필터를 넣으면 sublayer를 지울 수 없어 `disconnect`와 복구 스크립트가 실패한다(차단은 유지). 그런 프로그램이 있을 가능성은 낮다.

### 가상 머신에서 할 실행 검증

1. 연결 전 기준을 기록한다: `netsh wfp show filters`의 HomeVPN 항목 수(0), 기본 경로, DNS, 바깥으로의 HTTP·DNS·ping.
2. 일반 권한으로 `connect`: 종료 코드 2, 보호되지 않음, 필터 없음.
3. 관리자 권한으로 `connect seoul`: 종료 코드 1, BLOCKED. 조회되는 필터 19개(넣는 것은 부팅용을 더해 23개). HTTP, DNS, ping, IPv6가 막힘. pktmon으로 바깥 NIC에서 게이트웨이 UDP·DHCP·NDP 말고 나가는 것이 없음. 게이트웨이 UDP는 이 단계에서 보낼 주체가 없으므로, 허용 규칙은 W3에서 확인한다.
4. `connect`를 다시: 필터 19개 그대로(겹치지 않음).
5. `connect` 도중 강제 종료, 재부팅: 차단 유지(`status`의 `killswitch_active`가 true, 평문 막힘).
6. `disconnect`: 필터 0개, 기준과 같음. 다시 `disconnect`: 종료 코드 0.
7. 다른 프로그램의 필터를 하나 만든 뒤 `disconnect`·복구 스크립트: 그 필터는 남음.
8. 복구 스크립트로 3~5의 상태에서 기준으로 돌아옴.
9. DHCP 갱신(`ipconfig /renew`)이 차단 중에도 됨.
10. 로컬 68번에 묶은 소켓으로 바깥 주소의 67번에 보내면 막힘(DHCP 허용이 인터넷으로 새지 않음).
11. `connect` 전에 맺은 TCP 연결과 ping이 `connect` 직후 끊김(ALE 재인가).
12. 판정 방법 확인: 차단표를 지운 상태에서 같은 시도를 하면 pktmon이 그 패킷을 잡는지(누수를 잡아낼 수 있는지).

## W3: 터널, 경로, DNS, 검증, 연결 유지 프로세스

상태: 가상 머신에서 실행 검증을 마쳤다(아래 "실행 검증 결과"). 실제 PC에서는 실행하지 않았다.

### 연결 흐름 (`homevpn connect <출구>`, 관리자 권한)

1. 관리자 그룹을 경계로 한 private namespace를 만들어 소유권을 얻고, 그 안에 해제 요청용 이벤트를 만든다.
   - 이미 있으면 다른 homevpn이 연결 중이거나, 터널을 유지하거나, 해제하는 중이다. 아무것도 바꾸지 않고 거부한다(종료 코드 2).
   - 소유권은 프로세스가 끝날 때 놓인다. 일반 권한 프로세스는 이 이름을 먼저 만들 수 없다.
2. 상태 파일에 CONNECTING을 쓴다.
3. 차단표(W2)를 건다.
4. 개인키 파일을 읽는다.
5. WireGuardNT 어댑터 `HomeVPN`(고정 GUID)을 만들고 피어를 설정한다: 게이트웨이 하나, 0.0.0.0/0, keepalive 25초.
6. dynamic 세션으로 터널 어댑터로 나가는 IPv4를 허용한다.
7. 어댑터를 올린다.
8. 어댑터에 주소, MTU 1420, 지표 5, DNS를 넣는다.
9. 어댑터에 0.0.0.0/1, 128.0.0.0/1 경로를 넣는다.
10. 검증은 Linux와 같은 코드다: 핸드셰이크 → 터널 내부 ping → 송신 IP.
    - 검증 도중 disconnect가 오면 상태를 쓰지 않고 터널을 놓은 뒤 끝난다(종료 코드 1). 정리는 disconnect가 한다.
11. 결과
    - 통과: CONNECTED. 프로세스는 끝나지 않고 터널을 유지한다.
    - 실패: 어댑터를 놓고(주소, 경로, DNS도 함께 사라짐) 차단표를 남긴 채 BLOCKED. 종료 코드 1.

### 해제와 조회

- `disconnect`(관리자): 이벤트로 connect 프로세스에 알리고 그 프로세스가 끝날 때까지 기다린다(최대 연결 제한 시간 + 10초). 그 프로세스는 어댑터를 놓고 끝난다. 그 뒤 소유권을 넘겨받아, 새 connect를 막은 채 차단표와 상태 파일을 지운다. 연결 프로세스가 끝나지 않으면 차단표를 남기고 실패한다.
- `status`: CONNECTED이면 이름으로 연 어댑터에서 핸드셰이크를 읽고 터널 ping을 한다. 연결 프로세스가 없으면 `wireguard.dll`을 부르지 않고 "연결 프로세스 없음"으로 알린다.
- 연결 프로세스를 Ctrl+C나 강제 종료로 끝내면 비정상 종료와 같다. 터널은 사라지고 차단표는 남는다(평문 없음). `disconnect`로 정리한다.

### 설계 메모

- Windows는 DNS를 터널 어댑터에만 넣는다. 다른 어댑터로 가는 DNS는 차단표가 막는다. 그래서 Linux의 resolv.conf 처리(원본 저장, 되돌리기, 다른 설정 감지)는 Linux에서만 빌드한다.
- 게이트웨이 주소의 예외 경로는 두지 않는다. WireGuardNT가 자기 패킷이 터널로 되돌아가지 않는 경로를 고른다 **[확인: 설계 조사 때 본 WireGuardNT 자료, 가상 머신에서 연결됨]**.
- 송신 IP 확인(`egress.rs`)은 표준 라이브러리만 써서 두 플랫폼이 같이 쓴다. `platform/linux.rs`에서 옮겼고 내용은 같다.
- `wireguard.dll`은 실행 파일 옆에서 전체 경로로 불러온다. 받는 방법: `scripts\fetch-wireguard-nt.ps1 -Destination <homevpn.exe 폴더>`. zip의 sha256과 WireGuard LLC 서명을 확인하고, 라이선스 파일도 함께 둔다.
- 구조체 배치는 `wireguard.h`와 같은지 단위 시험이 크기와 위치로 확인한다.

### 알려진 사항 (W3 리뷰)

- 물리 어댑터에 다른 DNS 서버(공유기, 공용 DNS)가 설정돼 있으면 Windows가 그쪽에도 질의를 보낸다. 그 질의는 /1 경로를 따라 터널 안으로 나가므로 평문 누수는 아니다. 다만 출구 DNS가 아닌 리졸버가 질의를 받는다. 터널 규칙에서 53번을 출구 DNS로만 묶는 차단은 VM 검증 뒤에 판단한다.
- `wireguard.dll`은 실행 파일 옆에서 관리자 권한으로 불러온다. 일반 사용자가 쓸 수 있는 폴더에 두면 DLL을 바꿔 관리자 권한을 얻을 수 있다. 관리자만 쓸 수 있는 폴더(예: Program Files)에 둔다. 서비스로 옮기는 W4에서 설치 위치를 정한다.

### 가상 머신에서 할 실행 검증 (W2 항목에 더해)

1. `connect seoul`
   - CONNECTED.
   - 확인 서버가 본 출발지가 서울 서버의 송신 IP.
   - DNS 질의가 터널로만 감(pktmon, 바깥 NIC에서 53번 없음).
   - 바깥 NIC에는 게이트웨이 UDP 51820, DHCP, NDP만 보임.
   - IPv6 막힘.
2. 게이트웨이 키나 기대 송신 IP가 틀린 출구
   - BLOCKED. 어댑터가 사라짐. 평문 없음.
3. 게이트웨이 UDP를 막은 상태
   - 제한 시간 안에 BLOCKED.
4. 연결 중 다른 창에서
   - `status --json`이 CONNECTED.
   - 두 번째 `connect`는 거부됨.
   - 검증 도중(핸드셰이크 전)에 `disconnect`: connect가 CONNECTED를 쓰지 않고 끝나고, 그 뒤 기준과 같음.
5. `disconnect`
   - 연결 프로세스가 끝남.
   - 어댑터, 경로, DNS, 필터가 없음.
   - 기준과 같음.
6. 연결 프로세스 강제 종료
   - 어댑터가 실제로 사라지는지(문서에 없음).
   - 차단 유지.
   - 그 뒤 `disconnect`로 기준과 같음.
7. 차단표의 게이트웨이 허용(앱 ID 조건)이 커널 소켓인 WireGuardNT의 패킷에도 맞는지. 맞지 않으면 핸드셰이크 시간 초과로 드러난다.
8. 터널을 거친 실제 전달 확인(출구 설정의 `reach_check`. 이 시험 때는 선택 항목이었고 2026-12-23에 필수가 됐다). Windows도 같은 verify()를 지난다. 넣었을 때 "전달 확인" 로그 뒤 CONNECTED, 닿지 않는 주소면 BLOCKED, 빼면 "전달 확인 생략" 로그인지 본다.
9. 연결 중 재부팅
   - 터널은 없고 차단 유지.
   - `status`가 보호 상태를 맞게 보고.
   - `disconnect`로 복구.

## 실행 검증 결과 (2026-12-22~23)

### 환경과 방법

- Windows 11 Home 26300 가상 머신(VirtualBox 7.2.24, EFI, TPM 2.0, 보안 부팅, NAT). 게스트에 HomeVPN 말고 다른 VPN은 없다. 화면 끄기와 절전은 껐다. 출구는 실제 서울 게이트웨이다.
- 스크립트는 `lab/windows/`에 있다. 게스트의 SYSTEM 예약 작업 `HomeVPN-Test-Runner`가 읽기 전용 공유 폴더의 스크립트를 차례로 돌린다. 재부팅을 거치는 시험도 로그인 없이 이어진다. 시험이 모두 끝나면 지운다.
- 누수는 두 곳에서 본다. 게스트의 pktmon은 필요한 구간만, 호스트의 VirtualBox nictrace는 전원을 켠 순간부터 바깥 NIC를 지나는 모든 패킷을 담는다. `judge_capture.py`가 분류하며, 나간 패킷이 하나도 없는 캡처는 통과가 아니라 판정 불가로 센다.
- 최종 빌드(커밋 `9e35a6e`, 실행 파일 sha256 앞 16자리 `7a0353ce3500a3c4`)의 시험은 모두 가상 CPU 1개로 했다(아래 "한계"). 리뷰를 반영할 때마다 새 빌드로 부팅, W2, W3을 처음부터 다시 했고, 아래 수치는 따로 적지 않으면 최종 빌드의 것이다.
- 캡처의 판정 모드: 차단만 건 캡처는 `--no-tunnel`(WireGuard도 누수로 셈), 터널을 쓴 캡처는 `--tunnel`(WireGuard가 있어야 함). 게이트웨이 UDP를 막은 캡처와 호스트 캡처는 모드 없이 판정했다.

### 부팅 초기 누수 (High, 수정함)

- **증상**: 영구 필터만 있던 빌드에서, 차단한 채 재부팅하면 네트워크가 올라온 뒤 약 1~5초 동안 DNS, HTTP(응답까지 받음), LLMNR, NetBIOS, IGMP, MLD가 평문으로 나갔다. CPU 4개에서 2회, 1개에서 3회, 확인한 부팅마다 나왔다. 게스트 안의 캡처는 시작이 늦어 이것을 보지 못했고, 호스트 캡처로 찾았다.
- **원인**: 영구 필터는 BFE가 초기화를 마쳐야 적용된다. BFE 프로세스가 23:37:08.746에 시작했고 마지막 누수는 23:37:09.895였다. 그 뒤로는 없었다.
- **근거** **[확인: Microsoft Learn]**
  - `FWPM_FILTER0`: `PERSISTENT`와 `BOOTTIME`은 한 필터에 함께 줄 수 없다. 그래서 두 벌을 넣는다.
  - `FwpmFilterAdd0`, Object Management: 부팅용 필터는 TCP/IP 드라이버가 시작할 때 들어가고 BFE 초기화가 끝나면 빠진다.
  - Basic Operation: 한 provider에 부팅용과 영구 필터가 다 있으면 넘어가는 사이에 둘 다 없는 순간이 없다.
  - 부팅용 필터에 쓸 수 있는 계층이나 조건의 제한은 문서에서 찾지 못했다. 그래서 조건이 없는 차단과 루프백 허용만 넣었다.
- **수정 뒤**: 차단을 유지한 부팅 5회(재시작 2회, 종료 뒤 켜기 3회)에서 첫 패킷부터 나간 것은 ARP, DHCPv4, DHCPv6뿐이다. 부팅용에서 영구 필터로 넘어가는 순간도 들어 있다. 5회 모두 차단 중에 DHCP로 주소를 받았다. 수정한 뒤의 빌드 세 개로 각각 5회 했고 결과가 같다.
- **삭제**: `disconnect`나 복구 스크립트 뒤에는 BFE에 저장된 필터가 영구용, 부팅용 모두 0개다. `disconnect` 뒤 재부팅하면 BFE가 뜨기 전부터 평소처럼 패킷이 나가고 HTTP, DNS, ping이 된다.
- 필터 수: 넣는 것은 영구 15개와 부팅용 8개다. `netsh wfp show filters`에는 19개가 보인다(부팅용 차단 4개가 나오지 않는다. 이유는 미확인). 연결 중에는 터널 허용이 더해져 20개다.

### W2 (위 12개 항목)

최종 빌드에서 1~12번 모두 통과했다(확인 항목 실패 0).

"기준과 같음" 비교는 라우터 광고로 생기는 IPv6 주소, 경로, DNS의 차이만 참고로 두고, IPv4 차이나 HomeVPN이 남긴 것은 실패로 센다. 재부팅 뒤 이 IPv6 차이가 5개 있었고, 314초 뒤 라우터 광고를 받자 IPv6까지 기준과 완전히 같아졌다. 일부러 남긴 IPv4 경로를 이 비교가 실패로 잡는 것도 확인했다. 그 전 빌드에서는 이 차이까지 실패로 세어 비교 7건이 실패했다.

- 3번: 차단 중 바깥 NIC로 나간 것은 DHCP 1개와 NDP 4개뿐이다. 차단하지 않은 대조 캡처에는 TCP, DNS, ping, IPv6 TCP, 67번 포트 패킷이 모두 잡혔다(12번).
- 5번: `connect` 도중 강제 종료와 재부팅 뒤에도 차단 유지.
- 9번: 차단 중 `ipconfig /renew`가 되고 임대 시각이 바뀜.
- 10번: 막혀도 보내기 호출은 성공으로 끝난다. 이유는 미확인이고, 막혔는지는 캡처로 판정했다.
- IPv6: 게스트에 IPv6 인터넷이 없어 응답 여부로는 판정할 수 없다. 대조에서는 IPv6 TCP가 바깥 NIC로 나갔고, 차단 중에는 나가지 않았다.

### W3 (위 9개 항목)

최종 빌드에서 1~9번 모두 통과했다(확인 항목 실패 0, "기준과 같음"은 차이 없음).

- 1, 7번: 연결 중 바깥 NIC로 나간 것은 게이트웨이의 WireGuard UDP 63개뿐이다. 바깥 서버가 본 출발지는 서버의 송신 IP다. 앱 ID 조건은 WireGuardNT의 패킷에도 맞는다.
- 2, 3, 8번: 틀린 키, 틀린 송신 IP, 막힌 UDP, 닿지 않는 `reach_check`가 각각 그 이유로 BLOCKED가 됐다. 어댑터와 터널 허용은 사라지고 차단은 남았다.
- 6번: 보내는 중에 연결 프로세스를 강제로 끝내도 바깥 NIC로 나간 평문이 없다. 어댑터와 터널 허용은 사라지고 차단은 남았다.
- 9번: 연결한 채 재부팅한 뒤 터널과 터널 허용은 없고 차단은 유지됐다. `status`는 "연결 프로세스 없음"으로 알렸다.
- 연결 중 복구 스크립트: 연결 프로세스가 끝나고 필터가 0개가 됐다.
- `reach_check` 필수화 뒤(2026-12-23, `lab/windows/reach.ps1`, 실패 0): 이 항목이 없거나 게이트웨이 자신의 주소인 설정은 `connect`가 종료 코드 2로 거부했고 필터는 0개였다. 연결 중이거나 차단된 채로도 이 항목이 없는 설정의 `status`와 `disconnect`가 됐다. 바깥 NIC 캡처는 이때 하지 않았다.

차단이 걸리는 순간: ping과 UDP를 계속 보내는 중에 `connect`를 5회 했다. "차단표 적용" 로그를 읽은 뒤에 보낸 패킷은 0개다. 그 뒤에도 계속 보내려 한 것을 확인했다. 필터가 실제로 들어간 시각과 로그를 읽은 시각 사이는 구분하지 못한다.

### 리뷰에서 나온 경합과 방해

| 시험 | 이전 빌드(대조) | 최종 빌드 |
|---|---|---|
| `disconnect`를 여러 시점에 멈춰 세우고 그동안 `connect`(100회) | 상태 파일은 없는데 차단은 남은 경우 9회(앞선 실행), 1회(최종 실행) | 두 실행 모두 0회. `connect` 거부는 40회, 37회 |
| 일반 권한 프로세스가 이벤트 이름을 먼저 만들어 쥠 | `connect`가 거부됨 | `connect`, `disconnect` 모두 정상. 관리자 경계의 이름은 만들지 못함(접근 거부) |

이전 빌드의 어긋남도 드물게 나오므로, 새 빌드의 0회는 경합이 없다는 증명이 아니라 소유권 구조를 뒷받침하는 결과로 본다. 해제 요청용 이벤트의 권한은 SYSTEM과 관리자만, 모두 전체 권한인 것을 읽어 확인했다.

경합 시험은 네 번 고쳐서야 대조가 재현됐다. 처음 60회에서 최종 빌드도 38회 어긋난 것으로 나왔는데, BFE가 레지스트리에 몇 초 늦게 쓰는 것을 필터가 없는 것으로 잘못 센 것이다. 필터 엔진에 묻는 방식으로 바꿔 확인했다.

### Linux 회귀 (2026-12-23, 커밋 `9e35a6e`, main 4c2215f 포함, Target PC)

시작 전 부하 0.01(4코어), 다른 빌드 없음. `make test` 57개, `make client-check` 단위 테스트 26개, `lab-fixed`, `lab-direct`, `lab-blocked`, `lab-control`, `lab-rust`, `lab-exit`(54), `lab-exit-blocked`(48), `lab-home`(36), `lab-home-blocked`(30), `lab-agent`(회마다 70), `lab-stun` 모두 통과. 호스트 기본 경로와 DNS는 바뀌지 않았다. 성능 측정(`lab-measure`, `lab-measure-rust`)은 돌리지 않았다.

### 로그인한 사용자로 한 시험 (2026-12-23)

사용자가 게스트에 로그인한 뒤, 같은 실행 파일로 했다.

- 일반 권한(`user.ps1`): `connect`와 차단 중의 `disconnect`가 "관리자 권한 필요"로 거부되고(종료 코드 2) 필터는 그대로였다. 개인키를 읽거나 프로그램 폴더에 쓸 수 없었다.
- 관리자 PowerShell(`admin.ps1`, SYSTEM 쪽은 `system.ps1`): 16개 항목 모두 통과. 기본 설정 경로로 `connect`, `status`, 두 번째 `connect` 거부, `disconnect`를 했다. SYSTEM이 띄운 연결을 관리자가 해제하는 것과 그 반대도 된다. 해제할 때마다 기준과 차이가 없었다.
  - 그 뒤 리뷰에서 실패를 통과로 셀 수 있는 곳을 고치고 확인을 더 엄격하게 했다(21개 항목). 고친 스크립트는 SYSTEM으로만 돌렸고, 관리자 계정인지 보는 항목 말고 모두 통과했다. 연결 프로세스를 해제 전에 죽인 경우와 도중에 멈춘 경우를 실패로 잡는 것도 확인했다. 관리자 창에서는 다시 돌리지 않았다.
- 앞선 두 번은 1건씩 실패했고 모두 시험 스크립트 문제였다: homevpn의 UTF-8 출력을 콘솔 기본값 CP949로 읽은 것, 이미 끝난 연결 프로세스가 목록에 잠깐 남은 것을 돌고 있다고 센 것. 한 번 쓴 스크립트(저장소에 없음)로 6회 재 보니 연결 프로세스는 `disconnect`가 끝나기 43~104ms 전에 끝나 있었다.
- 처음 연결할 때 Windows 방화벽의 허용 확인 창이 떴다. 답하기 전에도 연결됐고, 생긴 수신 규칙은 허용이었다. 이것을 차단으로 바꿔도 연결, 통신, 해제가 됐다(SYSTEM으로 확인). "취소"를 눌렀을 때 생기는 상태는 따로 확인하지 않았다.

### 처음 실패한 것과 고친 이유

- 첫 W2에서 4건 실패했고 모두 시험 스크립트 문제였다: 종료 코드를 파일에 쓰는 문법, 보내기 결과로 막힘을 판정한 것(10번), 재부팅하면 바뀌는 IPv6 임시 주소를 비교한 것(2건).
- 첫 W3의 3번에서 숨은 어댑터 몇 개가 기준과 달랐다. 원인은 확인하지 못했고 그 뒤로는 나오지 않았다.
- 처음 판정기는 빈 캡처도 통과로 셌다. 고친 뒤 이전 캡처를 모두 다시 판정했다. 빈 캡처는 없었다. 틀린 키(2번)와 막힌 UDP(3번)의 이전 캡처는 차단을 걸기 전부터 찍어 평문이 섞여 있었으므로 통과에서 빼고, 차단을 건 뒤부터 다시 찍었다.
- pktmon의 시각은 시스템 시계와 0.1초 넘게 어긋날 때가 있어, 차단이 걸리는 순간의 비교에는 패킷에 넣은 시각(QPC)을 썼다. 그 전에 나온 두 건(W2의 ping 1개, 틀린 키 시험의 IPv6 TCP)은 차단 전에 나간 것으로 **[추정]**한다.
- 실행 파일이 C 런타임 DLL이 없는 Windows에서 시작되지 않아 정적으로 링크했다(`client/.cargo/config.toml`).

### 한계

- **CPU 2개 이상에서는 최종 빌드를 확인하지 못했다.** CPU 4개와 2개로 돌리는 동안 가상 머신이 6회 멈췄다(4개에서 4회, 2개에서 2회). 재시작 중이나 부팅 직후였고, 2개일 때는 두 번 모두 가상 머신의 펌웨어 단계였다. 이전 빌드에서도 멈췄다. 원인은 확인하지 못했다. 1개에서는 멈추지 않았다.
- 연결한 채 종료하고 켠 뒤 `status`가 2분 넘게 끝나지 않은 일이 한 번 있었다. 같은 순서를 5회 되풀이했지만 이전 빌드(0.6~2.2초)와 최종 직전 빌드(0.2초) 모두 재현되지 않았다. 원인은 미확정이다. 연결 프로세스가 없으면 시간 제한 없는 `wireguard.dll` 호출을 하지 않게 했지만, 그것이 원인이었다고는 말할 수 없다.
- 부팅, 누수, 재부팅 시험은 SYSTEM 예약 작업으로만 했다. 로그인한 관리자 창에서는 연결과 해제만 확인했다. `connect`는 스크립트가 숨은 창으로 띄웠다. 창에서 직접 실행했을 때의 한글 표시, Ctrl+C, 창 닫기는 확인하지 않았다.
- 다른 VPN이 함께 있는 환경은 시험하지 않았다. 실제 Windows PC, Wi-Fi, IPv6가 되는 회선은 이 시험 뒤에 노트북 한 대로 확인했다(아래 "실제 Windows 노트북").
- 앱은 설정 폴더의 권한을 검사하지 않는다. 만드는 방법은 [usage.md](usage.md#windows-클라이언트)에 적었다.
- `status`가 상태를 다시 쓰는 순간 `disconnect`가 상태 파일을 지우면 파일이 되살아날 수 있다(Linux에도 있던 경합). 다시 `disconnect`하면 지워진다.

## 집 출구: 설계와 결과 (2026-12-23)

목표는 Windows에서 `homevpn connect <집 이름> --path direct`, `status`, `disconnect`가 Linux와 같은 뜻으로 동작하는 것이다. 실패하면 다른 출구로 넘기지 않고 차단한다. 아래에서 [실행]은 가상 머신에서 확인한 것, [문서]는 Microsoft Learn에서 읽은 것, 표시가 없는 것은 구현한 설계다. 시험 결과는 아래 "실행 검증"에 있다.

### 빌드

rtc-ice, rtc-stun, rtc-shared, rustls(ring), bytes, sansio를 Windows 대상에 넣어 release와 시험 빌드가 됐다. `Cargo.lock`은 바뀌지 않았다.

### 바깥 소켓이 터널로 되돌아가지 않게

- ICE UDP 소켓은 NIC 주소마다 하나씩 그 주소에 바인드하고(Linux와 같음), 그 NIC의 `IP_UNICAST_IF`도 지정한다. 바인드만으로도 나가지만, 약한 호스트 송신이 켜진 PC에서는 바인드만으로 보장되지 않을 수 있어 둘 다 쓴다.
- [실행] 터널 경로(/1 두 개)가 있을 때 UDP와 TCP를 하나씩 보냈다. 설정이 없으면 둘 다 터널로, 바인드만·`IP_UNICAST_IF`만·둘 다 쓰면 모두 바깥 NIC로 나갔다. 이 가상 머신은 약한 호스트 송신이 꺼져 있다.
- [문서] `IP_UNICAST_IF`는 IPv4를 내보낼 인터페이스를 정한다. 값은 네트워크 바이트 순서의 인터페이스 번호다. 바인드와의 관계는 적혀 있지 않다.
- 제어 서버 TCP와 STUN은 터널을 만들기 전에만 쓴다. 따로 지정하지 않는다.
- WireGuardNT의 상대는 루프백 소켓이다. [실행] 차단표가 있고 터널 경로가 있는 상태에서 핸드셰이크 시작이 루프백으로 4번 왔다(약 5초 간격). 시험용 중계(루프백 ↔ NIC에 바인드한 소켓 ↔ 서울 게이트웨이)로 핸드셰이크, 터널 응답, 송신 IP까지 통과해 CONNECTED가 됐다. 차단표를 켠 채로도 같은 중계가 CONNECTED가 되어 루프백 응답 방향이 막히지 않는 것을 확인했다.

### 단계별 WFP 허용

영구 필터에는 제어 서버, STUN, 상대 주소를 넣지 않는다. 단계별 허용은 연결 프로세스의 dynamic 세션에 두고 한 트랜잭션으로 바꾼다. 차단은 늘 그대로라 바꾸는 동안 빈틈이 없고, 프로세스가 죽거나 재부팅하면 허용만 사라진다.

| 단계 | 영구 | dynamic (모두 이 실행 파일, 나가는 IPv4) |
|---|---|---|
| 1. 후보 모으기, 세션 | 전체 차단, 루프백, DHCP, NDP (14개, 부팅용 8개) | 제어 서버 TCP 주소:포트, STUN UDP 주소:포트 |
| 2. 연결성 검사 | 같음 | 1단계 + 상대 후보 주소의 UDP |
| 3. 상대를 고른 뒤 | 같음 | 고른 상대 UDP 주소:포트 하나 |
| 4. 터널 | 같음 | 3단계 + 터널 어댑터 허용(지금과 같음) |
| 실패, Ctrl+C, 강제 종료, 재부팅 | 같음 | 없음 |

- 후보 주소는 필터 하나에 원격 주소 조건 여러 개로 넣는다(같은 종류의 조건은 OR). 제어 서버의 후보 상한이 32개여도 필터는 하나다. dynamic 키는 60~62, 터널은 63이라 `MAX_FILTERS` 64와 복구 스크립트는 바꾸지 않는다.
- Linux와 다른 점: 3단계에서 제어 서버 허용도 뺀다. 연결 뒤에는 제어 서버를 부르지 않는다.
- 들어오는 쪽(ALE accept) 허용은 더하지 않는다. 이쪽이 먼저 보낸 흐름의 응답은 다시 묻지 않고 통과한다([문서] ALE stateful filtering). 그래서 상대가 알리지 않은 주소나 포트에서 먼저 오는 검사는 받지 못한다. Windows 방화벽의 기본 설정도 이런 수신을 막는다. 상대 쪽 NAT가 목적지마다 포트를 바꾸면 Linux에서는 되고 Windows에서는 안 될 수 있다.
- 단계를 바꾸는 트랜잭션이 실패하면 앞 단계의 허용도 거두고 BLOCKED로 끝난다. 다른 프로그램이 WFP 트랜잭션을 쥐고 있으면 5초만 기다린다. 다만 그 프로그램이 놓을 때까지 연결 프로세스가 끝나지 않는다. dynamic 세션을 닫는 데도 같은 잠금이 필요해서로 보인다(추정). 그동안에는 앞 단계의 허용(제어 서버와 STUN, 이 실행 파일만)이 남아 있을 수 있다.
- 서울 출구의 차단표는 바꾸지 않는다.

### 연결 프로세스의 종료

| 경우 | 동작 |
|---|---|
| `disconnect` | 지금의 이벤트를 쓴다. ICE와 전달 루프가 200ms 안에 본다(제어 서버 요청 중이면 그 요청이 끝난 뒤). 상태를 쓰지 않고 끝난다. disconnect는 프로세스가 끝난 뒤에 정리한다 |
| Ctrl+C, Ctrl+Break | `SetConsoleCtrlHandler`로 받아 터널을 내리고 BLOCKED로 적는다(Linux와 같음) |
| 창 닫기, 로그오프, 종료 | 같은 정리를 시작하고 처리기에서 기다린다. [문서] 약 5초가 지나면 Windows가 프로세스를 끝낸다 |
| 강제 종료 | 터널과 허용은 사라지고 차단은 남는다. 상태 파일은 그대로지만 status가 연결 프로세스가 없다고 보고 BLOCKED로 알린다 |

- 상태 파일: 상태를 읽기 전에 소유권(private namespace)을 얻고 프로세스가 끝날 때까지 쥔다. 그래서 connect와 disconnect가 동시에 쓰지 않는다. pid 파일은 쓰지 않는다.
- Linux와 다른 점: 이미 연결된 상태에서 다시 connect하면 Linux는 "이미 연결됨"으로 0을 돌려주고, Windows는 서울 출구처럼 거부한다. 끝나지 않는 프로세스를 disconnect가 강제로 끝내지도 않는다. 차단을 남기고 실패한다.

### 코드 구조

`home.rs`, `ice.rs`, `control.rs`를 함께 쓰고 OS 호출은 `platform/` 아래로 옮긴다: 소켓 묶기, 읽기 기다리기(`poll`/`WSAPoll`), NIC 주소 목록, 단계별 허용, WireGuard 수신 포트, 소유권, 종료 신호. Windows의 UDP 소켓은 `SIO_UDP_CONNRESET`을 꺼서 ICMP 응답이 수신 오류로 나오지 않게 한다. 새 크레이트는 없고 `windows-sys`의 콘솔 기능만 켠다.

### 실행 검증 (2026-12-23, 가상 머신)

집 쪽(제어 서버, STUN, Home Agent)은 Linux PC의 격리된 네임스페이스에 두고(`lab/windows/home_lab.py`) 가상 머신은 VirtualBox NAT로 나갔다. **인터넷을 거친 연결이 아니다**(인터넷을 거친 결과는 아래 "실제 Windows 노트북"). 스크립트는 `lab/windows/home-a.ps1`~`home-d.ps1`이다.

| 시험 | 결과 |
|---|---|
| 연결 | 3~5초에 직접 경로로 CONNECTED. 송신 IP와 DNS가 집 쪽. 바깥 허용은 고른 상대 하나, 연결 뒤 고르지 않은 후보와 제어 서버로 나간 패킷 0 |
| 두 번째 connect | 거부, 종료 코드 2, 지금 연결 유지 |
| 제어 서버 불통, UDP 막힘, 다른 공개키, 전달 실패 | 모두 BLOCKED, 평문 막힘 |
| 도중 disconnect, 연결 뒤 disconnect | 경로, DNS, 어댑터, 필터가 기준과 같음 |
| 서울 차단이 남은 상태에서 집으로 연결 | 서울 게이트웨이 허용이 넘어오지 않음(상태 파일만 지운 경우 포함) |
| 강제 종료 | 약 1.1초 안에 허용이 사라지고 차단은 남음. 해제 없이 다시 연결됨 |
| Ctrl+C | 신호 뒤 3.3초, 4.2초에 정리하고 BLOCKED(2회) |
| 창 닫기 | 스스로 정리하고 끝난 회차와, 5초 제한에 걸려 Windows가 끝낸 회차가 모두 있었다. 두 경우 모두 허용은 사라지고 차단은 남고 `status`는 BLOCKED |
| 연결 중 경로가 끊김, NIC가 꺼짐 | 약 30초에 BLOCKED. 그동안 평문 0 |
| NIC가 둘 | 소켓마다 자기 NIC와 자기 주소로만 나감. 쓰던 NIC를 끄면 다른 NIC로 옮기지 않고 BLOCKED. `disconnect` 뒤에는 둘째 NIC로 인터넷이 됨 |
| 단계 전환 실패(WFP 트랜잭션을 다른 프로그램이 쥠) | BLOCKED(위의 설명) |
| 연결 중 복구 스크립트 | 연결 프로세스와 필터가 없어지고 기준과 같음 |
| 연결한 채 재부팅 | 재부팅 뒤 BLOCKED, 평문 막힘, 해제 없이 다시 연결됨. 호스트에서 전원이 꺼졌다 켜지는 동안까지 잡은 캡처 110초에서 허용 밖 패킷 0 |
| 연결 중 기기 폐기 | 약 32초에 BLOCKED, 다시 connect하면 제어 서버가 403으로 거부 |

- 바깥 NIC 캡처는 모두 `judge_capture.py --allow`로 판정했다. 허용에서 상대를 빼면 같은 캡처를 누수로 세는 것도 확인했다.
- 서울 출구의 W2, W3(차단이 걸리는 순간 5회 포함)를 새 빌드로 다시 해 실패 0이었다. 부팅용 필터 시험(`boot.ps1`)은 다시 하지 않았다.
- Linux: `make client-check`, `make test`, lab 전체가 통과했다. 그 전의 실행에서 `lab-rust`의 제어 서버 실험이 한 번 "제어 서버 로그에 주소·키 없음"으로 실패했다. 그 회차의 로그가 남지 않아 **원인을 모른다.** 그 뒤 120회 넘게 반복했지만 다시 나오지 않았다. 다음에는 걸린 줄이 결과 파일에 남는다. 반복하다가 90회 중 1회 나온 다른 실패는 판정기의 문제였다: 인증과 세션 조회 사이에 폐기되면 `session_expired`로 거부되는데 실패로 셌다.

### 알려진 사항 (집 출구)

- 들어오는 허용이 없어서, 집 쪽 NAT가 목적지마다 포트를 바꾸면 Linux에서는 되는 연결이 안 될 수 있다. 막는 쪽으로 실패한다. 시험하지 않았다.
- 다른 프로그램이 WFP 트랜잭션을 5초 넘게 쥐고 있으면 `status`가 차단 필터를 읽지 못해 "차단표가 없어 보호되지 않음"으로 알린다. 실제 차단은 그대로다(가상 머신에서 확인). 서울 출구도 같다.
- 후보를 모으는 동안과 제어 서버 요청 중에는 Ctrl+C와 `disconnect`가 늦게 반영된다. STUN 답이 없는 NIC마다 최대 1.5초다(코드로 확인, Linux도 같음).
- 가상 머신에서 확인하지 못한 것: CPU 2개 이상, 약한 호스트 송신이 켜진 PC.

## 실제 Windows 노트북 (2026-12-23~24)

노트북 한 대에서 인터넷을 거쳐 실제 서울 서버와 실제 집 PC에 연결했다. **패킷 캡처는 하지 않았다.** 차단은 웹 요청(IPv4, IPv6)과 이름 풀이가 되는지로만 보았으므로 가상 머신 시험보다 약한 확인이다.

| 시험 | 회선 | 횟수 | 결과 |
|---|---|---|---|
| 서울 출구 연결과 해제 | 집 Wi-Fi | 1 | 약 3초에 CONNECTED. 밖에서 본 주소가 서울 서버로 바뀜. 해제 뒤 경로, DNS, 어댑터가 연결 전과 같음 |
| 집 출구 연결 | 휴대폰 핫스팟 | 3 | 7초, 4초, 2초에 CONNECTED. 모두 중계 없는 직접 경로. 뒤의 두 번은 `homevpn.exe`의 인바운드 방화벽 규칙을 차단으로 둔 상태였고, 마지막은 집 PC를 재부팅한 뒤였다. 첫 번째와 마지막에서 밖에서 본 주소가 집 공인 주소로 바뀌고, IPv6가 막히고, 해제 뒤 연결 전과 같음을 확인했다 |
| 연결 프로세스 강제 종료(집 출구) | 휴대폰 핫스팟 | 1 | 약 40초 동안 5번 확인해 모두 IPv4, 이름 풀이, IPv6가 막힘. 상태는 BLOCKED. `disconnect` 뒤 인터넷이 돌아옴 |
| 연결한 채 네트워크 전환(서울 출구) | 집 Wi-Fi에서 핫스팟으로 | 1 | 약 2분 37초 동안 86번 확인해 모두 서울 서버 주소, IPv6 막힘. 끝난 뒤 CONNECTED. 서버에 남은 마지막 접속 위치가 통신사 주소라 핫스팟에서도 터널이 살아 있었다. 바꾼 시각은 기록에 없다 |
| 연결한 채 재부팅(서울 출구) | 집 Wi-Fi | 1 | Wi-Fi가 붙은 뒤 연결하기 전에 IPv4와 이름 풀이가 막혀 있었고 `BLOCKED`, `killswitch_active: true`. 해제 뒤 직접 연결과 이름 풀이가 돌아옴 |

- 재부팅은 두 번 했다. 첫 번째는 연결하기 전의 상태를 기록하지 않아, 인터넷이 안 된 것이 차단 때문인지 Wi-Fi가 아직 붙지 않은 것인지 가릴 수 없다. 표의 결과는 다시 한 시험이다.
- 재부팅 뒤 `disconnect` 없이 다시 연결한 것은 약 1초에 CONNECTED가 됐다(1회).
- 재부팅 시험의 회선은 IPv6가 원래 되지 않아 IPv6 차단은 가릴 수 없었다. 핫스팟에서는 되던 IPv6가 연결 중 막혔다가 해제 뒤 돌아왔다.
- 연결 시험 중 Windows 방화벽 알림이 한 번 떴고, `homevpn.exe`의 인바운드 허용 규칙이 생겨 있었다. 차단으로 바꾼 뒤에도 집 출구에 두 번 연결됐으므로 허용은 필요 없다. 알림이 뜨지 않게 하는 처리는 아직 없다.
- 강제 종료 시험에서 해제한 뒤의 비교에 숨은 어댑터 하나가 사라진 차이가 있었다. HomeVPN의 어댑터가 아니고, 차단 중 비교에서는 같았다. Wi-Fi Direct 가상 어댑터로 **[추정]**하며 원인은 확인하지 못했다.
- 재부팅 재시험에서 해제한 직후(같은 초)에 주소 확인 사이트 요청 하나가 실패했다. 직접 연결과 이름 풀이는 됐다. 일시적인 실패로 **[추정]**하며 원인은 확인하지 못했다.

확인하지 못한 것:

- 바깥으로 나간 패킷(캡처하지 않음).
- 집 출구로 연결한 채 하는 네트워크 전환과 재부팅.
- 전환과 재부팅 시험에서 해제한 뒤 네트워크 설정이 연결 전과 같은지(연결 전 상태를 저장하지 않음).
- 장시간 유지, 처리량, 다른 통신사, 다른 노트북.

## PR 나누기

| PR | 내용 | 완료 기준 | 실행 시험 위치 |
|---|---|---|---|
| W1 | 플랫폼 분리. 동작 변화 없음 | Target PC에서 `make client-check`, `make test`, `make lab-exit`, `make lab-exit-blocked`, `make lab-rust`. 이 PC에서 `cargo fmt --check`, `cargo clippy`, `cargo test` | Target PC, 이 PC(빌드만) |
| W2 | WFP 차단표와 `disconnect`(빈 허용 목록) | 차단·해제·반복·강제 종료 뒤 차단 유지, 앱 필터만 삭제 | 가상 머신 |
| W3 | 터널·경로·DNS·검증, 상주 프로세스와 해제 이벤트 | `connect`, `status --json`, BLOCKED 처리, 송신 IP 검증 | 가상 머신 |
| W4 | 서비스 등록·해제, 재부팅 복구, 손 복구 스크립트, pktmon 누수 시험 | 재부팅·비정상 종료 뒤 복구, 바깥 NIC 캡처에서 누수 없음 | 가상 머신 |

## 확인한 것 (2026-12-22)

### 이 PC (읽기 전용 조사와 승인된 설치)

| 항목 | 결과 |
|---|---|
| OS | Windows 11 Home 26300, 64비트 |
| 가상화 | VBS와 메모리 무결성(HVCI)이 동작 중이라 Windows 하이퍼바이저가 켜져 있음. Windows Hypervisor Platform 기능은 꺼져 있음. Hyper-V와 Windows Sandbox는 Home에서 쓸 수 없음 **[확인: Microsoft Learn]** |
| 시험 조건의 한계 | IPv6 경로가 없어 IPv6 통신은 이 PC에서 확인할 수 없음 |
| Rust | rustup으로 stable-x86_64-pc-windows-msvc 설치(사용자 승인). rustc 1.100.1(Target PC와 같음). rustup-init은 서명이 없어 공식 sha256과 대조한 뒤 실행 |
| Build Tools | VS Build Tools 2022의 C++ 워크로드(`--includeRecommended`, Windows SDK 10.0.26100 포함) 설치(사용자 승인). |
| 빌드 | `cargo build`, `cargo test` 동작 확인. 빌드 산출물은 `CARGO_TARGET_DIR`로 저장소 밖에 둔다 |

### wireguard-nt 1.1

내려받아 서명만 확인했고 로드하지 않았다. 공식 체크섬은 공개돼 있지 않다.

| 파일 | 크기 | sha256 | 서명 |
|---|---|---|---|
| `wireguard-nt-1.1.zip` | 1,372,955 | `DCEB30A9BC4BE48CCE0F74160FC88A585A2C2627366E8F846FC6658F9038DACE` | - |
| `bin/amd64/wireguard.dll` | 1,352,800 | `B1B85E072C45D81358BE29D94C599DC76652F912BE8C0F0A41E2D5D89A6461D3` | WireGuard LLC, 유효 |

arm64·x86 DLL도 WireGuard LLC 서명이 유효했다.

## VirtualBox 가상 머신 준비 (조사와 계획, 끝남)

### 조사 결과

- VirtualBox 7.2.24(2026-12-15). 설치 파일 `VirtualBox-7.2.24-175303-Win.exe` 178,092,640바이트, 공식 `SHA256SUMS`의 값은 `689ce8e01977ebbc083ff2b7ba330f827d96e4a2d571738ef7882edf2a454bb5` **[확인]**. 기본 패키지는 GPLv3. 확장 팩(PUEL)은 쓰지 않는다.
- 하이퍼바이저가 켜진 호스트에서는 Windows Hypervisor Platform 위에서 돌고, 성능이 크게 떨어질 수 있다 **[확인: VirtualBox 매뉴얼]**. 이 PC는 그 기능이 꺼져 있어 켜고 재부팅해야 한다. 메모리 무결성을 끄는 방법은 보안을 낮추므로 쓰지 않는다.
- 설치 기능 중 브리지(VBoxNetworkFlt), 호스트 전용(VBoxNetworkAdp), USB, Python은 고를 수 있다 **[확인]**. NAT만 쓰므로 빼서 이 PC의 네트워크 스택에 붙는 드라이버를 줄인다.
- NAT는 TCP·UDP를 통과시킨다 **[확인]**. UDP 51820이 실제로 나가는지는 설치 직후 확인한다.
- Windows 11 게스트: EFI, TPM, 보안 부팅 설정이 있다 **[확인]**. 템플릿이 TPM 2.0을 켜는지는 **[추정]**.
- 파일 옮기기: 공유 폴더(Guest Additions 필요) **[확인]**. 빌드 폴더를 읽기 전용으로 공유한다.
- 스냅샷: `VBoxManage snapshot <vm> take <이름>`, `restore <이름>` **[확인]**.
- pktmon: VM 게스트에 대한 제한은 문서에 없다 **[확인]**. 권한 요건, WFP가 버린 패킷이 캡처에 보이는지는 문서에 없다. 일부러 누수를 낸 대조 시험으로 판정 방법부터 확인한다.
- 게스트 ISO: 평가판 대신 일반 Windows 11 26H2 ISO를 썼다.

### 설치 순서

| 순서 | 담당 | 내용 | 예상 시간 |
|---|---|---|---|
| 1 | 세션 | VirtualBox 설치 파일을 받아 sha256 대조 | 5분 |
| 2 | 사용자 | 관리자 PowerShell에서 `Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform`, 재부팅(모든 세션이 끊긴다) | 10분 |
| 3 | 사용자 | VirtualBox 설치(관리자 승인). 브리지·호스트 전용·USB·Python 기능 끄기 | 10분 |
| 4 | 사용자 | 일반 Windows 11 ISO 내려받기, 공개 해시와 대조 | 내려받기 |
| 5 | 세션 | `VBoxManage`로 VM 생성: Windows 11 템플릿, EFI·TPM·보안 부팅, 메모리 8GB, vCPU 4, 디스크 64GB 동적, NAT | 5분 |
| 6 | 사용자 | 게스트에 Windows 설치(계정 입력 등) | 30~40분 |
| 7 | 세션 | Guest Additions, 읽기 전용 공유 폴더, 게스트에서 UDP 51820과 pktmon 확인, 스냅샷 `clean` | 15분 |

디스크는 약 30GB가 든다(VirtualBox 0.5GB, ISO 6~7GB **[추정]**, VM 20~25GB **[추정]**). 게스트 계정 비밀번호 같은 값은 저장소에 남기지 않는다.

## 출처

[확인] 표기의 근거다. 2026-12-22에 읽었다.

- WireGuardNT: `git.zx2c4.com/wireguard-nt`의 `README.md`, `api/wireguard.h`, `prebuilt-binaries-license.txt`, `download.wireguard.com/wireguard-nt/`
- 공식 앱 동작: `git.zx2c4.com/wireguard-windows`의 `docs/netquirk.md`, `tunnel/firewall/blocker.go`, `tunnel/firewall/helpers.go`
- WFP: Microsoft Learn "Object Management"(Windows Filtering Platform), `FWPM_FILTER0` 구조체 문서
- DNS: Microsoft Learn `SetInterfaceDnsSettings`(netioapi.h)
- Hyper-V, Windows Sandbox: Microsoft Learn "Install Hyper-V", "Windows Sandbox"
- pktmon: Microsoft Learn "Packet Monitor (Pktmon)", "pktmon syntax", "pktmon pcapng support"
- VirtualBox: `virtualbox.org/wiki/Downloads`, `wiki/Changelog`, `download.virtualbox.org/virtualbox/7.2.24/SHA256SUMS`, 매뉴얼 7.2(installation, networkingdetails, AdvancedTopics, guestadditions, create-vm)
- 평가판: `microsoft.com/evalcenter/evaluate-windows-11-enterprise`
- 크레이트: crates.io API(`wireguard-nt`, `windows-sys`, `windows-service`)
