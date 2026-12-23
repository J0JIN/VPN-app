# 게스트 안에서 WireGuard 키를 만든다. 개인키는 게스트에만 두고(SYSTEM과 Administrators만 읽음) 공개키만 출력한다.
# X25519 계산은 Windows CNG가 한다. 이미 있으면 새로 만들지 않는다(서버에 등록한 키를 유지).
param([string]$Directory = 'C:\ProgramData\HomeVPN')
$ErrorActionPreference = 'Stop'
$Private = Join-Path $Directory 'private.key'
$Public = Join-Path $Directory 'public.key'
if (Test-Path $Private) { "이미 있음"; Get-Content $Public; return }
New-Item -ItemType Directory -Force $Directory | Out-Null
& icacls.exe $Directory /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'icacls 실패' }
$curve = [Security.Cryptography.ECCurve]::CreateFromFriendlyName('curve25519')
$key = [Security.Cryptography.ECDiffieHellmanCng]::new($curve)
$parameters = $key.ExportParameters($true)
[IO.File]::WriteAllText($Private, [Convert]::ToBase64String($parameters.D))
[IO.File]::WriteAllText($Public, [Convert]::ToBase64String($parameters.Q.X))
$key.Dispose()
[Array]::Clear($parameters.D, 0, 32)
Get-Content $Public
