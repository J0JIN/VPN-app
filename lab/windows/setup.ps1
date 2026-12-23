# 게스트 준비와 확인: 업데이트 멈춤, 절전 끄기, 프로그램 배치, 환경 정보, pktmon과 UDP 51820 송신 확인.
# 시험용 가상 머신 안에서만 돌린다. 게이트웨이 주소는 공유 폴더의 gateway.txt에서 읽는다(저장소에 두지 않는다).
$Share = '\\vboxsvr\hvshare'
'== Windows'
Get-CimInstance Win32_OperatingSystem | Format-List Caption, Version, BuildNumber, OSArchitecture
(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').EditionID
'== TPM, 보안 부팅'
Get-Tpm | Format-List TpmPresent, TpmReady, TpmEnabled
"SecureBoot: $(Confirm-SecureBootUEFI)"
'== 업데이트 멈춤(게스트만)'
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU'
New-Item -Path $policy -Force | Out-Null
Set-ItemProperty $policy NoAutoUpdate 1 -Type DWord
Set-ItemProperty $policy NoAutoRebootWithLoggedOnUsers 1 -Type DWord
Stop-Service wuauserv -Force -ErrorAction SilentlyContinue
Get-ItemProperty $policy | Format-List NoAutoUpdate, NoAutoRebootWithLoggedOnUsers
foreach ($setting in 'monitor-timeout-ac', 'standby-timeout-ac', 'hibernate-timeout-ac') { powercfg /change $setting 0 }
'== 프로그램 배치(관리자만 쓸 수 있는 폴더)'
$Program = 'C:\Program Files\HomeVPN'
New-Item -ItemType Directory -Force $Program | Out-Null
Copy-Item "$Share\bin\*" $Program -Force
Get-ChildItem $Program | Format-Table Name, Length
"vcruntime140.dll(System32): $(Test-Path C:\Windows\System32\vcruntime140.dll)"
& "$Program\homevpn.exe" 2>&1 | ForEach-Object { "$_" }
"homevpn exit=$LASTEXITCODE"
Add-Type -Namespace Native -Name Loader -MemberDefinition '[DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr LoadLibrary(string path);'
"wireguard.dll 로드: $([Native.Loader]::LoadLibrary("$Program\wireguard.dll") -ne [IntPtr]::Zero)"
'== 네트워크'
Get-NetAdapter | Format-Table Name, InterfaceDescription, Status, MacAddress
Get-NetIPAddress | Format-Table InterfaceAlias, IPAddress, PrefixLength
Get-NetRoute -DestinationPrefix '0.0.0.0/0', '::/0' -ErrorAction SilentlyContinue | Format-Table DestinationPrefix, NextHop, InterfaceAlias
Get-DnsClientServerAddress | Format-Table InterfaceAlias, AddressFamily, ServerAddresses
Get-Service Tailscale*, WireGuard*, OpenVPN* -ErrorAction SilentlyContinue
'== pktmon'
$Gateway = (Get-Content "$Share\gateway.txt" -TotalCount 1).Trim()
$Trace = 'C:\HomeVPNTest\setup.etl'
pktmon list
pktmon filter remove | Out-Null
pktmon filter add gateway -i $Gateway -t UDP -p 51820 | Out-Null
pktmon start --capture --comp nics --pkt-size 0 --file-name $Trace | Out-Null   # 출력에 게이트웨이 주소가 나온다
$client = New-Object Net.Sockets.UdpClient
1..3 | ForEach-Object { [void]$client.Send((New-Object byte[] 32), 32, $Gateway, 51820) }
$client.Close()
Start-Sleep 1
pktmon stop | Out-Null
pktmon etl2txt $Trace --out C:\HomeVPNTest\setup.txt | Out-Null
$lines = @(Select-String -Path C:\HomeVPNTest\setup.txt -Pattern '\.51820: ' -SimpleMatch:$false)
"바깥 NIC에서 잡힌 게이트웨이 UDP 51820: $($lines.Count)줄(보낸 것 3개)"
$lines | Select-Object -First 3 | ForEach-Object { $_.Line.Replace($Gateway, '<게이트웨이>') }
pktmon filter remove | Out-Null
