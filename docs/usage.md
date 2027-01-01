# HomeVPN 사용법

기준: `main` `e6c3665`(2026-12-22). 처음 설치는 [porting-manual.md](porting-manual.md)를 본다.

## 이 도구가 하는 일

HomeVPN은 외부 노트북의 인터넷 트래픽을 사용자가 고른 출구 하나로만 내보내는 개인용 VPN이다. 출구는 집 회선(집 PC)이나 AWS 서울 리전의 게이트웨이 서버다. 고른 출구에 연결하지 못하면 다른 출구로 넘어가지 않고 트래픽을 막는다.

### 지금 되는 것과 안 되는 것

| 출구 또는 기능 | 상태 | 검증 범위 |
|---|---|---|
| 서울 서버 출구(`homevpn connect <출구 이름>`) | 동작 | 격리 실험망과 실서버에서 검증. 실서버 검증(2026-12-21~22)은 실제 서울 게이트웨이(Lightsail)에 연결했지만, 클라이언트는 집 PC의 비특권 격리 네임스페이스였다(slirp4netns로 인터넷에 나감). 2026-12-23~24에 실제 Windows 노트북에서도 연결했다(아래 Windows 클라이언트 행). 실제 Linux 노트북에서는 아직 실행하지 않았다 |
| 서울 게이트웨이 운영(재부팅 뒤 자동 시작, 피어 폐기) | 동작 | 실서버에서 재부팅 1회, 폐기 1회 확인 |
| 제어 서버(기기 승인, 폐기, 세션 발급, 후보 교환) | 동작 | 서울 서버에 상주 서비스로 배포(2026-12-22). 집 PC의 격리 네임스페이스에서 인터넷을 거쳐 Python 클라이언트로 검증했다(`lab/real_control.sh`). Rust 클라이언트(rustls)와의 상호 인증은 2026-12-23에 집 PC와 임시 EC2에서 실서버를 상대로 확인 |
| 집 출구(`homevpn connect <집 이름> --path direct`) | 동작 | 격리 실험망의 두 NAT 뒤에서 Home Agent에 직접 경로로 연결하고, 송신 IP가 집 NAT 주소이며, 연결 중·실패·강제 종료·폐기 뒤 누수 0을 확인했다(`make lab-home`, `make lab-home-blocked`). 실제 회선에서는 2026-12-23에 집 PC와 임시 EC2 사이에서 3회 연결과 폐기를 확인했다. 클라이언트는 EC2의 격리 네임스페이스였다. 2026-12-23~25에는 휴대폰 핫스팟에 붙은 실제 Windows 노트북에서 8회 직접 연결했다([m2-home-results.md](m2-home-results.md)의 ⑧) |
| Home Agent(`homevpn agent`, 집 PC) | 동작 | 격리 실험망의 두 NAT 뒤에서 승인된 클라이언트 하나의 터널을 받아 인터넷으로만 전달하고, 집 LAN·공유기·관리 포트·집 공인 주소를 막고, 폐기 뒤 약 2초에 끊고, 죽은 뒤 다시 시작과 정리(`agent cleanup`), 집 PC의 관리 포트·인터넷·경로·DNS 보존을 검증했다(`make lab-agent` 3회). 2026-12-23에 실제 집 PC에 systemd 유닛으로 설치해 실제 회선에서 확인했다. 재부팅 뒤 자동 시작은 2026-12-24에 1회 확인했다. 아래 "집 PC의 Home Agent", 설치는 [porting-manual.md](porting-manual.md) 7장 |
| 집 중계(TURN), `--path auto`·`relay` | 동작(실제 회선은 `relay` 1회) | 직접 UDP가 막힌 실험망에서 Linux 클라이언트가 중계로 연결하는 것을 확인했다(`make lab-home-relay`). 2026-12-25에 서울 서버에 중계 서버를 설치하고 집 PC의 Agent를 중계를 아는 판으로 바꿨다. Windows에서는 가상 머신과 실험망으로 확인했다(2026-12-25). 실제 회선에서는 Windows 노트북이 `--path relay`로 한 번 연결됐다. 직접 연결이 막힌 실제 회선에서 `auto`가 중계로 넘어가는 것, 중계 중의 복구, 한도 소진, 장시간 유지는 확인하지 않았다([control-deploy-results.md](control-deploy-results.md)) |
| 품질 값(RTT, 지터, 손실률) | 없음 | `status`에서 항상 `null`. M4 |
| Windows 클라이언트(서울 출구, 집 출구) | 동작(설치 프로그램 없음) | CPU 1개짜리 Windows 11 가상 머신에서 연결, 해제, 강제 종료, 재부팅 뒤 차단을 확인했다. 집 출구의 상대는 격리 실험망의 Home Agent였고 인터넷을 거치지 않았다. 집 중계와 자동 복구도 이 환경에서 확인했다(2026-12-25). 2026-12-23~24에 실제 노트북 한 대에서 인터넷을 거쳐 두 출구의 연결, 강제 종료, 네트워크 전환, 재부팅을 대부분 1회씩 확인했다(패킷 캡처 없음). 2026-12-25에는 같은 노트북에서 새 판의 집 출구 연결, 회선이 끊긴 뒤의 자동 복구, 재부팅 뒤 차단을 확인했다(복구와 재부팅은 1회, 패킷 캡처 없음). 관리자 창에서 명령으로 쓰거나, 서비스를 등록하고 화면으로 쓴다. 서비스와 화면은 가상 머신에서만 확인했고, 화면을 설치하는 프로그램은 아직 없다. 아래 "Windows 클라이언트", 결과는 [m5-results.md](m5-results.md) |
| 실제 노트북 적용(DHCP 예외, NetworkManager·systemd-resolved 연동) | 준비 중 | 실제 기기 적용 작업이 병합되면 채운다 |

## 설정 파일

`homevpn`은 환경 변수 `HOMEVPN_CONFIG`가 가리키는 JSON 파일을 읽는다. 없으면 `/etc/homevpn/config.json`이다(Windows는 `C:\ProgramData\HomeVPN\config.json`). 모르는 항목이 있으면 거부한다(오타 방지).

```json
{
  "private_key_file": "/etc/homevpn/private.key",
  "state_dir": "/var/lib/homevpn",
  "connect_timeout_seconds": 15,
  "exits": {
    "seoul": {
      "endpoint": "<게이트웨이 공인 IPv4>:51820",
      "public_key": "<게이트웨이 공개키>",
      "tunnel_address": "10.66.0.2/32",
      "tunnel_check_ip": "10.66.0.1",
      "dns": ["<공용 DNS IPv4>"],
      "egress_check": "10.66.0.1:8080",
      "expected_egress_ip": "<게이트웨이 공인 IPv4>",
      "reach_check": "<바깥 대상 IPv4>:443"
    }
  },
  "homes": {
    "home": {
      "peer": "<Home Agent 기기 이름>",
      "public_key": "<Home Agent WireGuard 공개키>",
      "tunnel_address": "10.99.0.1/32",
      "tunnel_check_ip": "10.99.0.2",
      "diagnostic_port": 8080,
      "dns": ["<공용 DNS IPv4>"],
      "reach_check": "<서울 서버 공인 IPv4>:8443",
      "control_server": "<제어 서버 IPv4>:8443",
      "control_certificate": "/etc/homevpn/control/device.pem",
      "control_key": "/etc/homevpn/control/device.key",
      "control_ca": "/etc/homevpn/control/ca.pem",
      "stun_server": "<STUN 서버 IPv4>:3478"
    }
  }
}
```

`homes.home`의 `reach_check`와 `dns`는 권장안이다(사용자 확정 전). `reach_check`는 서울 서버의 제어 서버 포트(TCP 8443), `dns`는 공용 DNS다. 집 공유기 DNS는 사설 대역이라 Agent가 막는다.

`exits`와 `homes`의 이름은 출구 이름이다(`connect <이름>`). 둘에 같은 이름이 있으면 거부한다. `homes`는 넣지 않아도 된다. 둘 다 비면 거부한다.

| 항목 | 뜻 | 형식과 검사 |
|---|---|---|
| `private_key_file` | 이 기기의 WireGuard 개인키 파일 | base64 32바이트 한 줄. 차단표를 건 뒤에 읽는다 |
| `state_dir` | 상태 파일(`state.json`)과 DNS 원본(`resolv.conf.original`)을 두는 디렉터리 | 필수. 재부팅 뒤에도 남는 디스크(예: `/var/lib/homevpn`). 앱이 0700으로 만든다 |
| `connect_timeout_seconds` | 핸드셰이크, 터널 응답, 송신 IP 확인, 전달 확인을 모두 마쳐야 하는 시간(초). 집 출구는 후보 교환과 ICE도 이 안에. `auto`가 중계로 넘어가는 데 실험망에서 7~8초가 걸렸으므로 집 출구를 쓰면 15 이상을 권한다. ICE 연결 뒤 터널을 만드는 시간도 들어가므로, 느린 PC나 백신 검사와 겹치면 15초로도 모자랄 수 있다(아래 "알려진 제약") | 1 이상 |
| `exits` | 클라우드 출구 이름 → 출구 설정. 이름은 자유(코드에 없다). 빈 이름은 연결할 때와 서비스가 거부 | `homes`도 비어 있으면 거부 |
| `endpoint` | 게이트웨이의 WireGuard 주소 | `IPv4:포트`. 도메인과 IPv6는 받지 않는다(터널 전에 DNS를 쓰지 않으려고) |
| `public_key` | 게이트웨이의 WireGuard 공개키 | base64 32바이트 |
| `tunnel_address` | 이 기기의 터널 주소 | `IPv4/길이`. 게이트웨이 `PEERS`에 적은 주소와 같아야 한다 |
| `tunnel_check_ip` | 터널 안에서 ping으로 응답을 확인할 주소 | 보통 게이트웨이의 터널 주소(`TUNNEL_ADDRESS`의 주소 부분) |
| `dns` | 연결 중 `/etc/resolv.conf`에 쓸 DNS 서버 | IPv4 1개 이상. 터널 안으로 질의한다. 사설 대역은 게이트웨이가 막으므로 공용 DNS를 쓴다 |
| `egress_check` | 송신 IP를 HTTP 본문으로 돌려주는 확인 서버 | `IPv4:포트`. 게이트웨이의 확인 엔드포인트(`10.66.0.1:8080`)나 공용 확인 서비스(아래 참고) |
| `expected_egress_ip` | 확인 서버가 봐야 하는 송신 IP | 보통 게이트웨이 공인 IPv4 |
| `reach_check` | **필수.** 연결 전에 터널을 거쳐 TCP 연결을 맺어 볼 바깥 대상(전달 확인, 아래) | `IPv4:포트`. 기본값은 없다. 없으면 `connect`가 시스템을 바꾸기 전에 거부한다(종료 코드 2). 게이트웨이나 이 기기의 주소도 거부한다. `status`와 `disconnect`는 없어도 된다 |

`homes.<이름>`(집 출구):

| 항목 | 뜻 | 형식과 검사 |
|---|---|---|
| `peer` | 제어 서버에 등록된 Home Agent의 기기 이름 | 영문, 숫자, `_.-` 1~64자 |
| `public_key` | Home Agent의 WireGuard 공개키(관리자가 확인한 값). 제어 서버가 다른 값을 주면 연결하지 않는다 | base64 32바이트 |
| `tunnel_address` | 이 기기의 터널 주소. Agent 설정의 `peer_tunnel_address`와 같은 주소 | `IPv4/길이` |
| `tunnel_check_ip` | Agent의 터널 주소. ping과 진단 포트(Agent가 STUN으로 얻은 집 공인 주소를 답한다)에 쓴다 | IPv4 |
| `diagnostic_port` | Agent의 진단 포트(Agent 설정과 같게) | 포트 |
| `dns` | 연결 중 쓸 DNS | IPv4 1개 이상. 집 LAN과 사설 대역(집 공유기 DNS 포함)은 Agent가 막으므로 공용 DNS(권장안) |
| `reach_check` | **필수.** 전달 확인 대상 | `IPv4:포트`. 기본값은 없다. 권장안(사용자 확정 전): `<서울 서버 공인 IPv4>:8443` |
| `control_server` | 제어 서버 | `IPv4:포트` |
| `control_certificate`, `control_key`, `control_ca` | 이 기기의 제어 서버용 인증서·키, 사설 CA 인증서 | PEM 경로 |
| `stun_server` | STUN 서버 | `IPv4:포트`. 실서버는 `<서울 서버 공인 IPv4>:3478`(STUN 응답기). 응답기는 서울 서버에서 돌고 있다. 차단표가 이 주소로 가는 STUN만 허용한다 |

