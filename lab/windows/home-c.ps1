# 집 출구 시험 3: home-b.ps1이 연결한 채 재부팅한 뒤. 재부팅 중의 패킷은 호스트의 nictrace로 판정한다.
. '\\vboxsvr\hvshare\home-common.ps1'
Start-Capture hc-reboot
"부팅 뒤 $([int]((Get-Date) - (Get-CimInstance Win32_OperatingSystem).LastBootUpTime).TotalSeconds)초"
$holder = $null
Check-Dead '1 재부팅 뒤'
Check '1 연결 프로세스가 끝났다고 알림' ($output -match '연결 프로세스 (없음|중단)')   # 종료 처리기가 정리할 시간이 있었으면 중단이다
Stop-Capture hc-reboot
Start-Connect
Wait-Connect
Check-Connected '1 해제하지 않고 다시 connect'
Invoke-HomeVpn $HomeConfig disconnect
Check '1 disconnect 뒤 필터와 어댑터 없음' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0 -and (Get-Adapters) -eq 0)
$before = Get-Content "$Local\net-before-home.txt" -Encoding utf8
Compare-NetState '1 재부팅 전 기준과 같음' $before

'== 2. 연결 중 기기 폐기'
Start-Connect
Wait-Connect
Check-Connected '2 폐기 전'
Start-Capture hc-revoked
Send-Request revoke
$revoked = [Diagnostics.Stopwatch]::StartNew()
[void]$holder.WaitForExit(60000)
"  폐기한 뒤 $([math]::Round($revoked.Elapsed.TotalSeconds, 1))초에 끝남"
Show-Connect
Check-Failed '2' '제어 서버 거부 403.*경로 단절'
Start-Connect
Wait-Connect
Check-Failed '2 폐기 뒤 connect:' '제어 서버 거부 403'
Stop-Capture hc-revoked
Reset-Connection '2'
"합계: 실패 $failed"
exit $failed
