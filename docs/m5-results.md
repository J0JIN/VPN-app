# M5 Windows 클라이언트: 설계와 진행 기록

기준일: 2026-12-22. 첫 목표는 M1과 같은 기능의 Windows판이다. `homevpn connect <출구>`, `status --json`, `disconnect`로 서울 서버 출구에 연결한다. 집 모드, Tauri UI, 설치 프로그램은 이번 범위가 아니다.

표기: **[확인]** 공식 문서·소스·실행으로 확인함, **[추정]** 확인하지 않음.

## 지금 상태와 재개 메모 (2026-12-22 저녁, 재부팅과 VM 생성 뒤)

- 브랜치 `windows-client`에 main(0176fab)을 병합했다. W2(WFP 차단표)와 W3(터널)는 코드와 단위 시험까지만 했다. 가상 머신 실행 검증 전이라 `main`에 병합하지 않았다. 이 PC에서 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`(21개) 통과.
- VM `homevpn-test`를 만들고 ISO로 부팅했다. Windows 설치는 사용자가 진행한다(아래 "VM 생성 결과").
- 받아 둔 파일은 `%USERPROFILE%\HomeVPN-tools`(OneDrive 밖)에 있다. sha256은 복사 뒤 다시 대조했다.

  | 파일 | sha256 |
  |---|---|
  | `VirtualBox-7.2.24-175303-Win.exe` | `689ce8e0…454bb5` |
  | `wireguard-nt-1.1.zip` | `DCEB30A9…38DACE` |
  | `wireguard-nt\wireguard.dll`(amd64)와 `LICENSE.txt` | DLL `B1B85E07…6461D3` |

- 세션 환경 변수: `CARGO_TARGET_DIR=%USERPROFILE%\cargo-target\windows-client`. 저장소 설정에는 넣지 않는다. Git Bash에서는 `export CARGO_TARGET_DIR="$HOME/cargo-target/windows-client"`, 그리고 `PATH`에 `$HOME/.cargo/bin`을 더한다.
- Target PC 주소와 계정은 저장소에 두지 않는다. 작업 폴더는 `~/VPN-app-windows-client`이다.
- 다음 일
  - 게스트에 Windows 설치가 끝나면 아래 "설치 순서"의 7단계부터 진행한다.
  - 그 뒤 "W2 가상 머신에서 할 실행 검증"(12개)과 "W3 가상 머신에서 할 실행 검증"(9개)을 돌린다.
  - 일괄 실행 스크립트는 VM의 어댑터 이름과 pktmon 출력을 본 뒤 첫 항목을 돌리며 만든다.

## 확정된 결정 (사용자, 2026-12-22)

| 항목 | 결정 |
|---|---|
| 터널 | WireGuardNT(`wireguard.dll`)를 직접 쓴다. 공식 WireGuard 앱과 embeddable `tunnel.dll`은 쓰지 않는다 |
| 차단(누수 방지) | WFP(Windows Filtering Platform) 영구 필터. 프로세스가 죽어도, 재부팅 뒤에도 차단이 남는다. `disconnect`가 앱의 provider에 속한 필터만 지운다 |
| 차단 예외 | 앱 프로세스가 게이트웨이로 보내는 WireGuard UDP, 루프백, 터널 인터페이스의 IPv4, 터널 DNS(53), DHCPv4·DHCPv6, NDP |
| 연결 중 내부망 | 차단한다. 집 PC SSH를 포함한 사설 대역은 연결 중에 닿지 않는다 |
| 프로세스 구조 | 관리자 권한의 상주 프로세스가 어댑터를 쥐고, CLI는 이름 있는 파이프로 명령한다. Windows 서비스 등록은 W4에서 한다 |
| 첫 시험 환경 | 이 PC 안의 Oracle VirtualBox 가상 머신. 이 PC의 방화벽·경로·DNS를 바꾸는 실행은 하지 않는다 |
| 추가 승인 | `windows-sys` 0.101, `wireguard.dll` 1.1(수정 없이 함께 배포), `windows-service` 0.8.1(W4). 이 밖의 추가는 다시 승인받는다 |

## 설계 요약

### 터널: WireGuardNT

- 배포본: `wireguard-nt-1.1.zip`(download.wireguard.com). 소스는 GPLv2다. zip 안의 서명된 `wireguard.dll`은 별도 라이선스로, `wireguard.h`의 API만 쓰는 소프트웨어와 함께라면 수정하지 않은 채 재배포할 수 있다 **[확인]**.
- 키는 `WireGuardSetConfiguration`으로 드라이버에 넘긴다. 개인키 파일은 `%ProgramData%\HomeVPN`에 SYSTEM과 Administrators만 읽을 수 있게 둔다.
- 피어별 `LastHandshake`를 읽을 수 있다 **[확인]**. M1의 "핸드셰이크 → 터널 응답 → 송신 IP" 검증 순서를 그대로 쓴다.
- `WireGuardCloseAdapter`는 `WireGuardCreateAdapter`로 만든 어댑터를 제거하고, 소켓은 어댑터 상태를 up으로 바꾼 프로세스의 소유다 **[확인]**. 그래서 어댑터를 쥘 상주 프로세스가 필요하다. 프로세스가 비정상으로 끝났을 때 어댑터가 어떻게 되는지는 문서에 없다. W2·W3 시험에서 확인한다.
- 경로 루프: WireGuardNT가 경로표를 감시해 자기 자신으로 되돌아가지 않는 경로로 보낸다(`IP_PKTINFO`) **[확인: wireguard-windows `docs/netquirk.md`]**. 그래서 Linux의 게이트웨이 주소 규칙(31999)에 해당하는 항목은 두지 않는다.
- 라이브러리 바인딩: `wireguard-nt` 크레이트(0.5.0, 마지막 릴리스 2024-08, `windows-sys` 0.59 중복)는 쓰지 않는다. `wireguard.h`에서 필요한 함수만 `windows-sys`로 직접 불러 쓴다. 암호화는 드라이버가 한다.
- `wireguard.dll`은 저장소에 커밋하지 않는다. DLL을 쓰는 PR에서 스크립트가 공식 URL에서 zip을 받아, 아래의 고정 sha256과 서명자(WireGuard LLC)를 확인한 뒤 실행 파일 옆에 둔다.

### 차단: WFP 영구 필터

- Windows 방화벽 규칙으로는 "이것 말고 전부 차단"을 표현하기 어려워 WFP를 직접 쓴다.
- 공식 앱의 차단은 dynamic 세션이라(`FWPM_SESSION_FLAG_DYNAMIC`) 프로세스가 끝나면 사라진다 **[확인: wireguard-windows `tunnel/firewall/blocker.go`]**. 요구사항(죽어도 차단 유지)에 맞지 않는다.
- 앱 전용 provider·sublayer GUID 아래 `FWPM_FILTER_FLAG_PERSISTENT` 필터를 둔다. 영구 필터는 BFE를 멈췄다 다시 시작해도, 재부팅 뒤에도 남는다 **[확인: Microsoft Learn]**.
- 재부팅 직후 BFE가 뜨기 전까지는 필터가 적용되지 않는 공백이 있다. 이 공백은 `BOOTTIME` 플래그로 막을 수 있지만, `PERSISTENT`와 함께 쓸 수 없다 **[확인]**. 그래서 이 공백은 감수한다 **[추정]**.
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
- W1의 Windows 빌드는 `connect`, `status`, `disconnect`(와 `peer`)에서 시스템을 바꾸지 않고 "아직 지원하지 않음"으로 종료 코드 2를 냈다. W2에서 이 막음을 없앴다(아래 W2).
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

### main(0176fab) 병합 뒤 회귀 (2026-12-22, Target PC)

시작 전 부하는 0.05(4코어)였고 다른 빌드는 없었다. lab은 작업 폴더 사본 셋에서 동시에 돌렸고, 도는 동안 부하는 0.17~0.84였다. 성능 측정(`lab-measure`, `lab-measure-rust`)은 돌리지 않았다.

| 명령 | 결과 |
|---|---|
| `make test`, `make client-check` | 57개, 단위 테스트 25개 통과 |
| `make lab-fixed`, `lab-direct`(3회), `lab-blocked`, `lab-control`(3회), `lab-rust` | 모두 합격 |
| `make lab-exit`, `lab-exit-blocked` | 54개, 48개 모두 통과 |
| `make lab-home`, `lab-home-blocked` | 36개, 30개 모두 통과 |
| `make lab-agent`(3회) | 매회 59개 모두 통과 |
| `make lab-stun` | `lab-rust`, `lab-agent`, `lab-home` 모두 통과 |

호스트 기본 경로와 DNS는 바뀌지 않았다.

## W2: WFP 차단표와 disconnect (코드와 단위 시험까지, 실행 검증 전)

상태: 이 PC에서 컴파일, clippy, 단위 시험만 했다. WFP 필터를 실제로 걸고 지우는 실행은 하지 않았다. 가상 머신에서 아래 실행 검증을 마치기 전에는 병합하지 않는다.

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
- 터널 어댑터가 생기면(W3) 그 어댑터로 나가는 IPv4를 허용하는 규칙 하나를 더한다. DNS는 이 규칙으로 터널 안으로만 나간다.
- provider, sublayer, 필터 키가 고정돼 있다. 필터 키는 기준 GUID의 마지막 바이트에 순서 번호를 넣는다. 지울 때는 0~63번 키를 모두 시도한다. 차단표가 있는지는 0~3번(차단 필터)으로 확인한다.
- 이전 차단표 삭제와 새 차단표 추가를 한 트랜잭션으로 해서, 다시 걸 때도 차단에 빈틈이 없다.

### 손 복구

`homevpn disconnect`가 안 될 때 관리자 PowerShell에서:

```
powershell -ExecutionPolicy Bypass -File scripts\windows-unblock.ps1 [-StateDir <state_dir>]
```

앱과 같은 키로 필터, sublayer, provider만 지운다. 키가 같은지는 `wfp.rs`의 단위 시험이 확인한다. 이 PC에서는 구문 분석과 내장 C# 컴파일만 확인했고 실행하지 않았다.

### 알려진 사항

- 재부팅 때 영구 필터는 BFE가 시작되며 다시 적용된다. 그 전(TCP/IP 시작~BFE 시작)의 짧은 구간은 앱 필터가 막지 못한다. `BOOTTIME` 필터는 `PERSISTENT`와 함께 쓸 수 없어 W4에서 따로 검토한다.
- `status`는 상태 파일이 있을 때만 차단표를 확인한다. 상태 파일이 없는데 필터가 남은 경우(복구 스크립트에 `-StateDir`만 준 경우 등)에는 DISCONNECTED로 보이지만 네트워크는 막혀 있다. `disconnect`가 지운다.
- 차단표 확인은 엔진을 열 수 없으면(관리자 권한 없음) 없는 것으로 본다. 틀려도 "보호되지 않음" 쪽으로 틀린다.
- 다른 프로그램이 앱의 sublayer에 필터를 넣으면 sublayer를 지울 수 없어 `disconnect`와 복구 스크립트가 실패한다(차단은 유지). 그런 프로그램이 있을 가능성은 낮다.

### 가상 머신에서 할 실행 검증

1. 연결 전 기준을 기록한다: `netsh wfp show filters`의 HomeVPN 항목 수(0), 기본 경로, DNS, 바깥으로의 HTTP·DNS·ping.
2. 일반 권한으로 `connect`: 종료 코드 2, 보호되지 않음, 필터 없음.
3. 관리자 권한으로 `connect seoul`: 종료 코드 1, BLOCKED. 필터 15개. HTTP, DNS, ping, IPv6가 막힘. pktmon으로 바깥 NIC에서 게이트웨이 UDP·DHCP·NDP 말고 나가는 것이 없음. 게이트웨이 UDP는 이 단계에서 보낼 주체가 없으므로, 허용 규칙은 W3에서 확인한다.
4. `connect`를 다시: 필터 15개 그대로(겹치지 않음).
5. `connect` 도중 강제 종료, 재부팅: 차단 유지(`status`의 `killswitch_active`가 true, 평문 막힘).
6. `disconnect`: 필터 0개, 기준과 같음. 다시 `disconnect`: 종료 코드 0.
7. 다른 프로그램의 필터를 하나 만든 뒤 `disconnect`·복구 스크립트: 그 필터는 남음.
8. 복구 스크립트로 3~5의 상태에서 기준으로 돌아옴.
9. DHCP 갱신(`ipconfig /renew`)이 차단 중에도 됨.
10. 로컬 68번에 묶은 소켓으로 바깥 주소의 67번에 보내면 막힘(DHCP 허용이 인터넷으로 새지 않음).
11. `connect` 전에 맺은 TCP 연결과 ping이 `connect` 직후 끊김(ALE 재인가).
12. 판정 방법 확인: 차단표를 지운 상태에서 같은 시도를 하면 pktmon이 그 패킷을 잡는지(누수를 잡아낼 수 있는지).

## W3: 터널, 경로, DNS, 검증, 연결 유지 프로세스 (코드와 단위 시험까지, 실행 검증 전)

상태: 이 PC에서 컴파일, clippy, 단위 시험만 했다. `wireguard.dll`은 받기 스크립트로 세션 임시 폴더에 받아 해시와 서명만 확인했고, 불러오거나 어댑터를 만들지 않았다. 가상 머신에서 실행 검증을 마치기 전에는 병합하지 않는다.

### 연결 흐름 (`homevpn connect <출구>`, 관리자 권한)

1. 이벤트 `Global\HomeVPN-disconnect`를 만든다.
   - 이미 있으면 다른 connect가 연결 중이거나 터널을 유지하는 중이다. 아무것도 바꾸지 않고 거부한다(종료 코드 2).
   - 이벤트는 프로세스가 끝날 때 닫힌다.
2. 상태 파일에 CONNECTING을 쓴다.
3. 차단표(W2)를 건다.
4. 개인키 파일을 읽는다.
5. WireGuardNT 어댑터 `HomeVPN`(고정 GUID)을 만들고 피어를 설정한다: 게이트웨이 하나, 0.0.0.0/0, keepalive 25초.
6. 같은 트랜잭션으로 차단표를 바꿔 터널 어댑터로 나가는 IPv4를 허용한다.
7. 어댑터를 올린다.
8. 어댑터에 주소, MTU 1420, 지표 5, DNS를 넣는다.
9. 어댑터에 0.0.0.0/1, 128.0.0.0/1 경로를 넣는다.
10. 검증은 Linux와 같은 코드다: 핸드셰이크 → 터널 내부 ping → 송신 IP.
    - 검증 도중 disconnect가 오면 상태를 쓰지 않고 터널을 놓은 뒤 끝난다(종료 코드 1). 정리는 disconnect가 한다.
11. 결과
    - 통과: CONNECTED. 프로세스는 끝나지 않고 터널을 유지한다.
    - 실패: 어댑터를 놓고(주소, 경로, DNS도 함께 사라짐) 차단표를 남긴 채 BLOCKED. 종료 코드 1.

### 해제와 조회

- `disconnect`(관리자): 이벤트로 connect 프로세스에 알리고 그 프로세스가 끝날 때까지 기다린다(최대 연결 제한 시간 + 10초). 그 프로세스는 어댑터를 놓고 끝난다. 그 뒤 차단표와 상태 파일을 지운다. 연결 프로세스가 끝나지 않으면 차단표를 남기고 실패한다.
- `status`: CONNECTED이면 이름으로 연 어댑터에서 핸드셰이크를 읽고 터널 ping을 한다.
- 연결 프로세스를 Ctrl+C나 강제 종료로 끝내면 비정상 종료와 같다. 터널은 사라지고 차단표는 남는다(평문 없음). `disconnect`로 정리한다.

### 설계 메모

- Windows는 DNS를 터널 어댑터에만 넣는다. 다른 어댑터로 가는 DNS는 차단표가 막는다. 그래서 Linux의 resolv.conf 처리(원본 저장, 되돌리기, 다른 설정 감지)는 Linux에서만 빌드한다.
- 게이트웨이 주소의 예외 경로는 두지 않는다. WireGuardNT가 자기 패킷이 터널로 되돌아가지 않는 경로를 고른다 **[확인: 설계 조사 때 본 WireGuardNT 자료. 실행으로는 미확인]**.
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
8. 터널을 거친 실제 전달 확인(출구 설정의 `reach_check`, 선택 항목). Windows도 같은 verify()를 지난다. 넣었을 때 "전달 확인" 로그 뒤 CONNECTED, 닿지 않는 주소면 BLOCKED, 빼면 "전달 확인 생략" 로그인지 본다.
9. 연결 중 재부팅
   - 터널은 없고 차단 유지.
   - `status`가 보호 상태를 맞게 보고.
   - `disconnect`로 복구.

## PR 나누기

| PR | 내용 | 완료 기준 | 실행 시험 위치 |
|---|---|---|---|
| W1 | 플랫폼 분리. 동작 변화 없음 | Target PC에서 `make client-check`, `make test`, `make lab-exit`, `make lab-exit-blocked`, `make lab-rust`. 이 PC에서 `cargo fmt --check`, `cargo clippy`, `cargo test` | Target PC, 이 PC(빌드만) |
| W2 | WFP 차단표와 `disconnect`(터널 허용 없이) | 차단·해제·반복·강제 종료 뒤 차단 유지, 앱 필터만 삭제 | 가상 머신 |
| W3 | 터널·경로·DNS·검증, 상주 프로세스와 파이프 | `connect`, `status --json`, BLOCKED 처리, 송신 IP 검증 | 가상 머신 |
| W4 | 서비스 등록·해제, 재부팅 복구, 손 복구 스크립트, pktmon 누수 시험 | 재부팅·비정상 종료 뒤 복구, 바깥 NIC 캡처에서 누수 없음 | 가상 머신 |

## 확인한 것 (2026-12-22)

### 이 PC (읽기 전용 조사와 승인된 설치)

| 항목 | 결과 |
|---|---|
| OS | Windows 11 Home 26300, 64비트 |
| 가상화 | VBS와 메모리 무결성(HVCI)이 동작 중이라 Windows 하이퍼바이저가 켜져 있음. Windows Hypervisor Platform 기능은 조사 때 꺼져 있었고, 그 뒤 켬. Hyper-V와 Windows Sandbox는 Home에서 쓸 수 없음 **[확인: Microsoft Learn]** |
| WSL | 설치돼 있지 않음 |
| 기존 VPN 어댑터 | 다른 VPN 소프트웨어의 어댑터가 둘 있음. A08(다른 VPN 설정 보존) 시험 대상 |
| 네트워크 | 유선 DHCP, IPv4만(전역 IPv6 없음) |
| Rust | rustup으로 stable-x86_64-pc-windows-msvc 설치(사용자 승인). rustc 1.100.1(Target PC와 같음). `~/.rustup` 1,339MB, `~/.cargo` 172MB. rustup-init은 서명이 없어 공식 sha256과 대조한 뒤 실행 |
| Build Tools | VS Build Tools 2022의 C++ 워크로드(`--includeRecommended`, Windows SDK 10.0.26100 포함) 설치(사용자 승인). BuildTools 3.35GB, Windows Kits 1.69GB, 설치 캐시 1.23GB |
| 빌드 | `cargo build`, `cargo test` 동작 확인. 빌드 산출물은 `CARGO_TARGET_DIR`로 OneDrive 밖에 둔다(세션 환경 변수) |

### wireguard-nt 1.1

내려받아 서명만 확인했고 로드하지 않았다. 공식 체크섬은 공개돼 있지 않다.

| 파일 | 크기 | sha256 | 서명 |
|---|---|---|---|
| `wireguard-nt-1.1.zip` | 1,372,955 | `DCEB30A9BC4BE48CCE0F74160FC88A585A2C2627366E8F846FC6658F9038DACE` | - |
| `bin/amd64/wireguard.dll` | 1,352,800 | `B1B85E072C45D81358BE29D94C599DC76652F912BE8C0F0A41E2D5D89A6461D3` | WireGuard LLC, 유효 |

arm64·x86 DLL도 WireGuard LLC 서명이 유효했다.

## 다음: VirtualBox 가상 머신 준비 (2026-12-23 예정)

### 조사 결과

- VirtualBox 7.2.24(2026-12-15). 설치 파일 `VirtualBox-7.2.24-175303-Win.exe` 178,092,640바이트, 공식 `SHA256SUMS`의 값은 `689ce8e01977ebbc083ff2b7ba330f827d96e4a2d571738ef7882edf2a454bb5` **[확인]**. 기본 패키지는 GPLv3. 확장 팩(PUEL)은 쓰지 않는다.
- 하이퍼바이저가 켜진 호스트에서는 Windows Hypervisor Platform 위에서 돌고, 성능이 크게 떨어질 수 있다 **[확인: VirtualBox 매뉴얼]**. 이 PC는 그 기능을 켜고 재부팅했다. 메모리 무결성을 끄는 방법은 보안을 낮추므로 쓰지 않는다.
- 설치 기능 중 브리지(VBoxNetworkFlt), 호스트 전용(VBoxNetworkAdp), USB, Python은 고를 수 있다 **[확인]**. NAT만 쓰므로 빼서 이 PC의 네트워크 스택에 붙는 드라이버를 줄인다.
- NAT는 TCP·UDP를 통과시킨다 **[확인]**. UDP 51820이 실제로 나가는지는 설치 직후 확인한다.
- Windows 11 게스트: EFI, TPM, 보안 부팅 설정이 있다 **[확인]**. 템플릿이 TPM 2.0을 켜는지는 **[추정]**.
- 파일 옮기기: 공유 폴더(Guest Additions 필요) **[확인]**. 빌드 폴더를 읽기 전용으로 공유한다.
- 스냅샷: `VBoxManage snapshot <vm> take <이름>`, `restore <이름>` **[확인]**.
- pktmon: VM 게스트에 대한 제한은 문서에 없다 **[확인]**. 권한 요건, WFP가 버린 패킷이 캡처에 보이는지는 문서에 없다. 일부러 누수를 낸 대조 시험으로 판정 방법부터 확인한다.
- 게스트 ISO: Enterprise 평가판 대신 일반 Windows 11 26H2 한국어 x64 다중 버전 ISO를 쓴다(사용자 결정, 2026-12-22). 에디션은 Pro. 정품 인증 없이 시험용으로만 쓰며, 계속 쓰려면 라이선스가 필요하다.

### 설치 순서

| 순서 | 담당 | 내용 | 예상 시간 |
|---|---|---|---|
| 1 | 세션 | VirtualBox 설치 파일을 받아 sha256 대조(끝남, `%USERPROFILE%\HomeVPN-tools`) | 5분 |
| 2 | 사용자 | 관리자 PowerShell에서 `Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform`, 재부팅(끝남) | 10분 |
| 3 | 사용자 | VirtualBox 설치(관리자 승인). 브리지·호스트 전용·USB·Python 기능 끄기(끝남. 아래 "설치 상태") | 10분 |
| 4 | 사용자, 마스터 | 일반 Windows 11 ISO 내려받기, Microsoft 공개 해시와 대조한 뒤 `%USERPROFILE%\HomeVPN-tools`로 옮기기 | 내려받기 |
| 5 | 세션 | `VBoxManage`로 VM 생성: Windows 11 템플릿, EFI·TPM·보안 부팅, 메모리 8GB, vCPU 4, 디스크 64GB 동적, NAT(끝남, ISO 제외) | 5분 |
| 6 | 세션, 사용자 | 세션이 ISO를 붙이고 VM을 시작한다. 사용자가 Windows 11 Pro를 설치한다(약관 동의, 계정 입력) | 30~40분 |
| 7 | 세션 | Guest Additions, 읽기 전용 공유 폴더, 게스트에서 UDP 51820과 pktmon 확인, 스냅샷 `clean` | 15분 |

VM 생성 명령(5단계, 일반 권한 PowerShell). 7.2.24의 `VBoxManage help`와 대조해 고친 뒤 실행했다 **[확인]**. 초안에서 빠졌던 것은 필수 옵션 `--platform-architecture x86`과 vCPU 여러 개에 필요한 `--ioapic on`이다.

```powershell
$VBox = "C:\Program Files\Oracle\VirtualBox\VBoxManage.exe"
$Name = "homevpn-test"
$Disk = "$env:USERPROFILE\VirtualBox VMs\$Name\$Name.vdi"
& $VBox createvm --name $Name --platform-architecture x86 --ostype Windows11_64 --register
& $VBox modifyvm $Name --memory 8192 --cpus 4 --ioapic on --firmware efi --tpm-type 2.0 --graphicscontroller vboxsvga --vram 128
& $VBox modifyvm $Name --nic1 nat --nic-type1 82540EM --mouse usbtablet --usb-xhci on --audio-enabled off --clipboard-mode disabled --drag-and-drop disabled
& $VBox createmedium disk --filename $Disk --size 65536 --format VDI --variant Standard
& $VBox storagectl $Name --name SATA --add sata --controller IntelAhci --portcount 2
& $VBox storageattach $Name --storagectl SATA --port 0 --device 0 --type hdd --medium $Disk
& $VBox storageattach $Name --storagectl SATA --port 1 --device 0 --type dvddrive --medium emptydrive
# 보안 부팅: UEFI 변수 저장소를 만들고 Microsoft 키를 등록한다
& $VBox modifynvram $Name inituefivarstore
& $VBox modifynvram $Name enrollmssignatures
& $VBox modifynvram $Name enrollorclpk
& $VBox modifynvram $Name secureboot --enable
```

ISO를 받은 뒤(6단계)와 7단계 끝에 실행할 명령:

```powershell
& $VBox storageattach $Name --storagectl SATA --port 1 --device 0 --type dvddrive --medium "<ISO 전체 경로>"
& $VBox startvm $Name --type gui
& $VBox snapshot $Name take clean   # 7단계 끝에
```

### 설치 상태 (2026-12-22, 읽기로 확인)

- VirtualBox 7.2.24r175303. 확장 팩 없음. `HypervisorPlatform` 켜짐.
- 처음 설치 때는 브리지·호스트 전용·USB·Python이 함께 설치됐다. VM을 켜기 전에 사용자가 변경 설치로 뺐다.
- 변경 뒤: 브리지 드라이버와 바인딩, USB 드라이버, VirtualBox 네트워크 어댑터가 없다. `VBoxSup`만 실행 중이다.
- 남은 것: `VBoxNetAdp` 서비스 등록(Stopped)과 `sdk\installer\python` 폴더. 그대로 둔다.

### VM 생성 결과 (2026-12-22)

- `showvminfo`로 확인: EFI, vCPU 4, 메모리 8GB, 디스크 64GB 동적, NIC 1은 NAT, NIC 2~8은 꺼짐, 소리·클립보드·끌어 놓기 꺼짐, DVD 드라이브는 비어 있음.
- ISO `Windows11_Client_x64_ko-kr_26300_9457.iso`(8,744,642,560바이트, sha256 `EC4C80AA…308292`, Microsoft 다운로드 페이지의 값과 같음)를 붙이고 시작했다. Windows 설치 화면까지 떴다.
- VT-x를 직접 쓰지 못해 Windows Hypervisor Platform(NEM)으로 돈다(`VBox.log`로 확인).
- TPM 2.0과 보안 부팅은 설정했다. 게스트가 실제로 인식하는지, 속도, NAT의 UDP 51820 통과는 아직 확인하지 않았다.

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
- 크레이트: crates.io API(`wireguard-nt`, `windows-sys`, `windows-service`)