- 확인 서버는 `GET /`에 `HTTP/1.0 200` 또는 `HTTP/1.1 200`과 본문에 IPv4 주소 하나를 돌려줘야 한다.
- 게이트웨이의 **공인** IP를 확인 서버로 쓰면 항상 BLOCKED가 된다. 터널로 들어가도 게이트웨이가 자기 공인 주소로 가는 것을 막는다. 터널 주소(`10.66.0.1`)는 터널 안으로 가므로 괜찮다.

**송신 IP 확인의 권장 구성(사용자 결정, 2026-12-22): 출구의 터널 안 엔드포인트 + 전달 확인.** 클라우드 출구는 `egress_check`를 게이트웨이 엔드포인트(`"10.66.0.1:8080"`)로 두고 `reach_check`를 넣는다. 집 출구는 Agent 진단 포트(STUN으로 얻은 집 공인 주소를 답한다)가 같은 역할을 하고 `reach_check`가 필수다. 클라우드 출구의 `reach_check`에는 서울 서버 자신을 넣지 않는다(터널로 들어가도 게이트웨이가 자기 공인 주소로 가는 것을 막는다). 엔드포인트는 "연결한 출구가 기대한 출구다"를, 전달 확인은 "내 트래픽이 그 출구에서 실제로 밖으로 나간다"를 확인한다.

`egress_check`에 넣을 수 있는 것은 둘이다. 비교는 아래와 같다. 엔드포인트의 약점(전달 고장)은 `reach_check`가 메운다.

| 방식 | 값 | 확인하는 것 | 확인하지 못하는 것과 제약 |
|---|---|---|---|
| 게이트웨이의 확인 엔드포인트 | `"10.66.0.1:8080"` | 연결한 게이트웨이(피어 인증으로 확인)가 아는 자기 송신 공인 IP가 `expected_egress_ip`와 같다. 다른 서버를 잘못 넣었거나 고정 IP가 바뀐 경우를 잡는다. 터널 안이라 구간 위조가 안 된다 | **내 트래픽이 실제로 전달되어 그 주소로 나가는지는 확인하지 못한다.** 게이트웨이의 전달이 고장 나도(`ip_forward` 꺼짐, forward 규칙) 이 확인은 통과한다. 그래서 `reach_check`가 필수다 |
| 공용 확인 서비스 | 예: `checkip.amazonaws.com`의 IPv4와 80 | 내 트래픽의 실제 출발지. 전달 고장도 잡는다 | 주소가 여럿이고 바뀐다(IPv4 하나만 넣을 수 있어 바뀌면 BLOCKED). 평문 HTTP라 게이트웨이와 서비스 사이에서 위조되면 틀린 출구를 CONNECTED로 볼 수 있다 |

서울 서버의 확인 엔드포인트는 2026-12-22부터 8080(터널 안에서만)으로 가동 중이다. 실험망의 `lab-exit`는 이제 엔드포인트 역할(`lab/exit_servers.py fixed`)과 `reach_check`를 함께 쓴다.

**전달 확인(`reach_check`).** 검증의 마지막 단계다.

- 터널을 거쳐 대상과 TCP 연결이 맺어지는지만 본다. 데이터는 보내지도 읽지도 않는다. 그래서 대상의 응답이 무엇이든 송신 IP 판정에는 영향이 없다.
- 연결 거부(RST)는 통과로 보지 않는다. 시도마다 최대 2초, 마감까지 다시 한다.
- 대상이 죽거나 막혀 있으면 BLOCKED가 된다. 의도한 동작이다(전달을 확인하지 못했다). 권장 대상은 애니캐스트로 운영되는 큰 공용 서비스의 443 포트다. 연결을 한 번 맺을 뿐이라 그 서비스에는 접속 기록 정도만 남는다. 기본값은 코드에 두지 않았다.
- 연결 때 한 번만 한다. `status`는 다시 하지 않는다.
- 실험망에서 게이트웨이의 `ip_forward`를 끄면 송신 IP 확인은 통과하지만 전달 확인이 잡아 BLOCKED(`전달 확인 실패`)가 된다(`make lab-exit-blocked`). 집 PC의 전달을 끊어도 진단 포트는 통과하지만 전달 확인이 잡아 BLOCKED가 됐다(`make lab-home-blocked`).
- 오류 메시지는 키 값을 출력하지 않는다.

**`reach_check`가 없는 옛 설정 바꾸기.** 전에는 클라우드 출구의 `reach_check`가 선택이었다. 지금은 없으면 `connect`가 아래처럼 거부하고 아무것도 바꾸지 않는다.

```
homevpn: exits.seoul.reach_check가 없어 연결하지 않음(지금의 연결과 차단은 그대로). 출구가 트래픽을 실제로 내보내는지 확인할 대상이 필요하다. 설정의 seoul에 "reach_check": "<늘 켜져 있는 바깥 서버의 IPv4>:443"을 넣고 다시 연결할 것(게이트웨이 자신의 주소는 안 됨)
```

1. 연결 중이거나 차단된 상태라면 옛 설정 그대로 `homevpn disconnect`를 해도 된다.
2. 설정 파일의 `exits`에서 그 출구에 `"reach_check": "<바깥 대상 IPv4>:443"`을 더한다. 바로 앞 항목 뒤에 쉼표를 잊지 않는다. 값은 `IPv4:포트`만 된다. 도메인이나 예시 문구를 그대로 넣으면 설정 전체를 읽지 못해 `status`와 `disconnect`도 안 되니, 그때는 값을 고친다.
3. `homevpn connect <출구 이름>`을 다시 한다. 로그에 `전달 확인`이 나오고 CONNECTED가 되면 끝이다.

## 명령

모든 명령은 root로 실행한다(nft, 경로 규칙, WireGuard 인터페이스, `/etc/resolv.conf`를 바꾼다). 클라우드 출구는 상주 프로세스 없이 커널 WireGuard와 규칙이 연결을 유지한다. 집 출구는 `connect`가 앞에서 계속 돈다(아래).

```
homevpn connect <출구 이름> [--path auto|direct|relay]
homevpn status [--json]
homevpn disconnect
```

인자가 틀리면 아래를 출력하고 종료 코드 2로 끝난다(Target PC에서 실행해 확인).

```
homevpn: 사용법: homevpn connect <출구 이름> [--path auto|direct|relay] | status [--json] | disconnect
```

### `homevpn connect <출구 이름>`(클라우드 출구)

설정의 `exits`에서 그 이름을 찾아 연결한다. 그 출구에 `reach_check`가 없으면 여기서 거부한다. 순서는 다음과 같다.

1. `state_dir/state.json`에 CONNECTING을 먼저 쓴다.
2. 차단표: nft `table inet homevpn`. 출력과 전달 모두 기본 차단. 허용은 루프백, `hv0`의 IPv4, WireGuard 소켓이 게이트웨이로 보내는 UDP뿐이다.
3. 터널: 커널 WireGuard 인터페이스 `hv0`(fwmark 18518, keepalive 25초, 허용 대역 0.0.0.0/0).
4. 정책 라우팅: 경로표 18518에 `default dev hv0`, 규칙 31999(게이트웨이로 가는 UDP는 main), 32000(main의 구체 경로 먼저), 32001(표시 없는 트래픽은 경로표 18518).
5. DNS: `/etc/resolv.conf` 원본을 `state_dir/resolv.conf.original`에 저장하고(앱이 바꾼 내용이나 빈 파일로는 저장된 원본을 덮지 않는다), 첫 줄에 앱 표시를 넣어 `dns`로 덮어쓴다.
6. 검증: 핸드셰이크(피어 인증) → `tunnel_check_ip` ping → 확인 서버가 본 송신 IP가 `expected_egress_ip`와 같은지 → 전달 확인(`reach_check`). 모두 `connect_timeout_seconds` 안에 통과해야 CONNECTED다.

성공했을 때 표준 오류(실험망에서 실제 관측):

```
homevpn: 차단표 적용
homevpn: 터널과 정책 라우팅 적용
homevpn: DNS 설정
homevpn: 피어 인증(핸드셰이크) 확인
homevpn: 터널 내부 응답 확인
homevpn: 송신 IP 확인
homevpn: seoul: CONNECTED
```

위는 `reach_check`를 넣기 전의 관측이다. 지금 코드는 `송신 IP 확인` 다음 줄에 `전달 확인`을 출력한다.

| 종료 코드 | 뜻 |
|---|---|
| 0 | CONNECTED |
| 1 | BLOCKED. 터널은 내렸고 차단표는 남아 있다 |
| 2 | 설정·인자 오류, 다른 출구의 연결 상태가 남아 있음, 또는 BLOCKED인데 차단표가 없음(보호되지 않음) |

- 같은 출구로 다시 `connect`해도 된다(규칙이 겹치지 않는다).
- 다른 출구의 상태가 남아 있으면 거부한다: `출구 seoul의 연결 상태가 남아 있음. 출구를 바꾸려면 먼저 homevpn disconnect`.

### `homevpn connect <집 이름> [--path auto|direct|relay]`

설정의 `homes`에 있는 이름이면 집 출구(Home Agent)로 연결한다. Linux와 Windows에서 된다(Windows에서 다른 점은 아래 "Windows 클라이언트"). 실험망(`make lab-home`, `make lab-home-blocked`)과 실제 회선(집 PC와 임시 EC2, 2026-12-23)에서 확인했고, 휴대폰 핫스팟의 실제 Windows 노트북에서도 연결했다(2026-12-23~25, 8회). 실제 Linux 노트북에서는 아직 실행하지 않았다. 쓰려면 두 기기의 등록과 쌍 승인, 집 PC의 Agent 설치가 먼저 필요하다.

- **연결 프로세스가 앞에서 계속 돈다.** 집 출구는 어댑터(루프백 UDP ↔ ICE 소켓)가 살아 있어야 터널이 흐르기 때문이다. CONNECTED를 출력한 뒤에도 명령이 끝나지 않는다. 다른 터미널에서 `status`를 본다. 서비스로 돌릴 때는 systemd 등이 이 명령을 그대로 띄운다(유닛은 아직 없다).
- **끝낼 때는 `homevpn disconnect`.** 연결 프로세스에 SIGTERM을 보내고 끝날 때까지(최대 5초, 넘으면 SIGKILL) 기다린 뒤 클라우드 출구와 같은 순서로 정리한다. 연결 프로세스는 종료 코드 0으로 끝난다.
- **Ctrl+C는 해제가 아니다.** 터널을 내리고 차단표를 남긴 채 BLOCKED(`연결 프로세스 중단(Ctrl+C)`)로 끝난다(종료 코드 1). 인터넷을 다시 쓰려면 `disconnect`한다. Windows에서는 차단이 없고 다시 걸 수도 없거나, 서비스가 띄운 쥐는 프로세스(`HomeVPN Keep`)가 드라이버를 아직 쥐지 못했으면 끝나지 않고 기다린다. 이때 창을 닫거나 강제로 끝내면 보호 없이 나갈 수 있다.
- `--path`로 경로를 고른다. 생략하면 `auto`다. 클라우드 출구에서 `relay`는 오류(종료 코드 2)이고, 나머지는 붙여도 같은 동작이다.

  | 값 | 동작 |
  |---|---|
  | `auto` | 직접 연결을 먼저 시도하고, 5초 안에 안 되면 중계(TURN)로 연결한다. 중계를 쓸 수 없으면(제어 서버에 중계가 없음, 한도를 다 씀, 중계 서버에 닿지 않음) 직접만 시도한다 |
  | `direct` | 직접 연결만. 안 되면 BLOCKED |
  | `relay` | 중계로만. 직접 연결은 시도하지 않는다. 안 되면 BLOCKED |

