# M2 제어 서버 결과

실행일: 2026-12-21. 아래 수치는 모두 이 날 집 PC(Target PC)의 격리 실험망과 루프백에서 실제로 관측한 값이다. 실험망 기준이며, 실서버 배포나 실제 회선에서는 재지 않았다.

## 결론

- 등록된 두 기기(cli, home)가 TLS 상호 인증으로 세션을 받고 서로의 후보를 교환했다. 테스트 서버 대신 새 제어 서버를 거친 `lab-direct`와 같은 연결이 두 NAT 뒤에서 성립했다(`make lab-control` 3회 연속 합격).
- A07에 해당하는 거부 경우를 자동 시험으로 확인했다(`make test`): 미등록 기기, 폐기된 기기, 만료된 세션, 세션에 속하지 않은 기기, 승인되지 않은 기기 쌍, TLS 없는 접속, 잘못된 인증서.
- 폐기 뒤 활성 세션이 거부되기까지 0.028~0.031초 걸렸다(3회). 50ms 간격으로 묻는 클라이언트 기준이다. 서버는 요청마다 DB를 읽으므로, 이 값은 폐기 뒤 기기가 처음 보내는 요청의 지연에 해당한다. **폐기가 이미 맺어진 WireGuard 터널을 끊지는 않는다.** 터널을 끊는 일은 Home Agent의 몫이다(다음 PR).
- 계획서의 FastAPI 대신 표준 라이브러리(`http.server`, `ssl`, `sqlite3`)로 만들었다. 새 패키지는 없다.

## 설계

### 계획서와 달라진 선택

| 계획서 | 이번 구현 | 이유 |
|---|---|---|
| FastAPI | `http.server.ThreadingHTTPServer` + `ssl` | TLS 상호 인증 뒤 요청마다 클라이언트 인증서 지문을 DB와 대조해야 한다. 표준 `ssl`은 검증된 인증서를 `getpeercert(binary_form=True)`로 바로 준다. uvicorn은 클라이언트 인증서를 앱에 넘기는 경로가 표준화돼 있지 않다. 엔드포인트가 넷뿐이라 프레임워크 없이도 짧다. 패키지 추가도 필요 없다 |

### 기기 인증: TLS 1.3 상호 인증 + 등록 지문 대조

1. 기기가 EC P-256 키와 CSR을 만든다. 개인키는 기기 밖으로 나가지 않는다.
2. 기기가 공개키 지문을 보여 준다: `openssl pkey -in device.key -pubout -outform DER | sha256sum`
3. 관리자는 서버 기기에서 `control.admin approve`에 그 지문을 `--expect`로 넣는다. CLI는 CSR 자체 서명(키 소유)과 CSR 공개키 지문을 확인하고, 둘이 같을 때만 서명한다. CSR이 요청한 주체와 확장은 버리고 CA가 정한 이름(CN=기기 이름)과 확장(`CA:FALSE`, `clientAuth`)만 넣는다. 발급한 인증서의 SHA-256을 기기 이름, 역할(client·home), WireGuard 공개키와 함께 DB에 넣는다.
4. 서버는 TLS 1.3, `CERT_REQUIRED`로 사설 CA가 서명한 인증서만 받는다. 그다음 요청마다 인증서 SHA-256을 DB와 대조한다. 미등록이면 `unregistered_device`, 폐기면 `revoked_device`로 403을 준다.
5. 클라이언트는 같은 CA로 서버 인증서를 검증하고 주소(SAN)를 확인한다. 서버 인증서는 `serverAuth`만, 기기 인증서는 `clientAuth`만 갖는다.

버린 대안:
- 자체 서명 기기 인증서를 지문으로만 고정: Python `ssl`에는 CA 없이 임의 인증서를 받고 앱에서 판정하는 검증 콜백이 없다.
- 베어러 토큰(API 키): 유출되면 다른 곳에서 그대로 재사용된다. TLS 클라이언트 인증서는 개인키가 기기에 남는다.
- CRL·OCSP로 폐기: 서버가 요청마다 DB를 보므로 필요 없다.

CA 개인키가 유출되면 임의의 기기 인증서를 만들 수 있다. 하지만 그런 인증서는 DB에 지문이 없어 `unregistered_device`로 거부된다. 시험 `test_unregistered_ca_signed_certificate`가 CA가 서명했지만 등록하지 않은 인증서(이름을 등록 기기와 같은 `cli`로 줌)로 이를 확인한다. CA 키로 할 수 있는 나머지 공격은 서버 인증서 위조, 즉 기기에 대한 서버 사칭이다. 그래서 CA 키는 서버 기기의 관리자만 읽게 둔다. `admin init`이 디렉터리를 0700, `ca.key`·`server.key`·`control.db`를 0600으로 만든다(`test_file_permissions`). 실서버에서는 CA 키를 서버 밖(오프라인)에 두는 방안도 있다(아래 "남은 일").

