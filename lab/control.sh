# M2 제어 서버 실험: lab-direct와 같은 두 NAT 실험망에서 후보 교환만 제어 서버(203.0.113.1:8443)로 한다.
# lab.sh가 격리된 네임스페이스 안에서 불러온다(직접 실행하지 않는다). STUN은 그대로 lab.server가 맡는다.
#
# 관리자 절차를 그대로 밟는다: 기기가 키와 CSR을 만들고 공개키 지문을 보여 준다 → CA 키가 있는 곳에서 그 지문으로 서명
# → 서버에서 인증서 등록 → 쌍 승인. 실서버처럼 CA 키는 서버 디렉터리 밖($CA)으로 옮긴 뒤 서버를 띄운다.
# CA 키, 서버 키, DB, 기기 키는 모두 /run tmpfs에 있고 실험이 끝나면 사라진다.
C=$R/control
CA=$R/control-ca
CONTROL_PORT=8443

ip netns exec pub "$PY" -m control.admin --dir $C init --server-name $SERVER
mkdir -m 700 $CA
mv $C/ca.key $CA/
cp $C/ca.pem $CA/
for n in cli home; do
  openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc \
    -keyout $R/$n-control.key -out $R/$n-control.csr -subj /CN=$n 2> /dev/null
  fingerprint=$(openssl pkey -in $R/$n-control.key -pubout -outform DER | sha256sum | cut -d' ' -f1)
  role=client; [ $n = home ] && role=home
  "$PY" -m control.admin --dir $CA sign $n $R/$n-control.csr --expect "$fingerprint" --out $R/$n-control.pem > /dev/null
  ip netns exec pub "$PY" -m control.admin --dir $C register $n $role $R/$n-control.pem "$(cat $R/$n.pub)" > /dev/null
done
ip netns exec pub "$PY" -m control.admin --dir $C pair cli home > /dev/null
RELAY_GRANTS=$R/relay/grants.json  # 중계 서버가 읽을 권한 목록
mkdir -p $R/relay
ip netns exec pub "$PY" -m control.server --dir $C --port $CONTROL_PORT --relay $SERVER:3479 --relay-grants $RELAY_GRANTS \
  --relay-usage $R/relay/usage.json 2> $R/control.log &
for i in $(seq 50); do  # 서버가 듣기 시작할 때까지
  grep -q 'op=listen' $R/control.log 2> /dev/null && break
  sleep 0.1
done

control_args() { # control_args <기기 이름>
  echo --control-port $CONTROL_PORT --control-cert $R/$1-control.pem --control-key $R/$1-control.key --control-ca $C/ca.pem
}
probe() { # probe <기기 이름> <하위 명령> [인자...]
  local name=$1; shift
  ip netns exec $name "$PY" -m lab.control_probe --server $SERVER $(control_args $name) "$@"
}

# 연결 뒤: home 폐기 → 활성 세션이 거부되기까지의 시간, 폐기 뒤 새 세션 발급 거부, 집계.
control_after() {
  probe home poll --peer cli --out $R/revoke-poll.json &
  local poll_pid=$!
  sleep 1
  ip netns exec pub "$PY" -m control.admin --dir $C revoke home > $R/revoked_at
  wait $poll_pid
  probe cli open --peer home > $R/reopen.json
  probe cli stats > $R/control.json
}
