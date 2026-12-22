# 서울 서버 STUN 응답기 결과

작성일: 2026-12-22. 권장안은 `docs/ca-offline.md` 부록이다. 이 문서는 구현, 실험망 검증, 실서버 설치 결과를 담는다. **2026-12-22에 사용자 승인을 받아 서울 서버에 설치했고, 인터넷을 거쳐 응답을 확인했다**(아래 "실서버 결과").

## 결론

- `scripts/stun_responder.py`: 표준 라이브러리로 쓴 응답기(76줄). RFC 5389 Binding 요청에 `XOR-MAPPED-ADDRESS` 하나만 담은 32바이트 응답을 보낸다. 그 밖의 데이터그램은 버린다.
- 실험망의 STUN을 이 응답기와 nft 규칙으로 바꾼 `make lab-stun`(lab-rust 5회, lab-agent 3회, lab-home 1회)이 모두 합격했다. 후보 교환은 `lab/server.py`가 그대로 맡는다.
  - Rust 피어는 NAT 뒤에서 이 응답기로 srflx 후보를 얻었다. 양쪽 모두 상대의 srflx 후보(203.0.113.10/20)로 연결됐다.
  - Home Agent는 이 응답기로 얻은 자기 공인 주소(srflx 203.0.113.20)를 터널 차단 목록에 넣었다.
  - `connect home`(lab-home)도 이 응답기로 집에 직접 연결했다. Agent 쪽 경로는 상대의 srflx 후보였다.
- 출발지별 nft 제한을 격리 네임스페이스에서 쟀다. 한 출발지가 50개를 몰아서 보내면 10개에 응답했다. 1.2초 뒤 다시 50개를 보내면 7개에 응답했다.

## 구성

| 항목 | 내용 |
|---|---|
| 응답기 | `scripts/stun_responder.py --listen 0.0.0.0:3478 --per-second 200`. IPv4만 쓴다. 상태도, 로그도 없다 |
| 응답 조건 | 메시지 유형 0x0001, 매직 쿠키 0x2112A442, 헤더의 길이 필드가 실제 길이와 같고 4의 배수일 때만 답한다. 속성이 붙은 요청에도 답하지만 속성은 읽지도 되돌리지도 않는다. 548바이트보다 긴 요청은 549바이트까지만 읽혀 길이가 맞지 않으므로 버린다(시험) |
| 응답 | Binding Success, 요청의 트랜잭션 ID, `XOR-MAPPED-ADDRESS`(요청이 온 주소와 포트). 32바이트로, 가장 작은 요청 20바이트의 1.6배다. 요청이 온 주소로만 보낸다 |
| 전체 상한 | 1초 창마다 응답 200개. 넘으면 응답하지 않는다 |
| 출발지별 제한 | `scripts/stun-firewall.nft`. 별도 표 `inet homevpn_stun`. UDP 3478에 출발지마다 초당 5개, 몰아서 10개. 넘는 것은 버리고 센다. 출발지 집합은 65536개까지다. 가득 차면(위조 출발지가 1분 안에 그보다 많으면) 새 출발지는 제한 없이 통과하고 응답기의 전체 상한만 남는다. 게이트웨이 표(`homevpn_gateway`)나 제어 서버 표(`homevpn_control`)와 겹치지 않는다 |
| 유닛 | `scripts/homevpn-stun.service`. `DynamicUser`, `ExecStartPre=+nft -f`, `PartOf`와 `ReloadPropagatedFrom=nftables.service`(ruleset이 비워지면 다시 건다), `Restart=always`, 샌드박스(제어 서버 유닛과 같은 항목, `RestrictAddressFamilies=AF_INET`, `MemoryMax=64M`, `TasksMax=4`) |
| 송신 제한 | 응답 상대가 인터넷의 아무 주소라 허용 목록은 쓸 수 없다. `IPAddressDeny=169.254.0.0/16 10.66.0.0/24`로 메타데이터와 게이트웨이 터널 대역만 막는다 |
| 설치 | `scripts/install-stun.sh`. 코드, nft, 유닛을 넣고 다시 시작한다. 설치와 갱신이 같은 명령이다 |

