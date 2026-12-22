# 차단한 채 부팅한 뒤 disconnect하면 빠져 있는 IPv6가 어댑터를 껐다 켜면 돌아오는지. jobs에 50-ipv6-0.ps1 ~ 53-ipv6-3.ps1로 넣는다(짝수: 차단하고 재시작, 홀수: 확인).
. '\\vboxsvr\hvshare\common.ps1'
$Step = [int]($PSCommandPath -replace '^.*ipv6-(\d)\.ps1$', '$1')
$Config = "$Data\ipv6.json"
$Saved = "$Local\net-before-ipv6.txt"
"== $Step"
if ($Step % 2 -eq 0) {
    Wait-Advertisement
    Get-NetState | Out-File $Saved -Encoding utf8
    New-Config $Config "$Data\no-such.key"   # 개인키가 없어 차단표만 걸린다
    Invoke-HomeVpn $Config connect, seoul
    Check "$Step 차단됨" ($code -eq 1 -and $output -match 'BLOCKED')
} else {
    Invoke-HomeVpn $Config disconnect
    $before = Get-Content $Saved -Encoding utf8
    Compare-NetState "$Step IPv6 말고는 기준과 같음" $before
    $missing = @(Get-NetDifference $before | Where-Object { Test-Advertised $_ }).Count
    Check "$Step 껐다 켜기 전에 IPv6가 빠져 있음(시험이 유효함)" ($missing -gt 0) "$missing"
    Start-Sleep 15
    Check "$Step 15초를 기다려도 그대로임" (@(Get-NetDifference $before).Count -gt 0)
    Get-NetAdapter -Physical | Where-Object Status -EQ Up | Restart-NetAdapter
    Wait-SameNetState "$Step 어댑터를 껐다 켜면 IPv6까지 기준과 같음" $before 60
}
"합계: 실패 $failed"
"exit=$failed" | Out-File "$Results\$([IO.Path]::GetFileNameWithoutExtension($PSCommandPath)).done" -Encoding ascii
if ($Step % 2 -eq 0) { Restart-Computer -Force; Start-Sleep 600 }
exit $failed
