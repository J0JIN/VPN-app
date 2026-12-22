# 연결한 채 종료하고 켠 뒤의 첫 status가 오래 걸리는지 반복해서 본다. runner의 jobs에 status0 ... status5로 넣는다.
# 이전 빌드의 status를 먼저 부른다(한 번 2분 넘게 멈춘 빌드). 0은 연결만, 마지막은 확인만 한다.
. '\\vboxsvr\hvshare\common.ps1'
$Step = [int]($PSCommandPath -replace '^.*status(\d)\.ps1$', '$1')
$Config = "$Data\w3.json"
New-Config $Config "$Data\private.key"
$env:HOMEVPN_CONFIG = $Config
$Old = "$Local\old\homevpn.exe"
Copy-Item 'C:\Program Files\HomeVPN\wireguard.dll' "$Local\old\" -Force
function Measure-Status([string]$Name, [string]$Program) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $process = Start-Process $Program 'status --json' -PassThru -WindowStyle Hidden -RedirectStandardOutput "$Local\status.txt" -RedirectStandardError "$Local\status-error.txt"
    $null = $process.Handle
    if (-not $process.WaitForExit(60000)) {
        "  ${Name}: 60초 넘게 끝나지 않음. 출력 $((Get-Item "$Local\status.txt").Length)바이트"
        $process.Refresh()
        $process.Threads | ForEach-Object { "    스레드 $($_.Id) $($_.ThreadState) $($_.WaitReason)" }
        $process.Modules | ForEach-Object { "    $($_.ModuleName)" }
        $process.Kill()
    }
    $script:seconds = $watch.Elapsed.TotalSeconds
    "  ${Name}: $([math]::Round($seconds, 2))초, $((Get-Content "$Local\status.txt" -Encoding utf8 | Select-String 'state|error') -join ' ')"
}
"== $Step"
if ($Step -gt 0) {
    "  부팅 $((Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToString('HH:mm:ss')), 지금 $(Get-Date -Format HH:mm:ss)"
    Measure-Status '이전 빌드' $Old
    Measure-Status '새 빌드' $Exe
    Check "$Step 새 빌드의 status가 10초 안에 끝남" ($seconds -lt 10)
}
if ($Step -lt 5) {
    $holder = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\connect.txt" -RedirectStandardOutput "$Local\connect-out.txt"
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ($watch.Elapsed.TotalSeconds -lt 40 -and -not $holder.HasExited -and "$(Get-Content "$Local\connect.txt" -Raw -Encoding utf8 -ErrorAction SilentlyContinue)" -notmatch ': CONNECTED') { Start-Sleep -Milliseconds 200 }
    Check "$Step 연결한 채 종료" (-not $holder.HasExited -and $watch.Elapsed.TotalSeconds -lt 40)
    "합계: 실패 $failed"
    Stop-Computer -Force
    Start-Sleep 600
}
Invoke-HomeVpn $Config disconnect
"합계: 실패 $failed"
exit $failed