증폭을 묶는 방식: 출발지를 속인 요청에서 "출발지"는 피해자다. 그래서 피해자 한 곳이 받는 응답은 초당 5개 × 32바이트(몰아서 10개)로 묶인다. 여러 피해자로 나눠 쏘면 전체 상한 초당 200개 × 32바이트, 약 6.4KB/s가 최대다. 정상 클라이언트는 연결 시도마다 소켓당 요청을 3개 이하로 보낸다(`client/src/ice.rs`, 0.5초씩 3회).

## 서버 설치

개발 PC에서 저장소 최상위에서 실행한다. `<서버>`는 SSH 접속 이름이다. 제어 서버 설치와 같은 방식이다. 되돌리기 예약을 먼저 건다.

1. 설치 전에 nft 되돌리기 예약을 건다. `ssh <서버> 'sudo systemd-run --on-active=5min --unit=homevpn-stun-revert sh -c "systemctl disable --now homevpn-stun; nft delete table inet homevpn_stun"'`
2. 설치한다. 끝에 `active`가 나와야 한다.

   ```bash
   tar cf - scripts/stun_responder.py scripts/stun-firewall.nft scripts/homevpn-stun.service scripts/install-stun.sh |
     ssh <서버> 'source=$(mktemp -d) && tar xf - -C "$source" && (cd "$source" && sudo bash scripts/install-stun.sh); status=$?; rm -rf "$source"; exit $status'
   ```

3. 새 SSH 접속이 되는지(nft 표는 UDP 3478에만 걸리지만 규칙대로 확인한다), `systemctl is-active homevpn-stun`이 active인지, `sudo nft list table inet homevpn_stun`에 표가 있는지, 기존 서비스와 nft 표가 그대로인지 확인한 뒤 예약을 취소한다. 하나라도 이상하면 취소하지 않고 되돌아가게 둔다. 예약된 되돌리기는 서비스와 nft 표만 없앤다. 파일까지 지우려면 아래 "되돌리기"를 실행한다. `ssh <서버> 'sudo systemctl stop homevpn-stun-revert.timer'`
4. 사용자가 Lightsail 방화벽에서 UDP 3478(모든 IPv4)을 연다.
5. 확인: 밖의 기기에서 Binding 요청을 보내 자기 공인 주소가 돌아오는지 본다. 같은 출발지에서 몰아서 보낸 요청은 10개까지만 응답해야 한다. `sudo nft list table inet homevpn_stun`의 counter가 버린 수다. 서울 출구 터널에 연결된 기기는 이 서버의 공인 IP에 닿지 못하므로 터널 밖에서 시험한다.

갱신(코드 변경 뒤): 같은 설치 명령을 다시 실행한다.

### 실서버 결과(2026-12-22)

`main` 0176fab의 파일을 위 순서로 설치했다. Lightsail의 UDP 3478(모든 IPv4)은 사용자가 열었다. 서버는 Ubuntu 24.04.5, systemd 255, nftables 1.0.9, Python 3.12.3이다.

| 항목 | 결과 |
|---|---|
| 설치 | `active`, 재시작 0회. 0.0.0.0:3478에서 듣는다 |
| 되돌리기 예약 | 설치 전에 걸고, 새 SSH 접속·서비스·nft 표를 확인한 뒤 취소했다. 타이머가 없어진 것을 확인했다. 예약된 되돌리기 자체는 실행해 보지 않았다 |
| 기존 서비스와 nft 표 | 게이트웨이, 송신 IP 확인, 제어 서버의 시작 시각이 설치 전후로 같다(재시작 없음). `homevpn_gateway`, `homevpn_control` 표가 남아 있다 |
| 인터넷 경유 Binding | 개발 PC(서울 터널 밖)에서 보낸 요청에 32바이트 응답. 돌아온 주소가 `checkip.amazonaws.com`이 본 공인 IPv4와 같다 |
| 출발지별 제한 | 같은 출발지에서 50개를 몰아 보내 10개에 응답(1회). nft counter는 40개 |
| `systemd-analyze verify` | 경고 없음 |
| `systemd-analyze security` | 1.5 OK |
| 메모리, 태스크 | 약 6MB, 1개 |

### 되돌리기

```bash
ssh <서버> 'sudo systemctl disable --now homevpn-stun; sudo nft delete table inet homevpn_stun;
  sudo rm -f /etc/systemd/system/homevpn-stun.service && sudo rm -rf /opt/homevpn-stun && sudo systemctl daemon-reload'
```

Lightsail 방화벽의 UDP 3478도 닫는다. 응답기는 데이터를 남기지 않는다(`DynamicUser`, 쓰기 경로 없음).

