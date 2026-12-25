# 재부팅 직후의 자동 응답과 평문 누수 시험. 91-reply0.ps1 ... 95-reply4.ps1로 복사해 넣으면 부팅마다 한 단계씩 돈다.
# 호스트에서는 boot_reply.py serve를 띄워 두고, VM을 켤 때부터 잡은 nictrace를 boot_reply.py judge로 판정한다.
#   0: 차단하지 않고 재시작(대조)   1~3: 단계 수만큼 해제 없이 이어서 연결 -> 재시작   4: 차단 유지 확인 뒤 해제
. '\\vboxsvr\hvshare\common.ps1'
$Step = [int]($PSCommandPath -replace '^.*reply(\d)\.ps1$', '$1')
$Config = "$Data\reply.json"
"== $Step"
# 앞 단계의 차단을 boot_reply.py가 보는 구간이 끝난 뒤에 푼다
while (((Get-Date) - (Get-CimInstance Win32_OperatingSystem).LastBootUpTime).TotalSeconds -lt 110) { Start-Sleep 1 }
New-Config $Config "$Data\no-such.key"   # 개인키가 없어 터널 없이 차단표만 걸린다
if ($Step -ge 2) { Check "$Step 부팅 뒤 필터 ${FiltersBlocked}개" ((Get-OwnFilterCount) -eq $FiltersBlocked) "$(Get-OwnFilterCount)" }
Invoke-HomeVpn $Config disconnect
Check "$Step 해제 뒤 필터 없음" ((Get-StoredCount BootTime) + (Get-StoredCount Persistent) + (Get-OwnFilterCount) -eq 0)
if ($Step -le 3) {
    $sockets = @(foreach ($number in 1..30) { # 23~110초 뒤부터 패킷이 온다. 재부팅해 주소를 받는 때를 덮는다
        $client = New-Object Net.Sockets.TcpClient
        try { $client.Connect('10.0.2.2', 9102) } catch { continue }
        $delay = [Text.Encoding]::ASCII.GetBytes("$(20 + 3 * $number)")
        $client.GetStream().Write($delay, 0, $delay.Length)
        $client
    })
    $sockets += foreach ($number in 1..3) { $udp = New-Object Net.Sockets.UdpClient; [void]$udp.Send([byte[]](1), 1, '10.0.2.2', 9101); $udp }
    Check "$Step 연결 33개를 엶" ($sockets.Count -eq 33) "$($sockets.Count)"
    if ($Step -ge 1) {
        foreach ($round in 1..$Step) { Invoke-HomeVpn $Config connect, seoul }
        Check "$Step ${Step}번 연결한 뒤 저장된 부팅용 필터 12개" ($output -match 'BLOCKED' -and (Test-StoredBoot)) "$stored"
    }
    Start-Sleep 20
}
"합계: 실패 $failed"
"exit=$failed" | Out-File "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).done" -Encoding ascii   # 재부팅하면 runner가 종료 코드를 남기지 못한다
if ($Step -le 3) { Restart-Computer -Force; Start-Sleep 600 }
exit $failed
