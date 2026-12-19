# Use an empty hosted image. Never install into a developer profile.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Hosted CI only' }
$destination = Join-Path $env:LOCALAPPDATA 'Programs\Rble'
$registry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Rble'
$desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Rble.lnk'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Rble.lnk'
foreach ($path in @($destination, $registry, $desktop, $menu)) {
    if (Test-Path $path) { throw 'Expected a clean test account.' }
}
$env:MAKENSIS = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
if (-not (Test-Path $env:MAKENSIS)) {
    choco install nsis --version=3.11 --no-progress --yes
    if ($LASTEXITCODE -ne 0) { throw 'NSIS is unavailable' }
}
$stage = Join-Path $env:RUNNER_TEMP 'Rble installer test'
New-Item -ItemType Directory "$stage\Rble\Notices" | Out-Null
Copy-Item 'target\debug\rble.exe' "$stage\Rble\Rble.exe"
foreach ($file in @('LICENSE','Lucide-License.txt','OpenMoji-Credits.md','OpenMoji-License.txt','Third-Party.txt')) {
    Set-Content "$stage\Rble\Notices\$file" 'CI fixture'
}
bun --no-env-file windows-installer.ts $stage
if ($LASTEXITCODE -ne 0) { throw 'NSIS failed' }
$setup = (Get-ChildItem "$stage\*-setup.exe").FullName
function Invoke-RbleSetup([bool] $success) {
    $result = Start-Process -FilePath $setup -ArgumentList '/S' -PassThru -Wait
    if (($result.ExitCode -eq 0) -ne $success) { throw "Unexpected setup code $($result.ExitCode)" }
}
Set-Content $desktop 'preserve existing shortcut'
Invoke-RbleSetup $true
$exe = "$destination\Rble.exe"
$expected = (Get-FileHash "$stage\Rble\Rble.exe").Hash
if ((Get-FileHash $exe).Hash -ne $expected -or -not (Test-Path $menu) -or -not (Test-Path $registry)) { throw 'Install incomplete' }
Set-Content "$destination\untouched.txt" 'user file'
$lock = [IO.File]::Open($exe, 'Open', 'Read', 'None')
try { Invoke-RbleSetup $false } finally { $lock.Dispose() }
if ((Get-FileHash $exe).Hash -ne $expected) { throw 'Locked application changed' }
Invoke-RbleSetup $true
if ((Get-FileHash $exe).Hash -ne $expected) { throw 'Upgrade failed' }
# NSIS _?= runs the uninstaller in place so that we wait for actual completion.
$result = Start-Process -FilePath "$destination\Uninstall.exe" -ArgumentList "/S _?=$destination" -Wait -PassThru
if ($result.ExitCode -ne 0 -or (Test-Path $exe) -or (Test-Path $registry) -or (Test-Path $menu)) { throw 'Uninstall incomplete' }
if ((Get-Content $desktop) -ne 'preserve existing shortcut' -or (Get-Content "$destination\untouched.txt") -ne 'user file') { throw 'User data was modified' }
Write-Output 'PASS install, locked update refusal, repair, uninstall, preserving user files'
