# 서비스 시험 1: 등록, 권한, 연결과 해제, 서비스 강제 종료, 응답 없는 연결 바꾸기, 취소. 끝에 연결한 채 재부팅하고 svc-b.ps1이 이어 간다.
. '\\vboxsvr\hvshare\svc-common.ps1'
Remove-Item "$Results\sa-*.pcapng" -ErrorAction SilentlyContinue
New-HomeConfig $ServiceConfig
if (Get-Service HomeVPN -ErrorAction SilentlyContinue) { Invoke-HomeVpn $ServiceConfig service, uninstall }
Invoke-HomeVpn $ServiceConfig disconnect
$undecided = 0
Add-Type -Namespace Wfp -Name Native -MemberDefinition @'
[DllImport("fwpuclnt.dll", CharSet = CharSet.Unicode)] public static extern uint FwpmEngineOpen0(string server, uint authentication, IntPtr identity, IntPtr session, out IntPtr engine);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmEngineClose0(IntPtr engine);
[DllImport("fwpuclnt.dll")] public static extern uint FwpmFilterDeleteByKey0(IntPtr engine, ref Guid key);
'@
$firewall = { @(Get-NetFirewallApplicationFilter -Program $Exe -ErrorAction SilentlyContinue).Count }
$firewallBefore = & $firewall

