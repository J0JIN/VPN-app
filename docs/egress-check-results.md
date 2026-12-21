# 송신 IP 확인 엔드포인트 결과

실행일: 2026-12-22(KST). 아래 수치는 이 날 서울 게이트웨이와 집 PC(Target PC)의 격리 네임스페이스에서 실제로 관측한 값이다.

## 결론

- 서울 게이트웨이에 송신 IP 확인 엔드포인트(`10.66.0.1:8080`, 터널 안에서만)를 올렸다. 클라이언트 설정의 `egress_check`를 `"10.66.0.1:8080"`으로 바꾸면 공용 확인 서비스 없이 CONNECTED까지 간다. `client/`는 고치지 않았다.
- `lab/real_exit.sh`를 새 엔드포인트로 돌려 통과 32, 실패 0(재부팅 전후 각 1회).
- 게이트웨이가 자기 공인 IP를 모르면(메타데이터 차단) 클라이언트는 BLOCKED로 끝났다(통과 9, 실패 0, 2회).
- 서버 재부팅 뒤 게이트웨이와 엔드포인트가 자동으로 올라왔다.

## 설계

### 게이트웨이가 자기 송신 공인 IP를 아는 방법

인스턴스 메타데이터(IMDSv2, `http://169.254.169.254/latest/meta-data/public-ipv4`)에서 읽는다.

| 방법 | 신뢰 근거 | 버린 이유 / 고른 이유 |
|---|---|---|
| 메타데이터(IMDSv2) | 하이퍼바이저가 주는 링크 로컬 응답. 인터넷을 거치지 않아 경로 중간에서 위조할 수 없다. 서버에서 v1(토큰 없음)은 401로 거부되고 v2는 고정 IP(`homevpn-gateway-ip`)를 돌려주는 것을 확인했다 | 고름. 바깥 의존과 전송량이 없다 |
| 바깥 확인 서비스를 HTTPS로 조회 | 웹 PKI. 실제로 밖에서 보이는 주소를 본다 | 버림. 그 서비스의 가용성과 응답 형식에 다시 묶인다. 이 엔드포인트를 만든 이유가 그 의존을 없애는 것이다 |

- 읽은 값은 60초 동안 쓴다. 다시 읽다가 실패하면 503으로 답한다. 옛 값으로 답하지 않는다. 클라이언트는 200이 아니면 재시도하다 마감에 BLOCKED가 된다.
- 메타데이터 조회 제한은 0.5초다. 클라이언트의 시도 제한(최대 2초) 안에 503이 가야 원인이 "응답 코드"로 보인다. 다만 마감 직전의 마지막 시도는 0.1~0.5초로 짧아, 기록되는 마지막 오류는 "응답 읽기 실패(시간 초과)"일 수 있다(실측에서 그랬다). BLOCKED라는 결과는 같다.
- 메타데이터의 값은 "AWS가 이 인스턴스에 붙인 공인 IPv4"다. 1:1 변환이라 게이트웨이가 masquerade로 내보낸 트래픽의 출발지와 같다. 고정 IP를 떼거나 바꾸면 값이 바뀌고, 클라이언트의 `expected_egress_ip`와 달라 BLOCKED가 된다.

### 이 엔드포인트가 증명하는 것과 못 하는 것

- WireGuard 피어 인증(핸드셰이크)은 "설정한 공개키의 게이트웨이에 닿았다"를 증명한다. 엔드포인트는 터널 주소에만 바인드하고 nft가 터널에서 온 것만 받으므로, 응답은 그 게이트웨이에서 온 것이다.
- 엔드포인트가 더하는 것: "그 게이트웨이가 아는 자기 송신 공인 IP가 기대값이다". 게이트웨이를 잘못 고르거나(다른 서버의 키·주소를 넣음) 고정 IP가 바뀐 경우를 잡는다.
- **증명하지 못하는 것**: 클라이언트 트래픽이 실제로 전달되어 그 주소로 나가는지. 공용 확인 서비스는 클라이언트 트래픽 자체의 출발지를 봤으므로 전달·주소 변환 고장도 잡았다. 새 엔드포인트는 게이트웨이 자신이 답하므로 `ip_forward`가 꺼졌거나 forward 규칙이 막아도 CONNECTED가 된다. 그 경우 트래픽은 나가지 못할 뿐 평문으로 새지는 않는다(클라이언트 차단표). 실서버 검증(`lab/real_exit.sh`)은 공용 확인 서비스로 실제 출발지를 따로 본다.
- 응답은 평문 HTTP지만 WireGuard 터널 안이라 구간 위조는 불가능하다. 게이트웨이 서버 자체가 장악되면 아무것도 증명하지 못한다(그때는 터널도 신뢰할 수 없다).

### 노출 범위