### API

| 요청 | 하는 일 | 거부 |
|---|---|---|
| `POST /sessions {"peer"}` | 승인된 쌍이면 그 쌍의 활성 세션을 돌려주고, 없으면 새로 발급한다(기본 만료 600초). 응답: 세션 ID, 만료 시각, 상대 이름, **관리자가 등록한** 상대 WireGuard 공개키 | `pair_not_approved`(쌍 미승인, 상대 폐기, 같은 역할, 없는 상대) |
| `PUT /sessions/<id>/offer` | 자기 후보(ufrag, pwd, candidates) 저장. 같은 기기가 다시 올리면 덮어쓴다 | `not_session_member`, `session_expired`, `bad_offer`, `bad_request`(본문 16KiB 초과 413) |
| `GET /sessions/<id>/offer` | 상대 후보. 아직 없으면 `null` | `not_session_member`, `session_expired` |
| `GET /stats` | 발급·폐기로 끝남·만료 세션 수, 사유별 거부 수 | 인증되지 않은 기기 |

- 모든 요청은 인증 뒤 기기별 빈도 제한(10초 창 100회, 넘으면 429 `rate_limited`)을 거친다.
- 없는 세션과 남의 세션은 같은 `not_session_member`로 거부해 세션 존재를 드러내지 않는다.
- 후보를 올려도 신뢰할 공개키는 바뀌지 않는다. 공개키는 승인 때 등록한 값뿐이고, `lab/peer.py`는 서버가 준 값이 미리 아는 값과 다르면 연결하지 않는다.
- 연결은 요청마다 닫는다(HTTP/1.0). TLS 핸드셰이크는 accept 스레드가 아니라 요청 스레드에서 하고, 핸드셰이크와 요청 읽기에 5초 제한을 둔다.

### 후보 검사와 터널 주소 필터

서버는 후보의 형식만 본다: UDP, IPv4 주소, 포트 1~65535, `typ`가 host·srflx·prflx·relay 중 하나, 한 줄 256자, 32개 이하. **터널 인터페이스 주소는 서버에서 거르지 않는다.** 서버는 각 기기의 어떤 주소가 터널 주소인지 알 수 없다. 터널 주소 대역을 서버 설정으로 두면 클라이언트 설정과 두 군데서 맞춰야 한다. 게다가 거른다고 해도 잘못 올라온 후보는 ICE 연결성 검사에서 실패할 뿐 거짓 연결을 만들지 않는다. 후보를 만드는 쪽(클라이언트, Home Agent)이 자기 터널 인터페이스를 빼는 것이 맞다(다음 PR). 형식 검사는 주소 수집·주입 도구로 쓰이는 것을 막는 최소 방어다.

### 저장(SQLite)

```
devices(name PK, role client|home, cert_sha256 UNIQUE, wg_pubkey, approved_at, revoked_at)
pairs(client, home)                      -- 관리자가 승인한 쌍
sessions(id PK, client, home, created_at, expires_at, ended_at)
offers(session_id, device, body)         -- 세션이 만료되거나 폐기되면 지운다
rejections(reason PK, count)
```

- WireGuard 개인키는 서버에 없다. 서버가 가진 키는 CA 키와 서버 TLS 키뿐이다.
- 폐기(`admin revoke`): `revoked_at`을 적고, 그 기기가 속한 활성 세션에 `ended_at`을 적고, 그 세션들의 후보를 지운다. 새 세션 발급과 기존 세션 요청이 모두 즉시 거부된다.
- 만료된 세션의 후보는 다음 세션 발급 때 지운다.

### 로그 정책

요청마다 한 줄: 시각, `device=`(이름), `op=`, `session=`(ID 앞 8자), `status=`, 거부 사유, 후보 개수 또는 후보 존재 여부. TLS 실패는 오류 종류만 남긴다. 다음은 남기지 않는다: 인증서 지문 전체, 키(TLS·WireGuard), 세션 ID 전체, ufrag·pwd, 후보 주소, 접속한 IP 주소. `http.server`의 기본 접근 로그는 요청 줄(세션 ID 전체)과 IP를 남기므로 껐다.