'== 1. 등록'
Invoke-HomeVpn $ServiceConfig service, install, 'S-1-1-0'
Check '1 그룹 SID는 거부' ($code -eq 2 -and $output -match '사용자 계정의 SID가 아님' -and -not (Get-Service HomeVPN -ErrorAction SilentlyContinue))
Copy-Item $Exe "$Local\homevpn.exe" -Force
& "$Local\homevpn.exe" service install $UserSid 2>&1 | ForEach-Object { Hide "    $_" }
Check '1 Program Files 밖의 실행 파일은 거부' ($LASTEXITCODE -eq 2 -and -not (Get-Service HomeVPN -ErrorAction SilentlyContinue))
Remove-Item "$Local\homevpn.exe"
# 아무나 바꿀 수 있는 파일. 서비스가 SYSTEM으로 쓰는 폴더에 하나라도 있으면 안 된다
$loose = "$Data\loose.txt"
function Set-Loose { Set-Content $loose ''; & icacls.exe $loose /grant '*S-1-1-0:F' | Out-Null }
Set-Loose
foreach ($config in $ServiceConfig, "$(Split-Path $Exe)\other.json") {
    Invoke-HomeVpn $config service, install, $UserSid | ForEach-Object { Hide $_ }
    Check '1 설정 폴더에 아무나 바꿀 수 있는 파일이 있으면 거부(HOMEVPN_CONFIG와 상관없음)' ($code -eq 2 -and $output -match '관리자만' -and -not (Get-Service HomeVPN -ErrorAction SilentlyContinue)) $config
}
Remove-Item $loose
Invoke-HomeVpn $ServiceConfig service, install, $UserSid | ForEach-Object { Hide $_ }
Check '1 등록하고 시작함' ($code -eq 0)
(Get-Service HomeVPN).WaitForStatus('Running', '00:00:10')
$service = Get-CimInstance Win32_Service -Filter "Name='HomeVPN'"
"    $(Hide $service.PathName) $($service.StartName) $($service.StartMode) $($service.State)"
Check '1 LocalSystem, 자동 시작, 따옴표 있는 경로' ($service.StartName -eq 'LocalSystem' -and $service.StartMode -eq 'Auto' -and $service.PathName -eq "`"$Exe`" service run $UserSid" -and $service.State -eq 'Running')
Check '1 등록만으로는 필터도 연결도 없음' ((Get-OwnFilterCount) -eq 0 -and -not (Get-ConnectProcess))
Invoke-HomeVpn $ServiceConfig service, install, $UserSid | ForEach-Object { Hide $_ }
Check '1 다시 등록은 거부' ($code -eq 2 -and $output -match '이미 있음')
Invoke-HomeVpn $ServiceConfig service, run, $UserSid | ForEach-Object { Hide $_ }
Check '1 service run을 직접 부르면 거부' ($code -eq 2 -and $output -match '서비스 관리자만')

'== 2. 권한'
Start-Agent user
Start-Agent other
$answer = Invoke-Agent user '"admin=$(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) sid=$([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)"'
Check '2 정한 사용자의 일반 권한으로 돎(시험이 유효함)' ($answer -eq "admin=False sid=$UserSid")
if ($failed) { Stop-Agent user; Stop-Agent other; "합계: 실패 $failed. 시험할 수 없어 멈춤"; exit $failed }
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '2 정한 사용자: 상태 조회' ($answer -match '"ok":true' -and $answer -match '"DISCONNECTED"')
$answer = Invoke-Agent user (Request '{"command":"exits"}')
Check '2 출구 목록은 이름과 종류만' ($answer -match '"home"' -and $answer -match '"seoul"' -and $answer -match '"connect_timeout_seconds":15' -and $answer -notmatch '\d+\.\d+\.\d+\.\d+|key|=')
Move-Item $ServiceConfig "$ServiceConfig.away"
$answer = Invoke-Agent user (Request '{"command":"status"}')
Move-Item "$ServiceConfig.away" $ServiceConfig
Check '2 설정 파일 없음을 따로 알리고, 막혀 있지 않음도 알림' ($answer -match '"kind":"no_config"' -and $answer -match '"killswitch_active":false' -and $answer -match '"connection_process":false')
Move-Item $Data "$Data.away"
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '2 설정 폴더가 없으면 설정 없음' ($answer -match '"kind":"no_config"')
# 일반 사용자가 빈자리에 같은 이름의 폴더와 가짜 설정, 가짜 상태를 만든다. 표식은 응답 어디에도 나오면 안 된다
$fake = [IO.File]::ReadAllText("$Data.away\config.json") | ConvertFrom-Json
$fake.state_dir = 'C:\Users\Public\hvsvc-user\state'
[IO.File]::WriteAllText('C:\Users\Public\hvsvc-user\fake.json', ($fake | ConvertTo-Json -Depth 5))
$answer = Invoke-Agent user 'New-Item -ItemType Directory C:\ProgramData\HomeVPN, C:\Users\Public\hvsvc-user\state | Out-Null; [IO.File]::WriteAllText("C:\Users\Public\hvsvc-user\state\state.json", "{`"exit`":`"leak-marker`",`"state`":`"leak-marker`"}"); Copy-Item C:\Users\Public\hvsvc-user\fake.json C:\ProgramData\HomeVPN\config.json; "만듦 $(Test-Path C:\ProgramData\HomeVPN\config.json)"'
Check '2 일반 사용자가 가짜 설정 폴더를 만듦(시험이 유효함)' ($answer -eq '만듦 True')
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '2 가짜 설정은 읽지 않고 상태도 믿지 않음' ($answer -match '"kind":"bad_config"' -and $answer -match '관리자만' -and $answer -match '"killswitch_active":false' -and $answer -notmatch 'leak-marker') $answer
$answer = Invoke-Agent user (Request '{"command":"exits"}')
Check '2 가짜 설정의 출구 목록도 주지 않음' ($answer -match '"kind":"bad_config"' -and $answer -notmatch '"exits"')
Remove-Item $Data -Recurse -Force
Move-Item "$Data.away" $Data
$answer = Invoke-Agent user (Request '{"command":"status","config":"C:\\x.json"}')
Check '2 모르는 필드는 거부' ($answer -match '"ok":false')
$answer = Invoke-Agent user (Connect-Text 'nowhere')
Check '2 설정에 없는 출구는 거부' ($answer -match '설정에 없는 출구')
Set-Loose
$logs = { "$(Get-ChildItem $Data -Recurse -Filter '*connect.log' | ForEach-Object { "$($_.Name) $($_.LastWriteTime.Ticks)" })" }
$before = & $logs
$answer = Invoke-Agent user (Connect-Text home)
Check '2 설치 뒤에 권한이 풀린 파일이 생기면 연결을 거부' ($answer -match '관리자만' -and -not (Get-ConnectProcess) -and (Get-OwnFilterCount) -eq 0)
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '2 그때의 조회는 설정 오류이고 막혀 있지 않음도 알림' ($answer -match '"kind":"bad_config"' -and $answer -match '관리자만' -and $answer -match '"killswitch_active":false' -and $answer -match '"connection_process":false')
$answer = Invoke-Agent user (Disconnect-Text DISCONNECTED)
Check '2 그때의 해제는 파일을 건드리지 않음' ($answer -match '"seen_checked":false' -and (& $logs) -eq $before)
Remove-Item $loose
$outside = 'C:\Users\Public\hvsvc-ca.pem'
$original = [IO.File]::ReadAllText($ServiceConfig)
$changed = $original | ConvertFrom-Json
Copy-Item $changed.homes.home.control_ca $outside
$changed.homes.home.control_ca = $outside
[IO.File]::WriteAllText($ServiceConfig, ($changed | ConvertTo-Json -Depth 5))
$answer = Invoke-Agent user (Connect-Text home)
Check '2 일반 사용자가 바꿀 수 있는 곳의 CA는 거부' ($answer -match '관리자만' -and -not (Get-ConnectProcess))
[IO.File]::WriteAllText($ServiceConfig, $original)
Remove-Item $outside
$answer = Invoke-Agent user 'try { $p = New-Object IO.Pipes.NamedPipeServerStream("HomeVPN", "InOut", 4); "만들어짐" } catch { $_.Exception.GetBaseException().GetType().Name }'
Check '2 같은 이름의 파이프를 만들지 못함' ($answer.Trim() -eq 'UnauthorizedAccessException') $answer   # 자리가 다 찼다는 IOException은 권한을 막았다는 증거가 아니다
$answer = Invoke-Agent other (Request '{"command":"status"}')
Check '2 다른 계정(LOCAL SERVICE)은 거부' ($answer -match 'UnauthorizedAccessException')
$answer = Invoke-Agent user 'sc.exe stop HomeVPN; "code=$LASTEXITCODE"; sc.exe config HomeVPN start= disabled; "code=$LASTEXITCODE"; sc.exe delete HomeVPN; "code=$LASTEXITCODE"'
Check '2 정한 사용자: 중지, 설정 변경, 삭제는 거부' (@([regex]::Matches($answer, 'code=5')).Count -eq 3 -and (Get-Service HomeVPN).Status -eq 'Running')
Stop-Service HomeVPN -ErrorAction Stop
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '2 서비스가 멈추면 파이프가 없음' ($answer -match '예외 TimeoutException')
$answer = Invoke-Agent user 'sc.exe query HomeVPN'
Check '2 정한 사용자가 멈춤을 알 수 있음' ($answer -match 'STOPPED')
$answer = Invoke-Agent other 'sc.exe start HomeVPN; "code=$LASTEXITCODE"'
Check '2 다른 계정은 시작도 거부' ($answer -match 'code=5')
$answer = Invoke-Agent user 'sc.exe start HomeVPN | Out-Null; "code=$LASTEXITCODE"'
Start-Sleep 2
Check '2 정한 사용자: 시작' ($answer -eq 'code=0' -and (Get-Service HomeVPN).Status -eq 'Running')

