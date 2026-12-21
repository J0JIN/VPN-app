# 출구 게이트웨이 배포 절차(실서버)

M1 서울 게이트웨이(AWS Lightsail, Ubuntu 24.04)에 `scripts/gateway.sh`를 올리는 절차다. 서버 주소, 키, 계정은 이 저장소에 적지 않는다. 아래 `<서버>`는 SSH 접속 대상, `<공인 IPv4>`는 서버의 고정 IP다. 2026-12-21~22에 이 절차로 실서버에 적용했다(결과는 [m1-results.md](m1-results.md)의 "실서버" 절).

## 전제

- Lightsail 방화벽: UDP 51820을 연다. TCP 22는 관리하는 곳의 주소에만 연다. 그 밖의 포트는 닫는다.
- 서버에 `ufw`·`nftables.service`가 꺼져 있다(켜져 있으면 유닛 순서가 `nftables.service` 뒤라 표는 남지만, 규칙끼리의 관계는 따로 확인한다).
- 커널 WireGuard 모듈이 있다(`wg` 명령은 필요 없다. 키는 pyroute2로 설정한다).

## 1. 패키지와 키

```
sudo apt-get install -y python3-pyroute2
sudo install -d -m 700 /etc/homevpn-gateway
sudo sh -c 'umask 077; cd /etc/homevpn-gateway
  openssl genpkey -algorithm X25519 -out key.pem
  openssl pkey -in key.pem -outform DER | tail -c 32 | base64 > private.key
  openssl pkey -in key.pem -pubout -outform DER | tail -c 32 | base64 > public.key
  rm key.pem'
sudo cat /etc/homevpn-gateway/public.key   # 클라이언트 설정의 public_key
```

개인키는 서버 밖으로 내보내지 않는다. 클라이언트 키는 기기에서 같은 방법으로 만들고 공개키만 서버로 가져온다.

## 2. 스크립트와 설정

```
scp scripts/gateway.sh scripts/gateway.conf.example scripts/homevpn-gateway.service <서버>:/tmp/
# 서버에서
sudo install -D -m 755 /tmp/gateway.sh /usr/local/lib/homevpn-gateway/gateway.sh
sudo install -m 600 /tmp/gateway.conf.example /etc/homevpn-gateway/gateway.conf
sudo editor /etc/homevpn-gateway/gateway.conf   # PEERS, BLOCKED_DESTINATIONS의 <공인 IPv4>/32 채우기
```

`BLOCKED_DESTINATIONS`의 마지막 항목은 게이트웨이 자신의 공인 IPv4다. Lightsail은 공인 주소를 1:1로 바꿔 인스턴스에 붙이지 않으므로 터널에서 그 주소로 가는 패킷은 input이 아니라 forward로 간다.

## 3. 처음 올릴 때(SSH가 끊기면 자동으로 내린다)

```
sudo systemd-run --unit=homevpn-gateway-failsafe --on-active=5min \
  /usr/local/lib/homevpn-gateway/gateway.sh down /etc/homevpn-gateway/gateway.conf
sudo /usr/local/lib/homevpn-gateway/gateway.sh up /etc/homevpn-gateway/gateway.conf
# 새 터미널에서 SSH가 되는 것을 확인한 뒤
sudo systemctl stop homevpn-gateway-failsafe.timer
```

SSH가 돌아오지 않으면 5분을 기다리거나 Lightsail 브라우저 SSH에서 `gateway.sh down`을 실행한다.

## 4. 재부팅 뒤에도 올라오게

```
sudo install -m 644 /tmp/homevpn-gateway.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now homevpn-gateway.service
```

`gateway.sh up`이 필터(nft) → 터널 → `ip_forward` 순서로 켜고, 부팅 기본값이 `ip_forward=0`이므로 유닛이 돌기 전에는 전달이 없다. 서비스를 멈추면(`systemctl stop`) `down`이 돌아 인터페이스와 nft 표를 지우고 `ip_forward`를 처음 값으로 되돌린다.

## 5. 기기 추가와 폐기

`/etc/homevpn-gateway/gateway.conf`의 `PEERS`를 고치고 `sudo systemctl restart homevpn-gateway`. 인터페이스를 다시 만들어 설정에 있는 피어만 남긴다(연결 중인 기기는 잠깐 끊긴다).

## 6. 확인

```
systemctl is-active homevpn-gateway
ip -br addr show wg0
sysctl net.ipv4.ip_forward
sudo nft list table inet homevpn_gateway   # 차단 대역 규칙의 counter가 터널에서 막힌 패킷 수
```

클라이언트 쪽 확인은 Target PC에서 `lab/real_exit.sh`(머리말의 사용법). 비특권 네임스페이스를 slirp4netns로 인터넷에 붙여 실서버에 연결한다.

## 되돌리기

```
sudo systemctl disable --now homevpn-gateway      # down 실행: wg0, nft 표 삭제, ip_forward 원래 값
sudo rm /etc/systemd/system/homevpn-gateway.service && sudo systemctl daemon-reload
sudo rm -r /usr/local/lib/homevpn-gateway /var/lib/homevpn-gateway
sudo rm -r /etc/homevpn-gateway                    # 게이트웨이 키도 지워진다. 다시 만들면 모든 기기 설정을 바꿔야 한다
sudo apt-get remove -y python3-pyroute2
```