- `auto`와 `relay`는 중계 할당이 끝나야 후보를 교환하므로 연결이 그만큼 늦게 시작된다. 중계 서버에 닿지 않는 망에서는 최대 3초를 기다린 뒤 `auto`는 직접만 시도하고 `relay`는 BLOCKED로 끝난다. 중계가 필요 없으면 `--path direct`를 쓴다. 집 PC의 Agent도 같은 할당을 하므로 그쪽 지연은 남는다.
- **경로가 끊기면 스스로 다시 잇는다.** 상태가 `RECOVERING`이 되고, 최대 5분 동안 **같은 집으로만** 다시 연결한다(시도 사이 1, 2, 5초, 이후 10초). `--path`는 처음 값을 지킨다. 그동안 차단표, 터널 경로, DNS를 내리지 않아 일반 트래픽은 나가지 않는다. `disconnect`는 복구 중에도 바로 듣는다(Linux는 제어 서버가 응답하다 멈춘 순간이면 최대 5초 뒤 강제 종료하고 정리한다). 마지막 시도가 끝나야 멈추므로 5분을 십여 초 넘을 수 있다.
  - 끊긴 것을 아는 시간: 쓰던 이 기기의 주소가 사라지면 약 1초, 그 밖에는 상대의 응답이 10초 없을 때다.
  - 손실이 큰 회선에서는 끊기지 않았는데도 복구로 넘어갈 수 있다. 실험망에서 방향마다 손실 30%를 60초 줬을 때 세 번의 실행에서 0회, 1회, 2회 넘어갔고, 20%에서는 세 번 모두 넘어가지 않았다(Linux). 5초 완전 끊김은 넘어가지 않는다.
  - 기다리지 않고 BLOCKED로 끝나는 때: 기기 폐기, 쌍 취소, 집의 공개키가 바뀜, `relay`에서 중계 한도 소진. `auto`에서 중계를 쓰다 한도가 소진되면 직접 연결을 한 번만 더 시도한다.
  - 5분과 시도 간격은 끊길 때마다 새로 센다. 다시 연결됐다가 곧 또 끊기면 첫 시도는 기다리지 않고 바로 한다. 그래서 끊김이 되풀이되는 회선에서는 포기하지 않고 계속 다시 잇는다.
  - 연결 프로세스가 죽거나 재부팅되면 스스로 복구하지 않는다.
  - Windows에서도 같다. 실험망에서 다시 연결되기까지 주소가 바뀌면 약 6~9초, 직접에서 중계로 약 18초, 중계에서 직접으로 약 15~17초 걸렸다(가상 머신, 1~2회). 실제 노트북에서 핫스팟을 껐다 켰을 때는 회선이 돌아온 뒤 6.9초였다(1회). 복구하는 동안 다른 프로그램이 앱의 차단 필터를 지우면 연결돼 있을 때와 같이 1초 간격으로 보고 다시 건다. 지워진 때부터 다시 걸 때까지는 보호되지 않을 수 있다. 실제 절전에서 깨어난 뒤의 복구는 확인하지 않았다.
- 정해진 경로는 끊기지 않는 한 바뀌지 않는다. 중계로 연결된 뒤 직접으로 돌아가려면 `disconnect`하고 다시 `connect`한다. 끊겨서 복구할 때는 경로를 다시 고르므로 `auto`면 직접과 중계가 바뀔 수 있다. 연결된 경로와 다른 `--path`로 다시 부르면 거부한다(종료 코드 2).
- 중계는 서울 서버의 한 달 전송량(송신과 수신의 합, 기본 100GB)을 쓴다. 80%를 넘으면 연결할 때 알린다. 다 쓰면 중계만 막히고 직접 연결과 클라우드 출구는 그대로 된다. 다음 달(UTC)에 풀린다.
- 집 PC의 Agent도 중계를 아는 판이어야 중계로 연결된다. 한쪽이 옛 판이면 직접으로만 연결된다.
- 연결 중에 다시 `connect`하면 종료 코드 0으로 `이미 연결됨(연결 프로세스 <pid>)`만 알린다. 연결 프로세스가 있는데 연결되지 않은 상태면 `연결 프로세스(<pid>)가 이미 있음. 먼저 homevpn disconnect`로 거부한다.
- 연결 프로세스는 `state_dir/connect.pid`에 배타 잠금을 쥔 채 돈다. `status`와 `disconnect`는 그 잠금으로 살아 있는지 본다.

순서:

1. 차단표: 클라우드 출구와 같은 표(`inet homevpn`, 출력·전달 기본 차단)를 건다. 루프백과 `hv0`의 IPv4는 늘 허용한다. 바깥으로는 표시(fwmark 18518)를 단 이 프로세스의 소켓만, 아래 표의 곳으로만 나간다. 표시는 root만 달 수 있다.
2. 후보 수집(STUN)과 후보 교환(제어 서버, `fresh` 세션). 제어 서버가 준 Home Agent 공개키가 설정의 `public_key`와 다르면 바로 멈춘다. 상대 후보는 0.5초(복구 중에는 1초) 간격으로 조회한다.
3. ICE 연결성 검사로 직접 또는 중계 경로를 고른다.
4. 터널(`hv0`), 정책 라우팅, DNS. 클라우드 출구와 다른 점: 규칙 31999는 상대 주소가 아니라 이 기기의 바깥 주소마다 `from <주소> table main protocol 86`이다. 복구할 때 이 규칙을 지금 주소로 다시 만들고 터널의 피어를 새로 넣는다. 그 사이 다른 프로그램이 `/etc/resolv.conf`를 다시 썼으면 그 내용을 새 원본으로 저장하고 앱의 DNS를 다시 쓴다.
5. 검증: 핸드셰이크 → `tunnel_check_ip`(Agent 터널 주소) ping → 진단 포트(집 송신 IP) → 전달 확인(`reach_check`). 모두 `connect_timeout_seconds` 안에 통과해야 CONNECTED다. 집 공인 IP는 바뀌므로 기대값을 두지 않는다. 집 출구임은 Home Agent의 WireGuard 키로 확인한다.

**단계마다 바깥으로 나갈 수 있는 것**(나머지는 차단표가 막는다):

| 단계 | 바깥으로 허용 |
|---|---|
| 후보 수집, 후보 교환 | 제어 서버 TCP, STUN 서버 UDP, 중계 서버 UDP(`direct`면 없음) |
| 연결성 검사 | 위에 더해 Home Agent가 알린 후보 주소(중계 후보 제외)의 **모든 포트**로 가는 UDP(`relay`면 없음), 중계 서버 UDP(`direct`면 없음) |
| 연결 뒤 | 제어 서버 TCP, 선택된 상대 주소:포트(중계면 중계 서버)로 가는 UDP. 나머지는 모두 터널로 |
| 복구 중(`RECOVERING`) | 후보 수집부터 다시 거치며 그 단계의 허용과 같다 |
| 실패, Ctrl+C, 연결 프로세스가 죽은 뒤, 폐기 뒤 | 없음(차단표 유지, 터널로도 흐르지 않음) |

- 연결하고 복구하는 동안 **이 기기의 실제 공인 주소가 집 쪽과 제어·STUN·중계 서버에 보인다.** 터널 밖에서 서로를 찾아야 하기 때문이다. `--path relay`로 연결하면 집 쪽에는 알리지 않는다(코드로 확인). 연결된 뒤에도 제어 서버와 상대(중계면 중계 서버)는 이 주소를 안다.
- Windows에서는 어느 단계에서나, 차단만 남은 때에도 주소를 유지하는 데 필요한 DHCP와 IPv6 이웃 탐색(NDP)이 같은 링크 안으로 나간다.
- 위의 허용을 Linux는 소켓의 표시로, Windows는 실행 파일(`homevpn.exe`)로 가른다. Windows에서 제어 서버와 이미 통신하던 다른 프로그램이 있었다면, 닫힌 연결의 자료 없는 TCP 응답은 그 주소와 포트로 나갈 수 있다. 새 연결은 막힌다.

실험망에서 연결 시도 중 바깥으로 나간 패킷은 제어 서버, STUN, Home Agent 후보뿐이었다(137개 중 허용 밖 0개). 연결 프로세스를 SIGKILL한 뒤와 폐기 뒤에는 바깥 패킷이 0개였다.

성공했을 때 표준 오류의 마지막 두 줄(코드로 확인한 문구, 앞 줄은 클라우드 출구와 비슷하다):

```
homevpn: 전달 확인
homevpn: home: CONNECTED (경로 direct)
```

중계로 연결됐으면 `경로 relay`다.

연결 뒤 끊기면(Agent 종료, 회선 변경) 위의 설명처럼 스스로 다시 잇는다. 5분 안에 잇지 못하면 BLOCKED로 남아 다시 `connect`해야 한다.


### `homevpn status [--json]`

CONNECTED이면 조회할 때 핸드셰이크와 터널 응답을 다시 확인하고 `last_checked`를 갱신한다. 터널은 바꾸지 않는다. 응답이 없으면 그 조회 결과만 BLOCKED로 보고하고, 회복되면 다음 조회에서 CONNECTED로 돌아온다. 종료 코드는 조회에 성공하면 항상 0이다. 확인한 시각을 Linux에서는 상태 파일에 남기고, Windows에서는 그 조회의 출력에만 넣는다.

연결된 상태의 출력(실험망에서 실제 관측):

```json
{
  "exit": "seoul",
  "path": "direct",
  "endpoint": "203.0.113.10:51820",
  "state": "CONNECTED",
  "killswitch_active": true,
  "last_checked": "2026-12-21T14:56:02Z",
  "error": null,
  "rtt_ms": null,
  "jitter_ms": null,
  "loss_percent": null,
  "relay_bytes": null
}
```

| 항목 | 뜻 |
|---|---|
| `exit` | 연결한 출구 이름. 연결 상태가 없으면 `null` |
| `path` | 실제 경로. 클라우드 출구는 `direct`, 집 출구는 `direct` 또는 `relay` |
| `endpoint` | 게이트웨이 주소. 저장된 연결이 아니라 **현재 설정**에서 읽는다. 연결 중 설정을 바꾸면 실제와 다를 수 있다 |
| `state` | `DISCONNECTED`, `CONNECTING`, `CONNECTED`, `RECOVERING`(집 출구, Linux), `BLOCKED` |
| `killswitch_active` | 앱의 차단표가 지금 온전히 있는지. Windows에서 `DISCONNECTED`일 때는 앱의 차단 필터가 하나라도 남아 있는지(`true`면 `disconnect`로 지운다) |
| `last_checked` | 마지막 확인 시각(UTC, ISO 8601) |
| `error` | 마지막 오류. 차단표가 없으면 상태와 관계없이 "보호되지 않음" 문구 |
| `rtt_ms`, `jitter_ms`, `loss_percent` | 아직 측정하지 않는다. 항상 `null` |
| `relay_bytes` | 집 출구: 이 연결에서 이 기기가 중계 서버와 주고받은 바이트(IP·UDP 헤더 포함). 약 10초마다 갱신한다. 직접이면 0. 끊겨서 복구하면 0부터 다시 센다. 클라우드 출구는 `null`. 집 PC 쪽이 쓴 양은 들어 있지 않아 한도에서 빠지는 양보다 작다 |

`--json` 없이 부르면 `상태 출구 오류` 한 줄을 출력한다. 상태 이름은 JSON과 같은 표기(`CONNECTED` 등)이고, 출구가 없으면 `-`다. 예: `CONNECTED seoul `(코드로 확인, 실행하지 않음).

집 출구에서 `status`는 연결 프로세스도 본다. 연결 프로세스가 없으면 BLOCKED와 아래 오류를 보고한다(연결 도중에 죽었어도 CONNECTING이 아니라 BLOCKED). 차단표는 남아 있고, 어댑터가 없어 터널로도 흐르지 않는다.

```
연결 프로세스 없음(터널로 흐르지 않음, 차단표는 유지). 다시 connect하거나 disconnect
연결 프로세스 없음(연결 도중 끝남, 차단표는 유지). 다시 connect하거나 disconnect
```

### `homevpn disconnect`

집 출구의 연결 프로세스가 있으면 먼저 끝낸다(SIGTERM, 최대 5초 기다리고 넘으면 SIGKILL). 그 뒤 앱이 만든 것만 되돌린다: 정책 규칙 → `hv0` → `/etc/resolv.conf` → 차단표 → 상태 파일. 다른 프로그램의 경로·규칙·nft 표는 건드리지 않는다.

- 반복해도 된다. 상태 파일이 없어도 차단표, `hv0`, 규칙 32000·32001은 지운다. 이때 `이미 해제된 상태(남은 항목 확인 후 정리)`를 출력한다.
- 중간 단계가 실패하면 차단표를 남긴 채 멈춘다. 원인을 고치고 다시 부르면 이어서 정리한다.
- 연결 중에 다른 프로그램이 `/etc/resolv.conf`를 바꿨으면 덮어쓰지 않고 그대로 둔다.
- 연결할 때와 같은 설정(`HOMEVPN_CONFIG`)으로 불러야 한다. 다른 `state_dir`의 설정으로 부르면 DNS 원본을 찾을 수 없어 아무것도 바꾸지 않고 멈춘다(종료 코드 2).

## 상태와 할 일