'== 3. 연결'
Send-Agent user "$(Connect-Text home); `"보냄=`$SentAt`""
Wait-PipeState CONNECTED
$answer = Receive-Agent user
Check '3 정한 사용자의 연결' ($answer -match '"ok":true')
# 연결을 보내기 전에 시작한 조회는 꺼짐이 맞다. 그 뒤에 시작한 조회만 본다
$sent = [long][regex]::Match($answer, '보냄=(\d+)').Groups[1].Value
$after = @($polls | Where-Object { $sent -and $_.begun -gt $sent } | ForEach-Object text)
Check '3 연결을 보낸 뒤 보호되지 않는 상태로 보인 적이 없음' ($after.Count -gt 1 -and $after[-1] -eq 'CONNECTED/True' -and -not ($after -match '/False|오류')) "보낸 뒤 $($after.Count), 전 $($polls.Count - $after.Count)"
$connected = @(Get-ConnectProcess)
Check '3 연결 프로세스 하나, 필터 수' ($connected.Count -eq 1 -and (Get-OwnFilterCount) -eq $FiltersHomeConnected) "$($connected.Count), $(Get-OwnFilterCount)"
$address = "$(& curl.exe -4 -s -m 5 -w ' curl=%{errormsg} %{time_total}s' http://1.1.1.1/)".Trim()
Check '3 송신 IP가 집' ($address -like "$HomeAddress*") $address
$answer = Invoke-Agent user (Connect-Text home)
Check '3 연결 중의 연결은 거부' ($answer -match '이미 연결돼')
$answer = Invoke-Agent user (Connect-Text seoul)
Check '3 다른 출구는 거부' ($answer -match '먼저 해제' -and (Get-ConnectProcess).ProcessId -eq $connected[0].ProcessId)
Send-Agent user "1..3 | ForEach-Object { $(Connect-Text home); Start-Sleep -Milliseconds 400; $(Connect-Text seoul); Start-Sleep -Milliseconds 400 }"
$during = @(while (-not (Test-Path 'C:\Users\Public\hvsvc-user\answer.txt')) { Get-StatusText (Get-PipeStatus); Start-Sleep -Milliseconds 20 })
$answer = Receive-Agent user
$refused = [regex]::Matches($answer, '이미 연결돼|먼저 해제').Count
Check '3 거부된 연결은 조회에 보이지 않음' ($refused -eq 6 -and $during.Count -gt 20 -and -not ($during -ne 'CONNECTED/True')) "거부 $refused, 조회 $($during.Count): $(($during | Group-Object | ForEach-Object { "$($_.Name) $($_.Count)" }) -join ', ')"
$answer = Invoke-Agent user (Disconnect-Text BLOCKED)
Check '3 본 상태와 다르면 해제하지 않음' ($answer -match '"kind":"state_changed"' -and (Get-OwnFilterCount) -eq $FiltersHomeConnected)
$saved = (Get-Item "$Data\state\state.json").LastWriteTime
1..5 | ForEach-Object { Start-Sleep -Milliseconds 600; [void](Get-PipeStatus) }
Check '3 조회가 상태 파일을 쓰지 않음' ((Get-Item "$Data\state\state.json").LastWriteTime -eq $saved)
Check '3 Windows 방화벽 규칙이 생기지 않음' ((& $firewall) -eq $firewallBefore) "$firewallBefore -> $(& $firewall)"

