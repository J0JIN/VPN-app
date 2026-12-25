# W2 실행 검증 앞부분(docs/m5-results.md의 번호). 마지막에 차단한 채 재부팅하고 w2b.ps1이 이어 간다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\w2.json"
New-Config $Config "$Data\no-such.key"   # 개인키가 없으면 차단표만 걸고 터널 없이 BLOCKED로 끝난다
Invoke-HomeVpn $Config disconnect

'== 1. 연결 전 기준'
Wait-Advertisement
$before = Get-NetState
'== 비교 판정 확인: 일부러 남긴 차이를 실패로 세는지'
$nic = (Get-NetAdapter -Physical | Where-Object Status -EQ Up | Select-Object -First 1).Name
foreach ($line in "=> route 192.0.2.0/24 10.0.2.2 $nic 256", "<= dns $nic 2 192.168.0.1", '=> adapter HomeVPN Up', '=> route 0.0.0.0/1 0.0.0.0 HomeVPN 0', '=> route fd00:1::/64 :: HomeVPN 256',
    '=> dns HomeVPN 2 1.1.1.1', '=> dns HomeVPN 23 fd00::1', "=> route ::/1 fe80::2 $nic 256", "=> route ::/0 2001:db8::1 $nic 256", "=> route 2001:db8::/48 :: $nic 256") {
    Check "비교: 실패로 셈 [$line]" (-not (Test-Advertised $line))
}
foreach ($line in "<= route ::/0 fe80::2 $nic 256", "=> route fd17:625c:f037:2::/64 :: $nic 256", "=> dns $nic 23 fd17:625c:f037:2::3") { Check "비교: 참고로 셈 [$line]" (Test-Advertised $line) }
New-NetRoute -DestinationPrefix 192.0.2.0/24 -InterfaceAlias $nic -NextHop 10.0.2.2 -PolicyStore ActiveStore | Out-Null
$failedBefore = $failed
Compare-NetState '(실패해야 맞음) 실제로 남긴 IPv4 경로' $before
$caught = $failed -eq $failedBefore + 1
$failed = $failedBefore
Check '비교: 실제로 남긴 IPv4 경로를 실패로 잡음' $caught
Remove-NetRoute -DestinationPrefix 192.0.2.0/24 -Confirm:$false
Compare-NetState '비교: 지우면 다시 같음' $before
$before | Set-Content "$Local\net-before.txt" -Encoding utf8
$before | ForEach-Object { "  $_" }
Check '1 앱의 필터 0개' ((Get-OwnFilterCount) -eq 0)
Start-Capture w2-open
$plain = Test-Plain
Stop-Capture w2-open
Check '1 연결 전에는 HTTP, DNS, ping이 됨(시험이 유효함)' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)