| 상태 | 뜻 | 트래픽 | 할 일 |
|---|---|---|---|
| DISCONNECTED | 연결 상태 파일이 없다 | 앱이 관여하지 않음 | 쓰려면 `connect` |
| CONNECTING | `connect`가 진행 중이거나, 진행 중에 죽었다(집 출구는 죽었으면 `status`가 BLOCKED로 보고) | 차단표가 걸렸다면 막힘. 집 출구는 위 단계별 허용만 | 진행 중이 아니면 `connect`를 다시 하거나 `disconnect` |
| CONNECTED | 검증을 모두 통과했다 | 터널로만 나감 | 없음 |
| RECOVERING | 집 경로가 끊겨 같은 집으로 다시 잇는 중(최대 5분). `error`에 까닭과 마지막 시도의 실패가 남는다 | 막힘(평문 없음) | 기다리거나 `disconnect` |
| BLOCKED | 검증 실패, 또는 조회 때 터널 응답 없음 | 막힘(평문 없음) | 아래 "연결이 안 될 때" |

**BLOCKED는 고장이 아니라 보호 동작이다.** 고른 출구를 확인하지 못했으므로 트래픽을 내보내지 않는다. 다른 출구로 자동으로 넘기지 않는다. 인터넷을 다시 쓰려면 원인을 고쳐 `connect`하거나, VPN 없이 쓰기로 하고 `disconnect`한다.

BLOCKED 때의 출력(실험망에서 실제 관측):

```
homevpn: seoul: BLOCKED (게이트웨이 핸드셰이크 시간 초과(게이트웨이에 닿지 않거나 피어 인증 실패)). 차단 상태를 유지한다. 해제하려면 homevpn disconnect
```

## 문제 해결

### 연결이 안 될 때 확인 순서

`homevpn status --json`의 `error`를 먼저 본다. 메시지별 원인:

| `error` 또는 출력 | 원인과 확인 |
|---|---|
| `설정 파일 ... 읽기 실패`, `설정 해석 실패`, `exits.<이름>.<항목>: ...` | 설정 파일 경로(`HOMEVPN_CONFIG`)와 형식. 메시지가 틀린 항목을 가리킨다 |
| `설정에 없는 출구: <이름>` | `exits`의 이름과 명령의 이름이 다르다 |
| `개인키 파일 ... 읽기 실패` 또는 `키가 base64가 아님` | `private_key_file` 경로와 내용 |
| `게이트웨이 핸드셰이크 시간 초과(...)` | ① 게이트웨이에 UDP가 닿는가(서버 방화벽의 UDP 포트, `endpoint` 주소·포트) ② 게이트웨이가 올라와 있는가(서버에서 `systemctl status homevpn-gateway`, `ip -d link show wg0`) ③ 키 짝: 설정의 `public_key`가 게이트웨이 공개키인가, 게이트웨이 `PEERS`에 이 기기의 공개키가 있는가(폐기한 기기면 여기서 실패) |
| `터널 내부 응답 없음(<주소>)` | `tunnel_check_ip`가 게이트웨이 터널 주소인가, `tunnel_address`가 게이트웨이 `PEERS`의 허용 주소와 같은가 |
| `송신 IP 불일치: 확인 서버가 본 주소 A, 기대한 주소 B` | `expected_egress_ip`가 게이트웨이 공인 IPv4인가. 실서버는 사설 주소 뒤 1:1 변환이라 인스턴스의 주소가 아니라 공인 주소를 적는다 |
| `송신 IP 확인 실패: ...` | 확인 서버가 떠 있는가, `egress_check` 주소와 포트. 게이트웨이 엔드포인트를 쓰면: 서버에서 `systemctl is-active homevpn-egress`, `journalctl -u homevpn-egress`에 `메타데이터 조회 실패`가 있는가(그때 엔드포인트는 503으로 답한다. 기록되는 오류는 `확인 서버 응답 코드가 200이 아님: HTTP/1.0 503 ...` 또는 마감 직전이면 `확인 서버 응답 읽기 실패: ...`), 터널 대역을 바꿨다면 유닛의 `IPAddressAllow`도 바꿨는가 |
| `전달 확인 실패(<대상>): ...` | 출구의 전달(게이트웨이 `ip_forward`, forward 규칙, NAT, 집 PC의 Agent)과, 대상이 그 포트를 듣는지. 대상이 죽어도 이 오류다 |
| `ICE 연결성 검사 시간 초과` | 집 출구. 두 쪽 NAT가 직접 UDP를 허용하는지(대칭 NAT면 중계가 필요), Agent가 떠 있는지. 뒤에 `(중계 없음: ...)`이 붙으면 중계를 쓰지 못한 까닭이다. `--path relay`에서 나오면 Agent가 중계를 모르는 옛 판일 수 있다 |
| `이번 달 중계 한도를 다 씀` | 집 출구. 중계의 한 달 전송량을 다 썼다. 직접 연결이 되는 망으로 옮기거나 클라우드 출구를 쓴다. 다음 달(UTC)에 풀린다 |
| `제어 서버에 중계가 없음` | 제어 서버가 중계를 켜지 않았거나 중계를 모르는 옛 판이다 |
| `중계 할당 실패: ...` | 중계 서버(UDP 3479)에 닿지 않거나 중계 서버가 거부했다. 이 망이 UDP를 막는지, 서버에서 `systemctl is-active homevpn-relay` |
| `Home Agent 응답 없음(후보 교환 시간 초과)` | 집 출구. Agent가 떠 있고 WAITING인지, 쌍 승인. 집 PC의 `status.json`에서 `last_cut`의 `reason`이 `집 공인 주소를 확인하지 못함`으로 시작하면 Agent 설정의 `stun_server`와 서버의 STUN 응답기·UDP 3478을 확인한다 |
| `제어 서버가 준 Home Agent 공개키가 설정의 public_key와 다름` | 설정의 `public_key`와 제어 서버에 등록한 Agent 공개키 |
| `Home Agent 핸드셰이크 시간 초과(피어 인증 실패 또는 경로 문제)` | 집 출구. Agent 설정의 `peer_public_key`가 이 기기의 공개키인지 |
| `진단 포트 확인 실패: ...` | 집 출구. ① `tunnel_check_ip`, `diagnostic_port`가 Agent 설정과 같은지 ② Agent가 집 주소를 정하지 못했는지(응답 502: `확인 서버 응답 코드가 200이 아님: HTTP/1.0 502 ...`). 서로 다른 srflx가 둘(업링크 둘 등)일 때다. 집 PC의 `status.json`의 `home_address`가 비어 있는지 본다 |
| `제어 서버 거부 403 ...` | 이 기기나 쌍이 폐기됐는지(`revoked_device`, `pair_not_approved`) |
| `경로 단절(ICE 동의 확인 실패 또는 이 기기의 주소가 사라짐)` | 집 출구가 연결 뒤 끊김(폐기, Agent 종료, 회선 변경). RECOVERING이면 다시 잇는 중이다. BLOCKED면 앞에 붙은 까닭을 보고 다시 `connect` |
| `5분 안에 복구하지 못함(...)` | 괄호 안이 마지막 시도의 실패다. 집 PC와 이 기기의 회선을 확인하고 다시 `connect` |
| `연결 프로세스 없음(...)` | 집 출구의 연결 프로세스가 죽음. 다시 `connect`하거나 `disconnect` |
| `연결 프로세스 중단(Ctrl+C)` | Ctrl+C로 끝냄. 해제가 아니다. `disconnect`로 해제 |
| `/etc/resolv.conf가 심볼릭 링크라 DNS를 바꾸지 않음(DNS 관리자 연동 미구현)` | systemd-resolved 등이 관리하는 기기. 지금은 지원하지 않는다(준비 중) |
| `hv0가 WireGuard가 아닌 인터페이스로 이미 있음` | 다른 프로그램이 같은 이름을 쓴다. 앱은 지우지 않는다 |

시간이 부족해서 실패하는 것으로 보이면 `connect_timeout_seconds`를 늘린다.

### 차단표가 없다는 경고

`error`가 아래 문구이고 `killswitch_active`가 `false`이면, 상태 파일은 연결을 말하지만 앱의 차단표가 없다.

```
차단표가 없어 트래픽이 보호되지 않음(Linux의 재부팅, 외부의 방화벽 초기화, 또는 차단표 적용 실패). homevpn disconnect 뒤 다시 연결할 것
```

- Windows에서는 괄호 안이 `다른 프로그램이 지웠거나 차단표 적용 실패`다. 차단은 재부팅해도 남는다. 할 일은 같다.
- 원인(Linux): 재부팅(nft 표는 재부팅하면 사라지지만 상태 파일과 바뀐 `resolv.conf`는 디스크에 남는다), 다른 프로그램의 `nft flush ruleset`, 또는 `connect` 중 차단표 적용 실패.
- 이 상태에서는 트래픽이 터널 밖으로 나갈 수 있다.
- 할 일: `homevpn disconnect` 뒤 다시 `connect`. 재부팅 뒤 자동 정리는 아직 없다.

### 네트워크가 잠겼을 때의 복구(앱 없이)

앱이 비정상으로 끝나 네트워크가 막혔고 `homevpn disconnect`도 쓸 수 없을 때 root로 실행한다. 먼저 `homevpn disconnect`를 시도하고, 안 될 때만 쓴다. `<state_dir>`는 설정의 값(예: `/var/lib/homevpn`), `<게이트웨이>`는 설정의 `endpoint` IPv4다. 없는 항목에서 나는 오류는 무시해도 된다.

```
ip -4 rule del pref 31999 to <게이트웨이> table main   # 클라우드 출구
ip -4 rule flush pref 31999 table main protocol 86      # 집 출구
ip -4 rule del pref 32000 table main suppress_prefixlength 0
ip -4 rule del pref 32001 not fwmark 18518 table 18518
ip link del hv0
cp <state_dir>/resolv.conf.original /etc/resolv.conf   # 파일이 있을 때만
rm -r <state_dir>
nft delete table inet homevpn
```

- 각 줄은 앱이 만드는 항목과 하나씩 대응한다(`client/src/platform/linux.rs`의 `tunnel_rules`·`allow_replies`, `plan.rs`의 `INTERFACE`·`FWMARK`·`NFT_TABLE`). 경로표 18518의 기본 경로는 `hv0`를 지우면 함께 사라진다.
- 규칙은 같은 내용으로 여러 번 들어 있을 수 있다. 규칙 줄은 오류가 날 때까지 반복해 지운다(앱의 `disconnect`도 그렇게 한다).
- 차단표를 맨 마지막에 지운다. 앞 단계를 하는 동안 평문이 나가지 않는다.
- 이 절차는 `make lab-exit`가 실험망에서 연결된 상태에 그대로 실행해, 연결 전 상태(경로, 규칙, nft, DNS)로 돌아가는지 확인한다. 실제 호스트에서는 실행하지 않았다.
- **집 출구:** 먼저 연결 프로세스가 남아 있으면 끝낸다(`kill $(cat <state_dir>/connect.pid)`). 집 출구의 규칙은 이 기기의 바깥 주소로 만들어(`from <주소> table main`) 우선순위 31999, 경로표 main, 앱의 표시(protocol 86)가 모두 맞는 것을 모아 지운다. `<게이트웨이>` 줄은 건너뛴다. M3의 복구가 들어가기 전 판으로 연결했다면 `<state_dir>/state.json`의 `gateway`를 `<게이트웨이>`에 넣어 지운다. 위 `rm -r <state_dir>`이 `connect.pid`도 지운다(코드와 결과 문서로 확인, 집 출구에서 이 손 절차를 실행하지는 않았다).

## Windows 클라이언트

시험판이다. 대부분 가상 머신에서 확인했고, 실제 노트북은 한 대에서만 확인했다. 클라우드 출구와 집 출구가 된다. 명령과 설정 형식은 위와 같고, 다른 점만 적는다.

**준비.** 프로그램과 설정은 관리자만 쓸 수 있는 폴더에 둔다. 일반 사용자가 쓸 수 있는 곳에 두면 DLL이나 설정을 바꿔치기해 관리자 권한을 얻거나 다른 출구로 보낼 수 있다. 직접 실행하는 `connect`는 `state_dir`만 검사한다(아래 3번). 프로그램, 설정, 키의 폴더는 검사하지 않는다. 서비스는 등록할 때와 요청을 받을 때마다 프로그램 폴더와 설정 폴더(안의 파일까지)를 검사한다. 관리자가 아닌 계정이 바꿀 수 있으면 등록, 연결, 상태 조회를 거부하고, 해제는 파일을 건드리지 않고 연결과 차단만 푼다. 서비스는 `HOMEVPN_CONFIG`를 쓰지 않고 늘 `C:\ProgramData\HomeVPN\config.json`을 읽는다.

