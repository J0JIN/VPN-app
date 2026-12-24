# 집 출구 시험 6: 복구. 집 쪽을 다른 서브넷에 둔 것처럼 만들고(기본 경로로만 닿음) 주소 교체, 경로 전환, 복구 중 해제와 강제 종료, 5분 한도, 중계 한도 소진을 본다.
# 마지막에 중계 한도를 다 쓴 상태로 남으므로, 다른 시험을 하려면 home_lab.py를 다시 띄운다.
# 캡처 판정: judge_capture.py는 중계(TURN)에 싸인 WireGuard를 알아보지 못한다. 중계 경로의 캡처에는 --tunnel을 주지 않고, 터널로 흘렀는지는 status의 경로와 송신 IP로 본다.
. '\\vboxsvr\hvshare\home-common.ps1'
Remove-Item "$Results\hf-*.pcapng" -ErrorAction SilentlyContinue
New-HomeConfig $HomeConfig
Invoke-HomeVpn $HomeConfig disconnect
$nic = (Get-NetIPAddress -IPAddress 10.0.2.15).InterfaceAlias
function Set-Address([string]$Address) { # 10.0.2.2는 같은 링크가 아니라 10.0.2.3을 거치는 기본 경로로만 닿는다
    Get-NetRoute -InterfaceAlias $nic -DestinationPrefix 0.0.0.0/0 -ErrorAction SilentlyContinue | Remove-NetRoute -Confirm:$false
    netsh interface ipv4 set address name="$nic" static $Address 255.255.255.255 | Out-Null
    New-NetRoute -InterfaceAlias $nic -DestinationPrefix 10.0.2.3/32 -NextHop 0.0.0.0 -PolicyStore ActiveStore -ErrorAction SilentlyContinue | Out-Null
    New-NetRoute -InterfaceAlias $nic -DestinationPrefix 0.0.0.0/0 -NextHop 10.0.2.3 -PolicyStore ActiveStore -ErrorAction SilentlyContinue | Out-Null
}
function Start-Home([string]$Name, [string]$Path = 'direct') {
    Start-Connect
    Wait-Connect
    Check "$Name CONNECTED, 경로 $Path" ($log -match "home: CONNECTED \(경로 $Path\)") "${seconds}초"
}
try {
    Set-Address 10.0.2.15
    while (-not (Get-NetIPAddress -IPAddress 10.0.2.15 -AddressState Preferred -ErrorAction SilentlyContinue)) { Start-Sleep -Milliseconds 200 }
    $before = Get-NetState

    '== 1. 주소 교체'
    Start-Home '1'
    $route = Find-NetRoute -RemoteIPAddress 10.0.2.2 | Where-Object DestinationPrefix
    Check '1 묶지 않으면 10.0.2.2는 터널로 감(시험이 유효함)' ($route.InterfaceAlias -eq 'HomeVPN') "$($route.InterfaceAlias) $($route.DestinationPrefix)"
    Start-Capture hf-address
    Start-Flood
    Start-Cut
    Set-Address 10.0.2.16
    Check-Recovering '1'
    Check-Recovered '1'
    Stop-Flood '1'
    Stop-Capture hf-address
    Start-Cut
    Set-Address 10.0.2.15
    Check-Recovered '1 되돌린 뒤'

    '== 2. 직접에서 중계로, 중계에서 직접으로'
    Start-Capture hf-paths
    Start-Flood
    Start-Cut
    Send-Request udp-off
    Check-Recovered '2 직접이 끊김' relay
    Send-Request udp-on
    Start-Cut
    Send-Request relay-off
    Check-Recovered '2 중계가 끊김' direct
    Stop-Flood '2'
    Stop-Capture hf-paths

    '== 3. 둘 다 20초 끊김'
    Start-Cut
    Send-Request udp-off
    Check-Recovering '3'
    Check-Blocked '3 복구 중 평문 막힘'
    Start-Sleep 20
    Send-Request udp-on
    Check-Recovered '3'

    '== 3-1. 복구 중 다른 프로그램이 WFP 트랜잭션을 20초 쥠'
    $engine = [IntPtr]::Zero
    [void][N.F]::FwpmEngineOpen0([IntPtr]::Zero, [uint32]::MaxValue, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine)
    Start-Capture hf-locked
    Start-Flood
    Start-Cut
    Send-Request udp-off
    Check-Recovering '3-1'
    $locked = [N.F]::FwpmTransactionBegin0($engine, 0)
    Start-Sleep 20
    [void][N.F]::FwpmEngineClose0($engine)
    # 허용을 놓는 것도 잠금을 기다리므로 실패는 풀린 뒤에 적힐 수 있다
    $refused = { @((Get-ConnectLog) -split 'home: RECOVERING')[-1] -match '복구 시도 실패\((WFP|차단표를 확인하지 못함)' }
    for ($i = 0; $i -lt 50 -and -not (& $refused); $i++) { Start-Sleep -Milliseconds 200 }
    Check '3-1 잠긴 동안 허용을 바꾸지 못함(시험이 유효함)' ($locked -eq 0 -and (& $refused)) "$locked"
    Send-Request udp-on
    Check-Recovered '3-1' direct 120
    Stop-Flood '3-1'
    Stop-Capture hf-locked

    '== 4. 복구 중 disconnect'
    Start-Cut
    Send-Request udp-off
    Check-Recovering '4'
    Start-Sleep 3
    Reset-Connection '4'
    Send-Request udp-on

    '== 5. 복구 중 강제 종료'
    Start-Home '5'
    Start-Capture hf-killed
    Start-Flood
    Start-Cut
    Send-Request udp-off
    Check-Recovering '5'
    Stop-Process -Id $holder.Id -Force
    Start-Sleep 2
    Stop-Flood '5'
    Check-Dead '5'
    Stop-Capture hf-killed
    Reset-Connection '5'
    Send-Request udp-on

    '== 6. 5분 안에 돌아오지 않음'
    Start-Home '6'
    Start-Capture hf-limit
    Start-Flood
    Start-Cut
    Send-Request udp-off
    [void]$holder.WaitForExit(360000)
    $elapsed = [int]$cut.Elapsed.TotalSeconds
    Stop-Flood '6'
    Show-Connect
    Check '6 5분 뒤 끝남' ($elapsed -gt 295 -and $elapsed -lt 330) "${elapsed}초"
    Check-Failed '6' '5분 안에 복구하지 못함'
    Stop-Capture hf-limit
    Reset-Connection '6'

    '== 6-1. 복구 중 다른 프로그램이 차단 필터 하나를 지움'
    Send-Request udp-on
    Start-Home '6-1'
    Start-Cut
    Send-Request udp-off
    Check-Recovering '6-1'
    $engine = [IntPtr]::Zero
    [void][N.F]::FwpmEngineOpen0([IntPtr]::Zero, [uint32]::MaxValue, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine)
    $key = [Guid]'020139e2-3929-4d04-8da8-dbe574433c00'
    $deleted = [N.F]::FwpmFilterDeleteByKey0($engine, [ref]$key)
    [void][N.F]::FwpmEngineClose0($engine)
    Check '6-1 차단 필터를 지움(시험이 유효함)' ($deleted -eq 0) "$deleted"
    Send-Request udp-on
    Start-Sleep 40
    Check '6-1 경로가 돌아와도 차단표 없이 허용을 열지 않음' (-not $holder.HasExited -and "$(Get-OutsidePermits)" -eq '' -and (Get-ConnectLog) -match '차단표를 확인하지 못함') "$(Get-OutsidePermits)"
    [void]$holder.WaitForExit(330000)
    Show-Connect
    Check-Failed '6-1' '차단표를 확인하지 못함'   # 끝나면서 차단표를 다시 건다
    Check '6-1 다시 건 것을 알림' ($log -match '차단표가 없어 다시 걸었음')
    Reset-Connection '6-1'

    '== 7. 중계를 쓰다 한도 소진(직접은 막힌 채)'
    Send-Request udp-off
    Send-Request relay-on
    Start-Home '7' relay
    Start-Capture hf-quota
    Send-Request quota
    [void]$holder.WaitForExit(90000)
    Show-Connect
    Check-Failed '7' '이번 달 중계 한도를 다 씀'
    Stop-Capture hf-quota
    Reset-Connection '7'
    Send-Request udp-on
} finally {
    if ($holder -and -not $holder.HasExited) { Invoke-HomeVpn $HomeConfig disconnect }
    Get-NetRoute -InterfaceAlias $nic -DestinationPrefix 0.0.0.0/0, 10.0.2.3/32 -ErrorAction SilentlyContinue | Remove-NetRoute -Confirm:$false
    netsh interface ipv4 set address name="$nic" dhcp | Out-Null
    netsh interface ipv4 set dnsservers name="$nic" dhcp | Out-Null
}
"합계: 실패 $failed"
exit $failed
