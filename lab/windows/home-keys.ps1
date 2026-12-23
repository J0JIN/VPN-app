# 게스트 안에서 제어 서버용 기기 키(EC P-256)를 만들고 CSR과 지문, WireGuard 공개키만 결과 폴더로 내보낸다. 개인키는 게스트에만 둔다.
. '\\vboxsvr\hvshare\common.ps1'
$ErrorActionPreference = 'Stop'
$KeyFile = "$Data\control.key"
$key = [Security.Cryptography.ECDsaCng]::new([Security.Cryptography.ECCurve]::CreateFromFriendlyName('nistP256'))
$parameters = $key.ExportParameters($true)
function ConvertTo-Bytes([string]$Hex) { [byte[]]@(for ($i = 0; $i -lt $Hex.Length; $i += 2) { [Convert]::ToByte($Hex.Substring($i, 2), 16) }) }
function ConvertTo-Pem([string]$Name, [byte[]]$Der) { "-----BEGIN $Name-----`n" + ([Convert]::ToBase64String($Der) -replace '(.{64})', "`$1`n").Trim() + "`n-----END $Name-----`n" }
# PKCS#8(RFC 5958)과 ECPrivateKey(RFC 5915)의 고정된 머리말 사이에 D, X, Y를 넣는다
$point = [byte[]]$parameters.Q.X + [byte[]]$parameters.Q.Y
$private = (ConvertTo-Bytes '308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420') + $parameters.D + (ConvertTo-Bytes 'a14403420004') + $point
$public = (ConvertTo-Bytes '3059301306072a8648ce3d020106082a8648ce3d03010703420004') + $point
[IO.File]::WriteAllText($KeyFile, (ConvertTo-Pem 'PRIVATE KEY' $private))   # 폴더 권한(SYSTEM, Administrators)을 물려받는다
$request = [Security.Cryptography.X509Certificates.CertificateRequest]::new('CN=windows', $key, [Security.Cryptography.HashAlgorithmName]::SHA256)
[IO.File]::WriteAllText("$Results\windows.csr", (ConvertTo-Pem 'CERTIFICATE REQUEST' $request.CreateSigningRequest()))
$fingerprint = -join ([Security.Cryptography.SHA256]::Create().ComputeHash([byte[]]$public) | ForEach-Object { $_.ToString('x2') })
[IO.File]::WriteAllText("$Results\windows.fingerprint", $fingerprint)
Copy-Item "$Data\public.key" "$Results\windows.pub" -Force
$key.Dispose()
[Array]::Clear($private, 0, $private.Length)
[Array]::Clear($parameters.D, 0, 32)
(& icacls.exe $KeyFile | Out-String).Trim()
"CSR 지문 $fingerprint"
