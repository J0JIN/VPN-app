# homevpn 없이 HomeVPN의 WFP 차단표를 지운다. 먼저 `homevpn disconnect`를 시도하고, 안 될 때만 관리자 PowerShell에서 실행한다.
#   powershell -ExecutionPolicy Bypass -File scripts\windows-unblock.ps1 [-StateDir <설정의 state_dir>]
# 돌고 있는 homevpn을 먼저 끝낸다. 남겨 두면 차단 없이 연결만 남는다.
# 드라이버를 붙들고 있는 homevpn(hold-driver)은 끝내지 않는다. 끝내면 드라이버가 내려가면서 Windows가 멈출 수 있다. 차단에는 관여하지 않는다.
# 드라이버를 붙들고 있는 어댑터(HomeVPN Keep)가 없는데 연결 프로세스가 있으면 아무것도 하지 않고 멈춘다. 끝내면 역시 드라이버가 내려간다.
# 이때는 Windows를 다시 시작한 뒤 다시 실행한다. 다시 시작하면 연결 프로세스가 없다.
# 지우는 것: homevpn이 만든 필터(키 고정), sublayer, provider. 다른 프로그램의 필터는 건드리지 않는다.
# 키는 client/src/platform/windows/wfp.rs와 같아야 한다(그 파일의 테스트가 확인한다).
# StateDir을 주면 상태 파일도 지운다. 주지 않으면 다음 homevpn disconnect가 지운다.
param([string]$StateDir)
$ErrorActionPreference = 'Stop'

$Provider = [Guid]'a78bd86e-cbaa-464d-93f5-5cf6dbafd2fc'
$SubLayer = [Guid]'2b8bd9e1-d16d-4636-a0f6-b6087a93ff8a'
$FilterKeyPrefix = '020139e2-3929-4d04-8da8-dbe574433c'
$MaxFilters = 64
$KeptAdapter = 'SWD\WIREGUARD\{5C0E3F0A-6D7B-4C1E-9A52-3B8F1D2E7C64}'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class HomeVpnWfp {
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmEngineOpen0(IntPtr serverName, uint authnService, IntPtr authIdentity, IntPtr session, out IntPtr engine);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmEngineClose0(IntPtr engine);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmTransactionBegin0(IntPtr engine, uint flags);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmTransactionCommit0(IntPtr engine);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmTransactionAbort0(IntPtr engine);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmFilterDeleteByKey0(IntPtr engine, ref Guid key);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmSubLayerDeleteByKey0(IntPtr engine, ref Guid key);
    [DllImport("fwpuclnt.dll")] public static extern uint FwpmProviderDeleteByKey0(IntPtr engine, ref Guid key);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode)] public static extern uint RegOpenKeyExW(IntPtr key, string path, uint options, uint access, out IntPtr opened);
    [DllImport("advapi32.dll")] public static extern uint RegFlushKey(IntPtr key);
    [DllImport("advapi32.dll")] public static extern uint RegCloseKey(IntPtr key);
}
'@

function Assert-Code([string]$Call, [uint32]$Code, [uint32]$Missing = 0) {
    if ($Code -ne 0 -and $Code -ne $Missing) {
        if ($Code -eq 5) { throw "$Call 실패: 관리자 권한 필요" }
        throw ('{0} 실패: 0x{1:X8}' -f $Call, $Code)
    }
}

