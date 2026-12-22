# WireGuardNT(wireguard.dll)를 공식 배포처에서 받아 homevpn.exe 옆에 둔다. 저장소에는 DLL을 넣지 않는다.
#   powershell -ExecutionPolicy Bypass -File scripts\fetch-wireguard-nt.ps1 -Destination <homevpn.exe가 있는 폴더>
# zip의 sha256이 아래 값과 같고 DLL이 WireGuard LLC 서명일 때만 둔다. 받은 그대로 두고 고치지 않는다(배포 조건).
# 관리자 권한이 필요 없고, 시스템 설정을 바꾸지 않는다. 드라이버는 homevpn connect가 어댑터를 만들 때 올라간다.
param([Parameter(Mandatory = $true)][string]$Destination)
$ErrorActionPreference = 'Stop'

$Url = 'https://download.wireguard.com/wireguard-nt/wireguard-nt-1.1.zip'
# 2026-12-22에 받은 zip의 값(공식 체크섬은 공개돼 있지 않다). 버전을 올리면 함께 바꾼다.
$ExpectedSha256 = 'DCEB30A9BC4BE48CCE0F74160FC88A585A2C2627366E8F846FC6658F9038DACE'
$ExpectedSigner = 'CN=WireGuard LLC,*'

$work = Join-Path ([IO.Path]::GetTempPath()) ('homevpn-wireguard-nt-' + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $zip = Join-Path $work 'wireguard-nt.zip'
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -Uri $Url -OutFile $zip -UseBasicParsing
    $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
    if ($actual -ne $ExpectedSha256) { throw "zip sha256 불일치: $actual" }

    Expand-Archive -LiteralPath $zip -DestinationPath $work
    $dll = Join-Path $work 'wireguard-nt\bin\amd64\wireguard.dll'
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    # 임시 폴더는 일반 권한 프로세스도 바꿀 수 있으므로, 둘 자리에 복사한 것의 서명을 확인한다.
    $target = Join-Path $Destination 'wireguard.dll'
    Copy-Item -LiteralPath $dll -Destination $target -Force
    $signature = Get-AuthenticodeSignature -LiteralPath $target
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notlike $ExpectedSigner) {
        Remove-Item -LiteralPath $target -Force
        throw "wireguard.dll 서명 확인 실패: $($signature.Status) $($signature.SignerCertificate.Subject)"
    }
    Copy-Item -LiteralPath (Join-Path $work 'wireguard-nt\LICENSE.txt') -Destination (Join-Path $Destination 'wireguard-nt-LICENSE.txt') -Force
    "wireguard.dll(1.1, amd64, 서명 확인)을 $Destination 에 둠"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
