# 서비스 시험 5: `service check`(설치 프로그램이 묻는 명령)가 상태마다 맞게 답하고 아무것도 바꾸지 않는지. 종료 코드 0 없음, 1 있음, 2 확인하지 못함.
. '\\vboxsvr\hvshare\svc-common.ps1'
Add-Type -Namespace Wfp -Name Native -MemberDefinition @'
[DllImport("fwpuclnt.dll", CharSet = CharSet.Unicode)] public static extern uint FwpmEngineOpen0(string server, uint authentication, IntPtr identity, IntPtr session, out IntPtr engine);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmEngineClose0(IntPtr engine);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmFilterDeleteByKey0(IntPtr engine, ref Guid key);
[DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr process);
'@
$record = "$Data\state\service-connect.json"
function Get-Everything { # 물어본 뒤에도 같아야 하는 것
    $service = Get-CimInstance Win32_Service -Filter "Name='HomeVPN'"
    $files = Get-ChildItem $Data -Recurse -File | Where-Object Name -NotIn 'relay_bytes' | ForEach-Object { "$($_.FullName) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" }
    "필터 $(Get-OwnFilterCount), 연결 $((Get-ConnectProcess).ProcessId -join ','), 쥔 어댑터 $(@(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ 'HomeVPN Keep').Count), 서비스 $($service.State)/$($service.StartMode)/$($service.ProcessId), $($files -join '; ')"
}
function Test-Answer([string]$Name, [int]$Expected, [string]$Program = $Exe) {
    $before = Get-Everything
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $global:LASTEXITCODE = -1   # 실행하지 못하면 앞 명령의 코드가 남는다
    $text = & { $ErrorActionPreference = 'Continue'; & $Program service check 2>&1 | ForEach-Object { "$_" } }   # homevpn은 stderr에 쓴다
    $code = $LASTEXITCODE
    $seconds = [math]::Round($watch.Elapsed.TotalSeconds, 2)
    Check $Name ($code -eq $Expected) "종료 코드 $code, ${seconds}초, $($text -join ' / ')"
    $after = Get-Everything
    Check "${Name}: 아무것도 바꾸지 않음" ($after -eq $before) $(if ($after -ne $before) { "$before => $after" })
}
function Connect-Home {
    $answer = Ask '{"command":"connect","exit":"home"}'
    Wait-PipeState CONNECTED
    Check '연결됨(시험이 유효함)' ($answer -match '"ok":true' -and $seen[$seen.Count - 1] -eq 'CONNECTED/True') $answer
}
function Disconnect-Home([string]$Seen) { $answer = Ask "{`"command`":`"disconnect`",`"seen`":`"$Seen`"}"; Check '해제됨(시험이 유효함)' ($answer -match '"ok":true' -and (Get-OwnFilterCount) -eq 0) $answer }
function Use-Config([string]$Kind, [scriptblock]$Work) { # 설정을 없애거나 깨뜨린 채 Work를 돌리고 되돌린다
    Move-Item $ServiceConfig "$ServiceConfig.away" -ErrorAction Stop
    try {
        if ($Kind -eq '깨짐') { [IO.File]::WriteAllText($ServiceConfig, '{') }
        & $Work
    } finally { Move-Item "$ServiceConfig.away" $ServiceConfig -Force }
}
function Use-StoppedService([scriptblock]$Work) { Stop-Service HomeVPN -ErrorAction Stop; try { & $Work } finally { Start-Service HomeVPN } }

Invoke-HomeVpn $ServiceConfig disconnect
New-HomeConfig $ServiceConfig
if (-not (Get-Service HomeVPN -ErrorAction SilentlyContinue)) { Invoke-HomeVpn $ServiceConfig service, install, $UserSid | ForEach-Object { Hide $_ } }
(Get-Service HomeVPN).WaitForStatus('Running', '00:00:20')
Start-Agent user
$asUser = "& '$Exe' service check 2>&1 | Out-Null; `"code=`$LASTEXITCODE`""

'== 1. 꺼짐'
Test-Answer '1 꺼짐' 0
foreach ($kind in '없음', '깨짐') { Use-Config $kind { Test-Answer "1 꺼짐, 설정 $kind" 0 } }
Use-StoppedService { Test-Answer '1 꺼짐, 서비스 멈춤' 0 }
$answer = Invoke-Agent user $asUser
Check '1 꺼짐, 권한 부족: 있다고 하지 않음' ($answer -match 'code=[02]') $answer   # Windows는 없는 필터를 권한과 상관없이 없다고 답한다

'== 2. 연결됨'
Connect-Home
Test-Answer '2 연결됨' 1
foreach ($kind in '없음', '깨짐') { Use-Config $kind { Test-Answer "2 연결됨, 설정 $kind" 1 } }
Use-StoppedService { Test-Answer '2 연결됨, 서비스 멈춤' 1 }
$answer = Invoke-Agent user $asUser
Check '2 연결됨, 권한 부족: 없다고 하지 않음' ($answer -match 'code=[12]') $answer
$renamed = "$(Split-Path $Exe)\homevpn.check.exe"   # PowerShell 5.1은 .exe가 아니면 출력을 받으며 실행하지 못한다
Use-StoppedService {
    Rename-Item $Exe $renamed -ErrorAction Stop
    try { Test-Answer '2 연결됨, 이름을 바꾼 실행 파일로 물음' 1 $renamed } finally { Rename-Item $renamed $Exe }
}

'== 2b. 차단과 기록 없이 연결 프로세스만 있음'
# 다른 단계에는 늘 차단이나 기록이 함께 있어 연결 프로세스를 보는 확인이 빠져도 통과한다. 프로세스를 멈춰 차단을 다시 걸지 못하게 하고 묻는다
if (-not @(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ 'HomeVPN Keep').Count) { throw '드라이버를 쥐는 어댑터가 없어 연결 프로세스를 멈추지 않음' }
$connection = Get-Process -Id (Get-ConnectProcess)[0].ProcessId
$handle = $connection.Handle
$engine = [IntPtr]::Zero
$opened = [Wfp.Native]::FwpmEngineOpen0([NullString]::Value, 10, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine)
if ($opened -ne 0) { throw "필터 엔진을 열지 못함: $opened" }
$deleted = 0
$refused = @()
Move-Item $record "$record.away" -ErrorAction Stop
try {
    if ([N.P]::NtSuspendProcess($handle) -ne 0) { throw '연결 프로세스를 멈추지 못함' }
    foreach ($index in 0..63) { # windows-unblock.ps1과 같은 키
        $key = [Guid]('020139e2-3929-4d04-8da8-dbe574433c{0:x2}' -f $index)
        $result = [Wfp.Native]::FwpmFilterDeleteByKey0($engine, [ref]$key)
        if ($result -eq 0) { $deleted++ } elseif ($result -ne 2150760451) { $refused += '{0}:{1:X8}' -f $index, $result }   # 없는 필터
    }
    $global:LASTEXITCODE = -1
    & { $ErrorActionPreference = 'Continue'; & $Exe service check 2>&1 | Out-Null }
    $code = $LASTEXITCODE
} finally {
    [void][Wfp.Native]::NtResumeProcess($handle)
    [void][Wfp.Native]::FwpmEngineClose0($engine)
    Move-Item "$record.away" $record -Force
}
Check '2b 차단을 모두 지움(시험이 유효함)' ($deleted -ge $FiltersHomeBlocked -and -not $refused) "지운 필터 $deleted, 지우지 못한 것 $($refused -join ' ')"
Check '2b 연결 프로세스만으로 1' ($code -eq 1) "종료 코드 $code"
Start-Sleep 2
Check '2b 다시 가게 하면 차단이 돌아옴' ((Get-OwnFilterCount) -ge $FiltersHomeBlocked -and -not $connection.HasExited) "필터 $(Get-OwnFilterCount)"

'== 3. 막힘'
if (-not @(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ 'HomeVPN Keep').Count) { throw '드라이버를 쥐는 어댑터가 없어 연결 프로세스를 끝내지 않음' }
Stop-Process -Id (Get-ConnectProcess)[0].ProcessId -Force
Start-Sleep 1
Check '3 차단만 남음(시험이 유효함)' ((Get-OwnFilterCount) -eq $FiltersHomeBlocked -and -not (Get-ConnectProcess))
Test-Answer '3 막힘' 1
foreach ($kind in '없음', '깨짐') { Use-Config $kind { Test-Answer "3 막힘, 설정 $kind" 1 } }
Use-StoppedService { Test-Answer '3 막힘, 서비스 멈춤' 1 }
$answer = Invoke-Agent user $asUser
Check '3 막힘, 권한 부족: 확인하지 못함' ($answer -match 'code=2') $answer

'== 4. 필터 일부만 남음'
$engine = [IntPtr]::Zero
[void][Wfp.Native]::FwpmEngineOpen0([NullString]::Value, 10, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine)
$key = [Guid]'020139e2-3929-4d04-8da8-dbe574433c04'   # 조건이 없는 00~03은 netsh에 나오지 않아 수로 확인할 수 없다
$deleted = [Wfp.Native]::FwpmFilterDeleteByKey0($engine, [ref]$key)
[void][Wfp.Native]::FwpmEngineClose0($engine)
Remove-Item "$Data\state\state.json"
$left = Get-OwnFilterCount
Check '4 일부만 남음(시험이 유효함)' ($deleted -eq 0 -and $left -eq $FiltersHomeBlocked - 1) "지우기 $deleted, 필터 $left"
Test-Answer '4 필터 일부만 남음' 1
Disconnect-Home DISCONNECTED

'== 5. 서비스의 연결 기록(살아 있는 다른 프로세스로 흉내 낸다)'
$kept = if (Test-Path $record) { [IO.File]::ReadAllText($record) }
$stand = Start-Process powershell.exe '-NoProfile -Command Start-Sleep 300' -WindowStyle Hidden -PassThru
$loose = "$Data\loose.txt"
try {
    [IO.File]::WriteAllText($record, "{`"pid`":$($stand.Id),`"created`":$($stand.StartTime.ToFileTimeUtc()),`"exit`":`"home`"}")
    Test-Answer '5 기록이 가리키는 프로세스가 살아 있음' 1
    Set-Content $loose 'x'
    & icacls.exe $loose /grant '*S-1-1-0:F' | Out-Null
    Test-Answer '5 설정 폴더의 권한이 어긋나도 기록을 봄' 1
    Remove-Item $loose
    Stop-Process -Id $stand.Id -Force
    $stand.WaitForExit()
    Test-Answer '5 기록이 가리키는 프로세스가 끝남' 0
    [IO.File]::WriteAllText($record, '{')
    Test-Answer '5 기록이 깨짐: 확인하지 못함' 2
} finally {
    if ($kept) { [IO.File]::WriteAllText($record, $kept) } else { Remove-Item $record }
    Remove-Item $loose -ErrorAction SilentlyContinue
    if (-not $stand.HasExited) { $stand.Kill() }
}
Test-Answer '5 기록을 되돌린 뒤' 0

'== 6. 기록이 깨진 채 제거(등록이 없어지면 앱으로 벗어날 수 없다)'
[IO.File]::WriteAllText($record, '{')
Test-Answer '6 기록이 깨짐(시험이 유효함)' 2
Invoke-HomeVpn $ServiceConfig service, uninstall
Check '6 제거의 종료 코드 0, 등록과 기록이 없음' ($code -eq 0 -and -not (Get-Service HomeVPN -ErrorAction SilentlyContinue) -and -not (Test-Path $record))
Test-Answer '6 제거한 뒤' 0
Invoke-HomeVpn $ServiceConfig service, install, $UserSid | ForEach-Object { Hide $_ }

Stop-Agent user
"합계: 실패 $failed"
exit $failed
