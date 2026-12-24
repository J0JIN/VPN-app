# 집 출구 시험 1: 연결, 단계별 허용, 해제, 실패. 결과의 캡처는 호스트의 judge_capture.py --allow로 판정한다.
. '\\vboxsvr\hvshare\home-common.ps1'
Remove-Item "$Results\ha-*.pcapng" -ErrorAction SilentlyContinue
New-HomeConfig $HomeConfig
Invoke-HomeVpn $HomeConfig disconnect
Wait-Advertisement
$before = Get-NetState
$before | Set-Content "$Local\net-before-home.txt" -Encoding utf8

'== 1. 연결'
Start-Connect
Wait-Log '차단표 적용'
Start-Capture ha-connecting
Wait-Connect
Check '1 CONNECTED' ($log -match 'home: CONNECTED')
Stop-Capture ha-connecting
Check-Connected '1'
$permits = Get-OutsidePermits
Check '1 바깥 허용은 제어 서버와 고른 상대' ("$permits" -eq 'home TCP home UDP' -and (Get-TunnelPermitCount) -eq 1 -and (Get-OwnFilterCount) -eq $FiltersHomeConnected) "$permits, 필터 $(Get-OwnFilterCount)"
Start-Capture ha-connected   # 상대를 고른 뒤. 복구할 때만 부르는 제어 서버, 그리고 STUN, 고르지 않은 후보로 가면 누수다
$plain = Test-Plain
Check '1 HTTP, DNS, ping은 터널로 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
Clear-DnsClientCache
$resolved = try { (Resolve-DnsName -Name example.com -Type A -DnsOnly -ErrorAction Stop | Select-Object -First 1).IPAddress } catch { '-' }
Check '1 기본 리졸버가 집 쪽 DNS로 이름 풀이' ($resolved -eq '192.0.2.80') $resolved
$seen = "$(& curl.exe -4 -s -m 5 http://1.1.1.1/)".Trim()
Check '1 바깥 서버가 본 출발지가 집의 송신 IP' ($seen -eq $HomeAddress) $seen
Start-Sleep 12
Check-Connected '1 12초 뒤에도'
Stop-Capture ha-connected
Invoke-HomeVpn $HomeConfig connect, home
Check '1 두 번째 connect 거부(종료 코드 2)' ($code -eq 2 -and $output -match '다른 homevpn이 연결 중')
Check-Connected '1 거부 뒤에도'
Reset-Connection '1'
Check '1 disconnect 뒤 connect 종료 코드 0' ($holder.ExitCode -eq 0) "$($holder.ExitCode)"

'== 2. 제어 서버에 닿지 않음'
New-HomeConfig "$Data\home-bad.json" @{ control_server = '10.0.2.2:8444' }
Start-Connect "$Data\home-bad.json"
Wait-Log '차단표 적용'
Start-Capture ha-no-control
Wait-Connect
Check-Failed '2' '제어 서버 통신 실패'
Stop-Capture ha-no-control
Reset-Connection '2'

'== 3. 상대 UDP가 막힘'
Send-Request udp-off
Start-Connect -Options '--path', 'direct'
Wait-Log '차단표 적용'
Start-Capture ha-no-udp
Wait-Log '후보 교환'
$permits = Get-OutsidePermits
Check '3 연결성 검사 중 허용은 제어 서버, 후보, STUN' ("$permits" -eq 'home candidates home TCP home UDP' -and (Get-TunnelPermitCount) -eq 0) "$permits"
Wait-Connect
Check-Failed '3' '시간 초과|연결성 검사 실패'
Stop-Capture ha-no-udp
Send-Request udp-on
Reset-Connection '3'

'== 4. 공개키가 설정과 다름'
New-HomeConfig "$Data\home-bad.json" @{ public_key = [Convert]::ToBase64String([byte[]](1..32)) }
Start-Connect "$Data\home-bad.json"
Wait-Connect
Check-Failed '4' '공개키가 설정의 public_key와 다름'
Reset-Connection '4'

'== 5. 전달 확인 실패'
New-HomeConfig "$Data\home-bad.json" @{ reach_check = '192.0.2.1:9' }
Start-Connect "$Data\home-bad.json"
Wait-Connect
Check-Failed '5' '전달 확인 실패'
Reset-Connection '5'

'== 6. 연결 도중 disconnect'
Send-Request udp-off
Start-Connect -Options '--path', 'direct'
Wait-Log '후보 교환'
Reset-Connection '6'
Check '6 connect가 CONNECTED를 쓰지 않음' ((Get-ConnectLog) -notmatch '(?<!DIS)CONNECTED')
Send-Request udp-on

'== 7. 서울 출구의 영구 허용이 집 모드로 넘어오지 않음'
New-Config "$Data\w3bad.json" "$Data\private.key" @{ public_key = [Convert]::ToBase64String([byte[]](1..32)) }
Start-Connect "$Data\w3bad.json" seoul
Wait-Connect
Check '7 서울 실패 뒤 게이트웨이 허용이 남음(시험이 유효함)' ("$(Get-OutsidePermits)" -eq 'WireGuard to gateway')
Invoke-HomeVpn $HomeConfig connect, home
Check '7 출구를 바꾸는 connect는 거부, 차단 유지' ($code -eq 2 -and $output -match '먼저 homevpn disconnect' -and (Get-OwnFilterCount) -eq $FiltersBlocked)
Remove-Item "$Data\state\state.json"   # 상태 파일만 사라진 경우
Start-Connect
Wait-Connect
Check '7 연결되고 게이트웨이 허용은 없음' ($log -match 'home: CONNECTED' -and "$(Get-OutsidePermits)" -eq 'home TCP home UDP') "$(Get-OutsidePermits)"
Reset-Connection '7'
"합계: 실패 $failed"
exit $failed