### 관리 CLI

`python -m control.admin --dir <디렉터리> init|approve|pair|revoke|list|stats`. 서버 기기에서만 실행하는 로컬 명령이다. 원격 관리 API는 없다. `revoke`는 폐기 시각을 출력한다.

## 실행으로 확인한 것

### `make test` (34개 통과, 3회)

- `tests/test_control_store.py`: 인증 조회, 양쪽이 같은 세션을 받음과 등록 공개키, 후보 교환, 미승인 쌍(다른 쌍, 같은 역할, 없는 기기, 역할이 뒤바뀐 승인), 세션 비구성원, 만료(경계 59.9초 허용, 60초 거부, 만료 후보 삭제), 폐기(활성 세션 종료, 새 발급 거부, 후보 삭제, 중복 폐기), 잘못된 등록, 거부 집계, 후보 형식 15가지, 빈도 제한.
- `tests/test_control_tls.py`(루프백, openssl 필요, 없으면 건너뜀): 아래 표.

| 경우 | 결과 |
|---|---|
| 등록된 쌍의 세션 발급과 후보 교환, 집계 조회 | 성공 |
| CA가 서명했지만 등록하지 않은 인증서(= 미등록 기기, CA 키 유출 상황) | 403 `unregistered_device`, 집계 조회도 거부 |
| 폐기된 기기 | 403 `revoked_device` |
| 승인되지 않은 쌍 | 403 `pair_not_approved` |
| 세션에 속하지 않은 기기의 읽기·쓰기 | 403 `not_session_member` |
| 만료된 세션 | 403 `session_expired` |
| 자체 서명 인증서, 다른 CA의 인증서 | TLS 단계에서 연결 실패 |
| 클라이언트 인증서 없음 | TLS 단계에서 연결 실패 |
| TLS 없는 평문 HTTP | 응답 없음, 서버 집계 `tls_handshake_failed` 증가 |
| 다른 CA가 서명한 서버(서버 사칭) | 클라이언트가 `SSLError`로 거부 |
| 16KiB 넘는 본문 | 거부(`bad_request` 집계 증가), 저장 안 됨 |
| 기기 쪽 공개키 지문과 CSR 지문 계산 일치 | 일치 |
| `ca.key`, `server.key`, `control.db` 권한 | 그룹·기타 권한 없음 |

### `make lab-control` (3회 연속 합격)

`lab-direct`와 같은 두 NAT 실험망이다. STUN은 기존 테스트 서버가 맡고, 후보 교환은 203.0.113.1:8443의 제어 서버로 한다. 연결 뒤 home을 폐기한다.

| 회차 | 연결 완료(cli / home) | cli→home, RTT 평균 | home→cli, RTT 평균 | 선택 경로 | 서버 경유 비STUN UDP | 폐기→거부 | 폐기 전 요청 수 |
|---|---|---|---|---|---|---|---|
| 1 | 0.590초 / 0.594초 | 100/100, 0.652 ms | 100/100, 0.679 ms | host ↔ srflx | 0바이트 | 0.0308초 | 19 |
| 2 | 0.113초 / 0.218초 | 100/100, 0.673 ms | 100/100, 0.675 ms | host ↔ srflx | 0바이트 | 0.0302초 | 19 |
| 3 | 0.113초 / 0.218초 | 100/100, 0.688 ms | 100/100, 0.663 ms | host ↔ srflx | 0바이트 | 0.0283초 | 19 |

- 모든 회차에서 판정 항목이 통과했다: 양쪽 CONNECTED, 핸드셰이크, 중계 아님, 테스트 서버의 인증 없는 후보 교환 미사용(`signal_puts` 비어 있음), 제어 서버 세션 1개 발급, 폐기 전 활성 세션 조회 성공, 폐기 뒤 활성 세션 `revoked_device` 거부, 폐기 뒤 cli의 새 세션 요청 `pair_not_approved` 거부, `sessions_ended_by_revoke` 1, 제어 서버 로그에 IPv4 주소·WireGuard 공개키·`PRIVATE`·ufrag·pwd 없음.
- 폐기→거부 시간은 관리 CLI가 폐기 시각을 정한 순간부터, home 쪽 보조 클라이언트(`lab/control_probe.py`, 50ms 간격 조회)가 첫 거부 응답을 받은 순간까지다. 같은 기기의 시계를 쓴다. 폐기 직전 마지막 성공 요청부터 첫 거부까지는 0.058초 안팎이었다. 이 값은 대부분 조회 간격과 요청 왕복이며, 서버가 폐기를 반영하는 데 따로 기다리는 시간은 없다(요청마다 DB를 읽는 코드로 확인).
- 1회차 연결 완료가 0.59초로 늦은 원인은 확인하지 않았다(2·3회차와 이후 단독 실행은 0.11초 / 0.22초).