'== 4. 서비스 강제 종료'
$servicePid = Get-ServicePid
Start-Capture sa-service-killed
Start-Flood
Stop-Process -Id $servicePid -Force
$killed = [Diagnostics.Stopwatch]::StartNew()
while ((Get-ServicePid) -in 0, $servicePid -and $killed.Elapsed.TotalSeconds -lt 20) { Start-Sleep -Milliseconds 100 }
Check '4 서비스가 다시 뜸' ((Get-ServicePid) -notin 0, $servicePid) "$([math]::Round($killed.Elapsed.TotalSeconds, 1))초"
Wait-PipeState CONNECTED 10
Start-Sleep 3
Stop-Flood '4'
Stop-Capture sa-service-killed
Check '4 같은 연결 프로세스로 CONNECTED' ($seen[$seen.Count - 1] -eq 'CONNECTED/True' -and (Get-ConnectProcess).ProcessId -eq $connected[0].ProcessId)

'== 5. 응답 없는 연결 바꾸기'
# 터널의 데이터는 연결 프로세스가 옮기므로 멈춰 세우면 터널만 응답하지 않는다. 앞 단계에서 서비스가 바뀌었으니 기록 파일로 찾는 것도 함께 본다
Check '5 연결 프로세스를 멈춰 세움(시험이 유효함)' ([N.P]::NtSuspendProcess((Get-Process -Id $connected[0].ProcessId).Handle) -eq 0)
Wait-PipeState BLOCKED
$status = (Get-PipeStatus).status
Check '5 BLOCKED, 차단 유지, 이유는 터널 응답 없음' ($status.state -eq 'BLOCKED' -and $status.killswitch_active -and $status.error -match '터널 응답 없음') $status.error
$answer = Invoke-Agent user (Connect-Text seoul)
Check '5 다른 출구로는 끝내지 않음' ($answer -match '먼저 해제' -and (Get-ConnectProcess).ProcessId -eq $connected[0].ProcessId)
$waiting = (Get-PipeStatus).status.awaiting_recovery
$answer = Invoke-Agent user (Connect-Text home)
Check '5 스스로 복구하기를 기다리는 동안은 busy이고 끝내지 않음' ($waiting -and $answer -match '"kind":"busy"' -and (Get-ConnectProcess).ProcessId -eq $connected[0].ProcessId)
Wait-Recovery
$status = (Get-PipeStatus).status
# 15초에 마지막 조회 하나(최대 10초)가 더해진다
Check '5 기다림이 끝나고 차단은 유지' ($recovery -le 25 -and $status.awaiting_recovery -eq $false -and $status.state -eq 'BLOCKED' -and $status.killswitch_active) "${recovery}초"
Start-Capture sa-replace
Start-Flood
Send-Agent user (Connect-Text home)
Wait-PipeState CONNECTED
$answer = Receive-Agent user
Stop-Flood '5'
Stop-Capture sa-replace
Check '5 같은 출구로 다시 연결' ($answer -match '"ok":true' -and $seen[$seen.Count - 1] -eq 'CONNECTED/True' -and -not ($seen -match '/False|오류'))
$replaced = @(Get-ConnectProcess)
Check '5 연결 프로세스가 새것 하나' ($replaced.Count -eq 1 -and $replaced[0].ProcessId -ne $connected[0].ProcessId)
$answer = Invoke-Agent user (Disconnect-Text CONNECTED)
Check '5 정한 사용자의 해제' ($answer -match '"ok":true' -and (Get-OwnFilterCount) -eq 0 -and -not (Get-ConnectProcess))

