# 같은 ID의 WireGuard 어댑터가 살아 있으면 지우지 않고 연결을 거부하는지, 그때 차단이 유지되는지. 시험용 가상 머신 안에서만 쓴다.
param([string]$Config = 'C:\ProgramData\HomeVPN\config.json', [string]$Program = 'C:\Program Files\HomeVPN\homevpn.exe', [switch]$Hold)
$guid = '189dd6bb-52a1-4bd9-b013-efa1e822bab4'   # client/src/platform/windows/mod.rs의 ADAPTER_GUID
if ($Hold) { # 다른 프로세스가 쥔 어댑터
    Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class Hold {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr LoadLibraryW(string path);
    [DllImport("wireguard.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr WireGuardCreateAdapter(string name, string type, ref Guid guid);
}
'@
    [void][Hold]::LoadLibraryW((Join-Path (Split-Path $Program) 'wireguard.dll'))
    $id = [Guid]$guid
    if ([Hold]::WireGuardCreateAdapter('HeldElsewhere', 'HeldElsewhere', [ref]$id) -eq [IntPtr]::Zero) { exit 1 }
    Start-Sleep 600
    exit
}
. '\\vboxsvr\hvshare\common.ps1'
$Exe = $Program
function Get-Held { @(Get-NetAdapter -Name HeldElsewhere -ErrorAction SilentlyContinue).Count }
Invoke-HomeVpn $Config disconnect
$holder = Start-Process powershell.exe "-NoProfile -ExecutionPolicy Bypass -File $PSCommandPath -Hold -Program `"$Program`"" -WindowStyle Hidden -PassThru
for ($i = 0; $i -lt 60 -and -not (Get-Held); $i++) { Start-Sleep -Milliseconds 500 }
Check '다른 프로세스가 쥔 어댑터가 있음(시험이 유효함)' ((Get-Held) -eq 1)
Check '연결하기 전에는 인터넷이 됨(시험이 유효함)' (Test-Http)
Invoke-HomeVpn $Config connect, seoul
Check '연결을 거부함' ($code -eq 1 -and $output -match '아직 남아 있음') "코드 $code"
Check '살아 있는 어댑터를 지우지 않음' ((Get-Held) -eq 1 -and -not $holder.HasExited)
Invoke-HomeVpn $Config status, --json
$status = $output | ConvertFrom-Json
Check '거부한 뒤 BLOCKED, 차단 유지' ($status.state -eq 'BLOCKED' -and $status.killswitch_active -and (Get-OwnFilterCount) -eq $FiltersBlocked -and -not (Test-Http)) "$($status.state), 필터 $(Get-OwnFilterCount)"

# 쥔 프로세스가 끝난 직후에는 장치가 내려가기를 기다렸다가, 남은 등록을 지우고 연결한다
$device = "SWD\WIREGUARD\{$guid}"
function Get-Registered { Get-PnpDevice -InstanceId $device -ErrorAction SilentlyContinue }
function Get-FirstInstall { (Get-PnpDeviceProperty -InstanceId $device -KeyName DEVPKEY_Device_FirstInstallDate).Data }
$profiles = @(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\NetworkList\Profiles').Count
$installed = Get-FirstInstall
$ended = Get-Date
Stop-Process -Id $holder.Id -Force
$env:HOMEVPN_CONFIG = $Config
$connect = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\stale.txt"
function Wait-Connected {
    for ($i = 0; $i -lt 60 -and -not $connect.HasExited; $i++) {
        Start-Sleep -Milliseconds 500
        if ((& $Exe status --json 2>$null | Out-String | ConvertFrom-Json).state -eq 'CONNECTED') { break }
    }
}
Wait-Connected
Invoke-HomeVpn $Config status
Check '쥔 프로세스가 끝나자 다시 연결됨' ($output -match '^CONNECTED') (Get-Content "$Local\stale.txt" -Tail 1 -Encoding utf8)
Check '남은 등록을 지우고 새로 만듦' ($installed -lt $ended -and (Get-FirstInstall) -gt $ended) "앞 등록 $installed, 지금 $(Get-FirstInstall)"
Check '어댑터 이름은 HomeVPN 하나' (@(Get-NetAdapter -IncludeHidden | Where-Object InterfaceDescription -Match 'WireGuard|HomeVPN|HeldElsewhere').Name -join ',' -eq 'HomeVPN') (@(Get-NetAdapter -IncludeHidden | Where-Object InterfaceDescription -Match 'WireGuard|HomeVPN|HeldElsewhere').Name -join ',')
"    네트워크 프로필 $profiles -> $(@(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\NetworkList\Profiles').Count)"

# 재부팅 뒤처럼 장치가 이미 내려가 있고 등록만 남은 경우
Stop-Process -Id $connect.Id -Force
for ($i = 0; $i -lt 60 -and (Get-Registered).Present; $i++) { Start-Sleep -Milliseconds 500 }
Check '등록만 남음(시험이 유효함)' (@(Get-Registered).Count -eq 1 -and -not (Get-Registered).Present)
$ended = Get-Date
$connect = Start-Process $Exe 'connect seoul' -PassThru -WindowStyle Hidden -RedirectStandardError "$Local\stale.txt"
Wait-Connected
Check '등록만 남은 뒤 다시 연결됨, 등록은 새것' ((Get-FirstInstall) -gt $ended -and (& $Exe status 2>$null) -match '^CONNECTED')
Invoke-HomeVpn $Config disconnect
Check '해제 뒤 필터가 남지 않음' ($code -eq 0 -and (Get-OwnFilterCount) -eq 0)
"합계: 실패 $failed"
exit $failed