### 회귀 시험

| 명령 | 결과 |
|---|---|
| `make lab-fixed` | 합격 |
| `make lab-direct` | 3회 합격 |
| `make lab-blocked` | 합격 |
| `make client-check` | 통과(Rust 11개) |
| `make lab-exit` | 통과 53, 실패 0 |
| `make lab-exit-blocked` | 통과 37, 실패 0 |
| 호스트 설정 | 전체 실행 전후 `ip route show default`와 `/etc/resolv.conf` 해시가 같음 |

## 코드로만 확인한 것

- 폐기는 다음 요청부터 바로 반영된다. 서버가 인증서 지문을 연결마다가 아니라 요청마다 DB와 대조하고, 연결은 요청마다 닫는다.
- 빈도 제한은 서버 경로에 연결돼 있다. 429 응답을 실제 서버로 보내는 시험은 하지 않았다(`RateLimiter` 단위 시험만).
- 핸드셰이크와 요청 읽기의 5초 제한(`IO_TIMEOUT`). 연결만 잡고 아무것도 보내지 않는 클라이언트로는 시험하지 않았다.
- 세션 ID는 `secrets.token_urlsafe(24)`(192비트)이고, 경로에서는 64자 이하 영숫자·`_`·`-`만 받는다.

## 미실행

- 실서버(서울 리전) 배포, 실제 회선, 인터넷 너머의 TLS. 이번 PR 범위 밖이다.
- Home Agent가 폐기를 알고 터널을 끊는 동작, 클라이언트 쪽 터널 주소 후보 필터, Rust 클라이언트의 `connect home`. 다음 PR이다.
- 동시 연결 다수, 장시간 운영, DB 손상 복구. 실험하지 않았다.
- 서버 재시작 뒤 세션 유지. DB에 남으므로 유지될 것으로 보지만(추정) 실행하지 않았다.

## 실서버 배포 전에 남은 일

1. **CA 키 보관.** 지금은 서버 디렉터리에 있다. 승인 때만 쓰므로 오프라인 기기로 옮기고, 서버에는 `ca.pem`과 서버 인증서만 두는 방안을 정한다.
2. **동시 연결 제한.** `ThreadingHTTPServer`는 연결마다 스레드를 만든다. TLS 핸드셰이크는 인증 전이라 빈도 제한이 듣지 않는다. 연결 수 상한(세마포어)이나 앞단의 방화벽 속도 제한이 필요하다.
3. **인증서 만료와 갱신.** 기기 인증서는 825일, CA는 3650일이다. 갱신 절차(새 CSR 승인, 옛 지문 폐기)를 문서로 정한다.
4. **서버 인증서 이름.** 실험은 IP SAN을 쓴다. 실서버는 도메인 또는 고정 IP에 맞춰 `init --server-name`을 정한다.
5. **세션 만료 시간과 제어 서버 장애 때의 유지 시간**(계획서 6장). 세션 만료 600초는 실험값이다. 이미 맺은 터널을 제어 서버 없이 얼마나 유지할지는 Home Agent와 함께 정한다.
6. **Rust 클라이언트 호환.** rustls로 TLS 1.3 클라이언트 인증서(EC P-256)를 쓸 수 있는지는 확인하지 않았다.
7. **운영 로그 보관 기간과 DB 백업**(DB에는 후보 주소가 활성 세션 동안 남는다).
8. **쌍 승인 해제.** `pair` 승인을 되돌리는 명령이 없다. 지금은 기기 폐기로만 끊는다.

## 되돌리는 방법

이 PR은 새 디렉터리(`control/`)와 실험 경로(`lab/control.sh`, `lab/control_probe.py`, `lab.sh`·`peer.py`·`judge.py`의 control 분기), `make lab-control`을 더한다. 기존 `lab-*`의 동작은 바꾸지 않는다(`peer.py`는 `--control-cert`를 줄 때만 새 경로를 쓴다). 배포된 것이 없으므로 병합 커밋을 `git revert -m 1 <병합 커밋>`으로 되돌리면 된다. 호스트나 서버에 남는 상태는 없다. 실험 중 만든 CA·키·DB는 네임스페이스의 tmpfs에 있다가 함께 사라진다.
