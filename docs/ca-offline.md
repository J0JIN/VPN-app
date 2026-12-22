# 제어 서버 CA 키를 서버 밖에 두기

작성일: 2026-12-22. 사용자 결정(2026-12-22)에 따라 제어 서버의 사설 CA 개인키(`ca.key`)를 서버에서 없앤다. 이 문서는 코드 변경, 이전 절차, 이전 뒤의 운영 절차를 담는다. **2026-12-22에 개발 PC로 복사하고 확인했다. 서버의 `ca.key`는 아직 지우지 않았다**(삭제는 사용자 승인 대기). 지울 때까지는 서버가 뚫리면 CA 키도 넘어간다.

## 결론

- 승인을 둘로 나눴다(`control/admin.py`).
  - `sign`: CA 키가 있는 곳에서 서명만 한다. DB를 쓰지 않는다.
  - `register`: 서버에서 CA 키 없이 등록한다. `ca.pem`으로 인증서가 이 CA의 기기 인증서인지 확인하고, 이름을 대조한 뒤 지문을 넣는다.
  - `sign-server`: 서버 인증서를 갱신할 때 서명한다.
  - `approve`는 `sign` + `register`로 남겼다. 실험망과, CA 키가 한곳에 있는 경우에 쓴다.
- 서명은 openssl 1.1.1에서도 된다(개발 PC의 Git 동봉 openssl). 그 대신 CSR의 주체가 정확히 `CN=<이름>`이어야 서명한다. 예전처럼 CSR의 주체를 버리고 덮어쓰는 `x509 -subj`는 openssl 3.0에만 있다. 결과 인증서의 이름(출력 형태)과 확장은 예전과 같다. 주체의 문자열 인코딩은 이제 CSR이 정한다. 서버는 인증서 지문으로만 인증하므로 보안에는 영향이 없다.
- 실험망 `lab-control`(과 같은 설정을 쓰는 `lab-agent`)이 이제 CA 키를 서버 디렉터리 밖으로 옮긴 상태에서 서명과 등록을 나눠 한다.
- 권장 보관 위치: 개발 PC의 `%USERPROFILE%\HomeVPN-CA`(OneDrive 밖). 아래 "보관 위치".

## 바뀐 동작

| 명령 | 어디서 | `--dir`에 필요한 것 | 하는 일 |
|---|---|---|---|
| `sign NAME CSR --expect 지문 --out 인증서` | CA 키가 있는 곳 | `ca.key`, `ca.pem` | CSR 자체 서명과 공개키 지문(`--expect`)을 확인하고, 주체가 `CN=NAME`일 때만 기기 인증서(clientAuth, 825일)를 서명한다 |
| `register NAME ROLE 인증서 WG_PUBKEY` | 서버(서비스 계정) | `ca.pem`, `control.db` | `openssl verify -CAfile ca.pem -purpose sslclient`, 인증서 주체 `CN=NAME`, 이름 중복을 확인한 뒤 인증서 SHA-256을 등록한다 |
| `sign-server CSR --server-name 주소 --out 인증서` | CA 키가 있는 곳 | `ca.key`, `ca.pem` | 주체가 `CN=control`인 CSR에 serverAuth와 SAN(IP 또는 DNS)을 넣어 서명한다 |
| `approve` | 한곳에 다 있을 때 | 전부 | `sign` 뒤 `register` |

- `register`가 거부하는 것: 다른 CA의 인증서, 기기용이 아닌 인증서(예: 서버 인증서), 이름이 다른 인증서, 이미 있는 이름. 거부되면 DB에 아무것도 넣지 않는다(단위 시험).
- `sign`이 거부하는 것: 지문이 다른 CSR, 주체가 `CN=NAME`이 아닌 CSR. 거부되면 인증서 파일을 만들지 않는다.
- 기기 쪽 절차는 그대로다. 기기는 이미 `-subj /CN=<이름>`으로 CSR을 만든다(`docs/usage.md`, `lab/control.sh`). 이름을 다르게 만든 CSR만 다시 만들어야 한다.

## 보관 위치

**개발 PC, `%USERPROFILE%\HomeVPN-CA`**. 사용자만 읽게 권한을 좁힌다. 사본은 같은 PC의 다른 내장 SSD인 `D:\HomeVPN-CA-backup`에 같은 권한으로 둔다(사용자 결정, 2026-12-22).

