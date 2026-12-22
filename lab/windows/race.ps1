# 리뷰에서 나온 경합과 방해의 재현(docs/m5-results.md). 이전 빌드(공유 폴더의 old\)를 대조로 먼저 돌린다.
. '\\vboxsvr\hvshare\common.ps1'
$Config = "$Data\race.json"
New-Config $Config "$Data\no-such.key"
$New = $Exe
$Old = "$Local\old\homevpn.exe"
New-Item -ItemType Directory -Force "$Local\old" | Out-Null
Copy-Item "$Share\old\homevpn.exe" $Old -Force

'== disconnect와 connect의 경합'
# disconnect를 띄운 뒤 임의의 시점에 멈춰 세우고, 그동안 connect를 끝까지 돌린 다음 disconnect를 마저 돌린다.
# 끝난 뒤에는 상태 파일과 차단표가 둘 다 있거나 둘 다 없어야 한다. 상태 파일만 남으면 BLOCKED라면서 평문이 나간다.
# 차단표는 필터 엔진에 묻는 status로 본다. BFE의 레지스트리는 몇 초 늦게 바뀌어 여기에 쓸 수 없다.
Add-Type -Namespace N -Name Process -MemberDefinition '[DllImport("ntdll")] public static extern int NtSuspendProcess(IntPtr h); [DllImport("ntdll")] public static extern int NtResumeProcess(IntPtr h);'
function Measure-Race([string]$Program, [int]$Rounds) {
    $env:HOMEVPN_CONFIG = $Config
    $script:broken = 0; $script:both = 0; $script:none = 0; $script:refused = 0; $script:held = 0
    $times = foreach ($sample in 1..5) { # 시작부터 끝까지 걸리는 시간. 이 구간에 고르게 멈춘다
        & $Program connect seoul 2>&1 | Out-Null
        $watch = [Diagnostics.Stopwatch]::StartNew()
        (Start-Process $Program disconnect -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\race-d.txt").WaitForExit()
        $watch.Elapsed.TotalMilliseconds
    }
    $span = ($times | Measure-Object -Maximum).Maximum
    foreach ($round in 1..$Rounds) {
        & $Program connect seoul 2>&1 | Out-Null
        $delay = [int]($span * $round / $Rounds)
        $disconnect = Start-Process $Program disconnect -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\race-d.txt"
        $null = $disconnect.Handle
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while ($watch.Elapsed.TotalMilliseconds -lt $delay) { [void][Threading.Thread]::Yield() }   # CPU가 하나라 양보하지 않으면 disconnect가 진행하지 못한다
        [void][N.Process]::NtSuspendProcess($disconnect.Handle)
        if (-not $disconnect.HasExited) { $script:held++ }
        & $Program connect seoul 2>&1 | Out-Null
        if ($LASTEXITCODE -eq 2) { $script:refused++ }
        [void][N.Process]::NtResumeProcess($disconnect.Handle)
        $disconnect.WaitForExit()
        $state = Test-Path "$Data\state\state.json"
        $filters = if ($state) { "$(& $Program status --json 2>&1)" -match '"killswitch_active":\s*true' } else { (Get-OwnFilterCount) -gt 0 }
        if ($state -ne $filters) { $script:broken++; "    $round ${delay}ms: 상태 파일 $state, 차단표 $filters" }
        elseif ($state) { $script:both++ } else { $script:none++ }
    }
    & $Program disconnect 2>&1 | Out-Null
    "  어긋남 $broken, 둘 다 있음 $both, 둘 다 없음 $none (0~$([int]$span)ms에 멈춤, 끝나기 전 $held, connect 종료 코드 2: $refused)"
}
'이전 빌드(대조)'
Measure-Race $Old 100
"  대조에서 재현됨: $($broken -gt 0)"
'새 빌드'
Measure-Race $New 100
Check '새 빌드는 어긋남 0번(중간에 멈춘 것과 거부가 있어야 유효함)' ($broken -eq 0 -and $held -gt 0 -and $refused -gt 0) "$broken/100"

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
$config = try { [IO.File]::WriteAllText('C:\ProgramData\HomeVPN\squat.json', 'x'); 'config=written' } catch { "config=$($_.Exception.InnerException.GetType().Name)" }
$config | Out-File $out -Append -Encoding ascii
'ready' | Out-File $out -Append -Encoding ascii
Start-Sleep 300
'@ | Set-Content "$Open\squat.ps1" -Encoding ascii
"@powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Open\squat.ps1 > $Open\log.txt 2>&1" | Set-Content "$Open\squat.cmd" -Encoding ascii
$action = New-ScheduledTaskAction -Execute "$Open\squat.cmd"
$principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\LOCAL SERVICE' -LogonType ServiceAccount -RunLevel Limited
Register-ScheduledTask -TaskName hv-squat -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask hv-squat
for ($wait = 0; $wait -lt 180 -and "$(Get-Content "$Open\out.txt" -Raw -ErrorAction SilentlyContinue)" -notmatch 'ready'; $wait++) { Start-Sleep -Milliseconds 500 }
$text = "$(Get-Content "$Open\out.txt" -Raw -ErrorAction SilentlyContinue)"
$text
Get-Content "$Open\log.txt" -ErrorAction SilentlyContinue | Select-Object -First 15 | ForEach-Object { "    $_" }
"  예약 작업: $((Get-ScheduledTask hv-squat).State), 결과 $((Get-ScheduledTaskInfo hv-squat).LastTaskResult)"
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
Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | Where-Object CommandLine -Match 'squat\.ps1' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Sleep 1
Unregister-ScheduledTask hv-squat -Confirm:$false
Remove-Item -Recurse -Force $Open

"== 소유권 이벤트의 권한"
# 예약 작업은 SYSTEM으로 돈다. 관리자도 해제를 요청할 수 있도록 두 계정 모두 전체 권한이어야 한다
Add-Type -Namespace N -Name Own -MemberDefinition @"
[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr CreateBoundaryDescriptor(string n, uint f);
[DllImport("kernel32", SetLastError=true)] public static extern bool AddSIDToBoundaryDescriptor(ref IntPtr b, byte[] s);
[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr OpenPrivateNamespace(IntPtr b, string p);
[DllImport("kernel32")] public static extern bool ClosePrivateNamespace(IntPtr h, uint f);
[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr OpenEvent(uint a, bool i, string n);
[DllImport("advapi32", SetLastError=true)] public static extern bool GetKernelObjectSecurity(IntPtr h, uint i, byte[] d, int l, out int n);
"@
[IO.File]::WriteAllText("$Data\throwaway.key", [Convert]::ToBase64String([byte[]](1..32 | ForEach-Object { Get-Random -Maximum 256 })))
New-Config "$Data\own.json" "$Data\throwaway.key"   # 등록되지 않은 키라 핸드셰이크를 기다리는 동안 소유권을 쥐고 있다
$env:HOMEVPN_CONFIG = "$Data\own.json"
$holder = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\own.txt"
Start-Sleep 3
$sid = New-Object Security.Principal.SecurityIdentifier 'S-1-5-32-544'
$bytes = New-Object byte[] $sid.BinaryLength
$sid.GetBinaryForm($bytes, 0)
$boundary = [N.Own]::CreateBoundaryDescriptor('HomeVPN', 0)
[void][N.Own]::AddSIDToBoundaryDescriptor([ref]$boundary, $bytes)
$namespace = [N.Own]::OpenPrivateNamespace($boundary, 'HomeVPN')
$event = [N.Own]::OpenEvent(0x20000, $false, 'HomeVPN\disconnect')
$descriptor = New-Object byte[] 1024
$size = 0
$read = [N.Own]::GetKernelObjectSecurity($event, 4, $descriptor, 1024, [ref]$size)
[void][N.Own]::ClosePrivateNamespace($namespace, 0)
$entries = if ($read) { (New-Object Security.AccessControl.RawSecurityDescriptor $descriptor, 0).DiscretionaryAcl | ForEach-Object { '{0}={1:x}' -f $_.SecurityIdentifier, $_.AccessMask } }
Check '이벤트: SYSTEM과 관리자만, 모두 전체 권한' ((@($entries) | Sort-Object) -join ' ' -eq 'S-1-5-18=1f0003 S-1-5-32-544=1f0003') "$entries"
Invoke-HomeVpn "$Data\own.json" disconnect
Check '해제됨' ($code -eq 0 -and $holder.HasExited)
Remove-Item "$Data\throwaway.key"

'== 기본 설정 경로'
"  폴더 권한: $((Get-Acl $Data).Owner); $(((Get-Acl $Data).Access | ForEach-Object { "$($_.IdentityReference) $($_.FileSystemRights)" }) -join '; ')"
Copy-Item $Config "$Data\config.json"
Remove-Item Env:HOMEVPN_CONFIG
$output = (& $Exe status 2>&1 | ForEach-Object { "$_" }) -join "`n"
Check 'HOMEVPN_CONFIG 없이 ProgramData의 설정을 읽음' ($LASTEXITCODE -eq 0 -and $output -match 'DISCONNECTED') $output
Remove-Item "$Data\config.json"
"합계: 실패 $failed"
exit $failed
