# 서비스 시험 2: svc-a.ps1이 연결한 채 재부팅한 뒤에 돈다. 재부팅 뒤 상태, 복구 스크립트, 제거.
. '\\vboxsvr\hvshare\svc-common.ps1'
Start-Agent user

'== 9. 재부팅 뒤'
"  부팅 $((Get-CimInstance Win32_OperatingSystem).LastBootUpTime), 지금 $(Get-Date)"
Start-Capture sb-reboot
(Get-Service HomeVPN).WaitForStatus('Running', '00:01:00')
Check '9 서비스가 저절로 뜸' ((Get-Service HomeVPN).Status -eq 'Running')
$status = (Get-PipeStatus).status
Check '9 BLOCKED, 차단 유지, 연결은 시작하지 않음' ($status.state -eq 'BLOCKED' -and $status.killswitch_active -and -not (Get-ConnectProcess) -and (Get-OwnFilterCount) -eq $FiltersHomeBlocked) $status.error
Check-Blocked '9 평문 막힘'
Stop-Capture sb-reboot
$answer = Invoke-Agent user (Connect-Text home)
Wait-PipeState CONNECTED
Check '9 정한 사용자가 다시 연결' ($answer -match '"ok":true' -and $seen[$seen.Count - 1] -eq 'CONNECTED/True')

'== 10. 연결 중 복구 스크립트(서비스도 homevpn 프로세스다)'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$Share\windows-unblock.ps1" -StateDir "$Data\state" 2>&1 | ForEach-Object { "    $_" }
Check '10 종료 코드 0, 필터와 연결 프로세스 없음' ($LASTEXITCODE -eq 0 -and (Get-OwnFilterCount) -eq 0 -and -not (Get-ConnectProcess))
Start-Sleep 4
Check '10 서비스는 다시 뜨고 차단은 돌아오지 않음' ((Get-Service HomeVPN).Status -eq 'Running' -and (Get-OwnFilterCount) -eq 0)
$status = (Get-PipeStatus).status
Check '10 DISCONNECTED' ($status.state -eq 'DISCONNECTED')
$plain = Test-Plain
Check '10 인터넷이 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)

'== 11. 연결 중 제거'
$answer = Invoke-Agent user (Connect-Text home)
Wait-PipeState CONNECTED
Check '11 제거 전 CONNECTED' ($seen[$seen.Count - 1] -eq 'CONNECTED/True')
Invoke-HomeVpn $ServiceConfig service, uninstall
Check '11 종료 코드 0, 서비스와 필터와 연결 프로세스 없음' ($code -eq 0 -and -not (Get-Service HomeVPN -ErrorAction SilentlyContinue) -and (Get-OwnFilterCount) -eq 0 -and -not (Get-ConnectProcess))
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '11 파이프가 없음' ($answer -match 'TimeoutException')
$plain = Test-Plain
Check '11 인터넷이 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
Invoke-HomeVpn $ServiceConfig service, uninstall
Check '11 다시 제거하면 실패로 알림' ($code -eq 2)
Stop-Agent user
Remove-TestUser
"합계: 실패 $failed"
exit $failed