- 알려진 사항: 사본이 뽑아 두는 오프라인 매체가 아니다. 디스크 하나의 고장은 견디지만 PC의 도난, 악성 코드, 화재에는 두 사본을 함께 잃거나 노출한다. 처음 권장안은 USB 같은 오프라인 매체였다.
- OneDrive로 동기화되는 폴더에는 이 폴더를 여는 바로 가기만 둔다. 키와 인증서 파일은 두지 않는다.

- 이 PC는 바탕 화면과 문서가 OneDrive로 동기화된다(`[Environment]::GetFolderPath`로 확인). 그래서 사용자 폴더 바로 아래, 동기화 밖에 둔다. 저장소 밖이기도 하다.
- 개발 PC는 이미 서버의 SSH 키(비밀번호 없는 sudo, 곧 root)를 갖고 있다. 이 PC가 뚫리면 서버의 root도 넘어가므로, CA 키를 여기 두어도 새로 믿어야 할 곳이 생기지 않는다. 서버에서 CA 키를 없애면 "서버만 뚫린 경우"에 CA가 넘어가지 않는다.
- 이 PC에서 서명이 실제로 되는 것을 확인했다. Git Bash의 Python 3과 openssl 1.1.1u로 기기 인증서와 서버 인증서를 서명했고, 그 인증서를 Target PC(openssl 3)에서 `ca.key` 없이 `register`하고 검증했다.
- 알려진 사항: 디스크 암호화(BitLocker)는 꺼진 것으로 보인다(비관리자 조회에서 C·D·E의 보호 상태 값이 0. 관리자 권한으로 확인하지는 않았다). PC나 디스크를 잃어버리면 키가 그대로 읽힌다. 사용자에게 알렸고, 집에 두는 데스크톱이라 감수하기로 했다.
- 버린 대안:
  - Target PC(집 PC): 늘 켜져 있고 Home Agent로 인터넷 요청을 받는다.
  - 서버 안의 root 전용 파일(지금 상태): 서버가 뚫리면 같이 넘어간다.

## 이전 절차(실서버, 사용자가 있을 때)

개발 PC의 Git Bash에서 실행한다. `<서버>`는 SSH 접속 이름이다. Git Bash는 `/CN=…` 같은 인자를 Windows 경로로 바꾸므로, 개발 PC에서 `-subj`를 쓰는 openssl 명령에는 `MSYS_NO_PATHCONV=1`을 앞에 붙인다.

```bash
# 1. 보관 폴더를 만들고 사용자만 접근하게 한다
mkdir -p ~/HomeVPN-CA
icacls "$(cygpath -w ~/HomeVPN-CA)" /inheritance:r /grant:r "${USERNAME}:(OI)(CI)F"

# 2. 서버에서 CA 키와 인증서를 가져온다(키는 SSH 안으로만 지나간다)
ssh <서버> 'sudo cat /var/lib/homevpn-control/ca.key' > ~/HomeVPN-CA/ca.key
ssh <서버> 'sudo cat /var/lib/homevpn-control/ca.pem' > ~/HomeVPN-CA/ca.pem

# 3. 사본이 온전한지: 서버와 해시가 같고, 키와 인증서의 공개키가 짝인지
sha256sum ~/HomeVPN-CA/ca.key; ssh <서버> 'sudo sha256sum /var/lib/homevpn-control/ca.key'
diff <(openssl pkey -in ~/HomeVPN-CA/ca.key -pubout) <(openssl x509 -in ~/HomeVPN-CA/ca.pem -pubkey -noout) && echo 짝이 맞음

# 4. 이 PC에서 서명이 되는지 시험 기기로 확인한다(아래 "기기 등록" 절차 그대로, 끝나면 시험 기기를 폐기)

# 5. 다른 디스크에 사본을 두고 1과 같이 권한을 좁힌 뒤, 3의 확인을 사본에도 한다(이 단계가 끝나기 전에는 6을 하지 않는다)

# 6. 서버의 사본을 지운다
ssh <서버> 'sudo shred -u /var/lib/homevpn-control/ca.key && sudo ls -l /var/lib/homevpn-control'
```

**진행 상황(2026-12-22).**

