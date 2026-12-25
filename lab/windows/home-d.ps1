# 집 출구 시험 4: NIC가 둘일 때. 가상 머신에 두 번째 NAT 어댑터를 붙이고 돌린다. 제어 서버와 집에는 첫 NIC(10.0.2.15)로만 닿는다.
. '\\vboxsvr\hvshare\home-common.ps1'
Remove-Item "$Results\hd-*.pcapng" -ErrorAction SilentlyContinue
New-HomeConfig $HomeConfig
Invoke-HomeVpn $HomeConfig disconnect
Start-Sleep 5
Get-NetAdapter -Physical | ForEach-Object { "  $($_.Name) $($_.ifIndex) $($_.MacAddress) $((Get-NetIPAddress -InterfaceIndex $_.ifIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue).IPAddress)" }
$first = (Get-NetIPAddress -IPAddress 10.0.2.15).InterfaceAlias
$second = @(Get-NetAdapter -Physical | Where-Object { $_.Status -eq 'Up' -and $_.Name -ne $first })
Check 'NIC가 둘(시험이 유효함)' ($second.Count -eq 1)
Start-Connect
Wait-Log '차단표 적용'
Start-Capture hd-connecting
Wait-Connect
Stop-Capture hd-connecting
Check-Connected '1'
Start-Capture hd-nic-lost
Start-Cut
Disable-NetAdapter -Name $first -Confirm:$false
$plain = Test-Plain
Check '2 첫 NIC를 끈 뒤 평문이 둘째 NIC로 나가지 않음' (-not ($plain.http -or $plain.dns -or $plain.ping)) (Format-Plain $plain)
Check-Recovering '2'
Start-Sleep 10
Enable-NetAdapter -Name $first -Confirm:$false
Check-Recovered '2'
Stop-Capture hd-nic-lost
Start-Cut
Disable-NetAdapter -Name $first -Confirm:$false
Check-Recovering '2 다시 끄면'
Invoke-HomeVpn $HomeConfig disconnect
Check '2 복구 중 disconnect로 연결 프로세스가 끝남' ($code -eq 0 -and $holder.WaitForExit(1000) -and $holder.ExitCode -eq 0)
Check '2 disconnect 뒤 둘째 NIC로 인터넷이 됨(막은 것이 차단표였음)' ($code -eq 0 -and (Test-Http))
Enable-NetAdapter -Name $first -Confirm:$false
"합계: 실패 $failed"
exit $failed
