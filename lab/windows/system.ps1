# admin.ps1의 짝. SYSTEM으로 연결하거나 해제한다(runner의 jobs에 넣는다). admin.ps1이 돌기를 15분까지 기다린다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\config.json"
Remove-Item "$Local\mix-*" -ErrorAction SilentlyContinue
function Wait-File([string]$Name, [int]$Seconds) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Path "$Local\$Name")) {
        if ($watch.Elapsed.TotalSeconds -ge $Seconds) { "FAIL  $Name 을 기다리다 끝남"; exit 1 }
        Start-Sleep -Milliseconds 200
    }
}
'준비됨' | Out-File "$Results\system-ready.txt" -Encoding utf8
Wait-File mix-1 900
$env:HOMEVPN_CONFIG = $Config
$holder = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\system-connect.txt" -RedirectStandardOutput "$Local\system-connect-out.txt"
$watch = [Diagnostics.Stopwatch]::StartNew()
while ($watch.Elapsed.TotalSeconds -lt 30 -and -not $holder.HasExited -and "$(Get-Content "$Local\system-connect.txt", "$Local\system-connect-out.txt" -Encoding utf8)" -notmatch '(?<!DIS)CONNECTED') { Start-Sleep -Milliseconds 200 }
Note ((Get-Content "$Local\system-connect.txt", "$Local\system-connect-out.txt" -Encoding utf8) -join "`n")
New-Item "$Local\mix-1-ok" -ItemType File | Out-Null
Wait-File mix-2 120
Invoke-HomeVpn $Config disconnect
Set-Content "$Local\mix-2-ok.tmp" $code
Rename-Item "$Local\mix-2-ok.tmp" mix-2-ok
exit $code
