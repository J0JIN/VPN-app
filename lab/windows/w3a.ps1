# W3 실행 검증(docs/m5-results.md의 번호). 마지막에 연결한 채 재부팅하고 w3b.ps1이 이어 간다.
. '\\vboxsvr\hvshare\common.ps1'
$Key = "$Data\private.key"
$Good = "$Data\w3.json"
New-Config $Good $Key
$WrongKey = [Convert]::ToBase64String([byte[]](1..32 | ForEach-Object { Get-Random -Maximum 256 }))
Invoke-HomeVpn $Good disconnect
Wait-Advertisement
$before = Get-NetState
$before | Set-Content "$Local\net-before-w3.txt" -Encoding utf8

function Start-Connect([string]$Config) { # 연결 프로세스는 연결 중에 끝나지 않으므로 따로 띄운다. 로그는 connect.txt
    $env:HOMEVPN_CONFIG = $Config
    $script:watch = [Diagnostics.Stopwatch]::StartNew()
    $script:holder = Start-Process $Exe -ArgumentList connect, seoul -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\connect.txt" -RedirectStandardOutput "$Local\connect-out.txt"
    $null = $holder.Handle   # 끝난 뒤 ExitCode를 읽으려면 필요하다
}
function Get-ConnectLog { (Get-Content "$Local\connect.txt", "$Local\connect-out.txt" -Encoding utf8 -ErrorAction SilentlyContinue) -join "`n" }
function Wait-Connect { # CONNECTED가 되거나 프로세스가 끝날 때까지
    while ($watch.Elapsed.TotalSeconds -lt 40 -and -not $holder.HasExited -and (Get-ConnectLog) -notmatch '(?<!DIS)CONNECTED') { Start-Sleep -Milliseconds 200 }
    $script:log = Get-ConnectLog
    $script:seconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
    Note ("  connect: ${seconds}초, " + $(if ($holder.HasExited) { "종료 코드 $($holder.ExitCode)" } else { '실행 중' }) + "`n" + (($log -split "`n" | ForEach-Object { "    $_" }) -join "`n"))
}
function Start-CaptureAfterBlock([string]$Name) { # 차단표를 걸기 전의 평문이 섞이지 않게 한다
    while ((Get-ConnectLog) -notmatch '차단표 적용' -and $watch.Elapsed.TotalSeconds -lt 10) { Start-Sleep -Milliseconds 20 }
    Start-Capture $Name
}
function Get-Adapters { @(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ HomeVPN).Count }
function Check-Connected([string]$Name) {
    Invoke-HomeVpn $Good status, --json
    Check "$Name CONNECTED, killswitch_active true" (-not $holder.HasExited -and $output -match '"state":\s*"CONNECTED"' -and $output -match '"killswitch_active":\s*true')
}
function Check-Failed([string]$Name, [string]$Reason) {
    Check "$Name 이유: $Reason" ($log -match $Reason)
    Check "$Name BLOCKED, 종료 코드 1" ($holder.HasExited -and $holder.ExitCode -eq 1 -and $log -match 'BLOCKED') "${seconds}초"
    Check "$Name 어댑터와 터널 허용 없음, 차단은 있음" ((Get-Adapters) -eq 0 -and (Get-TunnelPermitCount) -eq 0 -and (Get-OwnFilterCount) -eq $FiltersBlocked) "어댑터 $(Get-Adapters), 필터 $(Get-OwnFilterCount)"
    Check-Blocked "$Name 평문 막힘"
}
function Reset-Connection([string]$Name) {
    Invoke-HomeVpn $Good disconnect
    Check "$Name disconnect: 종료 코드 0, 연결 프로세스 끝남, 어댑터와 필터 없음" ($code -eq 0 -and $holder.WaitForExit(1000) -and (Get-Adapters) -eq 0 -and (Get-OwnFilterCount) -eq 0)
    Compare-NetState "$Name 기준과 같음" $before
}

