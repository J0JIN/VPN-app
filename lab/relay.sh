# M3 집 중계 서버 실험. lab.sh가 격리된 네임스페이스 안에서 불러온다(직접 실행하지 않는다). 판정은 lab/relay_probe.py가 한다.
# 기기 둘(other, otherhome)을 더 등록해 서로 다른 쌍을 만든다. 소켓은 각각 cli와 home 네임스페이스에 연다.
for n in other otherhome; do
  openssl genpkey -algorithm X25519 -out $R/$n.pem
  openssl pkey -in $R/$n.pem -pubout -outform DER | tail -c 32 | base64 > $R/$n.pub
  rm $R/$n.pem
  openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc \
    -keyout $R/$n-control.key -out $R/$n-control.csr -subj /CN=$n 2> /dev/null
  fingerprint=$(openssl pkey -in $R/$n-control.key -pubout -outform DER | sha256sum | cut -d' ' -f1)
  role=client; [ $n = otherhome ] && role=home
  "$PY" -m control.admin --dir $CA sign $n $R/$n-control.csr --expect "$fingerprint" --out $R/$n-control.pem > /dev/null
  ip netns exec pub "$PY" -m control.admin --dir $C register $n $role $R/$n-control.pem "$(cat $R/$n.pub)" > /dev/null
done
ip netns exec pub "$PY" -m control.admin --dir $C pair other otherhome > /dev/null
control_pid=$(pgrep -f 'control[.]server --dir')

# 중계 서버가 3479(와 한도 실험의 3480) 말고 다른 곳으로 보내는 UDP, 그리고 3480이 실제로 보낸 양을 센다.
ip netns exec pub nft -f - <<'NFT'
table inet hv_relay {
  counter elsewhere { }
  counter small_out { }
  counter small_in { }
  chain output {
    type filter hook output priority 0;
    ip daddr != { 203.0.113.10, 203.0.113.20 } meta l4proto udp udp sport { 3479, 3480 } counter name elsewhere
    udp sport 49152-65535 counter name elsewhere
    udp sport 3480 counter name small_out
  }
  chain input {
    type filter hook input priority 0;
    udp dport 3480 counter name small_in
  }
}
NFT
set +e
ip netns exec pub "$PY" -m lab.relay_probe --run-dir $R --server $SERVER --control-dir $C --control-port $CONTROL_PORT \
  --control-pid "$control_pid" --binary "$PWD/client/target/release/homevpn"
rc=$?
if [ $rc -ne 0 ]; then tail -n 30 $R/relay*.log $R/control.log; fi
exit $rc
