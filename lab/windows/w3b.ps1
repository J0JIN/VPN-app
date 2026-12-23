# W3 실행 검증 뒷부분. w3a.ps1이 연결한 채 재부팅한 뒤에 돈다.
. '\\vboxsvr\hvshare\common.ps1'
$Good = "$Data\w3.json"
'== 9. 재부팅 뒤'
Start-Capture w3-reboot
"  부팅 $((Get-CimInstance Win32_OperatingSystem).LastBootUpTime), 지금 $(Get-Date)"
Check '9 터널 허용 필터 0개, 차단은 남음' ((Get-TunnelPermitCount) -eq 0 -and (Get-OwnFilterCount) -eq $FiltersBlocked)
Check '9 터널 어댑터 없음' (@(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ HomeVPN).Count -eq 0)
Invoke-HomeVpn $Good status, --json
Check '9 CONNECTED로 보고하지 않음, killswitch_active true' ($output -notmatch '"state":\s*"CONNECTED"' -and $output -match '"killswitch_active":\s*true')
Check '9 연결 프로세스가 없다고 알림' ($output -match '연결 프로세스 없음')
Check-Blocked '9 평문 막힘'
Stop-Capture w3-reboot
Invoke-HomeVpn $Good disconnect
Check '9 disconnect: 종료 코드 0, 필터 0개' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
$before = Get-Content "$Local\net-before-w3.txt" -Encoding utf8
Compare-NetState '9 기준과 같음' $before
"  어댑터를 껐다 켜기 전 IPv6 차이: $(@(Get-NetDifference $before | Where-Object { Test-Advertised $_ }).Count)개"
Get-NetAdapter -Physical | Where-Object Status -EQ Up | Restart-NetAdapter
Wait-SameNetState '9 어댑터를 껐다 켜면 IPv6까지 기준과 같음' $before 60
$plain = Test-Plain
Check '9 HTTP, DNS, ping이 다시 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
"합계: 실패 $failed"
exit $failed