| 단계 | 결과 |
|---|---|
| 1~3 | 완료. 폴더 권한을 먼저 좁히고(상속 차단, 본인 계정만) 키를 받았다. 서버와 해시가 같고 키와 인증서가 짝이다 |
| 4 | 일부. 개발 PC에서 시험 CSR의 `sign`과 `openssl verify`까지 확인하고 시험 파일을 지웠다. 서버 `register`는 하지 않았다 |
| 5 | 완료. `D:\HomeVPN-CA-backup`의 권한, 해시, 짝을 확인했다 |
| 6 | 하지 않음. 사용자 승인 대기 |

- `shred`는 SSD와 저널링 파일 시스템에서 완전 삭제를 보장하지 않는다. 디스크에 흔적이 남을 수 있다. 스냅숏이 있으면 그 안에도 키가 남는다. 2026-12-22 콘솔에서 확인했을 때 계정의 스냅숏 목록은 비어 있고 자동 스냅숏은 꺼져 있었다. 6을 하기 직전에 다시 확인하고, 있으면 함께 지운다.
- 서비스는 다시 시작할 필요가 없다. 서비스는 `ca.key`를 쓰지 않는다. 유닛의 `InaccessiblePaths=-…/ca.key`는 파일이 없으면 무시된다(`-`).
- 이전 뒤 서버에서 `approve`는 `ca.key`가 없어 실패한다. 서버에서는 `register`만 쓴다.
- 확인: 6 뒤에 새 시험 기기로 `sign`(개발 PC)과 `register`(서버)를 하고 `lab/real_control.sh`를 돌린다. 그다음 시험 기기를 폐기한다.

되돌리기(서버에 다시 둘 때): `cat ~/HomeVPN-CA/ca.key | ssh <서버> 'sudo install -m 0600 -o root -g root /dev/stdin /var/lib/homevpn-control/ca.key'`.

## 이전 뒤의 운영

### 기기 등록

```bash
# 기기: 키와 CSR(주체는 CN=<이름>), 공개키 지문
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout device.key -out device.csr -subj /CN=<이름>
openssl pkey -in device.key -pubout -outform DER | sha256sum

# 개발 PC(저장소 최상위의 Git Bash): CSR만 받아 서명한다
python -m control.admin --dir ~/HomeVPN-CA sign <이름> device.csr --expect <지문> --out <이름>.pem

# 개발 PC → 서버: 인증서를 서비스 계정이 읽을 수 있는 곳에 둔다(인증서는 공개 정보다)
cat <이름>.pem | ssh <서버> 'sudo -u homevpn-control tee /var/lib/homevpn-control/<이름>.pem > /dev/null'

# 서버(서비스 계정): 인증서를 확인해 등록하고 쌍을 승인한다
ssh <서버>
cd /opt/homevpn-control
sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control register <이름> client|home /var/lib/homevpn-control/<이름>.pem <WireGuard 공개키>
sudo -u homevpn-control PYTHONDONTWRITEBYTECODE=1 python3 -m control.admin --dir /var/lib/homevpn-control pair <client 이름> <home 이름>
sudo -u homevpn-control rm /var/lib/homevpn-control/<이름>.pem
```

마지막으로 `<이름>.pem`을 기기에 넘긴다.

서버의 관리 명령이 이제 모두 서비스 계정으로 돈다. root로 서비스 계정 소유의 SQLite를 다루던 위험(배포 결과 문서의 알려진 사항)이 없어진다.

### 서버 인증서 갱신(만료 2029-03-25, 또는 고정 IP가 바뀔 때)

데이터 디렉터리는 서비스 계정만 들어갈 수 있다(0700). 그래서 서버 쪽 명령은 모두 서비스 계정의 셸 안에서 `cd`한다.

```bash
# 서버: 새 키와 CSR을 서비스 계정으로 만든다. 키는 서버 밖으로 나가지 않는다
ssh <서버> 'sudo -u homevpn-control sh -c "cd /var/lib/homevpn-control && umask 077 && openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc -keyout server.key.new -out server.csr -subj /CN=control"'
ssh <서버> 'sudo cat /var/lib/homevpn-control/server.csr' > server.csr
# 개발 PC: 서명
python -m control.admin --dir ~/HomeVPN-CA sign-server server.csr --server-name <서버 공인 IP 또는 도메인> --out server.pem
# 서버: 새 인증서를 넣고, CA로 확인되고 새 키와 짝이 맞을 때만 옛 파일을 .old로 남기고 바꾼 뒤 다시 시작한다
cat server.pem | ssh <서버> 'sudo -u homevpn-control sh -c "cd /var/lib/homevpn-control && umask 077 && cat > server.pem.new &&
  openssl verify -CAfile ca.pem -purpose sslserver server.pem.new &&
  [ \"\$(openssl pkey -in server.key.new -pubout)\" = \"\$(openssl x509 -in server.pem.new -pubkey -noout)\" ] &&
  mv server.key server.key.old && mv server.pem server.pem.old &&
  mv server.key.new server.key && mv server.pem.new server.pem && rm server.csr" && sudo systemctl restart homevpn-control'
```

