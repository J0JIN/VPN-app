# 로그인한 관리자의 PowerShell("관리자 권한으로 실행")에서 직접 돌린다. 다른 시험은 모두 SYSTEM으로 돌기 때문이다.
# SYSTEM 쪽은 runner의 jobs에 넣은 system.ps1이 맡는다. 두 스크립트는 C:\HomeVPNTest의 mix-* 파일로 차례를 맞춘다.
$log = 'C:\HomeVPNTest\admin.txt'
[Console]::OutputEncoding = [Text.Encoding]::UTF8   # homevpn의 출력은 UTF-8이다. 한국어 Windows의 콘솔 기본값은 CP949다
& {
    . '\\vboxsvr\hvshare\common.ps1'
    $Default = "$Data\config.json"
    New-Config $Default "$Data\private.key"
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    Check 'SYSTEM이 아닌 관리자 권한으로 돌고 있음(시험이 유효함)' (-not $identity.IsSystem -and ([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))
    Check '설치된 실행 파일이 최종 빌드' ((Get-FileHash $Exe).Hash -eq (Get-FileHash "$Share\bin\homevpn.exe").Hash)
    Invoke-HomeVpn '' disconnect   # 빈 값이면 HOMEVPN_CONFIG가 없어 기본 경로의 config.json을 읽는다
    $before = Get-NetState

    function Start-Holder { # 사용자가 창 하나를 connect에 쓰는 것과 같다
        Remove-Item Env:\HOMEVPN_CONFIG -ErrorAction SilentlyContinue
        $script:holder = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\admin-connect.txt" -RedirectStandardOutput "$Local\admin-connect-out.txt"
        Wait-For { $holder.HasExited -or "$(Get-Content "$Local\admin-connect.txt", "$Local\admin-connect-out.txt" -Encoding utf8)" -match '(?<!DIS)CONNECTED' } 30
        Note ((Get-Content "$Local\admin-connect.txt", "$Local\admin-connect-out.txt" -Encoding utf8 | ForEach-Object { "    $_" }) -join "`n")
    }
    function Wait-For([scriptblock]$Condition, [int]$Seconds) {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while (-not (& $Condition) -and $watch.Elapsed.TotalSeconds -lt $Seconds) { Start-Sleep -Milliseconds 200 }
    }
    function Check-Connected([string]$Name) {
        Invoke-HomeVpn '' status, --json
        $plain = Test-Plain
        Check "$Name CONNECTED, 터널로 통신됨" ($output -match '"state":\s*"CONNECTED"' -and $plain.http -and $plain.dns -and $plain.ping -and (Get-TunnelPermitCount) -eq 1) (Format-Plain $plain)
    }
    function Check-Clean([string]$Name) {
        Check "$Name 어댑터와 필터 없음" (@(Get-NetAdapter -IncludeHidden | Where-Object Name -EQ HomeVPN).Count -eq 0 -and (Get-OwnFilterCount) -eq 0)
        Compare-NetState "$Name 기준과 같음" $before
    }

    '== 1. 관리자 창만 사용'
    Start-Holder
    Check-Connected '1'
    Invoke-HomeVpn '' connect, seoul
    Check '1 두 번째 connect는 거부' ($code -eq 2 -and $output -match '다른 homevpn이 연결 중')
    Invoke-HomeVpn '' disconnect
    Check '1 disconnect 성공, 연결 프로세스 끝남' ($code -eq 0 -and $holder.WaitForExit(2000))
    Check-Clean '1'

    '== 2. SYSTEM이 연결하고 관리자가 해제'
    New-Item "$Local\mix-1" -ItemType File -Force | Out-Null
    Wait-For { Test-Path "$Local\mix-1-ok" } 40
    Check '2 SYSTEM의 연결 프로세스가 있음(시험이 유효함)' (@(Get-CimInstance Win32_Process -Filter "Name='homevpn.exe'" | Where-Object SessionId -EQ 0).Count -eq 1)
    Check-Connected '2'
    $other = Get-Process homevpn
    $null = $other.Handle
    Invoke-HomeVpn '' disconnect
    Check '2 disconnect 성공, SYSTEM의 연결 프로세스 끝남' ($code -eq 0 -and $other.WaitForExit(2000))   # 끝난 프로세스도 목록에는 잠깐 남는다
    Check-Clean '2'

    '== 3. 관리자가 연결하고 SYSTEM이 해제'
    Start-Holder
    Check-Connected '3'
    New-Item "$Local\mix-2" -ItemType File -Force | Out-Null
    Wait-For { Test-Path "$Local\mix-2-ok" } 40
    Check '3 SYSTEM의 disconnect 성공, 관리자의 연결 프로세스 끝남' ("$(Get-Content "$Local\mix-2-ok" -ErrorAction SilentlyContinue)" -eq '0' -and $holder.WaitForExit(2000))
    Check-Clean '3'
    Invoke-HomeVpn '' disconnect
    "합계: 실패 $failed"
} *>&1 | Tee-Object $log
Get-Content $log | Out-File '\\vboxsvr\hvresults\admin.txt' -Encoding utf8
'끝났습니다. 창을 닫아도 됩니다.'
