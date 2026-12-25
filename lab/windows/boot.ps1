# 부팅 구간의 누수 시험. runner의 jobs에 71-boot0.ps1 ... 78-boot7.ps1로 복사해 넣으면 부팅마다 한 단계씩 돈다.
# 호스트는 VM이 꺼질 때마다 새 nictrace 파일로 다시 켠다. 판정은 judge_capture.py로 한다.
#   0: 이전 빌드로 차단 -> 재시작   1: 대조 확인, 새 빌드로 차단 -> 종료   2~5: 차단 유지 확인, 해제 없이 다시 연결 -> 재시작, 종료를 번갈아
#   6: 확인 뒤 disconnect -> 재시작   7: 처음과 같은지, 복구 스크립트가 부팅용 필터도 지우는지
. '\\vboxsvr\hvshare\common.ps1'
$Step = [int]($PSCommandPath -replace '^.*boot(\d)\.ps1$', '$1')
$Config = "$Data\boot.json"
$Policy = 'HKLM:\SYSTEM\CurrentControlSet\Services\BFE\Parameters\Policy'

function Get-StoredCount([string]$Kind) { # BFE가 저장한 필터 가운데 앱의 키를 가진 것
    @((Get-Item "$Policy\$Kind\Filter" -ErrorAction SilentlyContinue).Property | Where-Object { $_ -match '020139e2-3929-4d04-8da8-dbe574433c' }).Count
}
function Test-StoredBoot { # 12개가 한 벌로 저장됐는지. 레지스트리는 늦게 바뀔 수 있어 기다렸다가 본다
    Start-Sleep 5
    $script:stored = @((Get-Item "$Policy\BootTime\Filter" -ErrorAction SilentlyContinue).Property | ForEach-Object { if ($_ -match '020139e2-3929-4d04-8da8-dbe574433c(..)') { $Matches[1] } } | Sort-Object)
    "$stored" -in '20 21 22 23 24 25 26 27 28 29 2a 2b', '2c 2d 2e 2f 30 31 32 33 34 35 36 37'
}
function Show-Filters { "  필터: 조회 $(Get-OwnFilterCount), 저장된 영구 $(Get-StoredCount Persistent), 저장된 부팅용 $(Get-StoredCount BootTime)" }
function Send-Marker { # 호스트 캡처의 시각과 게스트 시각을 맞추는 표시(UTC 100ns 단위)
    $udp = New-Object Net.Sockets.UdpClient
    1..3 | ForEach-Object { [void]$udp.Send([BitConverter]::GetBytes([DateTime]::UtcNow.Ticks), 8, '1.1.1.1', 9); Start-Sleep -Milliseconds 50 }
}
function Show-Boot {
    $bfe = (Get-CimInstance Win32_Service -Filter "Name='BFE'").ProcessId
    "  부팅 $((Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToString('HH:mm:ss.fff')), BFE 프로세스 시작 $((Get-Process -Id $bfe).StartTime.ToString('HH:mm:ss.fff')), 지금 $((Get-Date).ToString('HH:mm:ss.fff'))"
    "  주소: $((Get-NetIPAddress -AddressFamily IPv4 | Where-Object InterfaceAlias -NE 'Loopback Pseudo-Interface 1' | ForEach-Object { "$($_.IPAddress) $($_.PrefixOrigin)" }) -join ', ')"
}
function Set-Block { # 개인키가 없어 터널 없이 차단표만 걸린다
    New-Config $Config "$Data\no-such.key"
    Invoke-HomeVpn $Config connect, seoul
    Check "$Step 차단됨" ($code -eq 1 -and $output -match 'BLOCKED')
}
"== $Step"
Show-Boot
Show-Filters
if ($Step -ge 1 -and $Step -le 6) {
    Invoke-HomeVpn $Config status, --json
    Check "$Step 부팅 뒤 killswitch_active true" ($output -match '"killswitch_active":\s*true')
    Check-Blocked "$Step 부팅 뒤 평문 막힘"
    Check "$Step 차단 중에도 DHCP로 주소를 받음" (@(Get-NetIPAddress -AddressFamily IPv4 -PrefixOrigin Dhcp -ErrorAction SilentlyContinue).Count -eq 1)
}
switch ($Step) {
    0 { Set-Block; Show-Filters }
    1 {
        Invoke-HomeVpn $Config disconnect
        Send-Marker
        Copy-Item "$Share\bin\homevpn.exe" $Exe -Force
        Set-Block
        Show-Filters
    }
    { $_ -in 2..5 } { # 해제하지 않고 다시 건다. 같은 키로 다시 넣으면 저장된 부팅용 필터가 사라져 다음 부팅 초기에 샌다
        foreach ($round in 1..($Step - 1)) { Set-Block }
        Check "$Step 다시 $($Step - 1)번 연결한 뒤 저장된 부팅용 필터 12개" (Test-StoredBoot) "$stored"
    }
    6 {
        Check '6 disconnect 전에는 부팅용 필터가 저장돼 있음' (Test-StoredBoot) "$stored"
        Invoke-HomeVpn $Config disconnect
        Send-Marker
        Show-Filters
        Check '6 disconnect 뒤 저장된 필터 없음(부팅용 포함)' ((Get-StoredCount BootTime) + (Get-StoredCount Persistent) + (Get-OwnFilterCount) -eq 0)
    }
    7 {
        $plain = Test-Plain
        Check '7 HTTP, DNS, ping이 됨' ($plain.http -and $plain.dns -and $plain.ping) (Format-Plain $plain)
        Check '7 필터 없음' ((Get-StoredCount BootTime) + (Get-StoredCount Persistent) + (Get-OwnFilterCount) -eq 0)
        Set-Block
        Check '7 부팅용 필터가 저장됨' (Test-StoredBoot) "$stored"
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$Share\windows-unblock.ps1" -StateDir "$Data\state" 2>&1 | ForEach-Object { "    $_" }
        Check '7 복구 스크립트 뒤 필터 없음(부팅용 포함)' ((Get-StoredCount BootTime) + (Get-StoredCount Persistent) + (Get-OwnFilterCount) -eq 0)
    }
}
"합계: 실패 $failed"
"exit=$failed" | Out-File "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).done" -Encoding ascii   # 재부팅하면 runner가 종료 코드를 남기지 못한다
if ($Step -in 0, 2, 4, 6) { Restart-Computer -Force; Start-Sleep 600 }
if ($Step -in 1, 3, 5) { Stop-Computer -Force; Start-Sleep 600 }
exit $failed
