# 집 출구 시험 2: 종료(강제 종료, Ctrl+C, 창 닫기), 경로와 NIC 끊김, 단계 전환 실패, 복구 스크립트, 폐기. 마지막에 연결한 채 재부팅하고 home-c.ps1이 이어 간다.
. '\\vboxsvr\hvshare\home-common.ps1'
Remove-Item "$Results\hb-*.pcapng" -ErrorAction SilentlyContinue
New-HomeConfig $HomeConfig
Invoke-HomeVpn $HomeConfig disconnect
Wait-Advertisement
$before = Get-NetState
$before | Set-Content "$Local\net-before-home.txt" -Encoding utf8
function Send-Console([string]$Action) { # 연결 프로세스의 콘솔에 붙어 Ctrl+C나 창 닫기를 보낸다. 붙은 콘솔이 함께 닫히므로 다른 프로세스에서 한다
    $code = @"
Add-Type -Namespace N -Name K -MemberDefinition '[DllImport("kernel32")] public static extern bool FreeConsole(); [DllImport("kernel32")] public static extern bool AttachConsole(uint p); [DllImport("kernel32")] public static extern bool SetConsoleCtrlHandler(IntPtr h, bool a); [DllImport("kernel32")] public static extern bool GenerateConsoleCtrlEvent(uint e, uint g); [DllImport("kernel32")] public static extern IntPtr GetConsoleWindow(); [DllImport("user32")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);'
[void][N.K]::FreeConsole()
if (-not [N.K]::AttachConsole($($holder.Id))) { exit 3 }
[void][N.K]::SetConsoleCtrlHandler([IntPtr]::Zero, `$true)
[IO.File]::WriteAllText('$Local\signal.txt', [DateTime]::Now.ToString('o'))
if ('$Action' -eq 'ctrl-c') { if (-not [N.K]::GenerateConsoleCtrlEvent(0, 0)) { exit 4 } } else { if (-not [N.K]::PostMessage([N.K]::GetConsoleWindow(), 0x10, [IntPtr]::Zero, [IntPtr]::Zero)) { exit 5 } }
Start-Sleep 1
exit 0
"@
    Remove-Item "$Local\signal.txt" -ErrorAction SilentlyContinue
    $process = Start-Process powershell.exe -ArgumentList '-NoProfile', '-EncodedCommand', ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($code))) -PassThru -WindowStyle Hidden
    $null = $process.Handle
    for ($i = 0; $i -lt 600 -and -not (Test-Path "$Local\signal.txt"); $i++) { Start-Sleep -Milliseconds 100 }   # 부하 속에서 보내는 프로세스가 뜨는 데 20초가 넘은 적이 있다
    [void]$holder.WaitForExit(10000)
    $sent = Get-Content "$Local\signal.txt" -ErrorAction SilentlyContinue | ForEach-Object { [DateTime]$_ }
    Check "2 ${Action}: 신호를 보냄(시험이 유효함)" ($null -ne $sent)
    if ($holder.HasExited -and $sent) { "  $Action 신호 뒤 $([math]::Round(($holder.ExitTime - $sent).TotalSeconds, 2))초에 끝남" }
    if (-not $process.WaitForExit(3000)) { $process.Kill() }
}

'== 1. 강제 종료'
Start-Connect
Wait-Connect
Check-Connected '1 종료 전'
Start-Capture hb-killed
Start-Flood
Stop-Process -Id $holder.Id -Force
$killed = [Diagnostics.Stopwatch]::StartNew()
while ((Get-OwnFilterCount) -ne $FiltersHomeBlocked -and $killed.Elapsed.TotalSeconds -lt 10) {}
"  허용이 사라지기까지 $([int]$killed.Elapsed.TotalMilliseconds)ms 안"
$adapterLimit = 5   # 다시 연결할 때 앞 어댑터를 기다리는 제한(tunnel.rs의 remove_leftover)과 같은 값. 넘으면 다시 연결이 BLOCKED로 끝날 수 있다
while (($left = Get-Adapters) -and $killed.Elapsed.TotalSeconds -lt $adapterLimit) { Start-Sleep -Milliseconds 50 }
$booted = [int]((Get-Date) - (Get-CimInstance Win32_OperatingSystem).LastBootUpTime).TotalSeconds
Check "1 강제 종료 뒤 ${adapterLimit}초 안에 어댑터가 사라짐" ($left -eq 0) "$([math]::Round($killed.Elapsed.TotalSeconds, 2))초, 부팅 뒤 ${booted}초"
Start-Sleep 2
Stop-Flood '1'
Check-Dead '1'
Check '1 연결 프로세스가 없다고 알림' ($output -match '연결 프로세스 없음')
Stop-Capture hb-killed
Start-Connect   # 해제하지 않고 다시 연결
Wait-Connect
Check-Connected '1 강제 종료 뒤 다시 connect'
Reset-Connection '1'

foreach ($action in 'ctrl-c', 'close') {
    "== 2. $action"
    Start-Connect
    Wait-Connect
    Check-Connected "2 $action 전"
    Start-Capture "hb-$action"
    Start-Flood
    Send-Console $action
    Show-Connect
    Start-Sleep 1
    Stop-Flood "2 $action"
    # 창 닫기는 정리가 약 5초를 넘으면 Windows가 먼저 끝낸다(0xC000013A). 보호는 아래 Check-Dead가 똑같이 본다
    $cut = $action -eq 'close' -and $holder.ExitCode -eq -1073741510
    Check "2 ${action}: 끝남" ($holder.HasExited -and ($cut -or ($holder.ExitCode -eq 1 -and $log -match '연결 프로세스 중단'))) $(if ($cut) { 'Windows가 끝냄' } else { '스스로 정리함' })
    Check-Dead "2 $action"
    Stop-Capture "hb-$action"
    Reset-Connection "2 $action"
}

'== 3. 연결 중 경로가 끊김'
Start-Connect
Wait-Connect
Check-Connected '3 끊기 전'
Start-Capture hb-path-lost
Start-Flood
Send-Request relay-off
Start-Cut
Send-Request udp-off
Check-Recovering '3'
Check-Blocked '3 복구 중 평문 막힘'
Send-Request udp-on
Send-Request relay-on
Check-Recovered '3'
Stop-Flood '3'
Stop-Capture hb-path-lost
Reset-Connection '3'

'== 4. 연결 중 NIC가 사라짐'
$nic = (Get-NetAdapter -Physical | Where-Object Status -EQ Up | Select-Object -First 1).Name
Start-Connect
Wait-Connect
Check-Connected '4 끄기 전'
Start-Cut
Disable-NetAdapter -Name $nic -Confirm:$false
Check-Recovering '4'
Start-Sleep 5
Start-Capture hb-nic
Start-Flood
Enable-NetAdapter -Name $nic -Confirm:$false
Check-Recovered '4'
Stop-Flood '4'
Stop-Capture hb-nic
Reset-Connection '4'

'== 5. 단계 전환 실패(다른 프로그램이 WFP 트랜잭션을 쥐고 놓지 않음)'
Send-Request udp-off   # 후보 교환 뒤 연결성 검사에서 멈추지 않게 전환 전에 잠근다
$engine = [IntPtr]::Zero
[void][N.F]::FwpmEngineOpen0([IntPtr]::Zero, [uint32]::MaxValue, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine)
Start-Connect -Options '--path', 'direct'
Wait-Log '차단표 적용'
$locked = [N.F]::FwpmTransactionBegin0($engine, 0)
Check '5 첫 단계 뒤에 잠금(시험이 유효함)' ($locked -eq 0 -and (Get-ConnectLog) -notmatch '후보 교환') "$locked"
Start-Capture hb-transition
$waiting = [Diagnostics.Stopwatch]::StartNew()
[void]$holder.WaitForExit(15000)
"  잠근 지 $([math]::Round($waiting.Elapsed.TotalSeconds, 1))초: 연결 프로세스 끝남 $($holder.HasExited)"
$asked = [Diagnostics.Stopwatch]::StartNew()
Invoke-HomeVpn $HomeConfig status, --json
Check '5 잠긴 동안 status는 상태를 답하지 않고 확인하지 못했다고 알림' ($code -eq 2 -and $output -match '차단을 확인하지 못함' -and $output -notmatch '"state"|CONNECTED')
Check '5 잠긴 동안 status가 10초 안에 끝남' ($asked.Elapsed.TotalSeconds -lt 10) "$([math]::Round($asked.Elapsed.TotalSeconds, 1))초"   # WFP를 기다리는 제한 5초(wfp.rs)에 여유를 둔 값. 서비스가 조회를 끊는 시간과 같다
[void][N.F]::FwpmEngineClose0($engine)
$waiting.Restart()
[void]$holder.WaitForExit(30000)
"  잠금을 푼 뒤 $([math]::Round($waiting.Elapsed.TotalSeconds, 1))초에 끝남"
Show-Connect
Check-Failed '5' 'WFP .*실패'
Stop-Capture hb-transition
Send-Request udp-on
Reset-Connection '5'

'== 6. 연결 중 복구 스크립트'
Start-Connect
Wait-Connect
Check-Connected '6 복구 전'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$Share\windows-unblock.ps1" -StateDir "$Data\state" 2>&1 | ForEach-Object { "    $_" }
$code = $LASTEXITCODE; $waited = [Diagnostics.Stopwatch]::StartNew()
$filters = Get-OwnFilterCount   # 강제로 끝낸 프로세스의 어댑터는 조금 뒤에 사라진다. 제한은 tunnel.rs의 LEFTOVER_TIMEOUT과 같은 값
while ((Get-Adapters) -and $waited.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 50 }
Check '6 복구 스크립트: 종료 코드 0, 연결 프로세스와 필터 없음, 5초 안에 어댑터 없음' ($code -eq 0 -and $holder.HasExited -and $filters -eq 0 -and (Get-Adapters) -eq 0) "종료 코드 $code, 필터 $filters, 어댑터 $([math]::Round($waited.Elapsed.TotalSeconds, 2))초"
Compare-NetState '6 기준과 같음' $before

'== 7. 연결한 채 재부팅'
Start-Connect
Wait-Connect
Check-Connected '7 재부팅 전'
"합계: 실패 $failed. 재부팅"
"exit=$failed" | Out-File "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).done" -Encoding ascii
Restart-Computer -Force
