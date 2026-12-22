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
foreach ($file in @('LICENSE','Lucide-License.txt','TossFace-Credits.md','TossFace-License.txt','Third-Party.txt')) {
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
$installedMenu = (Get-FileHash $menu).Hash
Set-Content "$destination\untouched.txt" 'user file'
$lock = [IO.File]::Open($exe, 'Open', 'Read', 'None')
try { Invoke-RbleSetup $false } finally { $lock.Dispose() }
if ((Get-FileHash $exe).Hash -ne $expected) { throw 'Locked application changed' }
Invoke-RbleSetup $true
if ((Get-FileHash $exe).Hash -ne $expected) { throw 'Upgrade failed' }
# Reconstructing a delta produces the same app wrapped in a non-solid
# installer. Simulate the previous app still shutting down during handoff.
bun --no-env-file windows-installer.ts $stage --delta-target
if ($LASTEXITCODE -ne 0) { throw 'Delta target creation failed' }
$delta = (Get-ChildItem "$stage\*-update.exe").FullName
$lock = [IO.File]::Open($exe, 'Open', 'Read', 'None')
try {
    $installer = Start-Process -FilePath $delta -ArgumentList '/S /RBLEAUTO /RBLEVOICE' -PassThru
    for ($i=0; $i -lt 200 -and -not (Test-Path "$destination\Rble.pending"); $i++) { Start-Sleep -Milliseconds 100 }
    Start-Sleep -Milliseconds 800
    if ($installer.HasExited -or -not (Test-Path "$destination\Rble.pending")) { throw 'Auto update did not wait for the app' }
} finally { $lock.Dispose() }
if (-not $installer.WaitForExit(60000) -or $installer.ExitCode -ne 0) { throw 'Automatic installation failed' }
if ((Get-FileHash $exe).Hash -ne $expected) { throw 'Reconstructed update has wrong bytes' }
$reopened = Get-Process -Name Rble -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
if (@($reopened).Count -ne 1) { throw 'Automatic installation must relaunch exactly one Rble process' }
$command = (Get-CimInstance Win32_Process -Filter "ProcessId=$($reopened.Id)").CommandLine
if ($command -notmatch '\s--after-update-call$') { throw 'Missing the one-time call return marker' }
# Wait on the original process handle. Another lookup by name or PID can
# race with termination, and the executable can still be locked briefly.
try {
    $reopened.Kill()
    if (-not $reopened.WaitForExit(10000)) { throw 'Relaunched client did not stop' }
} finally { $reopened.Dispose() }
$timer = [Diagnostics.Stopwatch]::StartNew()
while ($true) {
    try {
        $probe = [IO.File]::Open($exe, 'Open', 'ReadWrite', 'None')
        $probe.Dispose()
        break
    } catch [IO.IOException] {
        if ($timer.ElapsedMilliseconds -ge 10000) { throw 'Rble.exe is still in use after exit' }
        Start-Sleep -Milliseconds 100
    }
}
Write-Output "Executable unlocked after $($timer.ElapsedMilliseconds) ms"
# NSIS _?= runs the uninstaller in place so that we wait for actual completion.
$result = Start-Process -FilePath "$destination\Uninstall.exe" -ArgumentList "/S _?=$destination" -Wait -PassThru
if ($result.ExitCode -ne 0) { throw "Uninstaller exited with code $($result.ExitCode)" }
if (Test-Path $exe) { throw 'Uninstall left the application executable' }
if (Test-Path $registry) { throw 'Uninstall left its registry entry' }
if (Test-Path $menu) {
    if ((Get-FileHash $menu).Hash -ne $installedMenu) { throw 'Start menu link changed before uninstall' }
    throw 'Uninstall left the original Start menu link'
}
if ((Get-Content $desktop) -ne 'preserve existing shortcut' -or (Get-Content "$destination\untouched.txt") -ne 'user file') { throw 'User data was modified' }
Write-Output 'PASS install, locked update refusal, repair, silent update and relaunch, uninstall, preserving user files'
