# 서비스 시험(svc-*.ps1)이 함께 쓰는 함수. 시험용 가상 머신 안에서만 쓴다.
. '\\vboxsvr\hvshare\home-common.ps1'
# 설치가 실패한 채 돌면 옛 빌드의 결과를 새 빌드의 것으로 적게 된다
if ((Get-FileHash $Exe).Hash -ne (Get-FileHash "$Share\bin\homevpn.exe").Hash) { throw '설치된 실행 파일이 공유 폴더의 빌드와 다름. 시험할 수 없어 멈춤' }   # 여기서 exit하면 이 파일만 끝나고 시험은 이어진다
$Pipe = 'HomeVPN'
$ServiceConfig = "$Data\config.json"   # 서비스는 기본 위치의 설정만 읽는다
$HomeConfig = $ServiceConfig
Add-Type -Namespace N -Name P -MemberDefinition '[DllImport("ntdll")] public static extern int NtSuspendProcess(IntPtr p);'

# 파이프에 한 줄을 보내고 한 줄을 받는다. 화면이 쓸 권한만 달라고 한다(PipeAccessRights.ReadWrite = 0x2019b, SYNCHRONIZE)
$AskText = @'
function Ask([string]$Request) {
    $rights = [IO.Pipes.PipeAccessRights]::ReadWrite -bor [IO.Pipes.PipeAccessRights]::Synchronize
    $client = New-Object IO.Pipes.NamedPipeClientStream('.', 'HomeVPN', $rights, [IO.Pipes.PipeOptions]::None, [Security.Principal.TokenImpersonationLevel]::Anonymous, [IO.HandleInheritability]::None)
    try {
        $client.Connect(5000)
        $bytes = [Text.Encoding]::UTF8.GetBytes("$Request`n")
        $client.Write($bytes, 0, $bytes.Length)
        $global:SentAt = [Diagnostics.Stopwatch]::GetTimestamp()   # 부팅 뒤의 값이라 다른 프로세스의 것과 견줄 수 있다
        (New-Object IO.StreamReader($client, [Text.Encoding]::UTF8)).ReadLine()
    } catch { "예외 $($_.Exception.GetBaseException().GetType().Name)" } finally { $client.Dispose() }
}
'@
. ([scriptblock]::Create($AskText))

function New-Password { # 게스트 밖으로 나가지 않고 기록하지도 않는다
    $random = New-Object byte[] 24
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($random)
    [Convert]::ToBase64String($random) + 'aA1!'
}
function Get-TestUser { # 정한 사용자 역할의 일회용 계정. 실제 계정처럼 관리자 그룹에 넣고 일반 권한(제한된 토큰)으로만 쓴다
    if (-not (Get-LocalUser hv-user -ErrorAction SilentlyContinue)) {
        New-LocalUser hv-user -Password (ConvertTo-SecureString (New-Password) -AsPlainText -Force) | Out-Null
        Add-LocalGroupMember -SID 'S-1-5-32-544' -Member hv-user
    }
    (Get-LocalUser hv-user).SID.Value
}
function Remove-TestUser { Remove-LocalUser hv-user -ErrorAction SilentlyContinue }
$UserSid = Get-TestUser
function Hide([string]$Text) { $Text.Replace($UserSid, '<사용자>') }