'== 6. 서비스가 띄우지 않은 연결'
Start-Connect
Wait-Connect
[void][N.P]::NtSuspendProcess($holder.Handle)
Wait-PipeState BLOCKED
Wait-Recovery
$answer = Invoke-Agent user (Connect-Text home)
Check '6 관리자가 직접 띄운 연결은 끝내지 않음' ($answer -match '이 서비스가 띄우지 않아' -and -not $holder.HasExited -and (Get-OwnFilterCount) -eq $FiltersHomeConnected)
Stop-Process -Id $holder.Id -Force
Start-Sleep 1
$answer = Invoke-Agent user (Disconnect-Text BLOCKED)
Check '6 끝난 뒤 해제' ($answer -match '"ok":true' -and (Get-OwnFilterCount) -eq 0)

'== 7. 막힌 채 설정이나 권한이 잘못돼도 풀 수 있음'
function Connect-Home([string]$Name) {
    $answer = Invoke-Agent user (Connect-Text home)
    Wait-PipeState CONNECTED
    Check "7 ${Name}: 연결됨(시험이 유효함)" ($answer -match '"ok":true' -and $seen[$seen.Count - 1] -eq 'CONNECTED/True') $answer
}
function Stop-Home([string]$Name) { # 연결 프로세스만 죽여 차단만 남긴다
    Stop-Process -Id (Get-ConnectProcess)[0].ProcessId -Force
    Start-Sleep 1
    Check "7 ${Name}: 차단만 남음(시험이 유효함)" ((Get-OwnFilterCount) -gt 0 -and -not (Get-ConnectProcess))
}
Connect-Home '기록 잠김'
Stop-Home '기록 잠김'
$lock = [IO.File]::Open("$Data\state\disconnect.log", 'OpenOrCreate', 'Read', 'None')
$answer = Invoke-Agent user (Disconnect-Text BLOCKED)
$lock.Close()
Check '7 기록 잠김: 기록 파일을 만들지 못해도 해제됨' ($answer -match '"ok":true' -and $answer -match '"seen_checked":true' -and (Get-OwnFilterCount) -eq 0 -and -not (Test-Path "$Data\state\state.json")) $answer
Connect-Home '권한'
Stop-Home '권한'
Set-Loose
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '7 권한: 막혀 있는지 알림' ($answer -match '"kind":"bad_config"' -and $answer -match '"killswitch_active":true' -and $answer -match '"connection_process":false') $answer
$answer = Invoke-Agent user (Disconnect-Text BLOCKED)
Check '7 권한: 차단은 풀리고 상태 파일은 남음' ($answer -match '"ok":true' -and $answer -match '"seen_checked":false' -and (Get-OwnFilterCount) -eq 0 -and (Test-Path "$Data\state\state.json")) $answer
Remove-Item $loose
# 서비스가 소유권을 쥔 채 남으면 여기부터 모두 실패한다
Connect-Home '권한 뒤'
Stop-Home '권한 뒤'
$answer = Invoke-Agent user (Disconnect-Text BLOCKED)
Check '7 권한 뒤: 다시 막혀도 해제됨' ($answer -match '"ok":true' -and $answer -match '"seen_checked":true' -and (Get-OwnFilterCount) -eq 0) $answer
foreach ($case in @{ name = '설정 없음'; kind = 'no_config' }, @{ name = '설정 깨짐'; kind = 'bad_config' }) {
    foreach ($alive in $true, $false) {
        $name = "$($case.name), 연결 프로세스 $(if ($alive) { '있음' } else { '없음' })"
        Connect-Home $name
        if (-not $alive) { Stop-Home $name }
        Move-Item $ServiceConfig "$ServiceConfig.away"
        if ($case.kind -eq 'bad_config') { [IO.File]::WriteAllText($ServiceConfig, '{') }
        $answer = Invoke-Agent user (Request '{"command":"status"}')
        Check "7 ${name}: 막혀 있는지 알림" ($answer -match "`"kind`":`"$($case.kind)`"" -and $answer -match '"killswitch_active":true' -and $answer -match "`"connection_process`":$("$alive".ToLower())") $answer
        $answer = Invoke-Agent user (Connect-Text home)
        Check "7 ${name}: 연결은 거부하고 차단은 그대로" ($answer -match "`"kind`":`"$($case.kind)`"" -and (Get-OwnFilterCount) -gt 0)
        $answer = Invoke-Agent user (Disconnect-Text BLOCKED)
        Check "7 ${name}: 해제됨" ($answer -match '"ok":true' -and $answer -match '"seen_checked":false' -and (Get-OwnFilterCount) -eq 0 -and -not (Get-ConnectProcess)) $answer
        Move-Item "$ServiceConfig.away" $ServiceConfig -Force
        $state = (Get-PipeStatus).status
        $answer = Invoke-Agent user (Disconnect-Text $state.state)
        Check "7 ${name}: 설정을 되돌린 뒤 한 번 더 해제하면 정리됨" ($answer -match '"ok":true' -and (Get-PipeStatus).status.state -eq 'DISCONNECTED') "$($state.state)/$($state.killswitch_active)"
    }
}
# 차단표의 일부와 상태 파일을 밖에서 지운다. 남은 필터가 막고 있으므로 풀 수 있어야 한다
Connect-Home '일부만 남음'
Stop-Home '일부만 남음'
$engine = [IntPtr]::Zero
[void][Wfp.Native]::FwpmEngineOpen0([NullString]::Value, 10, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine)
$key = [Guid]'020139e2-3929-4d04-8da8-dbe574433c00'
$deleted = [Wfp.Native]::FwpmFilterDeleteByKey0($engine, [ref]$key)
[void][Wfp.Native]::FwpmEngineClose0($engine)
$state = (Get-PipeStatus).status
Check '7 일부만 남음: 상태가 있으면 보호되지 않음으로 알림' ($deleted -eq 0 -and $state.state -eq 'BLOCKED' -and -not $state.killswitch_active) "삭제 $deleted, $($state.state)/$($state.killswitch_active)"
Remove-Item "$Data\state\state.json"
Set-Loose
$answer = Invoke-Agent user (Request '{"command":"status"}')
Check '7 일부만 남음: 설정 오류에서도 풀 것이 있음을 알림' ($answer -match '"kind":"bad_config"' -and $answer -match '"killswitch_active":true') $answer
Remove-Item $loose
Start-Sleep 1   # 서비스는 0.5초 안에 다시 물으면 앞의 답을 준다
$state = (Get-PipeStatus).status
Check '7 일부만 남음: 꺼짐이어도 풀 것이 있음을 알림' ($state.state -eq 'DISCONNECTED' -and $state.killswitch_active) "$($state.state)/$($state.killswitch_active)"
$answer = Invoke-Agent user (Disconnect-Text DISCONNECTED)
Check '7 일부만 남음: 해제하면 모두 지워짐' ($answer -match '"ok":true' -and (Get-OwnFilterCount) -eq 0) $answer

'== 8. 연결을 시작하자마자 취소'
function Test-Cancel([string]$Name, [string]$Exit) { # 취소가 끝날 때까지 차단이 이어지는지
    $answer = Invoke-Agent user (Connect-Text $Exit)
    $state = (Get-PipeStatus).status
    Check "8 ${Name}: CONNECTING이고 차단됨(시험이 유효함)" ($answer -match '"ok":true' -and $state.state -eq 'CONNECTING' -and $state.killswitch_active) $state.state
    $script:cancelled = (Get-ConnectProcess)[0]
    $filters = Get-OwnFilterCount
    Send-Agent user "`$w = [Diagnostics.Stopwatch]::StartNew(); $(Disconnect-Text CONNECTING); `$w.Elapsed.TotalSeconds"
    $counts = @(); $pending = 0
    $file = 'C:\Users\Public\hvsvc-user\answer.txt'
    while (-not (Test-Path $file) -and $counts.Count -lt 200) {
        $alive = @(Get-Process -Id $script:cancelled.ProcessId -ErrorAction SilentlyContinue).Count
        $count = Get-OwnFilterCount
        # 필터를 읽은 뒤에도 연결 프로세스가 살아 있을 때만 센다
        if ($alive -and (Get-Process -Id $script:cancelled.ProcessId -ErrorAction SilentlyContinue)) { $counts += $count }
        if ((Get-PipeStatus).pending.command -eq 'disconnect') { $pending++ }
    }
    $answer = Receive-Agent user
    Check "8 ${Name}: 취소됨" ($answer -match '"ok":true' -and (Get-OwnFilterCount) -eq 0 -and -not (Get-ConnectProcess))
    "    연결 프로세스가 사는 동안의 필터 수: $($counts -join ' ') (시작 $filters), 해제 중으로 답한 횟수 $pending"
    if (-not $counts.Count) { $script:undecided++; "판정 불가  8 ${Name}: 취소가 표본보다 빨리 끝남. svc-c의 cancel로 잰다"; return }
    Check "8 ${Name}: 연결 프로세스가 끝날 때까지 차단이 있음" (@($counts | Where-Object { $_ -lt $FiltersHomeBlocked }).Count -eq 0) "표본 $($counts.Count)"
}
$mixed = [IO.File]::ReadAllText($ServiceConfig) | ConvertFrom-Json
$mixed.exits.seoul.public_key = [Convert]::ToBase64String([byte[]](1..32))
[IO.File]::WriteAllText($ServiceConfig, ($mixed | ConvertTo-Json -Depth 5))
Test-Cancel '서울' seoul
Send-Request udp-off
Send-Request relay-off
Test-Cancel '집' home
Send-Request udp-on
Send-Request relay-on

'== 9. 연결한 채 재부팅'
$answer = Invoke-Agent user (Connect-Text home)
Wait-PipeState CONNECTED
Check '9 재부팅 전 CONNECTED' ($seen[$seen.Count - 1] -eq 'CONNECTED/True')
Stop-Agent user
Stop-Agent other
"합계: 실패 $failed, 판정 불가 $undecided. 재부팅"
"exit=$($failed + $undecided)" | Out-File "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).done" -Encoding ascii
Restart-Computer -Force
Start-Sleep 600   # 끝나면 실행기가 재부팅되기 전에 다음 시험을 시작한다