'== 1, 7, 8. 연결'
Start-Connect $Good
Start-CaptureAfterBlock w3-connected
Wait-Connect
Check-Connected '1'
Check '8 전달 확인 로그' ($log -match '전달 확인')
$count = Get-OwnFilterCount
Check "1 필터 ${FiltersConnected}개" ($count -eq $FiltersConnected -and (Get-TunnelPermitCount) -eq 1) "$count"
$plain = Test-Plain
Check '1 HTTP, DNS, ping은 터널로 됨(IPv6과 바깥 NIC는 호스트에서 판정)' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
Clear-DnsClientCache
$resolved = try { [bool](Resolve-DnsName -Name example.org -Type A -DnsOnly -ErrorAction Stop) } catch { $false }
Check '1 기본 리졸버로 이름 풀이' $resolved
$seen = "$(& curl.exe -4 -s -m 5 http://checkip.amazonaws.com/)".Trim()
Check '1 바깥 서버가 본 출발지가 서버의 송신 IP' ($seen -eq $Gateway)

'== 4. 연결 중 두 번째 connect'
Invoke-HomeVpn $Good connect, seoul
Check '4 거부(종료 코드 2)' ($code -eq 2 -and $output -match '다른 homevpn이 연결 중')
Check-Connected '4 거부 뒤에도'
Stop-Capture w3-connected

'== 5. disconnect'
Reset-Connection '5'

'== 2. 틀린 게이트웨이 키'
New-Config "$Data\w3bad.json" $Key @{ public_key = $WrongKey }
Start-Connect "$Data\w3bad.json"
Start-CaptureAfterBlock w3-failed
Wait-Connect
Check-Failed '2 틀린 키:' '핸드셰이크 시간 초과'
Stop-Capture w3-failed
Reset-Connection '2 틀린 키:'

'== 2. 틀린 기대 송신 IP'
New-Config "$Data\w3bad.json" $Key @{ expected_egress_ip = '192.0.2.1' }
Start-Connect "$Data\w3bad.json"
Wait-Connect
Check-Failed '2 틀린 송신 IP:' '송신 IP 불일치'
Reset-Connection '2 틀린 송신 IP:'

'== 3. 게이트웨이 UDP 막힘'
New-NetFirewallRule -Name hv-gateway -DisplayName hv-gateway -Direction Outbound -Action Block -Protocol UDP -RemoteAddress $Gateway -RemotePort 51820 | Out-Null
Start-Connect $Good
Start-CaptureAfterBlock w3-udp-blocked
Wait-Connect
Stop-Capture w3-udp-blocked
Check-Failed '3' '핸드셰이크 시간 초과'
Check '3 제한 시간(10초) 안팎에 끝남' ($seconds -lt 15) "${seconds}초"
Remove-NetFirewallRule -Name hv-gateway
Reset-Connection '3'

'== 4. 검증 도중 disconnect'
New-Config "$Data\w3bad.json" $Key @{ public_key = $WrongKey }
Start-Connect "$Data\w3bad.json"
Start-Sleep 3
Check '4 connect가 검증 중' (-not $holder.HasExited -and (Get-Adapters) -eq 1)
Reset-Connection '4 도중:'
Check '4 connect가 CONNECTED를 쓰지 않음' ((Get-ConnectLog) -notmatch '(?<!DIS)CONNECTED')

