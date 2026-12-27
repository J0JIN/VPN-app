# 로그인한 관리자의 PowerShell("관리자 권한으로 실행")에서 직접 돌린다. 다른 시험은 모두 SYSTEM으로 돌기 때문이다.
# 먼저 runner의 jobs에 system.ps1을 넣는다. 그쪽이 SYSTEM으로 연결하고 해제한다. 두 스크립트는 C:\HomeVPNTest의 mix-* 파일로 차례를 맞춘다.
$log = 'C:\HomeVPNTest\admin.txt'
$published = '\\vboxsvr\hvresults\admin.txt'
Remove-Item $published, $log -ErrorAction SilentlyContinue   # 도중에 멈추면 지난 결과를 이번 것으로 잘못 본다
[Console]::OutputEncoding = [Text.Encoding]::UTF8   # homevpn의 출력은 UTF-8이다. 한국어 Windows의 콘솔 기본값은 CP949다
& {
    . '\\vboxsvr\hvshare\common.ps1'
    $ErrorActionPreference = 'Stop'   # 오류가 난 Check는 건너뛰지 않고 실패로 센다

    function Wait-For([scriptblock]$Condition, [int]$Seconds) {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while (-not (& $Condition) -and $watch.Elapsed.TotalSeconds -lt $Seconds) { Start-Sleep -Milliseconds 200 }
    }
    function Get-ConnectLog { Get-Content "$Local\admin-connect.txt", "$Local\admin-connect-out.txt" -Encoding utf8 }
    function Start-Holder { # 사용자가 창 하나를 connect에 쓰는 것과 같다
        Remove-Item Env:\HOMEVPN_CONFIG -ErrorAction SilentlyContinue
        $script:holder = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\admin-connect.txt" -RedirectStandardOutput "$Local\admin-connect-out.txt"
        Wait-For { $holder.HasExited -or "$(Get-ConnectLog)" -match '(?<!DIS)CONNECTED' } 30
        Note ((Get-ConnectLog | ForEach-Object { "    $_" }) -join "`n")
    }
    function Check-Connected([string]$Name) {
        Invoke-HomeVpn '' status, --json
        $plain = Test-Plain
        $count = Get-OwnFilterCount
        Check "$Name CONNECTED, 차단과 터널 허용이 있고 통신됨" ($output -match '"state":\s*"CONNECTED"' -and $output -match '"killswitch_active":\s*true' -and $plain.http -and $plain.dns -and $plain.ping -and $count -eq $FiltersConnected -and (Get-TunnelPermitCount) -eq 1) "$(Format-Plain $plain) 필터 $count"
    }
    function Check-Empty([string]$Name) { Check "$Name 어댑터와 필터 없음" (@(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ HomeVPN).Count -eq 0 -and (Get-OwnFilterCount) -eq 0) }
    function Check-Release([string]$Name, [scriptblock]$Release) { # 해제 직전까지 돌던 연결 프로세스가 해제로 끝나는지
        $running = @(Get-CimInstance Win32_Process -Filter "Name='homevpn.exe'" | Where-Object CommandLine -Match ' connect ' | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
        Check "$Name 해제 전에 연결 프로세스 하나가 돌고 있음" ($running.Count -eq 1) "$($running.Count)"
        $running | ForEach-Object { $null = $_.Handle }
        & $Release
        Check "$Name 해제 성공, 연결 프로세스 끝남" ($code -eq 0 -and $running.Count -eq 1 -and $running[0].WaitForExit(2000))
        Check-Empty $Name
        Compare-NetState "$Name 기준과 같음" $before
    }

    try {
        New-Config "$Data\config.json" "$Data\private.key"
        $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
        Check 'SYSTEM이 아닌 관리자 권한으로 돌고 있음(시험이 유효함)' (-not $identity.IsSystem -and ([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))
        Check '설치된 실행 파일이 최종 빌드' ((Get-FileHash $Exe).Hash -eq (Get-FileHash "$Share\bin\homevpn.exe").Hash)
        if (-not (Test-Path "$Local\mix-ready")) { throw 'system.ps1이 기다리고 있지 않음' }
        Invoke-HomeVpn '' disconnect   # 빈 값이면 HOMEVPN_CONFIG가 없어 기본 경로의 config.json을 읽는다
        Check-Empty '0'
        Wait-Advertisement
        $before = Get-NetState

        '== 1. 관리자만 사용'
        Start-Holder
        Check-Connected '1'
        Invoke-HomeVpn '' connect, seoul
        Check '1 두 번째 connect는 거부' ($code -eq 2 -and $output -match '다른 homevpn이 연결 중')
        Check-Release '1' { Invoke-HomeVpn '' disconnect }

        '== 2. SYSTEM이 연결하고 관리자가 해제'
        New-Item "$Local\mix-1" -ItemType File | Out-Null
        Wait-For { Test-Path "$Local\mix-1-ok" } 40
        Check '2 SYSTEM의 연결 프로세스가 있음(시험이 유효함)' (@(Get-CimInstance Win32_Process -Filter "Name='homevpn.exe'" | Where-Object { $_.SessionId -eq 0 -and $_.CommandLine -match ' connect ' }).Count -eq 1)
        Check-Connected '2'
        Check-Release '2' { Invoke-HomeVpn '' disconnect }

        '== 3. 관리자가 연결하고 SYSTEM이 해제'
        Start-Holder
        Check-Connected '3'
        Check-Release '3' {
            New-Item "$Local\mix-2" -ItemType File | Out-Null
            Wait-For { Test-Path "$Local\mix-2-ok" } 40
            $script:code = [int](Get-Content "$Local\mix-2-ok")
        }
    } catch {
        $script:failed++
        Note "FAIL  도중에 멈춤: $_ (줄 $($_.InvocationInfo.ScriptLineNumber))"
    } finally {
        Invoke-HomeVpn '' disconnect
    }
    "합계: 실패 $failed"
} *>&1 | Tee-Object $log
Get-Content $log | Out-File $published -Encoding utf8
'끝났습니다. 창을 닫아도 됩니다.'
