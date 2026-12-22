# 제어 서버 실서버 배포 결과

실행일: 2026-12-22(KST). 아래 수치는 이 날 서울 서버와 집 PC(Target PC)의 격리 네임스페이스에서 실제로 관측한 값이다.

## 결론

- 서울 서버에서 `control.server`가 상주 서비스(`homevpn-control.service`)로 돈다. 전용 계정을 쓰고 TCP 8443에서 받는다. Lightsail 방화벽은 8443을 모든 IPv4에 연다(마스터가 콘솔에서 엶).
- Target PC의 격리 네임스페이스에서 인터넷을 거쳐 검증했다(`lab/real_control.sh`, 통과 10·실패 0, 재부팅 전후 각 1회). 등록된 기기가 세션을 받고 후보를 교환했고, 새 API(`fresh` 발급, `GET /peers/<이름>`)와 출발지별 연결 제한도 확인했다.
- 거부 경우는 서버 안에서 SSH 터널로 확인했고 인터넷 경유로도 일부 확인했다. 미등록(CA 서명), 폐기, 인증서 없음, 다른 CA, 평문, 서버 사칭 모두 거부됐다.
- 서버 재부팅 뒤 게이트웨이, 송신 IP 확인, 제어 서버의 세 유닛과 nft 표 둘이 자동으로 올라왔다. 게이트웨이 검증(`lab/real_exit.sh`)도 그대로 통과 32·실패 0이었다.
- 배포 중 **출발지별 동시 연결 제한(nft `ct count`)이 출발지를 영구히 잠그는 것**을 찾아 뺐다(아래 "연결 제한").

## 배포 형태

| 항목 | 값 |
|---|---|
| 계정 | `homevpn-control`(시스템 계정, 로그인 셸 없음, 홈 없음) |
| 코드 | `/opt/homevpn-control/control/*.py`(root 소유, 0644). 실행: `python3 -m control.server --dir /var/lib/homevpn-control --port 8443` |
| 데이터 | `/var/lib/homevpn-control`(서비스 계정, 0700). `server.key`·`server.pem`·`ca.pem`·`control.db`는 서비스 계정 0600. `ca.key`는 **root 0600** |
| 유닛 | `scripts/homevpn-control.service`. `Restart=always`, 샌드박스(`ProtectSystem=strict`, 쓰기는 데이터 디렉터리만, `InaccessiblePaths=ca.key`, 권한 없음, `SystemCallFilter=@system-service`, `MemoryMax=256M`, `TasksMax=128`). `systemd-analyze security` 1.3(OK) |
| 앞단 방화벽 | `scripts/control-firewall.nft`. 별도 표 `inet homevpn_control`. 유닛의 `ExecStartPre=+`가 건다. 게이트웨이 표와 겹치지 않는다(게이트웨이는 `wg0`과 터널 주소만 다룬다) |
| 설치·갱신 | `scripts/install-control.sh`. 처음에는 `--init <서버 공인 IP>`, 갱신은 인자 없이 |
| 설정 | 별도 설정 파일이 없다. 유닛의 `ExecStart` 인자(`--dir`, `--port`, 세션 만료는 기본 600초)가 설정이다 |

### 설치와 코드 갱신(한 명령)

```bash
# 개발 PC에서: 필요한 파일만 서버의 새 임시 디렉터리로 보내고 설치 스크립트를 돌린다. 종료 코드는 설치 스크립트의 것
tar cf - control/*.py scripts/install-control.sh scripts/control-firewall.nft scripts/homevpn-control.service |
  ssh <서버> 'source=$(mktemp -d) && tar xf - -C "$source" && (cd "$source" && sudo bash scripts/install-control.sh); status=$?; rm -rf "$source"; exit $status'
# 처음 한 번만: 위 명령의 install-control.sh 뒤에 --init <서버 공인 IP>. 데이터가 이미 있으면 스크립트가 거부한다
```

갱신은 코드, nft 파일, 유닛을 바꾸고 서비스를 다시 시작한다. 데이터 디렉터리는 건드리지 않는다. 이번에 main `d8dd849`(m2-home-direct의 `fresh`, `GET /peers/<이름>`)로 이 방법으로 갱신했다. 그 변경은 DB 스키마를 바꾸지 않아(쿼리만 추가) 옮길 일이 없었다. 스키마가 바뀌는 갱신은 `CREATE TABLE IF NOT EXISTS`만으로는 기존 표에 열이 더해지지 않으므로, 그때는 이전 명령을 따로 만들어야 한다.

