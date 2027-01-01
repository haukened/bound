# Signs the Store's package with a certificate that only this computer trusts, and installs it. For a build server:
# the certificate goes with it. Needs Windows' own PowerShell, and says where the program to start is.
param([string]$Package, [string]$Shared)
$ErrorActionPreference = 'Stop'
$identity = ([xml](Get-Content "$PSScriptRoot\Package.appxmanifest")).Package.Identity
$own = New-SelfSignedCertificate -Type Custom -Subject $identity.Publisher -KeyUsage DigitalSignature -CertStoreLocation Cert:\CurrentUser\My -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}'
$file = Join-Path $env:RUNNER_TEMP 'own.cer'
$null = Export-Certificate -Cert $own -FilePath $file
$null = Import-Certificate -FilePath $file -CertStoreLocation Cert:\LocalMachine\TrustedPeople
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" | Select-Object -Last 1
& $signtool.FullName sign /fd SHA256 /sha1 $own.Thumbprint $Package | Write-Host
if ($LASTEXITCODE) { throw "It can't be signed." }
Add-AppxPackage -Path $Package -DependencyPath $Shared
foreach ($name in $identity.Name, 'Microsoft.WindowsAppRuntime.2') {
    $files = Get-ChildItem -Recurse -File (Get-AppxPackage -Name $name | Where-Object Architecture -eq 'X64' | Select-Object -Last 1).InstallLocation
    Write-Host "$name takes $([int](($files | Measure-Object Length -Sum).Sum / 1KB)) KB."
    if ($name -eq $identity.Name) { $files | ForEach-Object { Write-Host "  $($_.Name) $($_.Length)" } }
}
Write-Host (Get-NetFirewallRule | Where-Object { "$($_.DisplayName) $($_.Name) $($_.Description)" -match 'Bound' } | Format-Table DisplayName, Direction, Profile, Enabled, Action | Out-String)
Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\bound.exe'