## 검증

| 항목 | 방법 | 결과 |
|---|---|---|
| 단위 시험 `tests/test_stun_responder.py` 5개 | `make test`(57개, 리뷰 반영과 main 병합 뒤 같은 수) | 통과. 응답이 32바이트이고 RFC 5389대로 풀면 요청자 주소와 포트가 나온다. 속성이 붙은 요청에는 속성 없이 답한다. 짧음, 응답, 지시, RFC 3489, 길이 필드 불일치(큼, 작음), 4바이트 정렬 아님, STUN 아님에는 답하지 않는다. 전체 상한이 동작한다. 실제 소켓에서 STUN 아닌 것과, 잘린 크기에 길이 필드를 맞춘 긴 요청에는 답하지 않고 Binding에는 답한다 |
| `make lab-stun` | 실험망 `pub`에서 `stun-firewall.nft`를 걸고 응답기를 띄운다. `lab.server --no-stun`이 후보 교환만 맡는다 | lab-rust(fixed, control 3회, blocked)와 lab-agent 3회(통과 36, 실패 0) 모두 합격. control에서 새 판정 "STUN 응답기로 얻은 srflx 후보로 연결"이 통과했다(NAT 뒤라 srflx는 이 응답기에서만 나온다) |
| lab-agent의 새 판정 | "Agent가 STUN으로 얻은 자기 공인 주소(srflx 203.0.113.20)를 막음". 전에는 값만 적었다 | 기존 STUN(`lab.server`)과 응답기 양쪽에서 통과 |
| nft 출발지별 제한 | Target PC의 격리 네임스페이스(`unshare -rn`)의 lo에서 nft 파일을 걸고 한 출발지로 Binding 50개 | 응답 10개. 1.2초 뒤 다시 50개를 보내면 7개. 다시 읽기(`nft -f` 두 번)에서 표 하나만 남음 |
| 기존 실험망 | main `d6c4991` 병합 뒤 `make lab-fixed`, `lab-direct`, `lab-blocked`, `lab-control`, `lab-rust`, `lab-agent`, `lab-home`, `lab-home-blocked`, `make client-check` | 모두 합격 |
| 잘린 긴 요청 시험이 결함을 잡는지 | 고치기 전 코드(`recvfrom(548)`)로 같은 소켓 시험을 돌림 | 실패(잘린 요청에 답함). 고친 코드는 통과 |
| 유닛 파일 | Target PC(Rocky 9)의 `systemd-analyze verify` | 서버에 없는 경로(`/opt/homevpn-stun`) 말고는 경고 없음. Ubuntu 24.04에서는 설치 뒤 경고 없음("실서버 결과") |

실행하지 못한 것:
- 실서버의 STUN을 쓰는 집 직접 연결(Home Agent와 `connect home`).
- 설치 뒤 서버 재부팅과 `nftables.service` 재시작 때 표가 다시 걸리는지.
- 서버에서 실제 공격 규모의 부하 시험.

실험망에서 응답기를 쓸 때 "서버 경유 비STUN UDP 0바이트" 판정(judge)과 lab-agent의 "STUN 서버를 지난 비STUN UDP 0바이트"는 `lab.server`가 UDP를 받지 않으므로 늘 참이다. 이 응답기는 받은 데이터를 다른 곳으로 보내지 않는다(코드로 확인).

## 클라이언트 설정(코드로 확인, `client/`는 고치지 않음)

- Home Agent: 설정 파일의 `stun_server`(`IPv4:포트`)가 이미 있다(`client/src/agent.rs`). 서울 서버의 공인 IP와 3478을 넣는다.
- `homevpn peer`(실험용 피어): 별도 STUN 설정이 없다. `--server` 주소의 3478 고정이다(`client/src/peer.rs`의 `STUN_PORT`). 실서버에서는 `--server`가 STUN 서버를 가리켜야 한다.
- 노트북 쪽 `connect home`: 설정의 `stun_server`가 있다(`client/src/home.rs`, `lab/home.sh`). 킬 스위치가 이 주소로 가는 STUN만 허용한다.

## 매뉴얼

구성, 반사 공격 방지, 설치·갱신, 점검, 되돌리기는 [porting-manual.md](porting-manual.md) 6.10으로, 포트는 2장, `make lab-stun`은 3장, `stun_server` 설정은 [usage.md](usage.md)의 "설정 파일"로 옮겼다.
