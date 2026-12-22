# w2, w3 시험이 함께 쓰는 함수. 시험용 가상 머신 안에서만 쓴다.
$Share = '\\vboxsvr\hvshare'
$Results = '\\vboxsvr\hvresults'
$Local = 'C:\HomeVPNTest'
$Data = 'C:\ProgramData\HomeVPN'
$Exe = 'C:\Program Files\HomeVPN\homevpn.exe'
$Gateway = (Get-Content "$Share\gateway.txt" -TotalCount 1).Trim()
$Provider = '{a78bd86e-cbaa-464d-93f5-5cf6dbafd2fc}'
$Tunnel = 'homevpn permit tunnel'
$FiltersBlocked = 19     # netsh에 보이는 수: 영구 15개와 부팅용 루프백 허용 4개. 부팅용 차단 4개는 저장되지만 여기에는 나오지 않는다
$FiltersConnected = 20   # 터널 허용(dynamic) 하나가 더 있다
$script:failed = 0

function Note([string]$Text) { $Text.Replace($Gateway, '<게이트웨이>') }
function Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    if (-not $Ok) { $script:failed++ }
    Note ('{0}  {1}{2}' -f $(if ($Ok) { 'PASS' } else { 'FAIL' }), $Name, $(if ($Detail) { "  [$Detail]" }))
}
function Invoke-HomeVpn([string]$Config, [string[]]$Arguments) { # 출력은 $script:output, 종료 코드는 $script:code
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
function Get-TunnelPermitCount { @(Get-WfpFilters | Where-Object Name -EQ $Tunnel).Count }
function Get-NetState { # 연결 전과 비교할 경로, 주소, DNS, 어댑터
    $temporary = @(Get-NetIPAddress -AddressFamily IPv6 -SuffixOrigin Random -ErrorAction SilentlyContinue | ForEach-Object { "$($_.IPAddress)/128" })   # 재부팅하면 바뀌는 임시 주소
    $lines = @(Get-NetRoute | Where-Object DestinationPrefix -NotIn $temporary | ForEach-Object { "route $($_.DestinationPrefix) $($_.NextHop) $($_.InterfaceAlias) $($_.RouteMetric)" })
    $lines += Get-DnsClientServerAddress | ForEach-Object { "dns $($_.InterfaceAlias) $($_.AddressFamily) $($_.ServerAddresses -join ',')" }
    $lines += Get-NetAdapter -IncludeHidden | ForEach-Object { "adapter $($_.Name) $($_.Status)" }
    $lines | Sort-Object -Unique
}
function Compare-NetState([string]$Name, $Before) {
    $difference = @(Compare-Object $Before (Get-NetState) | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" })
    # 라우터 광고로 생기는 IPv6 주소와 DNS. 차단한 채 부팅하면 라우터 요청이 막혀 다음 광고 때까지 늦게 돌아온다(docs/m5-results.md)
    $advertised = @($difference | Where-Object { $_ -match '^\S+ (route (::/0|[23fF][0-9a-dA-D]\w*:)|dns .* 23 )' -and $_ -notmatch 'HomeVPN' })
    $difference = @($difference | Where-Object { $_ -notin $advertised })
    Check $Name ($difference.Count -eq 0) ($difference -join '; ')
    if ($advertised) { "    참고: 라우터 광고에 따라 바뀐 IPv6: $($advertised -join '; ')" }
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
        tunnel_check_ip = '10.66.0.1'; dns = @('1.1.1.1'); egress_check = '10.66.0.1:8080'; expected_egress_ip = $Gateway
    }
    foreach ($name in $Change.Keys) { $exit[$name] = $Change[$name] }
    $config = [ordered]@{ private_key_file = $KeyFile; state_dir = "$Data\state"; connect_timeout_seconds = 10; exits = @{ seoul = $exit } }
    New-Item -ItemType Directory -Force (Split-Path $Path) | Out-Null
    [IO.File]::WriteAllText($Path, ($config | ConvertTo-Json -Depth 5))
}
