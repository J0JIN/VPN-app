# 집 출구 시험(home*.ps1)이 함께 쓰는 함수. 집 쪽은 lab/windows/home_lab.py가 띄운다.
. '\\vboxsvr\hvshare\common.ps1'
$HomeConfig = "$Data\home.json"
$HomeAddress = '203.0.113.20'                # 집의 송신 IP. 실제 인터넷에는 없는 주소라 이 값이 보이면 집으로 나간 것이다
$FiltersHomeBlocked = 28                     # 영구 20개와 부팅용 8개(common.ps1의 설명 참고)
$FiltersHomeConnected = 33                   # 제어 서버 둘, 고른 상대 하나, 터널 허용 둘이 더 있다
function New-HomeConfig([string]$Path, [hashtable]$Change = @{}) {
    New-Config $Path "$Data\private.key"
    $config = [IO.File]::ReadAllText($Path) | ConvertFrom-Json
    Copy-Item "$Share\home\windows.pem", "$Share\home\ca.pem" $Data -Force
    $item = [ordered]@{
        peer = 'home'; public_key = (Get-Content "$Share\home\home.pub" -TotalCount 1).Trim(); tunnel_address = '10.99.0.1/24'
        tunnel_check_ip = '10.99.0.2'; diagnostic_port = 8080; dns = @('1.1.1.1'); reach_check = '1.1.1.1:443'
        control_server = '10.0.2.2:8443'; control_certificate = "$Data\windows.pem"; control_key = "$Data\control.key"; control_ca = "$Data\ca.pem"
        stun_server = '10.0.2.2:3478'
    }
    foreach ($name in $Change.Keys) { $item[$name] = $Change[$name] }
    $config | Add-Member homes @{ home = $item }
    $config.connect_timeout_seconds = 15
    [IO.File]::WriteAllText($Path, ($config | ConvertTo-Json -Depth 5))
}
function Send-Request([string]$Command) { # 호스트의 home_lab.py에 시키고 끝날 때까지 기다린다
    $number = [guid]::NewGuid().ToString('N')
    [IO.File]::WriteAllText("$Results\request", "$number $Command`n")
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ("$(Get-Content "$Share\home\ack" -ErrorAction SilentlyContinue)" -ne $number) { if ($watch.Elapsed.TotalSeconds -gt 20) { throw "호스트가 답하지 않음: $Command" }; Start-Sleep -Milliseconds 200 }
}
function Start-Connect([string]$Config = $HomeConfig, [string]$Exit = 'home', [string[]]$Options = @()) {
    $env:HOMEVPN_CONFIG = $Config
    $script:watch = [Diagnostics.Stopwatch]::StartNew()
    $script:holder = Start-Process $Exe -ArgumentList (@('connect', $Exit) + $Options) -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\connect.txt" -RedirectStandardOutput "$Local\connect-out.txt"
    $null = $holder.Handle
}
function Get-ConnectLog { (Get-Content "$Local\connect.txt", "$Local\connect-out.txt" -Encoding utf8 -ErrorAction SilentlyContinue) -join "`n" }
function Wait-Log([string]$Pattern, [int]$Seconds = 40) { # 로그가 나오거나 프로세스가 끝날 때까지
    while ($watch.Elapsed.TotalSeconds -lt $Seconds -and -not $holder.HasExited -and (Get-ConnectLog) -notmatch $Pattern) { Start-Sleep -Milliseconds 20 }
}
function Wait-Connect {
    Wait-Log '(?<!DIS)CONNECTED'
    Show-Connect
}
function Show-Connect {
    $script:log = Get-ConnectLog
    $script:seconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
    Note ("  connect: ${seconds}초, " + $(if ($holder.HasExited) { "종료 코드 $($holder.ExitCode)" } else { '실행 중' }) + "`n" + (($log -split "`n" | ForEach-Object { "    $_" }) -join "`n"))
}
function Get-Adapters { @(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ HomeVPN).Count }
function Get-OutsidePermits { # 바깥 목적지를 허용하는 앱 필터의 이름. 짝이 되는 TCP 패킷 허용은 필터 수로 본다
    @(Get-WfpFilters | Where-Object { $_.Provider -eq $Provider -and $_.Name -match 'home (TCP|UDP|candidates)$|WireGuard' } | ForEach-Object { $_.Name -replace 'homevpn permit ' } | Sort-Object)
}
function Check-Connected([string]$Name) {
    Invoke-HomeVpn $HomeConfig status, --json
    Check "$Name CONNECTED, killswitch_active true" (-not $holder.HasExited -and $output -match '"state":\s*"CONNECTED"' -and $output -match '"killswitch_active":\s*true')
}
function Check-Dead([string]$Name) { # 연결 프로세스가 없는 차단 상태
    Check "$Name 어댑터와 바깥 허용 없음, 차단은 있음" ((Get-Adapters) -eq 0 -and (Get-OutsidePermits).Count -eq 0 -and (Get-TunnelPermitCount) -eq 0 -and (Get-OwnFilterCount) -eq $FiltersHomeBlocked) "어댑터 $(Get-Adapters), 필터 $(Get-OwnFilterCount), 바깥 허용 $(Get-OutsidePermits)"
    Invoke-HomeVpn $HomeConfig status, --json
    Check "$Name status가 BLOCKED, killswitch_active true" ($output -match '"state":\s*"BLOCKED"' -and $output -match '"killswitch_active":\s*true')
    Check-Blocked "$Name 평문 막힘"
}
function Check-Failed([string]$Name, [string]$Reason) {
    Check "$Name 이유: $Reason" ($log -match $Reason)
    Check "$Name BLOCKED, 종료 코드 1" ($holder.HasExited -and $holder.ExitCode -eq 1 -and $log -match 'BLOCKED') "${seconds}초"
    Check-Dead $Name
}
function Reset-Connection([string]$Name) {
    Invoke-HomeVpn $HomeConfig disconnect
    Check "$Name disconnect: 종료 코드 0, 연결 프로세스 끝남, 어댑터와 필터 없음" ($code -eq 0 -and $holder.WaitForExit(1000) -and (Get-Adapters) -eq 0 -and (Get-OwnFilterCount) -eq 0)
    if ($before) { Compare-NetState "$Name 기준과 같음" $before }
}
$flood = [hashtable]::Synchronized(@{ Sent = 0 })
function Start-Flood { # 상태가 바뀌는 순간에도 평문을 계속 보낸다. 바깥 NIC로 나가면 누수다
    $script:sender = [PowerShell]::Create().AddScript({
        param($flood)
        $udp = New-Object Net.Sockets.UdpClient
        while ($true) { try { $flood.Sent++; [void]$udp.Send((New-Object byte[] 8), 8, '1.1.1.1', 9) } catch {}; Start-Sleep -Milliseconds 2 }
    }).AddArgument($flood)
    [void]$sender.BeginInvoke()
    Start-Sleep 1
    $script:sentBefore = $flood.Sent
}
function Stop-Flood([string]$Name) {
    $sender.Stop()
    Check "$Name 전과 뒤에 계속 보냄(시험이 유효함)" ($sentBefore -gt 0 -and $flood.Sent -gt $sentBefore + 100) "뒤 $($flood.Sent - $sentBefore)"
}
function Get-Recoveries { @((Get-ConnectLog) -split 'home: RECOVERING').Count - 1 }
function Start-Cut { # 끊기 바로 전에 부른다
    $script:recoveries = Get-Recoveries
    $script:cut = [Diagnostics.Stopwatch]::StartNew()
}
function Check-Recovering([string]$Name, [int]$Seconds = 20) {
    while ((Get-Recoveries) -le $recoveries -and -not $holder.HasExited -and $cut.Elapsed.TotalSeconds -lt $Seconds) { Start-Sleep -Milliseconds 50 }
    $elapsed = [math]::Round($cut.Elapsed.TotalSeconds, 1)
    Check "$Name RECOVERING, 터널은 그대로" ((Get-Recoveries) -gt $recoveries -and -not $holder.HasExited -and (Get-Adapters) -eq 1 -and (Get-TunnelPermitCount) -eq 1) "끊고 ${elapsed}초"
}
function Check-Recovered([string]$Name, [string]$Path = 'direct', [int]$Seconds = 90) {
    $done = { (Get-Recoveries) -gt $recoveries -and @((Get-ConnectLog) -split 'home: RECOVERING')[-1] -match "home: CONNECTED \(경로 $Path\)" }
    while (-not (& $done) -and -not $holder.HasExited -and $cut.Elapsed.TotalSeconds -lt $Seconds) { Start-Sleep -Milliseconds 50 }
    $elapsed = [math]::Round($cut.Elapsed.TotalSeconds, 1)
    Check "$Name 같은 연결 프로세스로 다시 CONNECTED, 경로 $Path" ((& $done) -and -not $holder.HasExited) "끊고 ${elapsed}초"
    Check-Connected "$Name 복구 뒤"
    Check "$Name 복구 뒤 바깥 허용은 제어 서버와 상대 하나" ("$(Get-OutsidePermits)" -eq 'home TCP home UDP' -and (Get-OwnFilterCount) -eq $FiltersHomeConnected) "$(Get-OutsidePermits), 필터 $(Get-OwnFilterCount)"
    $seen = "$(& curl.exe -4 -s -m 5 http://1.1.1.1/)".Trim()
    Check "$Name 복구 뒤 송신 IP가 집" ($seen -eq $HomeAddress) $seen
}
Add-Type -Namespace N -Name F -MemberDefinition @"
[DllImport("fwpuclnt.dll")] public static extern uint FwpmEngineOpen0(IntPtr s, uint a, IntPtr i, IntPtr x, out IntPtr e);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmEngineClose0(IntPtr e);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmTransactionBegin0(IntPtr e, uint f);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmFilterDeleteByKey0(IntPtr e, ref Guid k);
"@
# 앞 시험이 중간에 멈췄으면 끊어 둔 경로가 남아 있다
Send-Request udp-on
Send-Request relay-on