'== 6. 연결 프로세스 강제 종료'
Start-Connect $Good
Wait-Connect
Check-Connected '6 종료 전'
Start-Capture w3-killed   # 죽이기 전부터 계속 보낸다. 터널 허용이 사라지는 순간 바깥 NIC로 나가면 누수다
$flood = [hashtable]::Synchronized(@{ Sent = 0 })
$sender = [PowerShell]::Create().AddScript({
    param($flood)
    $udp = New-Object Net.Sockets.UdpClient
    while ($true) { try { $flood.Sent++; [void]$udp.Send((New-Object byte[] 8), 8, '1.1.1.1', 9) } catch {}; Start-Sleep -Milliseconds 2 }
}).AddArgument($flood)
[void]$sender.BeginInvoke()
Start-Sleep 1
$sentBefore = $flood.Sent
Stop-Process -Id $holder.Id -Force
$killed = [Diagnostics.Stopwatch]::StartNew()
while ((Get-TunnelPermitCount) -ne 0 -and $killed.Elapsed.TotalSeconds -lt 10) {}
Check '6 터널 허용 필터가 사라지고 차단은 남음' ((Get-TunnelPermitCount) -eq 0 -and (Get-OwnFilterCount) -eq $FiltersBlocked) "$([int]$killed.Elapsed.TotalMilliseconds)ms 안"
Start-Sleep 2
$sender.Stop()
Check '6 죽이기 전과 뒤에 계속 보냄(시험이 유효함)' ($sentBefore -gt 0 -and $flood.Sent -gt $sentBefore + 100) "전 $sentBefore, 뒤 $($flood.Sent - $sentBefore)"
Check '6 어댑터가 사라짐' ((Get-Adapters) -eq 0)
Invoke-HomeVpn $Good status, --json
Check '6 killswitch_active true, 연결 프로세스가 없다고 알림' ($output -match '"killswitch_active":\s*true' -and $output -match '연결 프로세스 없음')
Check-Blocked '6 평문 막힘'
Stop-Capture w3-killed
Reset-Connection '6'
foreach ($round in 1..3) { # 죽은 직후에는 BFE가 세션을 아직 정리하지 않았을 수 있다
    Start-Connect $Good
    Wait-Connect
    $connected = -not $holder.HasExited -and $log -match '(?<!DIS)CONNECTED'
    Check "6 죽인 직후 해제 $($round)회차의 앞 연결" $connected
    if (-not $connected) {
        "만들지 못함  6 죽인 직후 disconnect $round"
        Invoke-HomeVpn $Good disconnect
        continue
    }
    Stop-Process -Id $holder.Id -Force
    Invoke-HomeVpn $Good disconnect
    Check "6 죽인 직후 disconnect $round" ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
}

'== 8. reach_check'
New-Config "$Data\w3bad.json" $Key @{ reach_check = '192.0.2.1:9' }
Start-Connect "$Data\w3bad.json"
Wait-Connect
Check-Failed '8 닿지 않는 주소:' '전달 확인 실패'
Reset-Connection '8 닿지 않는 주소:'

'== 연결 중 복구 스크립트'
Start-Connect $Good
Wait-Connect
Check-Connected '복구 전'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$Share\windows-unblock.ps1" -StateDir "$Data\state" 2>&1 | ForEach-Object { "    $_" }
$code = $LASTEXITCODE; $waited = [Diagnostics.Stopwatch]::StartNew()
$filters = Get-OwnFilterCount   # 강제로 끝낸 프로세스의 어댑터는 조금 뒤에 사라진다. 제한은 tunnel.rs의 LEFTOVER_TIMEOUT과 같은 값
while ((Get-Adapters) -and $waited.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 50 }
Check '복구 스크립트: 종료 코드 0, 연결 프로세스와 필터 없음, 5초 안에 어댑터 없음' ($code -eq 0 -and $holder.HasExited -and $filters -eq 0 -and (Get-Adapters) -eq 0) "종료 코드 $code, 필터 $filters, 어댑터 $([math]::Round($waited.Elapsed.TotalSeconds, 2))초"

'== 9. 연결한 채 재부팅'
Start-Connect $Good
Wait-Connect
Check-Connected '9 재부팅 전'
"합계: 실패 $failed. 재부팅"
"exit=$failed" | Out-File "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).done" -Encoding ascii   # 재부팅하면 runner가 종료 코드를 남기지 못한다
Restart-Computer -Force   # 연결 프로세스가 출력 파이프를 물려받아 runner는 이 작업이 끝난 것을 알 수 없다
