# 집 출구 시험 5: 집 중계(auto, relay). 중계 서버는 10.0.2.2:3479, 직접 경로는 10.0.2.2:40000이다.
# 캡처 판정: judge_capture.py는 중계(TURN)에 싸인 WireGuard를 알아보지 못한다. 중계 경로의 캡처에는 --tunnel을 주지 않고, 터널로 흘렀는지는 status의 경로와 송신 IP로 본다.
. '\\vboxsvr\hvshare\home-common.ps1'
Remove-Item "$Results\he-*.pcapng" -ErrorAction SilentlyContinue
New-HomeConfig $HomeConfig
Invoke-HomeVpn $HomeConfig disconnect
Wait-Advertisement
$before = Get-NetState
function Check-Path([string]$Name, [string]$Path) {
    Wait-Connect
    Check "$Name CONNECTED, 경로 $Path" ($log -match "home: CONNECTED \(경로 $Path\)") "${seconds}초"
    Check-Connected $Name
    Check "$Name 바깥 허용은 제어 서버와 상대 하나" ("$(Get-OutsidePermits)" -eq 'home TCP home UDP') "$(Get-OutsidePermits)"
    $seen = "$(& curl.exe -4 -s -m 5 http://1.1.1.1/)".Trim()
    Check "$Name 바깥 서버가 본 출발지가 집의 송신 IP" ($seen -eq $HomeAddress) $seen
}

'== 1. auto, 직접 가능'
Start-Connect
Check-Path '1' direct
Reset-Connection '1'

'== 2. auto, 직접 차단'
Send-Request udp-off
Start-Connect
Wait-Log '후보 교환'
$permits = Get-OutsidePermits
Check '2 연결성 검사 중 허용은 제어 서버, 후보, STUN, 중계 서버' ("$permits" -eq 'home candidates home TCP home UDP home UDP') "$permits"
Check-Path '2' relay
Start-Capture he-relayed     # 중계 서버(10.0.2.2:3479) 말고 나가면 누수다
Start-Sleep 12
Check-Connected '2 12초 뒤에도'
Stop-Capture he-relayed
Reset-Connection '2'
Send-Request udp-on

'== 3. relay, 직접 가능'
Start-Connect -Options '--path', 'relay'
Wait-Log '차단표 적용'
Start-Capture he-forced      # 직접 경로(10.0.2.2:40000)로 가면 안 된다
Check-Path '3' relay
Stop-Capture he-forced
Reset-Connection '3'

'== 4. relay, 중계 차단'
Send-Request relay-off
Start-Connect -Options '--path', 'relay'
Wait-Log '차단표 적용'
Start-Capture he-no-relay
Wait-Connect
Check-Failed '4' '중계 할당 실패'
Stop-Capture he-no-relay
Reset-Connection '4'

'== 5. auto, 둘 다 차단'
Send-Request udp-off
Start-Connect
Wait-Connect
Check-Failed '5' '중계 없음'
Reset-Connection '5'
Send-Request udp-on
Send-Request relay-on
"합계: 실패 $failed"
exit $failed
