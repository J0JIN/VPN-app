# reach_check가 없는 옛 설정: connect는 시스템을 바꾸기 전에 거부하고, 연결 중이거나 차단된 상태에서도 status와 disconnect는 된다.
. '\\vboxsvr\hvshare\common.ps1'
$ErrorActionPreference = 'Stop'   # 판정 자체가 깨졌을 때 실패 0으로 끝나지 않게 한다
$Good = "$Data\reach.json"
$Old = "$Data\reach-old.json"
$Bad = "$Data\reach-bad.json"
$Own = "$Data\reach-own.json"
New-Config $Good "$Data\private.key"
New-Config $Old "$Data\private.key" @{ reach_check = $null }
New-Config $Bad "$Data\private.key" @{ reach_check = '192.0.2.1:9' }
Check '옛 설정에 reach_check 없음(시험이 유효함)' ((Get-Content $Old -Raw) -notmatch 'reach_check')
Invoke-HomeVpn $Good disconnect
$before = Get-NetState

'== 1. 거부'
Invoke-HomeVpn $Old connect, seoul
Check '1 종료 코드 2, 이유와 고칠 방법' ($code -eq 2 -and $output -match 'exits\.seoul\.reach_check가 없어' -and $output -match '넣고 다시 연결')
Check '1 필터 0개, 상태 파일 없음' ((Get-OwnFilterCount) -eq 0 -and -not (Test-Path "$Data\state\state.json"))
New-Config $Own "$Data\private.key" @{ reach_check = '10.66.0.1:8080' }
Invoke-HomeVpn $Own connect, seoul
Check '1 게이트웨이 자신의 주소도 거부(종료 코드 2), 필터 0개' ($code -eq 2 -and $output -match '게이트웨이나 이 기기의 주소' -and (Get-OwnFilterCount) -eq 0)
Compare-NetState '1 기준과 같음' $before
Invoke-HomeVpn $Old status, --json
Check '1 옛 설정의 status: DISCONNECTED' ($code -eq 0 -and $output -match '"DISCONNECTED"')

'== 2. 정상 연결, 연결 중 옛 설정'
$env:HOMEVPN_CONFIG = $Good
function Get-Log { "$(Get-Content "$Local\reach.txt" -Encoding utf8 -ErrorAction SilentlyContinue)" }   # 아직 비어 있어도 문자열이다
Remove-Item "$Local\reach.txt" -ErrorAction SilentlyContinue
$holder = Start-Process $Exe -ArgumentList connect, seoul -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\reach.txt"
$null = $holder.Handle
for ($i = 0; $i -lt 100 -and -not $holder.HasExited -and (Get-Log) -notmatch 'CONNECTED'; $i++) { Start-Sleep -Milliseconds 200 }
Note (Get-Log)
Check '2 전달 확인 뒤 CONNECTED' ((Get-Log) -match '(?s)전달 확인.*seoul: CONNECTED')
Check '2 HTTP가 터널로 됨' (Test-Plain).http
Invoke-HomeVpn $Old connect, seoul
Check '2 옛 설정의 connect: 거부(종료 코드 2)' ($code -eq 2 -and $output -match 'reach_check가 없어')
Invoke-HomeVpn $Old status, --json
Check '2 옛 설정의 status: 연결은 그대로 CONNECTED' ($output -match '"CONNECTED"' -and -not $holder.HasExited)
Invoke-HomeVpn $Old disconnect
Check '2 옛 설정의 disconnect: 종료 코드 0, 필터 0개' ($code -eq 0 -and $holder.WaitForExit(1000) -and (Get-OwnFilterCount) -eq 0)
Compare-NetState '2 기준과 같음' $before

'== 3. 차단된 채 옛 설정'
Invoke-HomeVpn $Bad connect, seoul
Check '3 전달 확인 실패로 BLOCKED' ($code -eq 1 -and $output -match '전달 확인 실패')
Invoke-HomeVpn $Old connect, seoul
Check '3 옛 설정의 connect: 거부(종료 코드 2), 차단은 그대로' ($code -eq 2 -and $output -match 'reach_check가 없어' -and (Get-OwnFilterCount) -eq $FiltersBlocked)
Invoke-HomeVpn $Old status, --json
Check '3 옛 설정의 status: BLOCKED, killswitch_active true' ($output -match '"BLOCKED"' -and $output -match '"killswitch_active":\s*true')
Check-Blocked '3 평문 막힘'
Invoke-HomeVpn $Old disconnect
Check '3 옛 설정의 disconnect: 종료 코드 0, 필터 0개' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
Compare-NetState '3 기준과 같음' $before
Check '3 HTTP가 다시 됨' (Test-Plain).http
"합계: 실패 $failed"
exit $failed
