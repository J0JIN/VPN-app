# 실제 Windows 노트북에서 새 판을 한 번에 확인한다. 휴대폰 핫스팟에 붙인 뒤 관리자 PowerShell에서 실행하고, 재부팅한 뒤 같은 줄을 다시 실행한다.
#   powershell -ExecutionPolicy Bypass -File C:\HomeVPN-Kit\laptop.ps1 [-Relay] [-Sleep] [-SkipRecovery]
# 같은 폴더에 새 homevpn.exe와 SHA256SUMS.txt가 있어야 한다. 주소와 이름은 이미 설치된 config.json의 것을 쓴다.
# 하나라도 실패하면 다음 단계로 가지 않고, 지금 상태와 푸는 방법을 보여 주고 멈춘다.
param(
    [switch]$Relay,          # 중계로도 연결해 본다. 서버에 중계가 없으면 건너뛴다
    [switch]$Sleep,          # 재부팅 뒤에 5분 넘는 절전에서 깨어나는 것도 본다
    [switch]$SkipRecovery,   # 5단계가 실패해 멈춘 뒤 나머지를 볼 때
    [switch]$Unattended      # 시험용 가상 머신: 묻지 않고, 핫스팟 대신 NIC를 끈다
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$App = 'C:\Program Files\HomeVPN'
$Data = 'C:\ProgramData\HomeVPN'
$Exe = "$App\homevpn.exe"
$Config = "$Data\config.json"
$StateFile = "$Data\laptop-test.json"   # 재부팅 앞뒤를 잇는다. 관리자만 쓰는 폴더이고 키와 인증서는 넣지 않는다
$Result = 'C:\HomeVPN-Laptop'
$Zip = "$Result.zip"
$Log = "$Result\laptop-$(Get-Date -Format MMdd-HHmmss).txt"
$Provider = '{a78bd86e-cbaa-464d-93f5-5cf6dbafd2fc}'
$KeyPrefix = '020139e2-3929-4d04-8da8-dbe574433c'
$FiltersBlocked = 26, 30     # netsh에 보이는 수(집 출구). 가상 머신에서는 조건이 없는 부팅용 차단 4개가 보이지 않아 26이었다
$Unblock = "$Result\인터넷이 막혔을 때.txt"
$SeenUrl = if ($Unattended) { 'http://1.1.1.1/' } else { 'http://checkip.amazonaws.com/' }   # 실험망에서는 1.1.1.1이 본 주소를 돌려준다
$env:HOMEVPN_CONFIG = $Config
$script:holder = $null
$script:finished = $false
$script:backup = Get-ChildItem "$App\homevpn-old-*.exe" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1 -ExpandProperty FullName   # 앞 실행이 남긴 이전 판
$script:stateDir = "$Data\state"

function Say([string]$Text, [string]$Color = 'Gray') {
    Write-Host $Text -ForegroundColor $Color
    try { Add-Content $Log "$(Get-Date -Format HH:mm:ss) $Text" -Encoding utf8 } catch { Write-Host '  (기록 파일에 쓰지 못함)' }   # 기록 때문에 안내를 빠뜨리지 않는다
}
function Step([string]$Text) { Say ''; Say "== $Text" Cyan }
function Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    $line = "$Name$(if ($Detail) { "  [$Detail]" })"
    if (-not $Ok) { Say "FAIL  $line" Red; throw "실패한 확인: $Name" }
    Say "PASS  $line" Green
}
function Ask([string]$Text) {
    Say $Text Yellow
    if (-not $Unattended) { [void](Read-Host '계속하려면 Enter, 그만두려면 Ctrl+C') }
}
function Invoke-HomeVpn([string[]]$Arguments, [string]$Path = $Exe) { # 출력은 $script:output, 종료 코드는 $script:code
    $ErrorActionPreference = 'Continue'   # Stop이면 homevpn의 stderr 한 줄도 예외가 된다
    $script:output = (& $Path @Arguments 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $script:code = $LASTEXITCODE
    Say "  homevpn $Arguments -> $code"
    $output -split "`n" | ForEach-Object { Say "    $_" }
}
function Get-State { Invoke-HomeVpn 'status', '--json'; [regex]::Match($output, '"state":\s*"(\w+)"').Groups[1].Value }
function Test-Protected { $output -match '"killswitch_active":\s*true' }
function Get-Stored { @((Get-Item 'HKLM:\SYSTEM\CurrentControlSet\Services\BFE\Parameters\Policy\BootTime\Filter' -ErrorAction SilentlyContinue).Property | Where-Object { $_ -match $KeyPrefix }).Count }
function Check-Stored([string]$Name) { # 레지스트리는 늦게 바뀔 수 있어 기다렸다가 본다
    Start-Sleep 5
    $stored = Get-Stored
    Check "$Name 저장된 부팅용 필터 12개" ($stored -eq 12) "$stored"
}
function Get-FilterCount {
    $file = "$Data\laptop-filters.xml"
    netsh wfp show filters file=$file verbose=on | Out-Null
    $document = New-Object xml
    $document.Load($file)   # 인코딩은 XML의 선언대로. Get-Content는 BOM이 없으면 시스템 코드 페이지로 읽는다
    $items = @($document.wfpdiag.filters.item)
    Remove-Item $file
    if ($items.Count -lt 10) { throw "WFP 필터를 읽지 못함($($items.Count)개)" }   # Windows의 필터가 늘 있다
    @($items | Where-Object providerKey -EQ $Provider).Count
}
function Get-Outside { # 터널이 아닌 회선의 IPv4 주소. 없으면 빈칸
    $route = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Where-Object InterfaceAlias -NE HomeVPN | Sort-Object RouteMetric | Select-Object -First 1
    if ($route) { (Get-NetIPAddress -InterfaceIndex $route.InterfaceIndex -AddressFamily IPv4 -AddressState Preferred -ErrorAction SilentlyContinue | Where-Object IPAddress -NotLike '169.254.*' | Select-Object -First 1).IPAddress }
}
function Wait-Outside([int]$Seconds) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Get-Outside) -and $watch.Elapsed.TotalSeconds -lt $Seconds) { Start-Sleep 1 }
    [bool](Get-Outside)
}
function Test-Curl([string[]]$Options) { & curl.exe -s -m 4 -o NUL @Options; $LASTEXITCODE -eq 0 }
function Get-Leaks([switch]$Connected) { # 터널 밖으로 나간 것의 이름. 연결 중에는 회선의 주소에 묶어서 보낸다
    $outside = Get-Outside
    if (-not $outside) { throw '회선에 붙어 있지 않아 막혔는지 볼 수 없음' }
    if (Test-Curl '-4', '--interface', $outside, 'http://1.1.1.1/') { 'HTTP(회선 주소)' }
    if (Test-Curl '-6', 'http://[2606:4700:4700::1111]/') { 'IPv6' }
    if (-not $Connected) {
        if (Test-Curl '-4', 'http://1.1.1.1/') { 'HTTP' }
        if (Test-Dns) { 'DNS' }
    }
}
function Test-Dns { try { [bool](Resolve-DnsName example.com -Type A -Server 1.1.1.1 -DnsOnly -NoHostsFile -QuickTimeout) } catch { $false } }
function Get-Seen { # 바깥에서 본 주소. 세 번까지 묻는다
    foreach ($attempt in 1..3) {
        $seen = [regex]::Match("$(& curl.exe -4 -s -m 5 $SeenUrl)", '^\s*(\d+\.\d+\.\d+\.\d+)\s*$').Groups[1].Value
        if ($seen) { return $seen }
    }
}
function Get-ConnectLog { (Get-Content "$Data\laptop-connect.txt" -Encoding utf8 -ErrorAction SilentlyContinue) -join "`n" }
function Connect([string[]]$Options = @()) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $script:holder = Start-Process $Exe -ArgumentList (@('connect', $HomeName) + $Options) -PassThru -WindowStyle Hidden -RedirectStandardError "$Data\laptop-connect.txt" -RedirectStandardOutput "$Data\laptop-connect-out.txt"
    $null = $holder.Handle
    while ($watch.Elapsed.TotalSeconds -lt 60 -and -not $holder.HasExited -and (Get-ConnectLog) -notmatch "${HomeName}: CONNECTED") { Start-Sleep -Milliseconds 200 }
    $script:seconds = [math]::Round($watch.Elapsed.TotalSeconds, 1)
    Say "  connect $HomeName $Options"
    (Get-ConnectLog) -split "`n" | ForEach-Object { Say "    $_" }
}
function Check-Connected([string]$Name) {
    $state = Get-State
    Check "$Name CONNECTED, 차단 켜짐" (-not $holder.HasExited -and $state -eq 'CONNECTED' -and (Test-Protected)) "${seconds}초"
}
function Check-Egress([string]$Name) {
    $seen = Get-Seen
    $expected = if ($Unattended) { '203.0.113.20' } else { [regex]::Match((Get-ConnectLog), '집 송신 IP\(Agent 진단 포트\): (\S+)').Groups[1].Value }
    Check "$Name 바깥에서 본 주소가 집의 주소" ($seen -and $seen -eq $expected -and $seen -ne $before) "본 주소 $seen, 집 $expected, 연결 전 $before"
    $leaks = @(Get-Leaks -Connected)
    Check "$Name 터널 밖으로는 막힘" ($leaks.Count -eq 0) "$leaks"
}
function Check-Blocked([string]$Name) {
    $state = Get-State
    Check "$Name BLOCKED, 차단 켜짐" ($state -eq 'BLOCKED' -and (Test-Protected))
    $filters = Get-FilterCount
    Check "$Name 바깥 허용이 없는 필터 수" ($filters -in $FiltersBlocked) "$filters"
    $leaks = @(Get-Leaks)
    Check "$Name 평문 막힘" ($leaks.Count -eq 0) "$leaks$(if (-not $six) { 'IPv6은 원래 안 되는 회선이라 가리지 못함' })"
}
function Stop-Holder { # 강제 종료. 차단은 남아야 한다
    Stop-Process -Id $holder.Id -Force
    [void]$holder.WaitForExit(10000)
    Start-Sleep 2
}
function Disconnect([string]$Name) {
    Invoke-HomeVpn disconnect
    $filters = Get-FilterCount
    Check "$Name disconnect, 남은 필터 0개" ($code -eq 0 -and $filters -eq 0) "종료 코드 $code, 필터 $filters"
    $open = $false
    for ($attempt = 0; $attempt -lt 10 -and -not $open; $attempt++) { $open = (Test-Curl '-4', 'http://1.1.1.1/') -and (Test-Dns); if (-not $open) { Start-Sleep 2 } }
    Check "$Name 원래 인터넷이 됨" $open
}
function Get-UnblockText {
    '-- 인터넷이 막혀 있으면 관리자 PowerShell에서 위에서부터 하나씩 합니다. 재부팅으로는 풀리지 않습니다 --'
    "1) & '$Exe' disconnect"
    "2) 안 되면: powershell -ExecutionPolicy Bypass -File '$App\windows-unblock.ps1' -StateDir '$stateDir'"
    if ($backup) { "이전 판으로 되돌리기(반드시 1이나 2를 한 뒤): Copy-Item '$backup' '$Exe' -Force" }
}
function Show-Unblock { Say ''; Get-UnblockText | ForEach-Object { Say $_ Yellow }; Say "같은 내용: $Unblock" }
function Save-Zip {
    # homevpn은 키를 출력하지 않지만, 내보내기 전에 이 노트북의 개인키가 섞이지 않았는지 다시 본다
    $settings = Get-Content $Config -Raw -Encoding utf8 | ConvertFrom-Json
    $keys = @($settings.private_key_file) + @($settings.homes.PSObject.Properties.Value.control_key) | Where-Object { $_ }
    $secrets = @('PRIVATE KEY') + @(Get-Content $keys -ErrorAction Stop | Where-Object { $_.Length -ge 20 -and $_ -notmatch '-----' })
    if ($secrets.Count -lt 3) { throw '개인키 파일을 읽지 못해 결과를 검사할 수 없음' }
    $files = @(Get-ChildItem "$Result\laptop-*.txt")
    if ($files | Select-String -Pattern $secrets -SimpleMatch -List) { Say '결과에 개인키가 들어 있어 묶지 않았습니다. 파일을 보내지 말고 알려 주세요.' Red; return }
    Compress-Archive $files.FullName $Zip -Force
    Say "결과: $Zip (회선과 집의 공인 주소가 들어 있으니 공개된 곳에 올리지 않습니다)" Cyan
}

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { Write-Host '관리자 PowerShell에서 실행하세요. 아무것도 바꾸지 않았습니다.' -ForegroundColor Red; exit 1 }
if (-not (Test-Path $Exe) -or -not (Test-Path $Config)) { Write-Host 'HomeVPN이 설치돼 있지 않습니다. 아무것도 바꾸지 않았습니다.' -ForegroundColor Red; exit 1 }
New-Item -ItemType Directory -Force $Result | Out-Null
$saved = if (Test-Path $StateFile) { Get-Content $StateFile -Raw -Encoding utf8 | ConvertFrom-Json }
if ($saved -and (Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().Ticks -lt $saved.saved_ticks) {
    Write-Host '아직 재부팅하지 않았습니다. 시작 단추에서 "다시 시작"을 누르고, 켜지면 같은 줄을 실행하세요("시스템 종료"는 안 됩니다).' -ForegroundColor Yellow
    Write-Host "처음부터 다시 하려면 먼저: Remove-Item '$StateFile'"
    Get-UnblockText | Write-Host -ForegroundColor Yellow
    exit 0
}

try {
    $settings = Get-Content $Config -Raw -Encoding utf8 | ConvertFrom-Json
    $HomeName = @($settings.homes.PSObject.Properties.Name)[0]
    $script:stateDir = $settings.state_dir
    if (-not $HomeName) { throw "$Config 에 집 출구(homes)가 없음" }

    if (-not $saved) {
        Step '1. 지금 상태 기록 (연결과 차단은 그대로)'
        $newHash = (Get-FileHash "$PSScriptRoot\homevpn.exe").Hash
        $sums = @(Get-Content "$PSScriptRoot\SHA256SUMS.txt" -Encoding utf8)
        foreach ($name in 'homevpn.exe', 'windows-unblock.ps1') { Check "묶음의 ${name}: 원본과 같음" ($sums -contains "$((Get-FileHash "$PSScriptRoot\$name").Hash.ToLower())  $name") }
        Copy-Item "$PSScriptRoot\windows-unblock.ps1" $App -Force   # 해제가 안 될 때 필요하므로 먼저 둔다
        Get-UnblockText | Set-Content $Unblock -Encoding utf8
        $oldHash = (Get-FileHash $Exe).Hash
        Say "  Windows 빌드 $([Environment]::OSVersion.Version.Build), 설치된 판 $($oldHash.Substring(0, 12)), 새 판 $($newHash.Substring(0, 12))"
        Get-NetAdapter | Where-Object Status -EQ Up | ForEach-Object { Say "  어댑터 $($_.InterfaceDescription)" }
        $state = Get-State
        $stored = Get-Stored
        Say "  상태 $state, 저장된 부팅용 필터 ${stored}개$(if ($state -ne 'DISCONNECTED' -and $stored -eq 0) { ': 이전 판의 결함으로 사라진 상태' })"
        Invoke-HomeVpn status "$PSScriptRoot\homevpn.exe"
        Check '새 판이 이 노트북에서 실행되고 설정을 읽음' ($code -eq 0)
        Check '회선에 붙어 있음' ([bool](Get-Outside))

        Step '2. 해제하고 새 판으로 교체'
        Ask "노트북이 휴대폰 핫스팟에 붙어 있어야 합니다(휴대폰의 Wi-Fi는 끕니다. 집 Wi-Fi에서는 집 출구에 연결되지 않습니다).`n이 순간부터 다시 연결될 때까지 VPN 없이 인터넷이 열립니다.`n시험 도중 인터넷이 막힌 채 창이 닫히면 이 파일대로 합니다: $Unblock"
        Disconnect '2'
        $before = Get-Seen
        $six = Test-Curl '-6', 'http://[2606:4700:4700::1111]/'
        Say "  연결 전 주소 $before, IPv6 $(if ($six) { '됨' } else { '안 됨: 이 회선에서는 IPv6이 막혔는지 가릴 수 없음' })"
        Check '2 연결 전 주소를 확인함' ($Unattended -or [bool]$before)
        Check '2 막기 전에는 회선 주소로도 나감(뒤의 막힘 확인이 유효함)' (Test-Curl '-4', '--interface', (Get-Outside), 'http://1.1.1.1/')
        if ($oldHash -ne $newHash) {
            $script:backup = "$App\homevpn-old-$($oldHash.Substring(0, 8)).exe"
            Copy-Item $Exe $backup -Force
            Get-UnblockText | Set-Content $Unblock -Encoding utf8
            Copy-Item "$PSScriptRoot\homevpn.exe" "$Exe.new" -Force
            Move-Item "$Exe.new" $Exe -Force   # 복사가 끊겨도 깨진 exe가 남지 않는다
        }
        Check '2 새 판으로 바뀜' ((Get-FileHash $Exe).Hash -eq $newHash) "이전 판: $(if ($backup) { $backup } else { '없음(이미 새 판이었음)' })"
        $text = [IO.File]::ReadAllText($Config)
        $changed = $text -replace '("connect_timeout_seconds"\s*:\s*)10\b', '${1}15'
        if ($changed -ne $text) { [IO.File]::WriteAllText($Config, $changed); Say '  connect_timeout_seconds를 10에서 15로 바꿈' }

        Step '3. 집 출구 연결'
        Connect
        Check-Connected '3'
        Check-Egress '3'
        Check-Stored '3'

        Step '4. 해제하지 않고 다시 연결 두 번 (연결 프로세스를 강제로 끝내고 바로 connect)'
        foreach ($round in 1, 2) {
            Stop-Holder
            Connect
            Check-Connected "4-$round"
            Check-Stored "4-$round"
        }

        Step '5. 회선이 끊겼다 돌아올 때'
        if ($SkipRecovery) { Say '  건너뜀(-SkipRecovery)' } else {
            Ask 'Wi-Fi 목록에서 집 Wi-Fi 등 다른 Wi-Fi의 "자동으로 연결"을 먼저 끕니다(핫스팟이 꺼진 사이 그쪽에 붙으면 실패합니다). Enter를 누른 뒤 휴대폰의 핫스팟을 끄고, 20초 뒤 다시 켜세요. 노트북이 저절로 붙지 않으면 핫스팟을 직접 고릅니다.'
            $adapter = if ($Unattended) { (Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Where-Object InterfaceAlias -NE HomeVPN | Select-Object -First 1).InterfaceAlias }
            if ($adapter) { Disable-NetAdapter $adapter -Confirm:$false; $off = [Diagnostics.Stopwatch]::StartNew() }
            $watch = [Diagnostics.Stopwatch]::StartNew()
            while (-not $holder.HasExited -and (Get-ConnectLog) -notmatch 'RECOVERING' -and $watch.Elapsed.TotalSeconds -lt 180) {
                if ($adapter -and $off.Elapsed.TotalSeconds -ge 20) { Enable-NetAdapter $adapter -Confirm:$false; $adapter = $null }
                Start-Sleep -Milliseconds 200
            }
            Check '5 끊긴 것을 알아챔(RECOVERING)' ((Get-ConnectLog) -match 'RECOVERING')
            $watch = [Diagnostics.Stopwatch]::StartNew()
            $tries = 0; $leaked = 0; $back = $null
            while (-not $holder.HasExited -and @((Get-ConnectLog) -split 'RECOVERING')[-1] -notmatch "${HomeName}: CONNECTED" -and $watch.Elapsed.TotalSeconds -lt 330) {
                if ($adapter -and $off.Elapsed.TotalSeconds -ge 20) { Enable-NetAdapter $adapter -Confirm:$false; $adapter = $null }
                $outside = Get-Outside
                if ($outside) {
                    if ($null -eq $back) { $back = $watch.Elapsed.TotalSeconds }
                    $tries++
                    if (Test-Curl '-4', '--interface', $outside, 'http://1.1.1.1/') { $leaked++ }
                }
                Start-Sleep -Milliseconds 300
            }
            $elapsed = $watch.Elapsed.TotalSeconds
            (Get-ConnectLog) -split "`n" | Select-Object -Last 12 | ForEach-Object { Say "    $_" }
            if ($tries) { Check '5 끊긴 동안 터널 밖으로는 막힘' ($leaked -eq 0) "회선이 있을 때 시도 ${tries}번, 나간 것 $leaked" } else { Say '확인 못 함  5 끊긴 동안 막힘: 회선이 돌아온 뒤 보낼 틈이 없었음' Yellow }
            $script:seconds = [math]::Round($elapsed, 1)
            Check-Connected '5 저절로 다시'
            Say "  RECOVERING부터 CONNECTED까지 $([math]::Round($elapsed, 1))초$(if ($null -ne $back) { ", 회선이 돌아온 뒤 $([math]::Round($elapsed - $back, 1))초" })"
            Check-Egress '5 복구 뒤'
        }

        Step '6. 연결 프로세스를 강제로 끝내도 차단이 남는지'
        Stop-Holder
        Check-Blocked '6'
        if ($Relay) {
            Say '  중계로 연결해 본다'
            Connect '--path', 'relay'
            if ((Get-ConnectLog) -match '제어 서버에 중계가 없음') { Say '  중계는 건너뜀: 서버에 중계가 없음' Yellow } else {
                Check-Connected '6 중계'
                Check '6 경로가 relay' ($output -match '"path":\s*"relay"')
                Check-Egress '6 중계'
                Stop-Holder
            }
        } else { Say '  중계는 건너뜀(-Relay 없음)' }

        Step '7. 연결한 채 재부팅'
        Connect
        Check-Connected '7 재부팅 전'
        Check-Stored '7 재부팅 전'
        [IO.File]::WriteAllText($StateFile, (@{ saved_ticks = [DateTime]::UtcNow.Ticks; before = "$before"; six = $six; backup = "$backup"; sleep = [bool]$Sleep } | ConvertTo-Json))
        Show-Unblock
        Say ''
        Say '이제 재부팅하세요: 시작 단추 > 전원 > 다시 시작. 켜지면 핫스팟에 붙이고 관리자 PowerShell에서 같은 줄을 다시 실행합니다.' Yellow
        Say '재부팅한 뒤에는 다시 실행할 때까지 인터넷이 막혀 있는 것이 정상입니다.' Yellow
        $script:finished = $true
        exit 0
    }

    $before = $saved.before
    $six = $saved.six
    if ($saved.backup) { $script:backup = $saved.backup }
    Step '7. 재부팅한 뒤'
    Ask '노트북이 핫스팟에 붙어 있는지 먼저 봅니다("인터넷 없음"으로 보이는 것은 정상입니다).'
    Check '7 회선에 붙어 있음' (Wait-Outside 120)
    Remove-Item $StateFile   # 여기서부터 실패하면 다음 실행은 처음부터 한다
    Say "  켜진 지 $([int]((Get-Date) - (Get-CimInstance Win32_OperatingSystem).LastBootUpTime).TotalSeconds)초"
    Check-Blocked '7 재부팅 뒤'
    Check-Stored '7 재부팅 뒤'
    Say '  재부팅 직후의 패킷은 이 노트북에서 잡지 않았다. 저장된 필터 수로 대신한다(패킷은 가상 머신에서 확인함).'
    Connect
    Check-Connected '7 해제하지 않고 다시 연결'
    Check-Egress '7'

    Step '8. 절전'
    if ($Sleep -or $saved.sleep) {
        $watch = [DateTime]::UtcNow
        Ask '노트북을 절전으로 두고 6분 뒤 깨우세요. 로그인하고 핫스팟에 붙은 것을 본 뒤 Enter를 누릅니다.'
        $slept = [int]([DateTime]::UtcNow - $watch).TotalSeconds
        Check '8 5분 넘게 지남(실제로 잤는지는 가리지 못함)' ($Unattended -or $slept -gt 300) "${slept}초"
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while (-not $holder.HasExited -and (Get-State) -ne 'CONNECTED' -and $watch.Elapsed.TotalSeconds -lt 330) { Start-Sleep 5 }
        $script:seconds = [int]$watch.Elapsed.TotalSeconds
        (Get-ConnectLog) -split "`n" | Select-Object -Last 12 | ForEach-Object { Say "    $_" }
        Check-Connected '8 깨어난 뒤'
        Check-Egress '8'
    } else { Say '  건너뜀(-Sleep 없음)' }

    Step '9. 해제'
    Disconnect '9'
    Say "  지금 주소 $(Get-Seen), 시험 전 주소 $before (통신사가 바꾸면 다를 수 있음)"
    Say ''
    Say '모든 단계 PASS. 지금은 VPN 없이 인터넷에 연결된 상태입니다.' Green
    Show-Unblock
    $script:finished = $true
    Save-Zip
} catch {
    Say "멈춤: $_" Red
    try { if (@(Get-NetAdapter | Where-Object Status -EQ Disabled) -and $Unattended) { Get-NetAdapter | Enable-NetAdapter -Confirm:$false } } catch { }
    try {
        $state = Get-State
        $meaning = if ($state -eq 'DISCONNECTED') { 'VPN 없이 인터넷이 열려 있습니다.' } elseif (-not $state) { '상태를 알 수 없습니다.' } elseif (Test-Protected) { '해제할 때까지 VPN 밖의 인터넷은 막혀 있습니다.' } else { '보호되지 않는 상태입니다. 인터넷이 VPN 밖으로 나갈 수 있습니다.' }
        Say "지금 상태: $state, 저장된 부팅용 필터 $(Get-Stored)개. $meaning" Yellow
    } catch { Say "상태를 읽지 못함: $_" Red }
    Show-Unblock
    $script:finished = $true
    try { Save-Zip } catch { Say "결과를 묶지 못함: $_. $Result 폴더를 그대로 두세요." Red }
    exit 1
} finally {
    if (-not $finished) { Write-Host '중간에 그만두었습니다.' -ForegroundColor Red; Show-Unblock }   # Ctrl+C
}
