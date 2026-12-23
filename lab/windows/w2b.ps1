# W2 실행 검증 뒷부분. w2a.ps1이 차단한 채 재부팅한 뒤에 돈다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\w2.json"
$before = Get-Content "$Local\net-before.txt" -Encoding utf8

'== 5. 재부팅 뒤'
"  부팅 $((Get-CimInstance Win32_OperatingSystem).LastBootUpTime), 지금 $(Get-Date)"
Start-Capture w2-reboot
Invoke-HomeVpn $Config status, --json
Check '5 재부팅 뒤 killswitch_active true' ($output -match '"killswitch_active":\s*true')
Check-Blocked '5 재부팅 뒤 평문 막힘'
Stop-Capture w2-reboot

'== 6. disconnect'
Invoke-HomeVpn $Config disconnect
Check '6 종료 코드 0, 필터 0개' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
Compare-NetState '6 경로, DNS, 어댑터가 연결 전과 같음' $before
$plain = Test-Plain
Check '6 HTTP, DNS, ping이 다시 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
Invoke-HomeVpn $Config disconnect
Check '6 다시 disconnect: 종료 코드 0' ($code -eq 0)

'== 7, 8. 다른 프로그램의 필터, 복구 스크립트'
New-NetFirewallRule -Name hv-other -DisplayName hv-other -Direction Outbound -Action Block -Protocol UDP -RemotePort 9 | Out-Null
Start-Sleep 1
$other = { @(Get-WfpFilters | Where-Object Name -EQ hv-other).Count }
$expected = & $other
Check '7 비교용 방화벽 필터가 있음' ($expected -gt 0) "$expected"
foreach ($way in 'disconnect', 'windows-unblock.ps1') {
    Invoke-HomeVpn $Config connect, seoul
    Check "8 ${way} 앞: 필터 있음" ((Get-OwnFilterCount) -eq $FiltersBlocked)
    if ($way -eq 'disconnect') { Invoke-HomeVpn $Config disconnect } else {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$Share\windows-unblock.ps1" -StateDir "$Data\state" 2>&1 | ForEach-Object { "    $_" }
        Check '8 복구 스크립트 종료 코드 0' ($LASTEXITCODE -eq 0)
    }
    Check "8 ${way}: 앱의 필터 0개" ((Get-OwnFilterCount) -eq 0)
    Check "7 ${way}: 다른 필터는 남음" ((& $other) -eq $expected)
}
Remove-NetFirewallRule -Name hv-other
Compare-NetState '8 복구 뒤 연결 전과 같음' $before
$plain = Test-Plain
Check '8 복구 뒤 HTTP, DNS, ping이 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
Wait-SameNetState '8 라우터 광고를 받은 뒤에는 IPv6까지 연결 전과 같음' $before 600
Invoke-HomeVpn $Config status, --json
Check '8 status: DISCONNECTED' ($output -match '"state":\s*"DISCONNECTED"')
"합계: 실패 $failed"
exit $failed
