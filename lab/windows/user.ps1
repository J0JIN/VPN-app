# 관리자 그룹에 속한 실제 사용자의 일반(제한된) 권한으로 할 수 없어야 하는 것을 확인한다(docs/m5-results.md의 W2 2번 보충).
# 로그인한 세션이 있어야 한다. 그 세션의 제한된 권한으로 예약 작업을 돌리고 끝나면 지운다. 사용자 이름은 출력하지 않는다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\user.json"
New-Config $Config "$Data\no-such.key"
# 일반 사용자도 읽는 설정을 준다. 관리자 전용 폴더의 설정이면 권한 검사에 닿기 전에 읽기 실패로 끝난다
$Open = 'C:\Users\Public\hvuser'
New-Item -ItemType Directory -Force $Open | Out-Null
New-Config "$Open\user.json" "$Open\no-such.key"
if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) { '확인 불가: 로그인한 사용자가 없음'; exit 1 }
& icacls.exe $Open /grant '*S-1-5-4:(OI)(CI)F' | Out-Null

@"
`$env:HOMEVPN_CONFIG = '$Open\user.json'
`$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
"admin=`$admin"
try { [void][IO.File]::ReadAllText('$Data\private.key'); 'key=read' } catch { "key=`$(`$_.Exception.InnerException.GetType().Name)" }
try { [IO.File]::WriteAllText('C:\Program Files\HomeVPN\wireguard.dll.test', 'x'); 'program=written' } catch { "program=`$(`$_.Exception.InnerException.GetType().Name)" }
`$text = & '$Exe' `$args[0] `$(if (`$args[0] -eq 'connect') { 'seoul' }) 2>&1 | ForEach-Object { "`$_" }
"code=`$LASTEXITCODE"
`$text
"@ | Set-Content "$Open\user.ps1" -Encoding utf8

function Invoke-AsUser([string]$Command) {
    Remove-Item "$Open\out.txt", "$Open\done.txt" -ErrorAction SilentlyContinue
    $action = New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -Command `"[Console]::OutputEncoding=[Text.Encoding]::UTF8; & $Open\user.ps1 $Command *> $Open\out.txt; 'x' > $Open\done.txt`""
    $principal = New-ScheduledTaskPrincipal -GroupId 'S-1-5-4' -RunLevel Limited
    Register-ScheduledTask -TaskName hv-user -Action $action -Principal $principal -Force | Out-Null
    Start-ScheduledTask hv-user
    for ($wait = 0; $wait -lt 60 -and -not (Test-Path "$Open\done.txt"); $wait++) { Start-Sleep -Milliseconds 500 }
    Unregister-ScheduledTask hv-user -Confirm:$false
    $script:text = "$(Get-Content "$Open\out.txt" -Raw -ErrorAction SilentlyContinue)"
    Note (($text.Trim() -split "`r?`n" | ForEach-Object { "    $_" }) -join "`n")
}

'== 일반 권한 connect'
Invoke-AsUser connect
Check '관리자 권한이 아닌 상태로 돌았음(시험이 유효함)' ($text -match 'admin=False')
Check '개인키 파일을 읽을 수 없음' ($text -match 'key=UnauthorizedAccessException')
Check '프로그램 폴더에 쓸 수 없음' ($text -match 'program=UnauthorizedAccessException')
Check 'connect: 관리자 권한 필요, 종료 코드 2, 필터 없음' ($text -match 'code=2' -and $text -match '관리자 권한 필요' -and (Get-OwnFilterCount) -eq 0)

'== 차단 중 일반 권한 disconnect'
Invoke-HomeVpn $Config connect, seoul
$count = Get-OwnFilterCount
Get-WfpFilters | Where-Object Provider -EQ $Provider | Group-Object Name | ForEach-Object { "    $($_.Count) $($_.Name)" }
Invoke-AsUser disconnect
Check 'disconnect: 실패하고 필터가 그대로 남음' ($text -match 'admin=False' -and $text -match 'code=2' -and $text -match '관리자 권한 필요' -and $count -gt 0 -and (Get-OwnFilterCount) -eq $count) "$count"
Check-Blocked '평문은 계속 막힘'
Invoke-HomeVpn $Config disconnect
Check '관리자 disconnect로 정리됨' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
Remove-Item -Recurse -Force $Open
"합계: 실패 $failed"
exit $failed