# 관리자만 바꿀 수 있는 파일이면 아무것도 돌려주지 않고, 아니면 까닭을 돌려준다. client/src/platform/windows/service/access.rs와 같은 규칙이다(그 파일의 테스트가 계정과 권한의 값을 견준다)
function Get-Distrust([string]$Path) {
    $admins = 'S-1-5-18', 'S-1-5-32-544', 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
    $sid = [Security.Principal.SecurityIdentifier]
    $systemRoot = [IO.Path]::GetPathRoot([Environment]::SystemDirectory)   # 이 최상위만 뺀다. 환경 변수로 정하지 않는다
    for ($place = $Path; $place -and ($place -eq $Path -or $place -ne $systemRoot); $place = Split-Path $place) {
        if ((Get-Item -LiteralPath $place -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { return "${place}: 다른 곳을 가리키는 링크" }
        $acl = Get-Acl -LiteralPath $place
        $owner = $acl.GetOwner($sid).Value
        if ($owner -notin $admins) { return "${place}: 소유자가 $owner" }
        $upper = $place -ne $Path
        # 위쪽 폴더는 아래를 바꿔치기할 수 있는지만 본다. 드라이브 최상위는 DELETE를 뺀다
        $forbidden = if (-not $upper) { 0x500D0156 } elseif ($place -match '^[a-z]:\\$') { 0x100C0040 } else { 0x100D0040 }
        foreach ($rule in $acl.GetAccessRules($true, $true, $sid)) {
            if ($rule.AccessControlType -ne 'Allow' -or $rule.IdentityReference.Value -in ($admins + 'S-1-3-0')) { continue }
            if ($upper -and ($rule.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly)) { continue }
            if ([int]$rule.FileSystemRights -band $forbidden) { return "${place}: $($rule.IdentityReference.Value)가 바꿀 수 있음" }
        }
    }
}

$processes = @(Get-Process homevpn -ErrorAction SilentlyContinue)
$commandLines = @{}
try { Get-CimInstance Win32_Process -Filter "Name='homevpn.exe'" -OperationTimeoutSec 10 | ForEach-Object { $commandLines[[int]$_.ProcessId] = $_.CommandLine } } catch { }   # 못 읽은 것은 아래에서 끝내지 않는다
$unknown = @($processes | Where-Object { -not $commandLines[$_.Id] -and -not $_.HasExited })
$holders = @($processes | Where-Object { $commandLines[$_.Id] -match 'homevpn(\.exe)?"?\s+"?hold-driver"?\s*$' })
$running = @($processes | Where-Object { $_.Id -notin @($unknown + $holders).Id })
if ($holders) { "드라이버를 붙들고 있는 homevpn 프로세스($($holders.Id -join ', '))는 끝내지 않음. 끝내면 Windows가 멈출 수 있고, 차단에는 관여하지 않음" }
if ($unknown) { "homevpn 프로세스($($unknown.Id -join ', '))의 명령줄을 읽지 못해 끝내지 않음" }
$connections = @($running | Where-Object { $commandLines[$_.Id] -match 'homevpn(\.exe)?"?\s+"?connect"?(\s|$)' })
if ($connections -and (Get-PnpDevice -InstanceId $KeptAdapter -PresentOnly -ErrorAction SilentlyContinue).Status -ne 'OK') {
    throw "아무것도 바꾸지 않음. 차단은 그대로 남아 있음. 지금 연결 프로세스($($connections.Id -join ', '))를 끝내면 Windows가 멈출 수 있음. PC를 다시 시작한 뒤, 연결하지 말고 이 스크립트를 다시 실행할 것"
}
if ($running) {
    $running | Stop-Process -Force -ErrorAction SilentlyContinue   # 그 사이 스스로 끝났을 수 있다
    $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    if ($running | Where-Object { -not $_.HasExited }) { throw 'homevpn 프로세스를 끝내지 못함: 관리자 권한 필요' }
    Start-Sleep 1   # 필터 엔진이 끝난 프로세스의 필터를 지울 시간
}

# 다른 프로그램이 필터 엔진을 잠그고 있으면 15초만 기다린다. 제한을 주지 않으면 한 시간을 기다린 일이 있었다
$session = [Runtime.InteropServices.Marshal]::AllocHGlobal(72)   # FWPM_SESSION0
[Runtime.InteropServices.Marshal]::Copy((New-Object byte[] 72), 0, $session, 72)
[Runtime.InteropServices.Marshal]::WriteInt32($session, 20 + 2 * [IntPtr]::Size, 15000)   # txnWaitTimeoutInMSec
$engine = [IntPtr]::Zero
$code = [HomeVpnWfp]::FwpmEngineOpen0([IntPtr]::Zero, [uint32]::MaxValue, [IntPtr]::Zero, $session, [ref]$engine)
[Runtime.InteropServices.Marshal]::FreeHGlobal($session)
Assert-Code 'FwpmEngineOpen0' $code
try {
    try {
        Assert-Code 'FwpmTransactionBegin0' ([HomeVpnWfp]::FwpmTransactionBegin0($engine, 0))
        $deleted = 0
        for ($index = 0; $index -lt $MaxFilters; $index++) {
            $key = [Guid]('{0}{1:x2}' -f $FilterKeyPrefix, $index)
            $code = [HomeVpnWfp]::FwpmFilterDeleteByKey0($engine, [ref]$key)
            Assert-Code 'FwpmFilterDeleteByKey0' $code 2150760451  # FWP_E_FILTER_NOT_FOUND
            if ($code -eq 0) { $deleted++ }
        }
        Assert-Code 'FwpmSubLayerDeleteByKey0' ([HomeVpnWfp]::FwpmSubLayerDeleteByKey0($engine, [ref]$SubLayer)) 2150760455  # FWP_E_SUBLAYER_NOT_FOUND
        Assert-Code 'FwpmProviderDeleteByKey0' ([HomeVpnWfp]::FwpmProviderDeleteByKey0($engine, [ref]$Provider)) 2150760453  # FWP_E_PROVIDER_NOT_FOUND
        Assert-Code 'FwpmTransactionCommit0' ([HomeVpnWfp]::FwpmTransactionCommit0($engine))
    } catch {
        [void][HomeVpnWfp]::FwpmTransactionAbort0($engine)
        if ("$_" -notmatch '관리자 권한') { throw "차단을 풀지 못함. 차단이 그대로 남아 있음($_). $(if ($unknown) { "끝내지 않은 homevpn 프로세스($($unknown.Id -join ', '))가 연결을 유지하고 있을 수 있음. " })Windows를 다시 시작한 뒤, 연결하지 말고 이 스크립트를 다시 실행할 것" }
        throw
    }
} finally {
    [void][HomeVpnWfp]::FwpmEngineClose0($engine)
}
"HomeVPN WFP 필터 ${deleted}개와 sublayer, provider를 지움(없던 것은 건너뜀)"
# 디스크에 바로 내려쓴다. 그러지 않으면 곧바로 전원이 끊겼을 때 푼 차단이 되살아날 수 있다
$store = [IntPtr]::Zero
$code = [HomeVpnWfp]::RegOpenKeyExW([IntPtr]([int]0x80000002), 'SYSTEM\CurrentControlSet\Services\BFE\Parameters\Policy', 0, 1, [ref]$store)   # HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE
if ($code -eq 0) {
    $code = [HomeVpnWfp]::RegFlushKey($store)
    [void][HomeVpnWfp]::RegCloseKey($store)
}
if ($code -ne 0) { "경고: 차단은 풀었지만 디스크에 저장하지 못함(오류 $code). 곧바로 PC가 꺼지면 다시 켰을 때 막혀 있을 수 있음. 그때는 이 스크립트를 다시 실행할 것" }
if ($unknown) { "차단은 풀렸지만 끝내지 않은 homevpn 프로세스($($unknown.Id -join ', '))가 보호 없는 연결을 유지하고 있을 수 있음. Windows를 다시 시작하고, 그 뒤에도 막혀 있으면 연결하지 말고 이 스크립트를 다시 실행할 것" }

if ($StateDir) {
    # 지우기만 하면 곧바로 전원이 끊겼을 때 되살아나 막힌 것으로 보인다. 해제됨 표시(homevpn의 RELEASED와 같은 값)를 앞부분에 덮어써 디스크에 내린 뒤 지운다. 관리자 권한으로 쓰므로 관리자만 바꿀 수 있는 파일에만 쓴다
    $path = Join-Path $StateDir 'state.json'
    if (Test-Path -LiteralPath $path) {
        try {
            if ($distrust = Get-Distrust (Convert-Path -LiteralPath $path)) { throw "관리자만 바꿀 수 있는 파일이 아님: $distrust" }
            $file = [IO.File]::Open((Convert-Path -LiteralPath $path), 'Open', 'Write', 'ReadWrite, Delete')
            try { $mark = [Text.Encoding]::ASCII.GetBytes('RELEASED'); $file.Write($mark, 0, $mark.Length); $file.Flush($true) } finally { $file.Dispose() }
        } catch { "경고: 해제한 것을 상태 파일에 저장하지 못함($_). 곧바로 PC가 꺼지면 다시 켰을 때 막힌 것으로 보일 수 있음. 그때는 homevpn disconnect를 실행할 것" }
    }
    $removed = foreach ($name in 'state.json', 'state.tmp') {
        $path = Join-Path $StateDir $name
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force; $name }
    }
    if ($removed) { "상태 파일을 지움: $StateDir ($($removed -join ', '))" } else { "지울 상태 파일이 없음: $StateDir. 설정의 state_dir과 같은지 볼 것" }
}