**2026-12-22 갱신(`main` 60d5785, 사용자 승인).** 바뀐 것은 `admin.py`(`sign`, `register`, `sign-server`)와 nft의 출발지 집합 크기(65536)뿐이고 DB 스키마는 그대로다.

- 이전 코드·nft·유닛을 서버의 root 전용 폴더에 백업하고, 5분 뒤 복원하는 예약을 건 뒤 갱신했다. 확인 뒤 예약을 취소했다. 복원 스크립트는 실행해 보지 않았다.
- 서버의 파일 해시가 저장소와 같고, 적용된 집합 크기가 65536이다. 데이터 디렉터리의 소유자·권한, DB의 기기 기록 7대(유효 0, 폐기된 시험 기기 7)와 쌍 기록 4개(양쪽 모두 폐기, 유효한 쌍 없음)의 내용, 다른 서비스 3개의 시작 시각이 전후로 같다.
- 개발 PC에서 인터넷을 거쳐 확인했다: 서버 인증서가 CA와 주소로 검증된다(TLS 1.3). 인증서 없는 접속은 `CERTIFICATE_REQUIRED`로, TLS 1.2는 버전 오류로 거부된다.
- `lab/real_control.sh`는 돌리지 않았다(시험 기기의 키와 인증서가 필요하다). 등록된 기기의 세션 발급은 갱신 뒤 확인하지 못했다. 새 `register`도 실서버에서 아직 쓰지 않았다.

### 기기 등록(서버 안, root)

기기에서 키와 CSR을 만들고 공개키 지문을 본다. CSR만 서버로 보낸다.

```bash
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout device.key -out device.csr -subj /CN=<이름>
openssl pkey -in device.key -pubout -outform DER | sha256sum
```

서버에서는 아래처럼 승인한다. 승인만 `ca.key`를 읽으므로 root로 한다. CA가 필요 없는 명령(`pair`, `revoke`, `list`, `stats`)은 서비스 계정으로 한다. 서비스 계정 소유의 디렉터리에서 root가 SQLite를 다루는 일을 줄이기 위해서다.

```bash
work=$(mktemp -d)   # CSR을 여기에 올리고 인증서도 여기에 받는다
cd /opt/homevpn-control
sudo PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control approve <이름> client|home $work/device.csr <WireGuard 공개키> --expect <지문> --out $work/device.pem
sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control pair <client 이름> <home 이름>
```

이번 시험의 관리 명령은 모두 root로 실행했다(문서를 고치기 전). DB 파일의 소유자는 바뀌지 않았다(`ls -l`로 확인).

## "실서버 배포 전에 남은 일" 8항목 처리

