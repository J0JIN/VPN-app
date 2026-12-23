# homevpn 없이 HomeVPN의 WFP 차단표를 지운다. 먼저 `homevpn disconnect`를 시도하고, 안 될 때만 관리자 PowerShell에서 실행한다.
#   powershell -ExecutionPolicy Bypass -File scripts\windows-unblock.ps1 [-StateDir <설정의 state_dir>]
# 돌고 있는 homevpn을 먼저 끝낸다. 연결 중에는 그 프로세스의 터널 허용 필터 때문에 sublayer를 지울 수 없다.
# 지우는 것: homevpn이 만든 필터(키 고정), sublayer, provider. 다른 프로그램의 필터는 건드리지 않는다.
# 키는 client/src/platform/windows/wfp.rs와 같아야 한다(그 파일의 테스트가 확인한다).
# StateDir을 주면 상태 파일도 지운다. 주지 않으면 다음 homevpn disconnect가 지운다.
param([string]$StateDir)
$ErrorActionPreference = 'Stop'

$Provider = [Guid]'a78bd86e-cbaa-464d-93f5-5cf6dbafd2fc'
$SubLayer = [Guid]'2b8bd9e1-d16d-4636-a0f6-b6087a93ff8a'
$FilterKeyPrefix = '020139e2-3929-4d04-8da8-dbe574433c'
$MaxFilters = 64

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
}
'@

function Assert-Code([string]$Call, [uint32]$Code, [uint32]$Missing = 0) {
    if ($Code -ne 0 -and $Code -ne $Missing) {
        if ($Code -eq 5) { throw "$Call 실패: 관리자 권한 필요" }
        throw ('{0} 실패: 0x{1:X8}' -f $Call, $Code)
    }
}

$running = @(Get-Process homevpn -ErrorAction SilentlyContinue)
if ($running) {
    $running | Stop-Process -Force -ErrorAction SilentlyContinue   # 그 사이 스스로 끝났을 수 있다
    $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    if ($running | Where-Object { -not $_.HasExited }) { throw 'homevpn 프로세스를 끝내지 못함: 관리자 권한 필요' }
    Start-Sleep 1   # 필터 엔진이 끝난 프로세스의 필터를 지울 시간. 모자라면 실패하고 차단이 남으니 다시 실행한다
}

$engine = [IntPtr]::Zero
Assert-Code 'FwpmEngineOpen0' ([HomeVpnWfp]::FwpmEngineOpen0([IntPtr]::Zero, [uint32]::MaxValue, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$engine))
try {
    Assert-Code 'FwpmTransactionBegin0' ([HomeVpnWfp]::FwpmTransactionBegin0($engine, 0))
    try {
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
        throw
    }
} finally {
    [void][HomeVpnWfp]::FwpmEngineClose0($engine)
}
"HomeVPN WFP 필터 ${deleted}개와 sublayer, provider를 지움(없던 것은 건너뜀)"

if ($StateDir) {
    foreach ($name in 'state.json', 'state.tmp') {
        $path = Join-Path $StateDir $name
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }
    }
    "상태 파일을 지움: $StateDir"
}