1. 일반 창에서 빌드한다. `client` 폴더 안에서 해야 C 런타임이 정적으로 링크된다.

   ```
   cd client; cargo build --release --locked
   ```

2. 관리자 PowerShell에서 폴더를 새로 만든다. `C:\ProgramData` 아래에는 일반 사용자도 폴더를 만들 수 있으므로, 이미 있으면 멈추고 내용을 본 뒤 이름을 바꾸거나 지운다. 있는 폴더에 `icacls`만 실행하면 먼저 들어 있던 권한이 남는다.

   ```
   if (Test-Path C:\ProgramData\HomeVPN) { throw '이미 있음' }
   mkdir C:\ProgramData\HomeVPN
   icacls C:\ProgramData\HomeVPN /setowner *S-1-5-32-544
   icacls C:\ProgramData\HomeVPN /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F'
   mkdir 'C:\Program Files\HomeVPN'
   copy <빌드 폴더>\release\homevpn.exe 'C:\Program Files\HomeVPN\'
   powershell -ExecutionPolicy Bypass -File scripts\fetch-wireguard-nt.ps1 -Destination 'C:\Program Files\HomeVPN'
   powershell -ExecutionPolicy Bypass -File lab\windows\keygen.ps1
   ```

   마지막 줄은 개인키를 `C:\ProgramData\HomeVPN\private.key`에 만들고 공개키만 출력한다. 그 공개키를 게이트웨이에 등록한다.
3. 설정 파일을 `C:\ProgramData\HomeVPN\config.json`에 두고 `state_dir`도 그 아래로 정한다(예: `"state_dir": "C:\\ProgramData\\HomeVPN\\state"`. 폴더는 연결할 때 생긴다). 다른 곳의 파일은 옮기지 말고 복사한다. 옮긴 파일은 원래 권한을 그대로 가져온다.
   - `state_dir`이 관리자만 바꿀 수 있는 폴더가 아니면 `connect`가 시스템을 바꾸기 전에 거부한다(`관리자만 바꿀 수 있어야 씀`, 종료 코드 2). 연결이 쓰는 파일(`state.json`, `state.tmp`, `relay_bytes`)이 이미 있으면 그것도 본다. 상대 경로와 `..`이 든 경로도 거부한다. `status`와 `disconnect`는 그대로 된다.
   - Windows가 없는 드라이브(`D:` 등)에 두면 그 드라이브 최상위의 권한도 본다. 최상위의 권한을 바꾼 드라이브나 권한이 없는 파일 시스템(FAT 등)에서는 거부될 수 있다. 그때는 드라이브의 권한을 바꾸지 말고 위의 폴더로 복사한다(프로그램은 `C:\Program Files` 아래). 서비스가 보는 프로그램과 키의 폴더도 같다. 네트워크 드라이브나 다른 폴더를 드라이브로 보이게 한 곳에는 두지 않는다.
   - 전에 다른 폴더를 쓰고 있었으면: 지금 설정으로 먼저 `homevpn disconnect` → 위 2번대로 폴더를 만듦(이미 2번대로 만들어 설정과 키를 두었으면 `state_dir`만 고치고 끝) → 설정과 키, 인증서를 새 폴더로 **복사** → 설정의 `state_dir`과 파일 경로를 새 폴더로 고침 → 다시 `connect`.
4. `icacls C:\ProgramData\HomeVPN /T`에 SYSTEM과 Administrators만 나오는지 확인한다. 소유자는 여기에 나오지 않으므로 따로 본다. 모두 `BUILTIN\Administrators`(또는 `NT AUTHORITY\SYSTEM`)여야 한다.

   ```
   Get-Acl C:\ProgramData\HomeVPN | Format-Table PSChildName, Owner
   Get-ChildItem C:\ProgramData\HomeVPN -Recurse -Force | Get-Acl | Format-Table PSChildName, Owner
   ```

   고치기 전에 폴더 안에 링크가 있는지 본다. 아래의 고치는 줄은 링크를 따라가 **HomeVPN 폴더 밖의 권한까지 바꾼다**. `다른 곳을 가리키는 링크`로 거부될 때도 이것으로 찾는다.

   ```
   Get-ChildItem C:\ProgramData\HomeVPN -Recurse -Force -Attributes ReparsePoint | Format-Table Mode, FullName
   ```

   나오면 링크만 지우고(폴더는 `cmd /c rmdir "<경로>"`, 파일은 `cmd /c del "<경로>"`. 가리키는 쪽은 남는다) 아무것도 나오지 않을 때 이어 간다.

   다른 소유자가 나오거나 `소유자가 S-1-5-21-…`로 거부되면 아래 첫 줄로 소유자를 바꾼다. 다른 계정이 나오거나 `…가 바꿀 수 있음`으로 거부되면(복사하지 않고 옮긴 파일에는 원래 권한이 남는다) 둘째 줄로 안에 든 것의 권한을 HomeVPN 폴더에서 다시 물려받게 한다. HomeVPN 폴더 자체의 권한은 바뀌지 않는다. **이 설명서대로 새로 만든 HomeVPN 폴더에만 쓴다.** 다른 폴더나 드라이브에 쓰면 그곳을 못 쓰게 될 수 있다.

   ```
   icacls C:\ProgramData\HomeVPN /setowner *S-1-5-32-544 /T
   icacls C:\ProgramData\HomeVPN\* /reset /T
   ```

   둘째 줄 뒤에도 `C:\ProgramData\HomeVPN` 자체가 걸리면 폴더를 2번대로 만들지 않은 것이다. 새로 만들어 복사한다.

**집 출구를 쓰려면** 제어 서버용 기기 키와 인증서가 더 필요하다. 관리자 PowerShell에서 Git for Windows에 든 openssl로 키와 CSR을 만들고 공개키 지문을 읽는다.

```
$openssl = 'C:\Program Files\Git\usr\bin\openssl.exe'
cd C:\ProgramData\HomeVPN
& $openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout control.key -out device.csr -subj /CN=<이름>
& $openssl pkey -in control.key -pubout -outform DER -out control.der
(Get-FileHash control.der).Hash.ToLower()
icacls C:\ProgramData\HomeVPN /setowner *S-1-5-32-544 /T
```

마지막 줄은 소유자를 Administrators로 바꾼다. 폴더 안에 링크가 있으면 그것부터 지운다(위 준비 4번). 이 openssl이 만든 파일은 관리자 창에서도 소유자가 사용자 계정이 될 수 있고, 그러면 서비스가 거부한다.

`device.csr`과 지문, WireGuard 공개키를 관리자에게 주고 기기 인증서와 CA 인증서를 받아 같은 폴더에 복사한다(절차는 아래 "기기 승인"). `control.key`는 이 PC 밖으로 보내지 않는다. 설정의 `homes`에는 이 파일들의 Windows 경로를 적는다(JSON이라 `\\`로 쓴다).

**서비스**(화면이 쓰는 것. 화면은 저장소의 `app/`에 있고 설치 프로그램은 아직 없다)

- 관리자 창에서 `homevpn service install <사용자 SID>`로 등록하고 시작한다. SID는 그 사용자의 창에서 `whoami /user`로 본다. 프로그램은 `Program Files` 아래에 있어야 한다.
- **등록하면 그 사용자 한 명은 관리자 승인 없이 연결하고, 차단까지 해제할 수 있다.** 서비스를 시작할 수도 있다. 멈추거나 설정을 바꾸거나 지우는 것은 관리자만 된다.
- 부팅하면 서비스는 저절로 뜨지만 연결은 시작하지 않는다. 서비스가 죽거나 멈춰도 연결과 차단은 그대로다.
- **네트워크 연결에 `HomeVPN Keep`이 보이고 작업 관리자에 `homevpn.exe`가 하나 더 보이는 것은 정상이다.** 서비스가 첫 연결 때 띄운 작은 프로세스가 쓰지 않는 WireGuard 어댑터 하나를 쥐고 있다. `ipconfig`와 "네트워크 연결"에 연결 끊김으로 나온다. 주소와 키가 없고 트래픽이 지나지 않으며, 이 프로세스는 아무 요청도 받지 않는다. WireGuard 드라이버가 내려가는 순간 Windows가 블루스크린으로 멈추는 문제를 피하려고 둔다. 서비스를 멈추거나 지워도 Windows를 **다시 시작**할 때까지 남는다. **작업 관리자에서 끝내지 않는다.** 가상 머신에서 이 프로세스를 강제로 끝냈을 때 Windows가 멈춘 일이 있다(1번 해서 1번). 서비스를 지우고 다시 시작하면 프로세스와 어댑터는 없어지고 `HomeVPN Keep`의 장치 등록만 남는다. "네트워크 연결"과 있는 장치의 목록에는 나오지 않는다(장치 관리자에서 숨겨진 장치를 볼 때의 화면은 확인하지 않았다).
- 쥐지 못해도 연결은 하고, 연결돼 있는 동안 1초마다 다시 시도한다. **쥐지 못한 채 해제하면 터널을 지우지 않고 기다리며, 끝내 쥐지 못하면 해제가 실패한다.** 차단은 남고 연결 프로세스도 끝내지 않는다. 막힌 상태에서 다시 연결하는 것도 같은 까닭으로 거부한다. 화면에서 다시 해제해 보고, 그래도 안 되면 Windows를 다시 시작한 뒤 해제한다. 관리자 창에서 `homevpn disconnect`를 쓰거나 서비스를 지울 때는 사라진 쥐는 프로세스를 새로 띄우지 않으므로, 먼저 화면에서 해제한다.
- **터널은 차단이 걸려 있는 것을 확인한 뒤에만 지운다.** 다른 프로그램이 차단을 지웠으면 다시 걸고 지운다. 다시 걸 수도 없으면 터널을 남긴 채 기다리고, 해제나 다시 연결은 실패한다. 이때는 일부가 보호되지 않을 수 있다. 잠시 뒤 다시 해제하고, 그래도 안 되면 Windows를 다시 시작한다. 다시 시작하면 인터넷이 보호 없이 열릴 수 있다. 연결 프로세스가 갑자기 끝날 때(작업 관리자, 명령줄로 띄운 클라우드 연결의 Ctrl+C와 창 닫기, 집 연결의 창을 닫은 뒤 약 5초 안에 정리하지 못했을 때)는 확인하지 못한다. 그 전에 다른 프로그램이 차단을 지웠다면 보호 없이 나간다. **연결을 시작한 뒤부터 끝낼 때까지 차단이 사라지면 스스로 다시 건다.** 1초 간격으로 보므로 사라진 때부터 1초 남짓은 보호되지 않을 수 있다. 그동안 IPv6와, 물리 네트워크 카드를 직접 고르는 프로그램의 통신은 VPN 밖으로 나갈 수 있고, 연결을 시작하는 중이면 터널이 아직 없어 모든 통신이 그렇다. 화면에는 알리지 않고 `connect.log`에만 적는다(명령줄로 연결했으면 그 창). 감시의 기록은 한 연결에 200줄까지다. 다시 거는 순간 이어지던 접속은 끊길 수 있고, 그때는 프로그램이 다시 이어야 한다. 다시 걸 수 없으면 계속 다시 해 보고, 그동안 조회하면 보호되지 않는다거나 차단을 확인하지 못했다고 나온다. 연결 프로세스가 끝났거나 멈춰 있으면 다시 걸지 않는다. 차단은 두고 허용만 지워지면 되돌리지 않는다. 이때는 새지 않고 막힌다.
- 다음 경우에는 보호가 없어 아래의 블루스크린 문제가 그대로 남는다: 서비스 없이 명령줄만 쓸 때, 서비스가 뜬 뒤 화면에서 한 번도 연결하지 않은 채 관리자 창에서 `homevpn connect`를 쓸 때(화면에서 한 번 연결하면 그 뒤로 보호된다), 쥐고 있는 프로세스를 끝낼 때, 첫 WireGuard 어댑터를 만들다 실패할 때(이때 멈춘 일은 없다), 쥐지 못한 채 연결 프로세스가 갑자기 끝날 때, Windows가 꺼질 때, 다른 WireGuard 프로그램이 드라이버를 바꿀 때.
- 새 판으로 바꿀 때: 먼저 해제한다. **따로 복사해 둔 `windows-unblock.ps1`이 있으면 그것도 새 것으로 바꾼다.** 옛 것은 드라이버를 붙들고 있는 homevpn까지 끝내 Windows가 멈출 수 있다. `homevpn.exe`만 바뀌면 서비스를 멈추고, 옛 파일의 이름을 바꾸고, 새 파일을 넣고, 서비스를 시작한다(옛 파일은 쓰는 중이라 다시 시작한 뒤에 지울 수 있다). **`wireguard.dll`이 바뀌면 Windows를 다시 시작한 직후, 연결하기 전에 바꾼다.** 새 드라이버를 넣을 때 쥐고 있는 어댑터까지 모두 꺼지며 드라이버가 내려가기 때문이다.
- 지울 때는 관리자 창에서 `homevpn service uninstall`. 연결과 차단을 푼 뒤 등록을 지운다. 풀지 못하면 등록을 남기고 실패한다. 그때는 HomeVPN 서비스를 시작해 화면에서 해제한 뒤 다시 지운다. 풀었지만 디스크에 저장하지 못해도 등록을 남기고 종료 코드 3으로 끝난다. 인터넷은 되지만 곧바로 PC가 꺼지면 다시 켰을 때 막혀 있을 수 있으므로, 잠시 뒤 다시 지우고 그래도 안 되면 Windows를 다시 시작한 뒤 지운다. 지우는 도중에 전원이 끊기면 막힌 채 켜지고 서비스가 시작되지 않을 수 있다. 그때는 관리자 창에서 `homevpn service uninstall`을 다시 실행하면 풀린다. **프로그램 파일을 먼저 지우지 않는다.** 차단이 남은 채 풀 프로그램이 없어진다.