되돌리기: 서비스 계정으로 `server.key.old`, `server.pem.old`를 원래 이름으로 되돌리고 다시 시작한다.

기기는 CA만 믿으므로 서버 인증서를 바꿔도 기기 설정은 그대로다.

### CA 자체의 만료(2036-12-18)

새 CA를 만들고 모든 기기의 인증서를 다시 발급해야 한다. 이 문서의 범위 밖이다.

## 실행으로 확인한 것

| 항목 | 결과 |
|---|---|
| Target PC에서 `admin init` → `ca.key`를 개발 PC로 복사 → 개발 PC(Windows, Python 3, openssl 1.1.1u)에서 `sign`, `sign-server` → Target PC에서 `ca.key`를 지운 디렉터리로 `register` | 등록 성공. 서버 인증서는 `openssl verify -purpose sslserver` OK, SAN과 serverAuth 확인. 서명 쪽 디렉터리에는 `ca.key`, `ca.pem`만 남음(DB를 만들지 않음) |
| 같은 흐름의 거부: 서버 인증서를 기기로 `register`, 이름이 다른 인증서 `register`, 지문이 다른 `approve` | 셋 다 거부, DB에 넣지 않음 |
| 개발 PC에서 지문이 틀린 `sign` | 거부 |
| 서버 인증서 갱신 명령(위 블록에서 `ssh`와 `sudo -u`만 빼고 Target PC에서 그대로) | 새 CSR → `sign-server` → 확인·짝 대조 통과 → `.old` 보관과 교체, 새 SAN 반영, 키·인증서 0600 |
| `make test` | 52개 통과(리뷰 반영 뒤). 새 시험: CSR 주체가 다르면 서명 거부(파일 없음), CA 키 없는 디렉터리에서 `register` 뒤 그 인증서로 TLS 세션 발급, 다른 CA·이름 불일치·서버 인증서의 `register` 거부, CSR이 요청한 `CA:TRUE`·serverAuth·SAN이 서명 결과에서 빠짐(openssl 3), 명령줄 `sign`이 DB를 만들지 않음, 명령줄 `register`·`approve` 성공, CA 키 없는 `approve`·없는 파일·다른 용도 인증서가 traceback 없이 한 줄로 거부 |
| `make lab-control` | 합격(CA 키를 서버 디렉터리 밖으로 옮긴 뒤 `sign` + `register`) |
| `make lab-agent` | 통과 35, 실패 0(같은 설정) |

## 미실행

- 서버의 `ca.key` 삭제(이전 절차 6)와, 개발 PC에서 서명한 인증서의 실서버 `register`(이전 절차 4의 나머지).
- 서버 인증서 갱신 절차와 기기 등록 절차의 실서버 실행. 명령의 각 부분(`sign-server`, `register`)은 따로 확인했지만, 문서의 셸 명령 전체를 그 순서대로 돌리지는 않았다. 이전할 때 시험 기기로 기기 등록 절차를 함께 확인한다.

---

## 부록: 서울 서버에 STUN 두기(권장안. 2026-12-22 설치함)

구현, 실험망 검증, 실서버 설치 결과는 `docs/stun-results.md`에 있다. 아래는 설치 전에 쓴 권장안이다.

Home Agent와 클라이언트가 바깥 주소(srflx)를 알려면 실서버용 STUN이 필요하다. 권장안을 쓸 때는 실험망의 `lab/server.py`(aioice 사용)만 있었다.

### 클라이언트가 요구하는 것(코드로 확인, `client/src/ice.rs`)