| 항목 | 처리 |
|---|---|
| 1. CA 키 보관 | **이번 PR: 서버 안, root 0600, 서비스에서 가림.** 서비스 계정은 읽지 못한다. 서비스의 마운트 공간에서는 빈 파일로 보이고(`InaccessiblePaths`), 계정 권한으로도 `Permission denied`다(둘 다 확인). 남는 위험은 서버의 root 탈취다. 그때는 `server.key`도 함께 넘어가므로 같은 이름의 서버 사칭은 CA 키가 없어도 가능하다. CA 키가 더 주는 것은 다른 이름의 서버 인증서를 만드는 일과, 서버를 다시 만든 뒤에도 남는 신뢰다. **사용자 결정(2026-12-22): 서버 밖 보관.** 다음 PR에서 승인을 서명(서버 밖)과 등록(서버)으로 나누고 서버의 `ca.key`를 없앤다 |
| 2. 인증 전 연결 폭주 | nft로 출발지별 새 연결을 분당 120개(몰아서 20개)까지만 받는다. 서버는 연결마다 10초 마감이 있어, 출발지 하나가 붙잡을 수 있는 연결은 약 40개다(서버 한도 64). 남는 위험: 출발지가 둘 이상인 분산 공격은 한도를 채울 수 있다(서비스 거부. 누수나 우회는 아님). 아래 "연결 제한" 참고 |
| 3. 인증서 만료와 갱신 | 서버 인증서는 2029-03-25, CA는 2036-12-18에 만료된다(`openssl x509 -enddate`). 기기 인증서는 825일이다. 기기 갱신: 기기가 새 키와 CSR을 만든다 → 새 이름(예: `<이름>-2`, 이름은 중복될 수 없다)으로 `approve` → `pair` → 새 인증서로 동작을 확인한 뒤 옛 이름을 `revoke`. 서버 인증서 갱신: root로 새 키와 CSR을 만들고 `ca.key`로 서명한다(`admin init`의 서버 인증서 부분과 같은 openssl 명령. 명령 묶음은 다음 PR에서 서버 밖 CA 절차와 함께 정한다). 기기는 CA만 믿으므로 서버 인증서를 바꿔도 기기 설정은 그대로다 |
| 4. 서버 인증서 이름 | IP SAN은 서버의 공인 IP(Lightsail 고정 IP). 고정 IP를 바꾸면 서버 인증서를 새로 만들어야 한다. 도메인을 쓰면 `--server-name`에 도메인을 준다 |
| 5. 세션 만료와 장애 때 유지 시간 | 사용자 결정: 폐기 확인 주기 2초, 제어 서버에 닿지 않을 때 유지 60초. 이 둘은 Home Agent의 동작이다(m2-home-direct). 서버는 세션 만료 600초(기본값)를 그대로 둔다. 2초 주기는 서버의 기기별 빈도 제한(10초에 100회) 안이다. 기기 하나가 분당 30회, 같은 NAT 뒤의 기기 둘이면 분당 60회라 nft 한도(분당 120회) 안이다. 서버는 `peer_status` 성공을 로그에 남기지 않는다(m2-home-direct가 넣음) |
| 6. Rust 클라이언트 호환 | m2-home-direct가 rustls 0.23.49로 확인했다(그쪽 결과). 이 PR에서는 Python 클라이언트(`control/client.py`)로만 인터넷 경유를 확인했다 |
| 7. 로그 보관과 DB 백업 | 로그는 journald다. 이 서버는 `/var/log/journal`이 있어 재부팅해도 남는다. 보관 한도는 전역 기본값(디스크 비율 기준, 기간 제한 없음)이고 바꾸지 않았다(전역 설정이라 사용자 결정). 로그에는 IP 주소가 없다(검증 뒤 30분 로그에서 IPv4 형식 0줄). DB 백업은 자동화하지 않았다. 잃으면 모든 기기를 다시 승인해야 한다. 수동 백업: `sudo -u homevpn-control python3 -c "import sqlite3; sqlite3.connect('/var/lib/homevpn-control/control.db').backup(sqlite3.connect('/var/lib/homevpn-control/backup.db'))"` 뒤 서버 밖으로 옮긴다. DB에는 활성 세션 동안 후보 주소가 있다 |
| 8. 쌍 승인 해제 | 명령이 없다. 지금은 기기 폐기로 끊는다. 제안: `admin unpair CLIENT HOME`. `pairs`에서 지우고, 그 쌍의 활성 세션에 `ended_at`을 적고 후보를 지운다(`revoke_device`와 같은 트랜잭션 모양). 이 PR에서는 만들지 않았다 |

## 연결 제한

처음에는 두 규칙을 걸었다: 출발지별 새 연결 속도 제한과 동시 연결 수 제한(`ct count over 16`). 서버 안에서 시험해 보니 동시 연결 제한이 출발지를 풀어 주지 않았다.

| 시험(서버 안, 127.0.0.1) | 결과 |
|---|---|
| 처음 규칙: 빠른 새 연결 90회 뒤, 61초 기다리고 24개 유지 | 7개만 성공 |
| 70초 더 기다린 뒤 24개 유지 | 0개 성공 |
| 70초 더 기다린 뒤 0.5초 간격 60회 | 60회 모두 실패. 집합에 `127.0.0.1 ct count over 16`이 남아 있었다 |

막힌 SYN의 연결 추적 항목이 확정되지 않은 채 세어져 풀리지 않은 것으로 추정한다(커널 동작은 확인하지 않았다). 인터넷의 출발지에서도 같은 일이 생기면 정상 기기가 계속 잠기므로 이 규칙을 뺐다. 동시 연결은 서버의 64개 한도와 연결마다 10초 마감으로 묶는다.

남긴 규칙(분당 120개, 몰아서 20개)의 시험:

| 시험 | 결과 |
|---|---|
| 서버 안, 0.6초 간격(분당 100회) 40회 | 실패 0 |
| 서버 안, 빠른 새 연결 40회 | 실패 8. 65초 뒤 새 연결 성공 |
| 인터넷 경유(`real_control.sh`), 빠른 새 연결 40회 | 실패 11. 65초 뒤 정상 요청 통과(재부팅 전후 각 1회) |
| 중간 값 분당 60개로 시험(나중에 올림), 1.5초 간격 40회 | 실패 0 |

