# 리뷰에서 나온 경합과 방해의 재현(docs/m5-results.md). 이전 빌드(공유 폴더의 old\)를 대조로 먼저 돌린다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\race.json"
New-Config $Config "$Data\no-such.key"
$New = $Exe
$Old = "$Local\old\homevpn.exe"
New-Item -ItemType Directory -Force "$Local\old" | Out-Null
Copy-Item "$Share\old\homevpn.exe" $Old -Force
$Filters = 'HKLM:\SYSTEM\CurrentControlSet\Services\BFE\Parameters\Policy\Persistent\Filter'
function Get-StoredCount { @((Get-Item $Filters -ErrorAction SilentlyContinue).Property | Where-Object { $_ -match '020139e2-3929-4d04-8da8-dbe574433c' }).Count }

'== disconnect와 connect의 경합'
# 둘을 거의 함께 띄운다. 끝난 뒤에는 상태 파일과 차단표가 둘 다 있거나 둘 다 없어야 한다.
function Measure-Race([string]$Program, [int]$Rounds) {
    $env:HOMEVPN_CONFIG = $Config
    $script:broken = 0; $script:both = 0; $script:none = 0; $script:refused = 0
    foreach ($round in 1..$Rounds) {
        & $Program connect seoul 2>&1 | Out-Null
        $disconnect = Start-Process $Program disconnect -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\race-d.txt"
        $null = $disconnect.Handle
        Start-Sleep -Milliseconds (Get-Random -Maximum 40)
        $connect = Start-Process $Program 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\race-c.txt"
        $null = $connect.Handle
        $disconnect.WaitForExit(); $connect.WaitForExit()
        if ($connect.ExitCode -eq 2) { $script:refused++ }
        $state = Test-Path "$Data\state\state.json"
        $filters = (Get-StoredCount) -gt 0
        if ($state -ne $filters) { $script:broken++; "    $round 상태 파일 $state, 차단표 $filters, connect 종료 코드 $($connect.ExitCode), disconnect $($disconnect.ExitCode)" }
        elseif ($state) { $script:both++ } else { $script:none++ }
    }
    & $Program disconnect 2>&1 | Out-Null
    "  어긋남 $broken, 둘 다 있음 $both, 둘 다 없음 $none (connect 종료 코드 2: $refused)"
}
'이전 빌드(대조)'
Measure-Race $Old 60
"  대조에서 재현됨: $($broken -gt 0)"
'새 빌드'
Measure-Race $New 60
Check '새 빌드는 어긋남 0번' ($broken -eq 0) "$broken/60"

'== 일반 권한 프로세스의 이름 선점'
$Open = 'C:\Users\Public\hvsquat'
New-Item -ItemType Directory -Force $Open | Out-Null
& icacls.exe $Open /grant '*S-1-5-19:(OI)(CI)F' | Out-Null
@'
Add-Type -Namespace N -Name K -MemberDefinition @"
[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr CreateEvent(IntPtr a, bool m, bool i, string n);
[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr CreateBoundaryDescriptor(string n, uint f);
[DllImport("kernel32", SetLastError=true)] public static extern bool AddSIDToBoundaryDescriptor(ref IntPtr b, byte[] s);
[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr CreatePrivateNamespace(IntPtr a, IntPtr b, string p);
"@
$handles = @()
$out = 'C:\Users\Public\hvsquat\out.txt'
"admin=$(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))" | Out-File $out -Encoding ascii
$handles += [N.K]::CreateEvent([IntPtr]::Zero, $true, $false, 'Global\HomeVPN-disconnect')
"event=$($handles[-1] -ne [IntPtr]::Zero)" | Out-File $out -Append -Encoding ascii
foreach ($name in 'S-1-5-32-544', 'S-1-5-19') {
    $sid = New-Object Security.Principal.SecurityIdentifier $name
    $bytes = New-Object byte[] $sid.BinaryLength
    $sid.GetBinaryForm($bytes, 0)
    $boundary = [N.K]::CreateBoundaryDescriptor('HomeVPN', 0)
    [void][N.K]::AddSIDToBoundaryDescriptor([ref]$boundary, $bytes)
    $handle = [N.K]::CreatePrivateNamespace([IntPtr]::Zero, $boundary, 'HomeVPN')
    $code = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    $handles += $handle
    "namespace $name=$($handle -ne [IntPtr]::Zero) error=$code" | Out-File $out -Append -Encoding ascii
}
try { [IO.File]::WriteAllText('C:\ProgramData\HomeVPN\squat.json', 'x'); 'config=written' } catch { "config=$($_.Exception.InnerException.GetType().Name)" } | Out-File $out -Append -Encoding ascii
'ready' | Out-File $out -Append -Encoding ascii
Start-Sleep 300
'@ | Set-Content "$Open\squat.ps1" -Encoding ascii
$action = New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -File $Open\squat.ps1"
$principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\LOCAL SERVICE' -LogonType ServiceAccount -RunLevel Limited
Register-ScheduledTask -TaskName hv-squat -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask hv-squat
for ($wait = 0; $wait -lt 80 -and "$(Get-Content "$Open\out.txt" -Raw -ErrorAction SilentlyContinue)" -notmatch 'ready'; $wait++) { Start-Sleep -Milliseconds 500 }
$text = "$(Get-Content "$Open\out.txt" -Raw)"
$text
Check '일반 권한으로 이름을 쥐고 있음(시험이 유효함)' ($text -match 'admin=False' -and $text -match 'event=True' -and $text -match 'ready')
Check '관리자 경계의 네임스페이스는 만들지 못함' ($text -match 'S-1-5-32-544=False error=5')
Check 'ProgramData\HomeVPN에 쓰지 못함' ($text -match 'config=UnauthorizedAccessException')
$Exe = $Old
Invoke-HomeVpn $Config connect, seoul
"  대조(이전 빌드)에서 connect가 방해받음: $($code -eq 2 -and $output -match '다른 homevpn connect')"
$Exe = $New
Invoke-HomeVpn $Config connect, seoul
Check '새 빌드의 connect는 방해받지 않음' ($code -eq 1 -and $output -match '차단표 적용')
Invoke-HomeVpn $Config disconnect
Check '새 빌드의 disconnect는 방해받지 않음' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
Stop-ScheduledTask hv-squat
Unregister-ScheduledTask hv-squat -Confirm:$false
Remove-Item -Recurse -Force $Open

'== 기본 설정 경로'
"  폴더 권한: $((Get-Acl $Data).Owner); $(((Get-Acl $Data).Access | ForEach-Object { "$($_.IdentityReference) $($_.FileSystemRights)" }) -join '; ')"
Copy-Item $Config "$Data\config.json"
Remove-Item Env:HOMEVPN_CONFIG
$output = (& $Exe status 2>&1 | ForEach-Object { "$_" }) -join "`n"
Check 'HOMEVPN_CONFIG 없이 ProgramData의 설정을 읽음' ($LASTEXITCODE -eq 0 -and $output -match 'DISCONNECTED') $output
Remove-Item "$Data\config.json"
"합계: 실패 $failed"
exit $failed
