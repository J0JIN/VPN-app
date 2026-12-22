# 시험용 가상 머신 안에서만 쓴다. SYSTEM 예약 작업이 부팅 때 실행한다(설치 명령은 docs/m5-results.md).
# 호스트가 읽기 전용 공유 폴더의 jobs\에 넣은 스크립트를 이름순으로 한 번씩 돌리고 결과를 결과 폴더에 남긴다.
# 재부팅을 거치는 시험도 게스트 로그인과 비밀번호 없이 이어 가려는 것이다. 실제 PC에는 두지 않는다.
$Share = '\\vboxsvr\hvshare'
$Results = '\\vboxsvr\hvresults'
$Local = 'C:\HomeVPNTest'
[Console]::OutputEncoding = [Text.Encoding]::UTF8   # homevpn의 출력은 UTF-8이다. 자식 PowerShell도 이 콘솔 설정을 물려받는다
New-Item -ItemType Directory -Force $Local | Out-Null
net use y: $Results | Out-Null   # UNC만 쓰면 부팅 직후의 접근 실패가 캐시돼 계속 닿지 않는다
while ($true) {
    foreach ($job in Get-ChildItem "$Share\jobs" -Filter *.ps1 -ErrorAction SilentlyContinue | Sort-Object Name) {
        $started = "$Local\$($job.BaseName).started"
        if (Test-Path $started) { continue }
        New-Item -ItemType File $started | Out-Null   # 재부팅하는 작업을 다시 돌리지 않는다
        $script = "$Local\$($job.Name)"
        Copy-Item $job.FullName $script -Force
        "$(Get-Date -Format o) 시작 $($job.Name) sha256=$((Get-FileHash $script).Hash)" | Out-File "$Results\runner.log" -Append -Encoding utf8
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script *>&1 | Out-File "$Results\$($job.BaseName).log" -Encoding utf8 -Width 250
        "exit=$LASTEXITCODE" | Out-File "$Results\$($job.BaseName).done" -Encoding ascii
        "$(Get-Date -Format o) 끝 $($job.Name) exit=$LASTEXITCODE" | Out-File "$Results\runner.log" -Append -Encoding utf8
        if (Test-Path "$Local\reboot") {   # 작업이 재부팅을 요청함
            Remove-Item "$Local\reboot"
            Restart-Computer -Force
            Start-Sleep 600
        }
    }
    Get-Date -Format o | Out-File "$Results\alive" -Encoding ascii
    Start-Sleep 2
}
