# 차단이 걸리는 순간의 누수 확인(5회). 빠른 ping과 UDP를 계속 보내는 중에 connect한다.
# 패킷마다 보내기 직전의 QPC 값을 넣는다. "차단표 적용" 줄을 읽은 뒤의 값을 가진 패킷이 나갔으면 누수다. 판정은 judge_capture.py --after로 한다.
# pktmon의 시각은 시스템 시계와 0.1초 넘게 어긋나서 비교에 쓸 수 없었다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\w3c.json"
New-Config $Config "$Data\no-such.key"
$env:HOMEVPN_CONFIG = $Config
$sender = {
    param($sent)
    $ping = New-Object Net.NetworkInformation.Ping
    $udp = New-Object Net.Sockets.UdpClient
    while ($true) {
        [void]$sent.Add([Diagnostics.Stopwatch]::GetTimestamp())
        try { [void]$ping.Send('1.1.1.1', 100, [BitConverter]::GetBytes([Diagnostics.Stopwatch]::GetTimestamp())) } catch {}
        try { [void]$udp.Send([BitConverter]::GetBytes([Diagnostics.Stopwatch]::GetTimestamp()), 8, '1.1.1.1', 9) } catch {}
        Start-Sleep -Milliseconds 5
    }
}
foreach ($round in 1..5) {
    Invoke-HomeVpn $Config disconnect | Out-Null
    $env:HOMEVPN_CONFIG = $Config
    $sent = [Collections.ArrayList]::Synchronized((New-Object Collections.ArrayList))
    $senders = [PowerShell]::Create().AddScript($sender).AddArgument($sent)
    [void]$senders.BeginInvoke()
    Start-Capture "w3-edge$round"
    $info = New-Object Diagnostics.ProcessStartInfo $Exe, 'connect seoul'
    $info.UseShellExecute = $false
    $info.RedirectStandardError = $true
    $started = [Diagnostics.Stopwatch]::GetTimestamp()
    $process = [Diagnostics.Process]::Start($info)
    $line = $process.StandardError.ReadLine()
    $applied = [Diagnostics.Stopwatch]::GetTimestamp()
    $process.WaitForExit()
    $finished = [Diagnostics.Stopwatch]::GetTimestamp()
    Start-Sleep 2
    Stop-Capture "w3-edge$round"
    $senders.Stop()
    $later = @($sent.ToArray() | Where-Object { $_ -gt $applied }).Count
    Check "$round 차단 적용 뒤에도 계속 보내려 함(시험이 유효함)" ($later -gt 20) "${later}번"
    Check "$round 차단됨, 종료 코드 1" ($process.ExitCode -eq 1 -and (Get-OwnFilterCount) -eq $FiltersBlocked)
    "edge$round start=$started applied=$applied end=$finished 초당=$([Diagnostics.Stopwatch]::Frequency) 로그=$line"
}
Invoke-HomeVpn $Config disconnect
'== 숨은 어댑터'
Get-NetAdapter -IncludeHidden | Sort-Object Name | Format-Table Name, InterfaceDescription, Status
Get-WinEvent -FilterHashtable @{LogName='System'; ProviderName='Service Control Manager','Microsoft-Windows-Kernel-PnP','Microsoft-Windows-UserPnp'} -MaxEvents 30 -ErrorAction SilentlyContinue | Sort-Object TimeCreated | ForEach-Object { "$($_.TimeCreated.ToString('HH:mm:ss')) $($_.Id) $(($_.Message -split "`n")[0])" }
"합계: 실패 $failed"
exit $failed