분당 60개에서 120개로 올린 이유: 집 PC와 외부 기기가 같은 NAT 뒤에서 각각 2초마다 물으면 분당 60회가 된다.

## 실행으로 확인한 것

### 서버 안(SSH 터널, 시험 기기 키는 개발 PC에서 만듦)

| 경우 | 결과 |
|---|---|
| 등록된 쌍의 세션 발급, 후보 교환, 양쪽 같은 세션 | 성공 |
| CA가 서명했지만 등록하지 않은 인증서(이름을 등록 기기와 같게 줌) | 403 `unregistered_device` |
| 폐기된 기기 | 403 `revoked_device` |
| 다른 CA의 기기 인증서 / 클라이언트 인증서 없음 | TLS 단계에서 거부 |
| TLS 없는 평문 HTTP | 응답 없이 닫힘 |
| 클라이언트가 다른 CA로 서버를 검증 | `SSLCertVerificationError`(서버 사칭 판정) |
| 서비스 로그 | 기기 이름, 동작, 세션 앞 8자, 상태만. IP 없음 |

### 인터넷 경유(Target PC의 격리 네임스페이스, `lab/real_control.sh`)

기기 키는 Target PC에서 만들었고 서버에는 CSR만 보냈다. 통과 10·실패 0이었다. 재부팅 전후 각 1회, 리뷰 반영 뒤 새 기기 쌍(`tp2-*`, 위 "기기 등록" 절차대로 등록)으로 1회 돌렸다. 세션 발급은 24~25ms 걸렸다.

- 세션 발급과 상대의 같은 세션, 후보를 그대로 읽음, 집계 조회.
- `GET /peers/<이름>`이 활성 세션 ID를 돌려주고, 그 뒤 발급 요청도 같은 세션을 받음. 활성 세션이 없을 때 세션을 만들지 않는 것은 확인하지 않았다(세션이 늘 있는 순서라서). 이 동작은 main의 단위 시험이 본다.
- `fresh` 발급이 새 세션을 주고 상대의 조회에도 보임. 이전 세션의 후보 읽기는 `session_expired`.
- 인증서 없이는 TLS 단계에서 거부. 다른 신뢰 기준으로는 서버 인증서를 받지 않음.
- 연결 제한이 걸리고 1분 뒤 풀림.
- 폐기도 인터넷 경유로 확인했다(Target PC 호스트에서). 폐기한 기기의 요청은 403 `revoked_device`, 폐기된 상대와의 세션 요청은 403 `pair_not_approved`.

### 그 밖

| 항목 | 결과 |
|---|---|
| `ca.key` 가림 | 서비스 마운트 공간에서 크기 0, 권한 없는 파일. 서비스 계정으로 읽으면 `Permission denied` |
| 서버 재부팅 | 1분 안에 `homevpn-gateway`·`homevpn-egress`·`homevpn-control` active, nft 표 `homevpn_gateway`·`homevpn_control` 복구 |
| 게이트웨이 회귀(`real_exit.sh`, 새 엔드포인트) | 재부팅 뒤 통과 32·실패 0 |
| `install-control.sh` 갱신 모드 | 4회 실행(같은 코드, main `d8dd849` 코드, 리뷰 반영 2회. 반영 뒤에는 위 "설치와 코드 갱신"의 명령 그대로). 데이터 디렉터리의 소유자와 권한 그대로, 종료 코드 0 |
| `install-control.sh --init`을 초기화된 서버에서 | "이미 초기화됨"으로 종료 코드 1. 데이터 그대로. 리뷰 반영 뒤에는 무엇도 바꾸기 전에 거부한다 |
| 다시 읽기 | nft 표를 지운 뒤 `systemctl reload homevpn-control`로 규칙이 다시 걸림 |
| 서비스 계정으로 관리 명령 | `stats`, `pair`, `revoke`, `list`가 `sudo -u homevpn-control`로 동작 |
| `make test` / `make client-check` | 47개 통과 / 통과(Rust 21개) |
| `make lab-exit` / `lab-exit-blocked` / `lab-agent` | 통과 53·0 / 37·0 / 35·0 |
| `make lab-fixed` / `lab-direct`(3회) / `lab-blocked` / `lab-control` / `lab-rust` | 모두 합격 |

