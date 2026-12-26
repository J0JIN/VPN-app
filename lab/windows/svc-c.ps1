# 서비스 시험 3: 상태마다 일반 요청이 나가는지, 나가면 터널로 나가는지 밖으로 나가는지 잰다.
# 켜 둔 측정기(svc-probe.cs)가 HTTP, DNS, ping, UDP, IPv6, 같은 서브넷의 UDP를 쉬지 않고 보내는 동안 상태를 바꾼다.
# 판정은 호스트의 svc_judge.py가 가상 머신 밖의 캡처(VirtualBox nictrace)로 한다. 여기서는 통과를 말하지 않는다.
param([int]$Rounds = 30, [string[]]$Cases = @('states', 'cancel', 'seoul_cancel', 'seoul_connected'))
. '\\vboxsvr\hvshare\svc-common.ps1'
Add-Type -Path "$Share\svc-probe.cs" -ReferencedAssemblies System, System.Core
$Log = "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).tsv"
Remove-Item $Log -ErrorAction SilentlyContinue
Invoke-HomeVpn $ServiceConfig disconnect
New-HomeConfig $ServiceConfig
if (-not (Get-Service HomeVPN -ErrorAction SilentlyContinue)) { Invoke-HomeVpn $ServiceConfig service, install, $UserSid | ForEach-Object { Hide $_ } }
(Get-Service HomeVPN).WaitForStatus('Running', '00:00:10')
$normal = [IO.File]::ReadAllText($ServiceConfig)
$slow = $normal -replace '"1\.1\.1\.1:443"', '"192.0.2.1:9"'   # 닿지 않는 전달 확인 대상: 터널이 선 채 검증만 제한 시간까지 이어진다
if ($slow -eq $normal) { throw '설정을 바꾸지 못함' }

function Wait-For([string]$Pattern, [int]$Seconds) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ([Probe]::State -notmatch $Pattern) {
        if ($watch.Elapsed.TotalSeconds -gt $Seconds) { throw "기다린 상태가 오지 않음: $Pattern (지금 $([Probe]::State), $([Probe]::Reason))" }
        Start-Sleep -Milliseconds 20
    }
}
function Wait-Reply($Reply, [int]$Seconds = 40) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (-not $Reply.Text) { if ($watch.Elapsed.TotalSeconds -gt $Seconds) { throw '응답이 오지 않음' }; Start-Sleep -Milliseconds 10 }
    if ($Reply.Text -notmatch '"ok":true') { throw "거부됨: $($Reply.Text)" }
}
function Connect-Exit([string]$Exit) { [Probe]::Send("{`"command`":`"connect`",`"exit`":`"$Exit`"}") }
function Disconnect-Exit([string]$Seen) { Wait-Reply ([Probe]::Send("{`"command`":`"disconnect`",`"seen`":`"$Seen`"}")) }
function Set-Config([string]$Text) { [IO.File]::WriteAllText($ServiceConfig, $Text) }

$steps = @{
    states = {
        Set-Config $slow
        [Probe]::Mark('꺼짐에서 연결')
        $reply = Connect-Exit home
        Wait-For '^CONNECTING' 15; Wait-Reply $reply
        Wait-For '^BLOCKED' 30
        [Probe]::Mark('차단됨'); Start-Sleep -Milliseconds 1500
        Set-Config $normal
        [Probe]::Mark('차단됨에서 다시 연결')
        $reply = Connect-Exit home
        Wait-Reply $reply; Wait-For '^CONNECTED' 30
        [Probe]::Mark('연결됨'); Start-Sleep -Milliseconds 1500
        [Probe]::Mark('경로 끊음')
        Send-Request udp-off; Send-Request relay-off
        Wait-For '^RECOVERING' 30
        [Probe]::Mark('복구 중'); Start-Sleep 4
        [Probe]::Mark('경로 이음')
        Send-Request udp-on; Send-Request relay-on
        Wait-For '^CONNECTED' 90
        [Probe]::Mark('복구됨'); Start-Sleep 1
        $process = Get-Process -Id (Get-ConnectProcess)[0].ProcessId
        [Probe]::Mark('연결 프로세스 멈춤')
        [void][N.P]::NtSuspendProcess($process.Handle)
        Wait-For '^BLOCKED' 20
        [Probe]::Mark('응답 없음'); Wait-Recovery
        [Probe]::Mark('응답 없음, 유예 끝')
        if ($recovery -gt 25) { throw "유예가 끝나지 않음: $recovery" }
        [Probe]::Mark('응답 없음에서 다시 연결')
        $reply = Connect-Exit home
        Wait-Reply $reply; Wait-For '^CONNECTED' 30
        [Probe]::Mark('다시 연결됨'); Start-Sleep 1
        [Probe]::Mark('연결됨에서 해제')
        Disconnect-Exit CONNECTED
    }
    cancel = {
        Set-Config $slow
        [Probe]::Mark('꺼짐에서 연결')
        $reply = Connect-Exit home
        Wait-For '^CONNECTING' 15; Wait-Reply $reply
        Start-Sleep -Milliseconds (($round % 6) * 1000)   # 누르는 때를 바꿔 터널이 서기 전과 뒤를 모두 본다
        [Probe]::Mark('연결 중 취소')
        Disconnect-Exit CONNECTING
    }
    seoul_cancel = {
        Set-Config $slow
        [Probe]::Mark('꺼짐에서 연결')
        $reply = Connect-Exit seoul
        Wait-For '^CONNECTING' 15; Wait-Reply $reply
        Start-Sleep -Milliseconds (($round % 6) * 1000)
        [Probe]::Mark('연결 중 취소')
        Disconnect-Exit CONNECTING
    }
    seoul_connected = {
        Set-Config $normal
        [Probe]::Mark('꺼짐에서 연결')
        $reply = Connect-Exit seoul
        Wait-Reply $reply; Wait-For '^CONNECTED' 30
        [Probe]::Mark('연결됨'); Start-Sleep -Milliseconds 1500
        [Probe]::Mark('연결됨에서 해제')
        Disconnect-Exit CONNECTED
    }
}

[Probe]::Start($HomeAddress, $Log)
[Probe]::Log('frequency', [Diagnostics.Stopwatch]::Frequency, 0, '')
[Probe]::Mark("계획 $Rounds $($Cases -join ' ')")
Start-Sleep 3
foreach ($case in $Cases) {
    foreach ($round in 1..$Rounds) {
        [Probe]::Mark("회차 $case $round $([DateTime]::UtcNow.ToString('o'))")
        Start-Sleep 1
        try { & $steps[$case]; $result = '끝까지 함' } catch {
            $result = "중단: $_"
            Copy-Item "$Data\state\connect.log" "$Results\connect-$case-$round.log" -ErrorAction SilentlyContinue
            [Probe]::Mark('회차 중단')
            Send-Request udp-on; Send-Request relay-on
            Get-ConnectProcess | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }   # 멈춰 세운 채 남으면 다음 회차도 실패한다
            Invoke-HomeVpn $ServiceConfig disconnect
        }
        [Probe]::Mark('해제됨'); Start-Sleep 2
        [Probe]::Mark("회차 끝 $result")
        [Probe]::Flush($Log)
        "$(Get-Date -Format HH:mm:ss) $case $round $result"
    }
}
[Probe]::Stop(); [Probe]::Flush($Log)
Set-Config $normal
Invoke-HomeVpn $ServiceConfig service, uninstall
Remove-TestUser
'측정 끝. 판정은 svc_judge.py'
exit 0