**다른 점**

- 서비스에 보내는 요청 말고, 모든 명령은 관리자 창에서 실행한다. `connect`는 연결 뒤에도 끝나지 않고 터널을 유지한다. 끊을 때는 다른 관리자 창에서 `homevpn disconnect`를 쓴다.
- 처음 연결할 때 Windows 방화벽이 homevpn의 네트워크 액세스를 허용할지 묻는 알림이 뜰 수 있다. 두 출구 모두 허용할 필요가 없다. 수신 규칙을 차단으로 바꾼 상태에서도 연결되는 것을 확인했다(서울 출구는 가상 머신, 집 출구는 실제 노트북에서 2회). 이미 허용했다면 Windows 방화벽의 인바운드 규칙에서 `homevpn.exe`를 차단으로 바꿔도 된다. "취소" 버튼을 누른 상태 자체는 확인하지 않았다.
- 집 출구가 Linux와 다른 점은 세 가지다.
  - 들어오는 연결은 허용하지 않는다. 이쪽이 먼저 보낸 곳의 응답만 받는다. 그래서 집 쪽 NAT가 목적지마다 포트를 바꾸면 Linux에서는 되는 연결이 Windows에서는 안 될 수 있다(BLOCKED로 끝난다).
  - 이미 연결된 상태에서 다시 `connect`하면 거부하고 종료 코드 2로 끝난다. 지금 연결은 그대로다.
  - 연결 프로세스가 끝나지 않으면 `disconnect`가 강제로 끝내지 않는다. 차단을 남기고 실패한다.
- 다른 프로그램이나 스크립트로 homevpn의 출력을 받으면 한글이 깨질 수 있다(출력은 UTF-8). PowerShell에서는 먼저 `[Console]::OutputEncoding = [Text.Encoding]::UTF8`을 실행한다.
- 다른 프로그램이 Windows 방화벽 엔진(WFP)을 잡고 있어 차단을 확인할 수 없으면 `status`는 상태를 답하지 않는다. 약 5초 뒤 `차단을 확인하지 못함`을 알리고 종료 코드 2로 끝난다. 차단이 없다는 뜻이 아니다. 잠시 뒤 다시 조회한다.
- 창을 닫거나 프로세스가 죽거나 재부팅하면 터널은 사라지고 차단은 남는다(`연결 프로세스 없음`). 다시 `connect`하거나 `disconnect`한다.
- 연결된 채 PC가 꺼지거나 연결 프로세스가 갑자기 끝난 뒤 다시 연결하면, 앞 연결이 남긴 WireGuard 장치 등록을 먼저 지운다. 앞 어댑터가 아직 살아 있으면 최대 5초 기다리고, 그래도 있으면 지우지 않고 `앞 연결의 WireGuard 어댑터가 아직 남아 있음`으로 끝난다(BLOCKED, 차단 유지). 잠시 뒤 다시 연결하고, 되풀이되면 PC를 다시 시작한다.
- **Windows가 멈추고 다시 시작할 수 있다(블루스크린).** 쓰고 있는 WireGuard 드라이버(WireGuardNT 1.1)가 내려가는 순간에 생긴다. 연결이 실패할 때(시험에서 실제로 멈춘 일이 있었다), 해제할 때, 연결 프로세스가 갑자기 끝날 때의 문제는, 위의 `HomeVPN Keep`이 드라이버를 쥐고 있지 않으면 아직 남아 있다. 다시 연결할 때는 위의 정리로, 남은 등록 때문에 드라이버가 한 번 더 내려가는 일을 없앴다(가상 머신에서 드라이버의 움직임을 추적해 확인). `HomeVPN Keep`이 쥐고 있는 동안에는, 멈추기 쉽게 부하를 준 CPU 1개의 가상 머신에서 해제, 연결 실패, 연결 프로세스 강제 종료, 서비스 제거와 재설치를 30번씩, 서비스 재시작과 서비스 강제 종료를 10번씩 되풀이해도 멈추지 않았고 드라이버도 내려가지 않았다. 쥐지 않는 이전 판은 같은 조건의 해제에서 첫 번째에 멈췄다. 실제로 쓸 때 얼마나 자주 나는지는 모른다. 멈춤이 관찰된 곳은 모두 CPU 1개의 가상 머신이다. CPU 4개의 가상 머신에서는 같은 부하로 드라이버를 3,951번 내리는 동안 나오지 않았다. CPU가 여럿이면 안전하다는 뜻은 아니다. 가상 머신의 시간이 멈춘 구간이 섞인 측정이고, 실제 PC에서는 재지 않았다. 다시 켜진 뒤에도 차단은 남아 있었으므로(가상 머신에서 한 번 확인) 다시 `connect`하거나 `disconnect`한다.
- 차단은 재부팅한 뒤에도, 부팅 초기부터 유지된다. 부팅 직후 Windows가 스스로 보내는 응답(TCP RST, ICMP 오류)도 막는다.
- 차단을 걸거나 풀면 그 설정을 디스크에 바로 저장한다. 직후에 전원이 끊겨도 다시 켰을 때 같은 상태로 남게 하려는 것이다. 가상 머신에서 173번 전원을 끊어, 건 차단이 없어지거나 푼 차단이 되살아난 것은 0번이었다. 실제 PC의 전원 끊기는 시험하지 않았다.
  - `차단은 걸었지만 디스크에 저장하지 못함`: 연결은 멈추고 막힌 채(BLOCKED)로 끝난다. 지금은 막혀 있지만 PC가 갑자기 꺼지면 다시 켰을 때 차단이 없을 수 있다. 다시 `connect`하거나 `disconnect`한다.
  - `경고: 차단은 풀었지만 디스크에 저장하지 못함`: 해제는 끝났다. 곧바로 PC가 꺼지면 다시 켰을 때 인터넷이 막혀 있을 수 있다. 그때는 `disconnect`나 복구 스크립트를 실행한다. 이 경고는 명령줄 출력과 `disconnect.log`에만 남고 화면에는 나오지 않는다.
  - 해제할 때와 복구 스크립트에 `-StateDir`을 주었을 때는 상태 파일을 지우기 전에 해제됨 표시를 써서 디스크에 내린다. 직후에 전원이 끊겨 파일이 되살아나도 꺼짐으로 보이게 하려는 것이다. 가상 머신에서 해제나 복구 스크립트 뒤 2초 안에 전원을 30번 끊어, 막힘으로 되살아난 것은 0번이었다. 해제 직후만 견주면 이 표시가 없던 이전 판은 6번 중 3번, 지금은 12번 중 0번이다.
  - 그래도 해제의 답이 나오기 전에 전원이 끊기거나, 표시를 쓰지 못했다는 경고(`해제한 것을 상태 파일에 저장하지 못함`)가 나온 직후에 끊기면, 인터넷은 되는데 상태가 `BLOCKED`(`killswitch_active: false`)로 남을 수 있다. 이 경고도 명령줄이나 스크립트의 출력과 `disconnect.log`에만 남고 화면에는 나오지 않는다. `disconnect`를 한 번 실행하면 지워진다. 설명서대로 두지 않은 폴더에서는 표시를 쓰지 않고 이 경고를 남기며, 상태 파일을 다루는 일의 안전도 보장하지 않는다. 남은 상태와 다른 출구로 연결하려면 먼저 `disconnect`해야 한다.
  - 이 표시를 모르는 이전 판으로 되돌릴 때는 먼저 한 번 `disconnect`한다. 표시가 든 파일이 남아 있으면 이전 판은 막힌 것으로 보고 연결을 거부한다(`disconnect` 한 번으로 정리됨).