- 바인드: 게이트웨이 터널 주소(`TUNNEL_ADDRESS`)만.
- nft(`gateway.sh`, `EGRESS_CHECK_PORT`가 있을 때만): `input`에 `iifname wg0 ip daddr 10.66.0.1 tcp dport 8080 accept`, `iifname != wg0 ip daddr 10.66.0.1 drop`. 두 번째 규칙은 리눅스의 약한 호스트 모델 때문이다. 바깥 인터페이스로 터널 주소를 겨냥해 온 패킷도 받아들이므로, 터널 주소로 오는 것은 포트와 상관없이 터널에서 온 것만 받는다. 다른 주소의 같은 포트는 건드리지 않는다. Lightsail 방화벽도 8080을 열지 않는다.
- 응답 본문은 공인 IP 한 줄뿐이다. 요청자 주소를 싣지 않고 로그에도 남기지 않는다. 메타데이터 조회 실패와 요청 처리 실패는 예외 종류만 남긴다(기본 `handle_error`의 주소·traceback 대신). 응답 헤더에 파이썬 버전을 싣지 않는다(`Server: homevpn`).
- 요청마다 스레드를 쓴다(`ThreadingHTTPServer`, 수신 한 번마다 2초). 느린 피어 하나가 다른 기기의 확인을 막지 못한다. 닿을 수 있는 것은 WireGuard로 인증된 피어뿐이다.

### systemd 유닛(`scripts/homevpn-egress.service`)

- `DynamicUser=yes`: 고정 계정 없이 실행마다 임시 UID. 파일을 쓰지 않으므로 상태 디렉터리도 없다.
- 샌드박스: `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`, `PrivateDevices`, `NoNewPrivileges`, `CapabilityBoundingSet=`(권한 없음, 8080은 1024 이상), `RestrictAddressFamilies=AF_INET`, `IPAddressDeny=any` + `IPAddressAllow=169.254.169.254 10.66.0.0/24`(메타데이터와 터널 피어만), `SystemCallFilter=@system-service`, `MemoryMax=64M` 등. `systemd-analyze security` 노출 점수 1.1(OK). 터널 대역을 바꾸면 `IPAddressAllow`도 바꿔야 한다(안 바꾸면 응답이 막혀 BLOCKED).
- `gateway.conf`는 systemd도 읽으므로 값 뒤에 주석을 붙이지 않는다(셸과 해석이 다르다).
- 순서: `After=`·`BindsTo=homevpn-gateway.service`, `WantedBy=homevpn-gateway.service`. 게이트웨이가 올라온 뒤 시작하고, 게이트웨이를 멈추거나 다시 시작하면 같이 멈추고 다시 올라온다.
- 주소와 포트는 `EnvironmentFile=/etc/homevpn-gateway/gateway.conf`에서 읽는다(systemd가 root로 읽고 서비스에 값만 넘긴다. 서비스 자신은 그 디렉터리를 읽지 못한다).

### 실험망에 넣지 않은 이유

실험망(`make lab-exit`)에는 메타데이터 서버가 없고, 실험망의 확인 서버는 클라이언트 트래픽의 실제 출발지를 보므로 전달·주소 변환까지 시험한다. 같은 방식을 넣으면 그 시험이 약해진다. `gateway.sh`의 새 규칙은 `EGRESS_CHECK_PORT`를 비우면 생기지 않아 실험망의 동작은 그대로다. 엔드포인트 코드는 가짜 메타데이터 서버로 단위 시험한다(`tests/test_egress_check.py`).

## 실행으로 확인한 것

| 항목 | 결과 |
|---|---|
| `make test` | 43개 통과(새 시험 6개: 정상 응답 형식, 모름·잘못된 값 503, 느린 메타데이터에 1초 안 503, 캐시 안 재조회 없음, 성공 뒤 실패에 옛 값 없음) |
| `make client-check` | 통과(Rust 11개). `client/`는 바뀌지 않았다 |
| `gateway.sh up`을 `EGRESS_CHECK_PORT=8080`으로 Target PC의 `unshare -rn` 안에서 실행 | 위 두 규칙이 `input` 체인에 들어감 |
| `lab/real_exit.sh`, `HV_EGRESS_CHECK=10.66.0.1:8080` | 통과 32, 실패 0(배포 직후, 재부팅 뒤, 리뷰 반영 재배포 뒤 각 1회). connect 0.068초 |
| 터널 밖에서 게이트웨이 공인 IP의 8080 | 연결 안 됨(위 실행의 "연결 전" 항목). Lightsail 방화벽도 막으므로 nft 규칙의 증거는 아니다 |
| 서버 안 루프백에서 `10.66.0.1:8080` | 응답 없음(`curl` 코드 000). nft `iifname != wg0 ip daddr 10.66.0.1 drop` 규칙의 증거. 같은 때 `127.0.0.1:22`는 연결됨(다른 주소는 영향 없음) |
| 메타데이터 차단 상태의 연결 | BLOCKED, 소요 10.2초(제한 10초), hv0 없음, 누수 없음, 통과 9·실패 0(3회). 서비스 로그 `메타데이터 조회 실패: URLError`. 차단 방법: 리뷰 반영 전 2회는 `systemctl set-property --runtime homevpn-egress IPAddressDeny=169.254.169.254`, 반영 뒤 1회는 `IPAddressAllow= IPAddressAllow=10.66.0.0/24`(유닛의 허용 목록이 거부보다 우선해 앞의 방법은 듣지 않는다. 실제로 CONNECTED가 나와 방법을 바꿨다). 시험 뒤 `/run/systemd/system.control/homevpn-egress.service.d/`의 런타임 설정을 지우고 원래대로 |
| 서버 재부팅 | 1분 안에 `homevpn-gateway`, `homevpn-egress` active, 8080 수신, nft 규칙 복구. 리뷰 반영 전 코드로 1회. 반영은 유닛 순서(After·BindsTo·WantedBy)를 바꾸지 않아 다시 하지 않았다 |
| `make lab-exit` / `lab-exit-blocked` | 통과 53·실패 0 / 통과 37·실패 0(리뷰 반영 전후 각 1회) |
| `make lab-fixed` / `lab-direct`(3회) / `lab-blocked` | 합격 / 합격 / 합격(리뷰 반영 전). 호스트 기본 경로와 DNS 변경 없음. 반영은 이 시험들이 쓰는 경로를 바꾸지 않는다 |
| main `1a89c1f` 병합 뒤 | `make test` 44개, `make client-check`(Rust 15개), `real_exit.sh`(새 엔드포인트) 통과 32·실패 0, `lab-exit` 53·0, `lab-exit-blocked` 37·0, `lab-fixed`·`lab-direct`(3회)·`lab-blocked`·`lab-control` 합격. 시작 때 부하 0.03 |