시작 때 Target PC 1분 부하 평균은 0.05~0.5였다.

### 보류 중인 보안 업데이트(읽기만)

2026-12-22 01:55 KST 무렵 `apt list --upgradable`의 결과는 0개였다(보안 업데이트 0개). `/var/run/reboot-required`는 없었다. `unattended-upgrades`는 enabled이고 `APT::Periodic::Unattended-Upgrade "1"`이다. 설치하거나 설정을 바꾸지 않았다.

## 알려진 사항

- 서울 출구 터널에 연결된 기기는 이 제어 서버에 닿지 못한다. 게이트웨이가 터널에서 자기 공인 IP로 가는 것을 막는다(차단 대역). 출구 연결과 집 직접 연결을 동시에 쓰지 않는 지금 설계에서는 문제가 없지만, 바뀌면 다시 본다.
- 서버의 수신 대기열은 `socketserver` 기본값 5다. 동시에 몰리는 정상 요청이 많아지면 SYN 재전송이 생길 수 있다(관측하지 않음).
- 시험 기기 일곱(`test-cli`, `test-home`, `test-revoked`, `tp-cli`, `tp-home`, `tp2-cli`, `tp2-home`)은 모두 폐기했다. 활성 기기는 0이다. DB에는 행이 남아 그 이름은 다시 쓸 수 없다. 개인키는 개발 PC의 임시 폴더와 Target PC의 `~/VPN-app-seoul-services/.control-test`, `.control-test2`에 남아 있다(폐기됐으므로 쓸 수 없다).
- 쌍 승인 해제 명령과 DB 자동 백업은 만들지 않았다(위 표).
- `approve`는 아직 root로 서비스 계정 소유 디렉터리의 SQLite를 다룬다. 서비스가 탈취되면 그 디렉터리에 저널 파일이나 링크를 미리 심어 root의 쓰기를 엉뚱한 곳으로 돌릴 여지가 있다(추정, 재현하지 않음). 다음 PR에서 승인을 서명(서버 밖)과 등록(서버, 서비스 계정)으로 나누면 없어진다.
- 서버의 `nftables.service`는 disabled·inactive다(읽어서 확인). 누가 켜거나 다시 읽게 하면 `/etc/nftables.conf`의 `flush ruleset`이 모든 표를 지운다. 제어 서버 유닛은 `PartOf`·`ReloadPropagatedFrom`으로 같이 다시 시작하거나 다시 읽어 연결 제한을 되건다. 게이트웨이 유닛은 다시 시작만 따라간다(`PartOf`). 다시 읽기를 따라가지 않으므로, 그때는 `systemctl restart homevpn-gateway`로 되살린다.

## 서버에서 한 변경

```bash
sudo nft list ruleset | sudo tee /root/seoul-services-backup/ruleset-before-control.nft
# nft를 바꿀 때마다: systemd-run 10분 자동 되돌림(homevpn-revert3~5) → 새 SSH 확인 → 취소
sudo useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin homevpn-control
# 코드·nft·유닛 설치와 init(install-control.sh가 하는 일과 같다), 서비스 enable·start
# 시험 기기 승인, 쌍 승인, 폐기(위 "알려진 사항")
# 재부팅 1회(16:55 UTC 무렵)
```

## 되돌리는 방법

```bash
sudo systemctl disable --now homevpn-control
sudo nft delete table inet homevpn_control
sudo rm /etc/systemd/system/homevpn-control.service && sudo systemctl daemon-reload
sudo rm -r /opt/homevpn-control
sudo rm -r /var/lib/homevpn-control   # CA와 기기 등록이 사라진다. 남기려면 먼저 서버 밖으로 옮긴다
sudo userdel homevpn-control
```

이어서 Lightsail 방화벽에서 TCP 8443 규칙을 지운다(콘솔). 저장소는 병합 커밋을 `git revert -m 1 <병합 커밋>`으로 되돌린다.

## 매뉴얼

배포, 갱신, 기기 등록, 실서버 검증, 되돌리기는 [porting-manual.md](porting-manual.md) 6장으로, 인증서 갱신·DB 백업·로그·카운터는 9장의 "제어 서버 운영"으로, 서울 출구 연결 중 제어 서버에 닿지 않는 제약은 [usage.md](usage.md)의 "알려진 제약"으로 옮겼다.