- **이 수정이 들어가기 전 판에는 결함이 있었다.** 차단을 건 지 얼마 안 되어 전원이 끊기거나 Windows가 멈추면, 다시 켰을 때 차단이 없어 평문이 나갈 수 있었다(가상 머신에서 전원을 끊어 확인: 10초 안에는 자주, 30초 뒤에는 10번 중 0번. Windows가 멈춘 경우는 추정). 새 판으로 바꾼다.
- **2026-12-25의 이 수정이 들어가기 전 판(PR #55까지)에는 결함이 있었다.** `disconnect` 없이 다시 `connect`하면 부팅용 필터가 사라져, 재부팅 직후 약 2초 동안 평문이 나갈 수 있었다. 새 판으로 바꾼 뒤 한 번 `disconnect`하고 다시 `connect`한다. 이전 판으로 되돌릴 때는 먼저 `disconnect`한다.
- 네트워크가 막혔고 `homevpn disconnect`가 안 되면 관리자 PowerShell에서 `powershell -ExecutionPolicy Bypass -File scripts\windows-unblock.ps1 -StateDir <state_dir>`을 실행한다. 돌고 있는 homevpn을 끝내고 앱의 필터와 상태 파일만 지운다. **연결 프로세스가 있는데 `HomeVPN Keep`이 드라이버를 쥐고 있지 않으면 아무것도 바꾸지 않고 실패한다.** 그때 끝내면 Windows가 멈출 수 있기 때문이다. Windows를 다시 시작한 뒤, 연결하지 않은 채 다시 실행한다. 명령줄로만 연결했을 때는 연결 프로세스가 있는 동안 늘 이렇게 거부한다. 드라이버를 붙들고 있는 homevpn(위의 `HomeVPN Keep`)은 끝내지 않는다. 끝내면 Windows가 멈출 수 있고, 차단에는 관여하지 않는다. 어떤 homevpn인지 알 수 없는 프로세스도 끝내지 않는다. 이때 차단은 풀려도 보호 없는 연결이 남을 수 있어, 스크립트가 알리면 Windows를 다시 시작한다. 차단을 풀지 못하면 그렇게 알리고 실패로 끝난다. 그때는 Windows를 다시 시작하고, 연결하지 않은 채 다시 실행한다.

**보호되지 않거나 확인하지 못한 것**

- 차단이 걸리기 직전에 닫은 연결에 Windows가 스스로 보내는 데이터 없는 TCP 확인 패킷(ACK)은 2026-12-31의 수정(PR #82)부터 막는다. 가상 머신에서 수정 전 빌드는 150개 가운데 150개, 수정한 빌드는 150개 가운데 0개가 나갔다. 남은 한계: 집 출구의 제어 서버 주소와 포트로는 여전히 나갈 수 있다(위 `homevpn connect <집 이름>` 절의 허용 표 아래). 이것을 막는 필터 둘만 다른 프로그램이 지우면 앱이 알아채지 못한다(새 연결은 계속 막힌다). 수정 전 판의 차단이 남은 채 판을 올리면 다음에 연결할 때부터 막는다. IPv6의 빈 응답, 서울 출구, 실제 PC에서는 시험하지 못했다.
- 꺼짐에서 연결을 누르면 차단이 걸리기까지 약 0.2초(중앙값) 동안은 평소처럼 바깥으로 나간다. 막힌 채 다시 연결할 때는 나간 것이 없었다.
- **WSL2와 Hyper-V 게스트(Windows Sandbox 등)의 트래픽은 보호를 확인하지 못했다.** 호스트의 차단 필터를 지나지 않고 나갈 수 있다. 쓰고 있다면 HomeVPN이 막아 준다고 보지 말 것. 인터넷 연결 공유(ICS)로 이 PC를 거치는 다른 기기도 마찬가지다. 이 PC가 그쪽으로 보내는 ICMP 오류("조각 필요" 등)도 막혀 큰 패킷이 사라질 수 있다 **[추정]**.
- 차단한 채 부팅한 뒤 `disconnect`하면 IPv6 주소가 바로 돌아오지 않을 수 있다. 관리자 PowerShell에서 `Restart-NetAdapter -Name <어댑터 이름>`으로 바깥 어댑터를 껐다 켜면 돌아온다. 자세한 조건은 [m5-results.md](m5-results.md)의 W2 "알려진 사항".
- CPU가 2개 이상인 환경에서의 부팅 구간은 확인하지 못했다(시험용 가상 머신이 멈춰서 1개로만 시험).

## 집 PC의 Home Agent

집 PC에서 root로 돈다. 실험망에서 확인한 뒤 2026-12-23에 실제 집 PC에 systemd 유닛으로 설치했다. 다시 시작한 Agent는 직전 세션에 먼저 붙으므로 `WAITING`이 되기까지 최대 30초 기다린다. 설치와 설정은 [porting-manual.md](porting-manual.md) 7장, 세부 명령과 설치 직후 확인 목록은 [home-agent-install.md](home-agent-install.md).

```
homevpn agent            # Agent 실행. 유닛이 띄운다(homevpn-agent.service)
homevpn agent check      # 설정·키·인증서·인터페이스 이름만 확인. 시스템을 바꾸지 않는다
homevpn agent cleanup    # 정리 없이 죽은 뒤 남은 nft 표, 인터페이스, ip_forward를 되돌린다
```

- 셋 다 `HOMEVPN_AGENT_CONFIG`(기본 `/etc/homevpn/agent.json`)를 읽는다.
- `check`: 통과하면 `설정 확인: 이상 없음`(표준 오류)과 인터페이스 이름(표준 출력)을 낸다. 같은 이름의 인터페이스가 이미 있거나 채우지 않은 예시 설정이면 거부한다. 유닛의 샌드박스 안에서만 드러나는 문제(`/home`의 키 등)와 `listen_port` 겹침은 거르지 못한다.
- `cleanup`: Agent가 **돌고 있지 않을 때만** 쓴다. 반복해도 된다. 유닛에서는 멈출 때마다 `ExecStopPost`가 부른다.
- 상태 보기: `systemctl is-active homevpn-agent`, `sudo cat /var/lib/homevpn-agent/status.json`(`state`가 `WAITING`이면 연결을 기다리는 중, `last_check_unix`가 최근이면 제어 서버에 닿음), `journalctl -u homevpn-agent`, 막힌 시도는 `sudo nft list table inet homevpn_agent`의 counter.
- 유닛이 `failed`면(60초에 5번 넘게 다시 시작) 원인을 고친 뒤 `sudo systemctl reset-failed homevpn-agent && sudo systemctl start homevpn-agent`.

## 제어 서버 관리 명령

제어 서버 기기에서 실행하는 로컬 명령이다. 원격 관리 API는 없다. openssl은 `init`에 3.0 이상, `sign`·`sign-server`·`register`에는 1.1.1 이상이 필요하다. 아래 예는 개발 환경의 형태다(저장소 루트에서 `uv sync --locked`로 만든 가상환경, `<디렉터리>`는 `init`이 만든 디렉터리).

```
.venv/bin/python -m control.admin --dir <디렉터리> <명령> ...
```

**서울 서버에서는** `cd /opt/homevpn-control` 뒤 시스템 `python3`으로 부른다. `approve`만 root(`sudo PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control ...`), 나머지는 서비스 계정(`sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control ...`)으로 한다. 이유와 전체 절차는 [porting-manual.md](porting-manual.md) 6.4.

**CA 키와 승인 절차.** 코드는 승인을 서명(`sign`, CA 키가 있는 곳)과 등록(`register`, 서버)으로 나눴다. CA 키를 서버 밖으로 옮기는 일은 아직 끝나지 않았다(서버의 `ca.key`를 지우지 않았다. 그때까지는 서버가 뚫리면 CA 키도 넘어간다). 그래서 아래 "기기 승인"은 이전 전과 이전 뒤를 나눠 적는다.

| 명령 | 하는 일 |
|---|---|
| `init --server-name <주소 또는 도메인>` | 사설 CA와 서버 인증서를 만든다. 이미 있으면 멈춘다 |
| `sign <이름> <CSR 파일> --expect <공개키 지문> --out <인증서 파일>` | CA 키가 있는 곳에서 기기 인증서만 서명한다. CSR 주체가 `CN=<이름>`이어야 한다. DB를 쓰지 않는다 |
| `register <이름> <client\|home> <인증서 파일> <WireGuard 공개키>` | 서버에서 CA 키 없이 등록한다. 이 CA의 기기 인증서이고 이름이 같을 때만 |
| `sign-server <CSR 파일> --server-name <주소> --out <인증서 파일>` | CA 키가 있는 곳에서 서버 인증서를 서명한다(갱신용) |
| `approve <이름> <client\|home> <CSR 파일> <WireGuard 공개키> --expect <공개키 지문> --out <인증서 파일>` | `sign` + `register`. CA 키와 DB가 한곳에 있을 때(실험망, 이전 전의 실서버) |
| `pair <client 이름> <home 이름>` | 이 클라이언트가 이 집 PC와 세션을 열 수 있게 한다 |
| `unpair <client 이름> <home 이름>` | 기기는 그대로 두고 쌍의 승인만 취소한다. 취소 시각(epoch 초)을 출력한다 |
| `pairs` | 쌍의 승인·취소 이력(JSON). `approved`는 지금 승인돼 있는지, `approved_at`이 `null`이면 승인 시각을 모르는 쌍 |
| `revoke <이름>` | 제어 서버에서만 기기 폐기. 폐기 시각(epoch 초)을 출력한다. 서울 서버에서는 [게이트웨이까지 함께 폐기하는 명령](#기기-폐기서울-서버)을 쓴다 |
| `list` | 등록 기기(이름, 역할, 인증서 지문, WireGuard 공개키, 승인·폐기 시각, 활성 세션 수) |
| `stats` | DB의 세션 수(발급, 폐기나 쌍 취소로 끝남, 만료). `sessions_ended_by_revoke`에는 쌍 취소로 끝난 세션도 들어간다 |

### 기기 승인

1. 기기에서 키와 CSR을 만들고 공개키 지문을 확인한다. 개인키는 기기 밖으로 보내지 않는다.

   ```
   openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout device.key -out device.csr -subj /CN=<이름>
   openssl pkey -in device.key -pubout -outform DER | sha256sum
   ```

   CSR의 주체는 정확히 `CN=<이름>`이어야 한다. Windows의 Git Bash에서는 `/CN=…`이 경로로 바뀌므로 `MSYS_NO_PATHCONV=1 openssl req …`처럼 앞에 붙인다. openssl 1.1.1에는 `-noenc`가 없으므로 `-nodes`로 바꾼다.

2. CSR 파일과 기기의 WireGuard 공개키를 CA 키가 있는 곳으로 옮긴다. 지문은 기기 화면에서 읽어 따로 전달한다(CSR과 같은 경로로 받지 않는다).
3. 승인한다. 지문이 CSR과 다르거나 CSR 주체가 `CN=<이름>`이 아니면 서명하지 않는다.
   - **이전 전(지금 실서버, 실험망):** 서버에서 한 번에.

     ```
     .venv/bin/python -m control.admin --dir <디렉터리> approve <이름> client device.csr <WireGuard 공개키> --expect <지문> --out device.pem
     ```

   - **이전 뒤(CA 키가 서버 밖에 있을 때):** CA 키가 있는 곳에서 서명하고, 인증서만 서버로 보내 등록한다.

     ```
     python -m control.admin --dir <CA 보관 폴더> sign <이름> device.csr --expect <지문> --out device.pem
     .venv/bin/python -m control.admin --dir <디렉터리> register <이름> client device.pem <WireGuard 공개키>
     ```

     서울 서버에서 쓰는 명령 전체(인증서 옮기기, 계정)는 [porting-manual.md](porting-manual.md) 6.4. 이전 뒤 서버에서 `approve`는 `CA 키 없음`으로 멈춘다.

4. `device.pem`과 `ca.pem`을 기기로 돌려준다.

이름은 영문자, 숫자, `_`, `-` 1~32자다. 같은 이름은 다시 승인하지 않는다. `sign`은 `서명: <이름>, 인증서 SHA-256 <지문>`, `register`는 `등록: <이름> (<역할>), 인증서 SHA-256 <지문>`을 출력한다(코드로 확인). `approve` 출력(격리 네임스페이스에서 실제 관측, 지문은 가렸다):

```
승인: laptop (client), 인증서 SHA-256 <지문>
CSR의 공개키가 확인한 지문과 다름: 승인하지 않음
이미 등록된 이름: laptop
```

### 쌍 승인, 폐기, 목록, 집계

```
$ .venv/bin/python -m control.admin --dir <디렉터리> pair laptop homepc
쌍 승인: laptop ↔ homepc
$ .venv/bin/python -m control.admin --dir <디렉터리> stats
{"sessions_issued": 1, "sessions_ended_by_revoke": 0, "sessions_expired": 0, "rejections": {}}
$ .venv/bin/python -m control.admin --dir <디렉터리> revoke homepc
1797865302.202129
```

- 폐기는 다음 요청부터 반영된다. 서버가 요청마다 인증서 지문을 DB와 대조한다. 폐기한 기기의 요청은 `{"error": "revoked_device"}`(403)로 거부된다. 그 기기가 속한 활성 세션도 끝난다. 집 PC의 Home Agent는 클라이언트 폐기를 다음 승인 조회(기본 2초 간격)에서 알아채고 터널을 끊는다.
- `pair`는 첫 인자가 client 역할, 둘째가 home 역할 기기여야 한다. `revoke`는 없거나 이미 폐기한 기기면 실패한다. 둘 다 `거부: ` 한 줄과 종료 코드 1로 끝난다(격리 네임스페이스에서 실제 관측):

  ```
  거부: pair는 client 역할 기기와 home 역할 기기여야 한다
  거부: 없거나 이미 폐기된 기기: nobody
  ```

- `unpair`는 그 쌍의 활성 세션과 후보도 끝낸다. 두 기기의 등록과 다른 쌍은 그대로다. 폐기된 기기가 든 쌍도 취소할 수 있다. 승인되지 않은 쌍이면 `거부: 승인된 쌍이 아님: ...`과 종료 코드 1로 끝난다.
- 다시 승인하려면 `pair`를 한 번 더 부른다. 지난 이력은 남고 새 줄이 생긴다. 집 PC의 Home Agent는 거부된 동안 30초마다 확인하므로, 다시 승인한 뒤 최대 30초쯤 지나야 연결된다.
- 이력이 생기기 전에 승인한 쌍의 `approved_at`은 `null`이다. 실제 시각을 알 수 없어 지어내지 않았다.
- 관리 CLI의 `stats`의 `rejections`는 항상 비어 있다. 거부 수는 서버 프로세스 메모리에 있고, 서버를 다시 시작하면 0부터 센다. 거부 수는 등록 기기의 인증서로 서버의 `GET /stats`를 불러 본다. 예(격리 네임스페이스에서 실제 관측):

  ```
  $ curl -s --cacert ca.pem --cert device.pem --key device.key https://<제어 서버>:8443/stats
  {"sessions_issued": 1, "sessions_ended_by_revoke": 1, "sessions_expired": 0, "rejections": {"tls_handshake_failed": 1, "revoked_device": 1}}
  ```

- 서버 로그(표준 오류, 서울 서버에서는 `journalctl -u homevpn-control`)는 요청마다 한 줄이다. 기기 이름, 동작, 세션 ID 앞 8자, 상태 코드, 거부 사유만 남고 키, 지문 전체, 후보 주소, 접속 IP는 남지 않는다.

  ```
  2026-12-22T00:01:42 device=- op=tls status=rejected error=SSLError
  2026-12-22T00:01:42 device=laptop op=open_session session=<앞 8자> status=200
  2026-12-22T00:01:42 device=- op=GET ? session=- status=403 reason=revoked_device
  ```

### 기기 폐기(서울 서버)

**제어 서버의 `revoke`만으로는 서울 게이트웨이의 피어가 남는다.** 서울 서버에서는 둘을 함께 하고 확인까지 하는 명령을 쓴다. 2026-12-23에 서울 서버에 설치했다. 실험망(`make lab-revoke`)과 서버 안의 격리된 임시 환경에서 확인했고, 게이트웨이에 피어가 있는 실제 기기를 이 명령으로 폐기한 적은 아직 없다([control-deploy-results.md](control-deploy-results.md)의 "2026-12-23 갱신").

```
sudo python3 /opt/homevpn-control/revoke_device.py <기기 이름>
```

제어 서버의 폐기, `gateway.conf`의 `PEERS`에서 피어 제거, 떠 있는 인터페이스에서 피어 제거를 차례로 한다. 끝에 실제 상태를 다시 읽어 다섯 줄로 알린다. 게이트웨이를 다시 시작하지 않아 다른 기기의 터널은 끊기지 않는다.

| 줄 | 확인하는 것 |
|---|---|
| 제어 서버의 폐기 | 폐기 시각이 기록됨 |
| 제어 서버의 활성 세션 | 0개 |
| 게이트웨이에서 찾은 피어 | 등록된 공개키의 피어가 있었음(이번이나 지난 실행에서) |
| 게이트웨이 설정의 피어 | `PEERS`에 없음(재부팅 뒤에도 올라오지 않음) |
| 게이트웨이 인터페이스의 피어 | 지금 떠 있는 WireGuard에 없음 |

- 하나라도 `실패`면 종료 코드 1로 끝난다. 확인하지 못한 것(인터페이스가 내려감, 설정을 읽지 못함)도 `실패`다. 고친 뒤 같은 명령을 다시 실행한다.
- `등록된 공개키의 피어를 찾지 못함`: 게이트웨이에 다른 키로 들어 있을 수 있다. 출력에 나오는 남은 피어를 보고 손으로 지운다([porting-manual.md](porting-manual.md) 9장). 남은 피어에 이 기기의 것이 없으면(집 출구만 쓰던 기기, 이미 손으로 지움, 지난 실행이 인터페이스에서만 지움) `--no-gateway-peer`를 붙여 다시 실행한다.
- `폐기되지 않은 다른 기기(...)가 같은 공개키를 써서`: 제어 서버에서만 폐기하고 게이트웨이는 건드리지 않는다. WireGuard 키는 그대로 두고 인증서만 새 이름으로 갱신했을 때 나온다. 그때는 더 할 일이 없다.
- 실행하는 동안 `gateway.conf`를 편집하거나 `homevpn-gateway`를 다시 시작하지 않는다. 지운 피어가 되살아날 수 있다. 이 명령끼리는 겹쳐 실행해도 차례로 처리한다.
- 집 출구의 터널은 서버에서 볼 수 없다. 집 PC의 `status.json`에서 `state`가 CONNECTED가 아니고 `last_cut`의 시각이 폐기 뒤인지 본다.

폐기한 기기로 서울 출구에 `connect`하면 핸드셰이크가 거부되어 BLOCKED(`게이트웨이 핸드셰이크 시간 초과`)로 끝난다.

## 서울 게이트웨이 운영 중 확인

서버에서 실행한다. 설치는 [porting-manual.md](porting-manual.md)의 4장.

| 확인 | 명령 | 정상 |
|---|---|---|
| 유닛 상태 | `systemctl status homevpn-gateway` | `active (exited)`, enabled |
| 터널 | `ip -d link show wg0` | wireguard, mtu 1420, UP |
| 필터 | `sudo nft list table inet homevpn_gateway` | 표가 있음 |
| 차단 카운터 | 위 출력의 `ip daddr @blocked_destinations counter packets N ...` | 터널에서 메타데이터, 사설망, 서버 자신의 공인 IP로 가려다 막힌 패킷 수. 늘었다면 연결된 기기가 그쪽으로 보내려 했다는 뜻이다 |
| 전달 | `sysctl net.ipv4.ip_forward` | 1 |
| 확인 엔드포인트 | `systemctl is-active homevpn-egress` | active. `journalctl -u homevpn-egress`에는 메타데이터 조회 실패만 찍힌다 |

- **손으로 `nft flush ruleset`을 했을 때:** 게이트웨이의 필터와 주소 변환만 사라지고 wg0와 `ip_forward=1`은 남는다. 터널 트래픽이 필터 없이 전달될 수 있으므로 바로 `sudo systemctl restart homevpn-gateway`를 부른다. `nftables.service`를 재시작한 경우에는 유닛이 따라 다시 올라간다.
- **유닛이 failed일 때:** `journalctl -u homevpn-gateway`로 원인을 보고 고친 뒤 `sudo systemctl restart homevpn-gateway`. `up`이 중간에 실패하면 `ip_forward`는 켜지지 않는다(전달 없음).
- **설정을 바꿨을 때(피어 추가·삭제):** `sudo systemctl restart homevpn-gateway`. 확인 엔드포인트도 함께 다시 올라온다. 터널 대역을 바꿨다면 `homevpn-egress.service`의 `IPAddressAllow`도 바꾼다.

## 알려진 제약

실제 호스트에서 검증하지 않은 것과 아직 없는 것이다. 자세한 목록은 [m1-results.md](m1-results.md)의 "실제 호스트 적용 전에 남은 일"과 [m2-control-results.md](m2-control-results.md)의 "실서버 배포 전에 남은 일"에 있다.

- Linux 클라이언트는 실제 노트북에서 실행하지 않았다. 실서버 검증의 Linux 클라이언트는 집 PC의 격리 네임스페이스였고, 바깥 캡처는 slirp4netns의 `tap0`에서 했다(호스트 바깥의 실제 패킷은 아니다). 실제 회선의 경로 MTU가 1500보다 작은 경우는 시험하지 않았다.
- Linux: 차단표가 DHCP 갱신(UDP 67/68)과 IPv6 RA/ND도 막는다. 연결이 길어지면 주소 임대가 끝나 바깥 연결이 끊길 수 있다.
- `/etc/resolv.conf`가 심볼릭 링크(systemd-resolved)면 연결을 거부한다. NetworkManager가 연결 중에 `resolv.conf`를 다시 쓰면 DNS가 실패한다(누수는 아님).
- Linux: 재부팅 뒤 자동 정리가 없다. 재부팅하면 `homevpn disconnect`를 직접 부른다.
- 동시 실행 잠금이 없다. `connect`와 `disconnect`를 동시에 부르지 않는다.
- 개인키 파일의 권한을 검사하지 않는다. 직접 0600, root 소유로 둔다.
- `reach_check` 대상이 죽거나 막히면 출구가 정상이어도 BLOCKED가 된다.
- 집 출구: 폐기나 Agent 쪽 단절을 클라이언트가 알기까지 약 10초 걸린다(상대의 응답이 그만큼 없어야 경로 단절로 본다). 그동안에도 Agent가 피어를 지워 터널로 흐르지 않고 평문도 나가지 않는다. `status`는 약 4초에 BLOCKED로 보고한다(실험망 3.8~4.1초).
- 집 출구: 연결성 검사 단계는 Home Agent가 알린 후보 주소로만 UDP를 허용한다. 여러 공인 IP를 쓰는 NAT(일부 CGNAT) 뒤의 Agent가 다른 주소에서 검사를 보내면 ICE가 실패할 수 있다(코드 확인, 시험 안 함). 막는 쪽으로 실패하므로 누수는 아니다.
- 집 출구: 같은 집 LAN 안에서는 공유기의 헤어핀 NAT가 없으면 연결되지 않는다(Agent가 host 후보를 거른다).
- 집 출구: **느린 PC나 백신 검사와 겹치면 새 연결이 제한 시간에 걸려 BLOCKED가 될 수 있다.** `connect_timeout_seconds`는 `connect`를 시작할 때부터 한 번만 세고, ICE 연결 뒤 어댑터와 경로를 만드는 시간도 들어간다. CPU 1개짜리 Windows 가상 머신에서 중계로 새로 연결할 때 한 번 `Home Agent 핸드셰이크 시간 초과`로 실패했다(제한 15초). 같은 단계의 나머지 실행 3회는 성공했다. 그때 백신 검사가 돌고 있었으나 그것이 원인이라는 것은 추정이다. 평문은 나가지 않았다. 다시 `connect`하고, 되풀이되면 이 값을 늘린다.
- 집 출구(Windows): 다른 `homevpn.exe` 프로세스도 같은 실행 파일이면 연결 중의 바깥 허용(제어 서버와 상대 주소)을 쓸 수 있다.
- 집 출구(Windows): 연결 중 터널 어댑터를 끄거나 지우면 복구하지 못하고 5분 뒤 BLOCKED로 끝난다(코드로 확인, 실행하지 않음).
- 집 출구(Windows): NIC가 여럿이면 제어 서버에 먼저 이어진 NIC를 그 시도 동안 쓴다. TCP를 대신 받아 주는 망(로그인 페이지가 있는 Wi-Fi 등)의 NIC가 먼저 이어지면 그 시도가 실패할 수 있다(시험 안 함).
- 집 출구: 이 기기의 인증서가 만료되면 제어 서버에 닿지 못한 것과 구분하지 못해, 복구 중이면 5분 동안 다시 시도한 뒤 BLOCKED로 끝난다(코드로 확인, 실행하지 않음). 그동안 차단은 유지된다.
- 집 출구(Linux): 새 판으로 연결한 것을 M3 전의 옛 판으로 해제하면 규칙 `from <이 기기의 주소> table main protocol 86`이 남는다. 연결은 풀리고 인터넷도 된다. 새 판의 `disconnect`나 `ip -4 rule flush pref 31999 table main protocol 86`으로 지운다. 재부팅해도 없어진다.
- 집 출구(Linux): 이 기기의 바깥 주소에 직접 묶은 프로그램의 연결은 터널이 아니라 바깥 인터페이스로 향하고 차단표가 막는다. 나가지는 않지만 그 프로그램은 연결되지 않는다. **이런 통신은 이제 차단표만이 막는다.** 연결된 채 다른 프로그램이 차단표를 지우면(`nft flush ruleset` 등) 터널 밖으로 나간다. 전에는 이런 통신도 터널 경로로 갔으므로 안전장치가 하나 줄었다. 차단표가 없으면 `status`가 `보호되지 않음`으로 알린다.
- 연결 중에는 이 기기가 하는 IP 전달(브리지, 컨테이너 사이)도 터널로 가는 IPv4 말고는 막힌다.
- 연결 중에는 게이트웨이 공인 주소의 SSH에 닿지 않는다. 서버 관리는 VPN을 끈 상태에서 한다.
- `homevpn`의 제어 서버 클라이언트는 집 출구 연결, 집 PC의 `homevpn agent`, 실험 전용 `homevpn peer`에서 쓴다. 서울 출구는 제어 서버 없이 설정 파일만으로 동작한다.
- **서울 출구에 연결된 동안은 제어 서버에 닿지 않는다.** 게이트웨이가 터널에서 자기 공인 IP로 가는 것을 막기 때문이다(차단 대역). 지금은 서울 출구와 집 직접 연결을 함께 쓰지 않으므로 문제가 없다. 관리 명령도 서버 안에서 한다.
- 집 출구는 실제 회선에서 임시 EC2(3회)와 휴대폰 핫스팟의 Windows 노트북(8회)으로 확인했다. 처리량, 장시간 유지, 다른 통신사, 실제 Linux 노트북, 집 출구로 연결한 채 다른 회선으로 바꾸는 네트워크 전환은 확인하지 않았다. 연결한 채 재부팅은 노트북에서 1회 확인했다. Agent는 클라이언트 하나만 받으므로 기기를 바꾸면 `agent.json`의 `peer`와 `peer_public_key`도 바꾼다.
- 집 출구: Agent가 집 공인 주소를 확인하지 못하면(STUN 무응답이고 직접 가진 공인 주소도 하나가 아닐 때) 연결되지 않는다. 그 주소를 막을 수 없어 터널을 열지 않는다.
- 집 출구: Agent는 연결을 시작할 때 본 집 공인 주소를 터널에서 막는다. 연결 중에 집 공인 주소가 바뀌면 새 주소는 다음 연결부터 막힌다. 업링크가 둘인 집 PC에서는 한쪽 공인 주소를 막지 못할 수 있다(코드로 확인, 시험 안 함).
- 집 출구: 진단 포트가 답하는 집 주소는 Agent가 STUN으로 본 주소다. 같은 내부 주소를 같은 공인 주소로 묶지 않는 NAT나 업링크가 둘인 집 PC에서는 터널 트래픽의 실제 송신 주소와 다를 수 있다(RFC 근거, 실측 아님).
- 제어 서버의 미정 사항: 로그 보관 기간, DB 자동 백업. 지금의 수동 절차는 [porting-manual.md](porting-manual.md) 9장의 "제어 서버 운영".
- `homevpn peer`는 격리 실험망 전용이다(`lab/lab.sh`가 부른다). 사용법 출력에도 없고 실제 기기에서 쓰지 않는다.