'== 2. 일반 권한 connect'
$open = 'C:\Users\Public\hvtest'
New-Config "$open\w2.json" "$open\no-such.key" @{}
(Get-Content "$open\w2.json" -Raw).Replace('C:\\ProgramData\\HomeVPN\\state', 'C:\\Users\\Public\\hvtest\\state') | Set-Content "$open\w2.json" -Encoding ascii
& icacls.exe $open /grant '*S-1-5-19:(OI)(CI)F' | Out-Null
"@echo off`r`nset HOMEVPN_CONFIG=$open\w2.json`r`n`"$Exe`" connect seoul > $open\out.txt 2>&1`r`n>$open\code.txt echo %errorlevel%" | Set-Content "$open\run.cmd" -Encoding ascii
$action = New-ScheduledTaskAction -Execute "$open\run.cmd"
$principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\LOCAL SERVICE' -LogonType ServiceAccount -RunLevel Limited
Register-ScheduledTask -TaskName hv-limited -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask hv-limited
for ($wait = 0; $wait -lt 40 -and -not (Get-Content "$open\code.txt" -ErrorAction SilentlyContinue); $wait++) { Start-Sleep -Milliseconds 500 }
$text = Get-Content "$open\out.txt" -Raw -Encoding utf8
Note "  $text"
Check '2 종료 코드 2' ((Get-Content "$open\code.txt" -ErrorAction SilentlyContinue) -eq '2')
Check '2 관리자 권한이 필요하다고 알림' ($text -match '관리자 권한 필요')
Check '2 필터 없음' ((Get-OwnFilterCount) -eq 0)
Unregister-ScheduledTask hv-limited -Confirm:$false

'== 11 준비: 연결 전에 맺은 TCP와 계속 도는 ping'
$tcp = New-Object Net.Sockets.TcpClient
$tcp.Connect('1.1.1.1', 80)
$tcp.ReceiveTimeout = 3000
$ping = Start-Process ping.exe -ArgumentList '-t', '-w', '900', '1.1.1.1' -RedirectStandardOutput "$Local\ping.txt" -PassThru -WindowStyle Hidden
Start-Sleep 3
$repliesBefore = @(Select-String -Path "$Local\ping.txt" -Pattern 'TTL=').Count

'== 3. 관리자 connect'
Invoke-HomeVpn $Config connect, seoul
$repliesAtBlock = @(Select-String -Path "$Local\ping.txt" -Pattern 'TTL=').Count
Start-Capture w2-blocked   # connect가 끝난 뒤부터. 도는 ping이 하나라도 나가면 누수다
Check '3 종료 코드 1, BLOCKED' ($code -eq 1 -and $output -match 'BLOCKED')
$count = Get-OwnFilterCount
Check "3 필터 ${FiltersBlocked}개" ($count -eq $FiltersBlocked) "$count"
Check-Blocked '3 HTTP, DNS, ping 막힘(IPv6은 캡처로)'
Check '3 받은 DNS 서버(NAT)로 가는 질의도 막힘' (-not (Test-Dns '10.0.2.3'))

'== 3-1. 이 기기 안의 닫힌 포트'
# 자동 응답을 막는 필터가 루프백까지 막으면 거부되지 않고 시간 초과까지 기다린다
$own = (Get-NetIPAddress -AddressFamily IPv4 -PrefixOrigin Dhcp | Select-Object -First 1).IPAddress
foreach ($address in '127.0.0.1', '::1', $own) {
    $family = ([Net.IPAddress]$address).AddressFamily
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $client = New-Object Net.Sockets.TcpClient $family
    $reason = try { $client.Connect($address, 9); '연결됨' } catch { $_.Exception.InnerException.SocketErrorCode }
    $client.Close()
    Check "3-1 TCP $address 바로 거부" ($reason -eq 'ConnectionRefused' -and $watch.Elapsed.TotalSeconds -lt 5) "$reason, $([int]$watch.Elapsed.TotalMilliseconds)ms"
    $udp = New-Object Net.Sockets.UdpClient $family
    $udp.Client.ReceiveTimeout = 3000
    $udp.Connect($address, 9)
    $reason = try { [void]$udp.Send([byte[]](1), 1); [void]$udp.Client.Receive((New-Object byte[] 10)); '받음' } catch { $_.Exception.InnerException.SocketErrorCode }
    $udp.Close()
    Check "3-1 UDP $address 도달 불가를 받음" ($reason -eq 'ConnectionReset') "$reason"
}

'== 11. 연결 전에 맺은 TCP와 ping'
$answered = $true
try {
    $request = [Text.Encoding]::ASCII.GetBytes("GET / HTTP/1.1`r`nHost: 1.1.1.1`r`nConnection: close`r`n`r`n")
    $stream = $tcp.GetStream(); $stream.Write($request, 0, $request.Length)
    $answered = $stream.Read((New-Object byte[] 100), 0, 100) -gt 0
} catch { $answered = $false; "  기존 TCP: $($_.Exception.InnerException.Message)" }
$tcp.Close()
Check '11 기존 TCP로 응답이 오지 않음' (-not $answered)
Start-Sleep 3
Stop-Process -Id $ping.Id
$repliesAfter = @(Select-String -Path "$Local\ping.txt" -Pattern 'TTL=').Count
Check '11 돌던 ping이 connect 직후 끊김' ($repliesBefore -ge 2 -and $repliesAfter -le $repliesAtBlock) "응답 수: 연결 전 $repliesBefore, connect 끝 $repliesAtBlock, 끝 $repliesAfter"

'== 4. 다시 connect'
Invoke-HomeVpn $Config connect, seoul
$count = Get-OwnFilterCount
Check '4 종료 코드 1, 필터 수 그대로' ($code -eq 1 -and $count -eq $FiltersBlocked) "$count"
Invoke-HomeVpn $Config status, --json
Check '4 status: BLOCKED, killswitch_active true' ($output -match '"state":\s*"BLOCKED"' -and $output -match '"killswitch_active":\s*true')

'== 9. 차단 중 DHCP 갱신'
$adapter = Get-NetAdapter -Physical | Where-Object Status -EQ Up | Select-Object -First 1
$cim = { Get-CimInstance Win32_NetworkAdapterConfiguration -Filter "InterfaceIndex=$($adapter.ifIndex)" }
$leaseBefore = (& $cim).DHCPLeaseObtained
$watch = [Diagnostics.Stopwatch]::StartNew()
ipconfig /renew | Out-Null
$renewCode = $LASTEXITCODE
$lease = & $cim
Check '9 ipconfig /renew 성공, 임대 시각이 바뀜' ($renewCode -eq 0 -and $lease.DHCPLeaseObtained -gt $leaseBefore) "종료 코드 $renewCode, $([int]$watch.Elapsed.TotalSeconds)초, $leaseBefore -> $($lease.DHCPLeaseObtained), $($lease.IPAddress -join ',')"

'== 10. 로컬 68번에서 바깥 67번으로'
function Send-FromDhcpPort {
    $socket = New-Object Net.Sockets.Socket([Net.Sockets.AddressFamily]::InterNetwork, [Net.Sockets.SocketType]::Dgram, [Net.Sockets.ProtocolType]::Udp)
    try {
        $socket.SetSocketOption([Net.Sockets.SocketOptionLevel]::Socket, [Net.Sockets.SocketOptionName]::ReuseAddress, $true)
        $socket.Bind((New-Object Net.IPEndPoint([Net.IPAddress]::Any, 68)))
        1..3 | ForEach-Object { [void]$socket.SendTo((New-Object byte[] 40), (New-Object Net.IPEndPoint([Net.IPAddress]::Parse('1.1.1.1'), 67))) }
        'sent'
    } catch { "$($_.Exception.InnerException.SocketErrorCode)" } finally { $socket.Close() }
}
$sent = Send-FromDhcpPort
"  보내기 결과: $sent. 막혔는지는 w2-blocked 캡처로 판정한다(막혀도 보내기가 성공으로 끝날 수 있다)"
Stop-Capture w2-blocked

'== 12. 판정 방법 확인: 차단을 지우고 같은 시도'
Invoke-HomeVpn $Config disconnect
Start-Capture w2-control
$plain = Test-Plain
$sent = Send-FromDhcpPort
Stop-Capture w2-control
Check '12 차단이 없으면 모두 나감(캡처는 호스트에서 판정)' ($plain.http -and $plain.dns -and $plain.ping -and $sent -eq 'sent') "$(Format-Plain $plain) 68->67=$sent"

'== 5. connect 도중 강제 종료, 재부팅'
[IO.File]::WriteAllText("$Data\throwaway.key", [Convert]::ToBase64String([byte[]](1..32 | ForEach-Object { Get-Random -Maximum 256 })))
New-Config "$Data\w2kill.json" "$Data\throwaway.key"   # 등록되지 않은 키라 핸드셰이크를 기다리는 동안 죽일 수 있다
$env:HOMEVPN_CONFIG = "$Data\w2kill.json"
$process = Start-Process $Exe -ArgumentList connect, seoul -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\kill.txt"
Start-Sleep 4
$alive = -not $process.HasExited
Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
Start-Sleep 2
Check '5 강제 종료 뒤 터널 허용 필터 0개' ((Get-TunnelPermitCount) -eq 0)
Note ((Get-Content "$Local\kill.txt" -Encoding utf8 | ForEach-Object { "    $_" }) -join "`n")
Check '5 connect가 도는 중에 죽임' $alive
"  강제 종료 뒤 HomeVPN 어댑터 수: $(@(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ HomeVPN).Count)"
Invoke-HomeVpn "$Data\w2kill.json" status, --json
Check '5 강제 종료 뒤 killswitch_active true' ($output -match '"killswitch_active":\s*true')
Check-Blocked '5 강제 종료 뒤 평문 막힘'
Remove-Item "$Data\throwaway.key"
"합계: 실패 $failed. 재부팅"
New-Item -ItemType File "$Local\reboot" -Force | Out-Null
exit $failed