# 예약 작업으로 띄우면 관리자 그룹의 계정은 승격된 채 돈다. 화면처럼 제한된 토큰이 되도록 대화형 로그온의 토큰으로 띄운다
Add-Type -TypeDefinition @'
using System; using System.ComponentModel; using System.Runtime.InteropServices;
public static class AsUser {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Startup { public int cb; public string reserved, desktop, title; public int x, y, w, h, cx, cy, fill, flags; public short show, reserved2; public IntPtr reserved3, stdin, stdout, stderr; }
    [StructLayout(LayoutKind.Sequential)] struct Info { public IntPtr process, thread; public int pid, tid; }
    [DllImport("advapi32", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool LogonUser(string user, string domain, string password, int type, int provider, out IntPtr token);
    [DllImport("advapi32", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcessAsUser(IntPtr token, string program, string command, IntPtr pa, IntPtr ta, bool inherit, int flags, IntPtr environment, string directory, ref Startup startup, out Info info);
    public static int Start(string user, string domain, string password, int type, string command) {
        IntPtr token; Info info; Startup startup = new Startup(); startup.cb = Marshal.SizeOf(startup); startup.desktop = "";
        if (!LogonUser(user, domain, password, type, 0, out token)) throw new Win32Exception();
        if (!CreateProcessAsUser(token, null, command, IntPtr.Zero, IntPtr.Zero, false, 0x08000000, IntPtr.Zero, "C:\\", ref startup, out info)) throw new Win32Exception();
        return info.pid;
    }
}
'@
# 다른 계정의 일반 권한으로 스크립트를 돌리는 대리인
$agents = @{}
function Start-Agent([string]$Name) { # user: 정한 사용자, other: LOCAL SERVICE
    $folder = "C:\Users\Public\hvsvc-$Name"
    Remove-Item -Recurse -Force $folder -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $folder | Out-Null
    & icacls.exe $folder /grant '*S-1-1-0:(OI)(CI)F' | Out-Null
    ($AskText + @"

while (`$true) {
    if (Test-Path '$folder\request.ps1') {
        `$result = try { & '$folder\request.ps1' *>&1 | Out-String } catch { "예외 `$_" }
        Remove-Item '$folder\request.ps1'
        [IO.File]::WriteAllText('$folder\answer.tmp', "`$result".Trim())
        Move-Item '$folder\answer.tmp' '$folder\answer.txt'
    }
    Start-Sleep -Milliseconds 30
}
"@) | Set-Content "$folder\agent.ps1" -Encoding utf8
    $command = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File $folder\agent.ps1"
    $script:agents[$Name] = if ($Name -eq 'user') {
        $password = New-Password
        Set-LocalUser hv-user -Password (ConvertTo-SecureString $password -AsPlainText -Force)
        [AsUser]::Start('hv-user', $env:COMPUTERNAME, $password, 2, $command)   # 2: 대화형
    } else { [AsUser]::Start('LOCAL SERVICE', 'NT AUTHORITY', $null, 5, $command) }   # 5: 서비스
}
function Stop-Agent([string]$Name) {
    Stop-Process -Id $agents[$Name] -Force -ErrorAction SilentlyContinue
    Start-Sleep 1
    Remove-Item -Recurse -Force "C:\Users\Public\hvsvc-$Name" -ErrorAction SilentlyContinue
}
function Send-Agent([string]$Name, [string]$Script) {
    $folder = "C:\Users\Public\hvsvc-$Name"
    Remove-Item "$folder\answer.txt" -ErrorAction SilentlyContinue
    $Script | Set-Content "$folder\request.tmp" -Encoding utf8
    Move-Item "$folder\request.tmp" "$folder\request.ps1" -Force
}
function Receive-Agent([string]$Name, [int]$Seconds = 60) {
    $file = "C:\Users\Public\hvsvc-$Name\answer.txt"
    $script:answer = '답 없음'
    for ($i = 0; $i -lt $Seconds * 20; $i++) { # 막 생긴 파일은 다른 프로그램이 잠깐 열고 있을 수 있다
        try { $script:answer = [IO.File]::ReadAllText($file); break } catch [IO.IOException] { Start-Sleep -Milliseconds 50 }
    }
    Write-Host (Note (Hide "    ${Name}: $answer"))
    $answer
}
function Invoke-Agent([string]$Name, [string]$Script, [int]$Seconds = 60) { Send-Agent $Name $Script; Receive-Agent $Name $Seconds }
function Request([string]$Json) { "Ask '$Json'" }
function Connect-Text([string]$Exit) { Request "{`"command`":`"connect`",`"exit`":`"$Exit`"}" }
function Disconnect-Text([string]$Seen) { Request "{`"command`":`"disconnect`",`"seen`":`"$Seen`"}" }
function Get-PipeStatus { $text = Ask '{"command":"status"}'; if ($text -like '예외*') { [pscustomobject]@{ error = $text } } else { $text | ConvertFrom-Json } }
function Get-ServicePid { (Get-CimInstance Win32_Service -Filter "Name='HomeVPN'").ProcessId }
function Get-ConnectProcess { @(Get-CimInstance Win32_Process -Filter "Name='homevpn.exe'" | Where-Object CommandLine -Match ' connect ') }
function Wait-Recovery { # 응답이 끊긴 집 연결은 15초 동안 스스로 복구하기를 기다린다. 그동안의 다시 연결은 busy다
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ((Get-PipeStatus).status.awaiting_recovery -and $watch.Elapsed.TotalSeconds -lt 30) { Start-Sleep -Milliseconds 200 }
    $script:recovery = [math]::Round($watch.Elapsed.TotalSeconds, 1)
}
function Get-StatusText($Status) { if ($Status.pending) { "pending:$($Status.pending.command)" } elseif ($Status.status) { "$($Status.status.state)/$($Status.status.killswitch_active)" } else { "오류:$($Status.error)" } }
function Wait-PipeState([string]$State, [int]$Seconds = 40) { # 그동안 본 것을 $script:seen에, 조회를 시작한 때와 함께 $script:polls에 모은다
    $script:seen = New-Object Collections.Generic.List[string]
    $script:polls = New-Object Collections.Generic.List[object]
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        $begun = [Diagnostics.Stopwatch]::GetTimestamp()
        $status = Get-PipeStatus
        $text = Get-StatusText $status
        $polls.Add([pscustomobject]@{ begun = $begun; text = $text })
        if (-not $seen.Count -or $seen[$seen.Count - 1] -ne $text) { $seen.Add($text) }
        if ($status.status.state -eq $State) { break }
        Start-Sleep -Milliseconds 100
    } while ($watch.Elapsed.TotalSeconds -lt $Seconds)
    "    화면이 볼 상태($([math]::Round($watch.Elapsed.TotalSeconds, 1))초): $($seen -join ' > ')"
}
