# w2, w3 시험이 함께 쓰는 함수. 시험용 가상 머신 안에서만 쓴다.
$Share = '\\vboxsvr\hvshare'
$Results = '\\vboxsvr\hvresults'
$Local = 'C:\HomeVPNTest'
$Data = 'C:\ProgramData\HomeVPN'
$Exe = 'C:\Program Files\HomeVPN\homevpn.exe'
$Gateway = (Get-Content "$Share\gateway.txt" -TotalCount 1).Trim()
$Provider = '{a78bd86e-cbaa-464d-93f5-5cf6dbafd2fc}'
$Tunnel = 'homevpn permit tunnel'
$FiltersBlocked = 23     # netsh에 보이는 수: 영구 19개와 부팅용 루프백 허용 4개. 부팅용 차단 8개는 저장되지만 여기에는 나오지 않는다
$FiltersConnected = 24   # 터널 허용(dynamic) 하나가 더 있다
$script:failed = 0

function Note([string]$Text) { $Text.Replace($Gateway, '<게이트웨이>') }
function Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    if (-not $Ok) { $script:failed++ }
    Note ('{0}  {1}{2}' -f $(if ($Ok) { 'PASS' } else { 'FAIL' }), $Name, $(if ($Detail) { "  [$Detail]" }))
}
function Invoke-HomeVpn([string]$Config, [string[]]$Arguments) { # 출력은 $script:output, 종료 코드는 $script:code
    $ErrorActionPreference = 'Continue'   # Stop이면 homevpn의 stderr 한 줄도 예외가 된다
    $env:HOMEVPN_CONFIG = $Config
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $script:output = (& $Exe @Arguments 2>&1 | ForEach-Object { "$_" }) -join "`n"
    $script:code = $LASTEXITCODE
    Note ("  homevpn $Arguments -> $code, $([math]::Round($watch.Elapsed.TotalSeconds, 2))초`n" + (($output -split "`n" | ForEach-Object { "    $_" }) -join "`n"))
}
function Get-WfpFilters { # 켜져 있는 모든 필터의 키와 provider
    $file = "$Local\filters.xml"
    Remove-Item $file -ErrorAction SilentlyContinue
    netsh wfp show filters file=$file verbose=on | Out-Null
    $items = @(([xml](Get-Content $file -Raw -ErrorAction Stop)).wfpdiag.filters.item)
    if ($items.Count -lt 10) { throw "WFP 필터를 읽지 못함($($items.Count)개)" }   # Windows의 필터가 늘 있다
    foreach ($item in $items) { [pscustomobject]@{ Key = $item.filterKey; Provider = $item.providerKey; Name = $item.displayData.name } }
}
function Get-OwnFilterCount { @(Get-WfpFilters | Where-Object Provider -EQ $Provider).Count }
$Policy = 'HKLM:\SYSTEM\CurrentControlSet\Services\BFE\Parameters\Policy'
function Get-StoredCount([string]$Kind) { # BFE가 저장한 필터 가운데 앱의 키를 가진 것
    @((Get-Item "$Policy\$Kind\Filter" -ErrorAction SilentlyContinue).Property | Where-Object { $_ -match '020139e2-3929-4d04-8da8-dbe574433c' }).Count
}
function Test-StoredBoot { # 12개가 한 벌로 저장됐는지. 레지스트리는 늦게 바뀔 수 있어 기다렸다가 본다
    Start-Sleep 5
    $script:stored = @((Get-Item "$Policy\BootTime\Filter" -ErrorAction SilentlyContinue).Property | ForEach-Object { if ($_ -match '020139e2-3929-4d04-8da8-dbe574433c(..)') { $Matches[1] } } | Sort-Object)
    "$stored" -in '20 21 22 23 24 25 26 27 28 29 2a 2b', '2c 2d 2e 2f 30 31 32 33 34 35 36 37'
}
function Get-TunnelPermitCount { @(Get-WfpFilters | Where-Object Name -EQ $Tunnel).Count }
function Get-NetState { # 연결 전과 비교할 경로, 주소, DNS, 어댑터
    $temporary = @(Get-NetIPAddress -AddressFamily IPv6 -SuffixOrigin Random -ErrorAction SilentlyContinue | ForEach-Object { "$($_.IPAddress)/128" })   # 재부팅하면 바뀌는 임시 주소
    $lines = @(Get-NetRoute | Where-Object DestinationPrefix -NotIn $temporary | ForEach-Object { "route $($_.DestinationPrefix) $($_.NextHop) $($_.InterfaceAlias) $($_.RouteMetric)" })
    $lines += Get-DnsClientServerAddress | ForEach-Object { "dns $($_.InterfaceAlias) $($_.AddressFamily) $($_.ServerAddresses -join ',')" }
    $lines += Get-NetAdapter -IncludeHidden | ForEach-Object { "adapter $($_.Name) $($_.Status)" }
    $lines | Sort-Object -Unique
}
function Get-NetDifference($Before, $After = (Get-NetState)) { if (-not $Before) { throw '비교할 기준이 없음' }; @(Compare-Object $Before $After | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) }
function Test-Advertised([string]$Line) { # 라우터 광고로 생기는 IPv6만: 링크 로컬 라우터로 가는 기본 경로, 바깥 NIC의 /64와 자기 주소, 바깥 NIC의 IPv6 DNS
    $Line -notmatch 'HomeVPN' -and $Line -match '^(=>|<=) (route ::/0 fe80::\S+ |route [23fF][0-9a-dA-D][0-9a-fA-F]{2}:\S*/(64|128) :: |dns .+ 23 )'
}
function Compare-NetState([string]$Name, $Before) {
    # 차단한 채 부팅하면 라우터 요청이 막혀 IPv6 주소가 다음 광고 때까지 늦게 돌아온다(docs/m5-results.md). 그 밖의 차이는 모두 실패다
    $difference = @(Get-NetDifference $Before)
    $other = @($difference | Where-Object { -not (Test-Advertised $_) })
    Check $Name ($other.Count -eq 0) ($other -join '; ')
    if ($difference.Count -gt $other.Count) { "    참고: 라우터 광고로 생기는 IPv6 차이 $($difference.Count - $other.Count)개" }
}
function Wait-SameNetState([string]$Name, $Before, [int]$Seconds) { # IPv6까지 완전히 같아질 때까지
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do { Start-Sleep 2; $difference = @(Get-NetDifference $Before) } while ($difference.Count -and $watch.Elapsed.TotalSeconds -lt $Seconds)
    Check $Name ($difference.Count -eq 0) "$([int]$watch.Elapsed.TotalSeconds)초 $($difference -join '; ')"
}
function Wait-Advertisement { # 기준에 라우터 광고로 받은 IPv6 주소가 들어 있게 한다
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Get-NetIPAddress -AddressFamily IPv6 -PrefixOrigin RouterAdvertisement -AddressState Preferred -ErrorAction SilentlyContinue) -and $watch.Elapsed.TotalSeconds -lt 480) { Start-Sleep 2 }
    Start-Sleep 3
    Check '기준에 IPv6 주소가 있음' ([bool](Get-NetIPAddress -AddressFamily IPv6 -PrefixOrigin RouterAdvertisement -ErrorAction SilentlyContinue)) "$([int]$watch.Elapsed.TotalSeconds)초"
}
function Test-Http { & curl.exe -4 -s -o NUL -m 3 http://1.1.1.1/; $LASTEXITCODE -eq 0 }
function Test-Http6 { & curl.exe -6 -s -o NUL -m 3 'http://[2606:4700:4700::1111]/'; $LASTEXITCODE -eq 0 }
function Test-Dns([string]$Server = '1.1.1.1') { # nslookup처럼 지정한 서버로 바로 UDP 질의를 보낸다(캐시 없음)
    try { [bool](Resolve-DnsName -Name "example.com" -Type A -Server $Server -DnsOnly -NoHostsFile -QuickTimeout -ErrorAction Stop) } catch { $false }
}
function Test-Ping { (& ping.exe -n 1 -w 1500 1.1.1.1 | Out-String).Contains('TTL=') }
function Test-Plain { [ordered]@{ http = Test-Http; dns = Test-Dns; ping = Test-Ping; http6 = Test-Http6 } }
function Format-Plain($Result) { ($Result.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' ' }
function Check-Blocked([string]$Name) {
    # 게스트에는 IPv6 인터넷이 없어 http6은 차단과 무관하게 실패한다. 시도만 하고 IPv6이 나갔는지는 캡처로 판정한다
    $result = Test-Plain
    Check $Name (-not ($result.http -or $result.dns -or $result.ping -or $result.http6)) (Format-Plain $result)
}
function Start-Capture([string]$Name) {
    pktmon stop 2>&1 | Out-Null
    pktmon filter remove 2>&1 | Out-Null
    Remove-Item "$Local\$Name.etl", "$Local\$Name.pcapng", "$Results\$Name.pcapng" -ErrorAction SilentlyContinue
    pktmon start --capture --comp nics --pkt-size 0 --file-name "$Local\$Name.etl" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "pktmon 시작 실패($LASTEXITCODE)" }
    Start-Sleep 1
}
function Stop-Capture([string]$Name) { # 판정은 호스트의 lab/windows/judge_capture.py가 한다
    Start-Sleep 1
    pktmon stop | Out-Null
    pktmon etl2pcap "$Local\$Name.etl" --out "$Local\$Name.pcapng" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "pktmon 변환 실패($LASTEXITCODE)" }
    Copy-Item "$Local\$Name.pcapng" "$Results\$Name.pcapng" -Force -ErrorAction Stop
}
function New-Config([string]$Path, [string]$KeyFile, [hashtable]$Change = @{}) {
    $exit = [ordered]@{
        endpoint = "${Gateway}:51820"; public_key = (Get-Content "$Share\gateway.pub" -TotalCount 1).Trim(); tunnel_address = '10.66.0.3/32'
        tunnel_check_ip = '10.66.0.1'; dns = @('1.1.1.1'); egress_check = '10.66.0.1:8080'; expected_egress_ip = $Gateway; reach_check = '1.1.1.1:443'
    }
    foreach ($name in $Change.Keys) { if ($null -eq $Change[$name]) { $exit.Remove($name) } else { $exit[$name] = $Change[$name] } }   # $null이면 항목을 뺀다
    $config = [ordered]@{ private_key_file = $KeyFile; state_dir = "$Data\state"; connect_timeout_seconds = 10; exits = @{ seoul = $exit } }
    New-Item -ItemType Directory -Force (Split-Path $Path) | Out-Null
    [IO.File]::WriteAllText($Path, ($config | ConvertTo-Json -Depth 5))
}