시작 때 Target PC 1분 부하 평균은 1.7~4.1이었다(다른 세션 작업). 이번 판정은 시간·처리량 기준이 없어 부하 영향은 보지 않았다.

## 미실행

- `make lab-control`: 이 PR은 `control/`과 실험망의 제어 경로를 바꾸지 않는다.
- 메타데이터가 다른 주소를 돌려주는 경우(고정 IP 교체)의 실서버 시험. 단위 시험에서 다른 값·잘못된 값을 다루고, 클라이언트의 "송신 IP 불일치" 경로는 `lab-exit-blocked`가 본다.

## 서버에서 한 변경

```bash
# 백업(되돌리기용)
sudo mkdir -p -m 0700 /root/seoul-services-backup
sudo cp -a /usr/local/lib/homevpn-gateway/gateway.sh /etc/homevpn-gateway/gateway.conf /root/seoul-services-backup/
sudo nft list ruleset | sudo tee /root/seoul-services-backup/ruleset-before.nft
# 10분 뒤 자동 되돌림 예약 → 새 SSH 접속 확인 뒤 취소(systemctl stop homevpn-revert.timer)
sudo systemd-run --unit=homevpn-revert --on-active=10min /bin/sh -c '...되돌리는 명령과 같음...'
# 설치
sudo install -m 0755 gateway.sh /usr/local/lib/homevpn-gateway/gateway.sh
sudo install -m 0644 egress_check.py /usr/local/lib/homevpn-gateway/egress_check.py
sudo install -m 0644 homevpn-egress.service /etc/systemd/system/homevpn-egress.service
echo EGRESS_CHECK_PORT=8080 | sudo tee -a /etc/homevpn-gateway/gateway.conf
sudo systemctl daemon-reload && sudo systemctl enable homevpn-egress
sudo systemctl restart homevpn-gateway   # 2026-12-21 15:32:07~08 UTC, 터널 약 1초 끊김
# 리뷰 반영 재배포: 같은 예약(homevpn-revert2)과 설치 세 줄, 게이트웨이 재시작 15:46:37~38 UTC
# 검증 중 서버 재부팅 1회(15:37 UTC 무렵, 약 1분)
```

## 되돌리는 방법

```bash
sudo systemctl disable --now homevpn-egress
sudo rm /etc/systemd/system/homevpn-egress.service /usr/local/lib/homevpn-gateway/egress_check.py
sudo systemctl daemon-reload
sudo cp /root/seoul-services-backup/gateway.sh /usr/local/lib/homevpn-gateway/gateway.sh
sudo cp /root/seoul-services-backup/gateway.conf /etc/homevpn-gateway/gateway.conf
sudo systemctl restart homevpn-gateway
```

클라이언트 설정의 `egress_check`는 공용 확인 서비스 주소로 되돌린다. 저장소는 병합 커밋을 `git revert -m 1 <병합 커밋>`.

## 매뉴얼에 넣을 내용

- 포팅 매뉴얼 4장(게이트웨이): `egress_check.py`와 `homevpn-egress.service` 설치(위 "서버에서 한 변경"의 설치 네 줄), `gateway.conf`의 `EGRESS_CHECK_PORT=8080`, Lightsail 방화벽은 열지 않는다는 점.
- 사용법: 클라이언트 설정의 `egress_check`를 `"10.66.0.1:8080"`으로. 증명 범위(위 "증명하지 못하는 것")와 BLOCKED 때의 오류 문구.
- 운영 확인: `systemctl is-active homevpn-egress`, `journalctl -u homevpn-egress`(메타데이터 조회 실패만 찍힌다).