- 속성 없는 Binding 요청(헤더 20바이트, 매직 쿠키 있음, 인증 없음)을 UDP로 보낸다.
- 응답은 STUN 서버 주소에서 왔고, Binding Success이고, 트랜잭션 ID가 같아야 한다. 그 안의 `XOR-MAPPED-ADDRESS`만 읽는다. IPv4만 쓴다.
- 0.5초씩 3번 기다린다. 답이 없으면 srflx 없이 host 후보만 쓴다.
- `MESSAGE-INTEGRITY`, `FINGERPRINT`, `SOFTWARE`, `MAPPED-ADDRESS`는 필요 없다.

### 비교

| | 표준 라이브러리 최소 응답기 | coturn(`stun-only`) |
|---|---|---|
| 설치 | 새 패키지 없음. `egress_check.py`처럼 파일 하나와 유닛 하나(코드 약 40줄로 추정) | apt 패키지 설치(사용자 승인 사항), 설정 파일 |
| 하는 일 | 올바른 Binding 요청에만 `XOR-MAPPED-ADDRESS` 하나로 답한다. 나머지는 버린다 | `--stun-only`면 TURN 요청을 무시한다(coturn 문서). 그래도 TURN 코드가 프로세스 안에 있고, 설정 실수로 중계가 열릴 수 있다 |
| 응답 크기 | 32바이트(헤더 20 + XOR-MAPPED-ADDRESS 12). 요청 20바이트 대비 1.6배 | 기본으로 `XOR-MAPPED-ADDRESS`. 문서는 증폭을 줄이려면 `--rfc5780`(NAT 동작 탐지 속성을 끔)를 켜고 `--stun-backward-compatibility`(MAPPED-ADDRESS 추가)와 `--software-attribute`를 끄라고 한다 |
| 리슨 | UDP 3478 하나 | 기본으로 UDP·TCP·TLS를 모두 연다. `no-tcp`, `no-tls`로 닫아야 한다 |
| 운영 | 상태 없음, 로그 없음 | 로그, 사용자 DB(쓰지 않아도 기본 sqlite) |
| 호환 | 클라이언트가 읽는 것만 정확히 준다. 실험망의 `lab/server.py`가 같은 응답(aioice로 만든 Binding 성공 + XOR-MAPPED-ADDRESS)으로 `lab-direct`, `lab-agent`를 통과한다 | 표준 구현이라 호환 문제는 없을 것으로 본다(이 클라이언트로 시험하지 않음) |

**권장: 표준 라이브러리 최소 응답기.** 클라이언트에 필요한 것은 Binding 응답 하나뿐이다. 중계를 쓰지 않는 설계(계획서)이므로 TURN 코드를 들일 이유가 없다. 패키지 설치도 필요 없다.

### 필요한 포트와 위치

- Lightsail 방화벽: UDP 3478, 모든 IPv4. 외부 기기는 이동망·공용 Wi-Fi에서 묻는다.
- 서버 nft: 별도 표(제어 서버와 같은 방식), UDP 3478의 출발지별 속도 제한.
- 서울 출구 터널에 연결된 기기는 이 서버의 공인 IP에 닿지 못한다(게이트웨이의 차단 대역). STUN은 집 직접 연결 때만 쓰므로 문제가 없다.

### 증폭 공격에 쓰이지 않게

출발지를 속인 요청으로 피해자에게 응답을 쏟게 하는 반사 공격을 막는다.

- 응답을 키우지 않는다: `XOR-MAPPED-ADDRESS` 하나만, 32바이트(1.6배). `SOFTWARE`, `MAPPED-ADDRESS`, `RESPONSE-ORIGIN`, `OTHER-ADDRESS`를 넣지 않는다.
- 올바른 요청에만 답한다: 길이 20바이트 이상, 메시지 유형 0x0001, 매직 쿠키 0x2112A442, 헤더의 길이 필드가 실제 길이와 같을 것. 옛 RFC 3489 형식(쿠키 없음)과 응답·오류·지시 메시지에는 답하지 않는다.
- nft에서 출발지별로 제한한다(예: 초당 5개, 몰아서 10개). 출발지를 속인 공격에서는 "출발지"가 피해자이므로, 피해자 하나가 받는 양이 초당 5 × 32바이트로 묶인다. 정상 클라이언트는 연결마다 소켓당 최대 3개를 보낸다.
- 응답기 전체의 초당 응답 수에도 상한을 둔다(예: 초당 200개). 여러 피해자로 나눠 쏘는 경우를 묶는다.
- 응답은 요청이 온 주소와 포트로만 보낸다(`CHANGE-REQUEST` 무시).
