[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$SourcePath,
    [string]$SetupPath,
    [switch]$InstallSmoke
)

$ErrorActionPreference = 'Stop'
$source = (Resolve-Path $SourcePath).Path
$allowed = @('evohime-updater.exe', 'evohime.bootstrap.json', 'updater')
$topLevel = @(Get-ChildItem -LiteralPath $source -Force | ForEach-Object { $_.Name })
foreach ($item in $topLevel) {
    if ($item -notin $allowed) { throw "Installer source contains unexpected top-level item: $item" }
}
foreach ($required in @('evohime-updater.exe', 'evohime.bootstrap.json', 'updater\EvoHimeUpdater.exe', 'updater\resources\app.asar')) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $required) -PathType Leaf)) { throw "Installer source misses: $required" }
}
foreach ($forbidden in @('EvoHime.exe', 'resources\app.asar', 'evohime-core.exe', 'evohime-supervisor.exe', 'evohime-listener.exe', 'evohime.manifest.json', 'evohime.components.json')) {
    if (Test-Path -LiteralPath (Join-Path $source $forbidden)) { throw "Installer source contains full-install component: $forbidden" }
}
$marker = Get-Content -LiteralPath (Join-Path $source 'evohime.bootstrap.json') -Raw | ConvertFrom-Json
if ($marker.schema -ne 'evohime.bootstrap.v1') { throw 'Installer marker schema is invalid.' }
if (@($marker.requiredFiles).Count -ne 3) { throw 'Installer marker requiredFiles is incomplete.' }
if ($SetupPath) {
    $setup = (Resolve-Path $SetupPath).Path
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw "Installer setup missing: $setup" }
    if ((Get-Item -LiteralPath $setup).Length -le 0) { throw 'Installer setup is empty.' }
}
if ($InstallSmoke) {
    if ($env:GITHUB_ACTIONS -ne 'true' -or -not $env:RUNNER_TEMP) {
        throw 'Installation smoke is restricted to a disposable GitHub Windows runner.'
    }
    if (-not $SetupPath) { throw 'SetupPath is required for installation smoke.' }
    $install = Join-Path $env:RUNNER_TEMP ('evohime-installer-smoke-' + [guid]::NewGuid().ToString('N'))
    $data = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'EvoHime'
    if (Test-Path -LiteralPath $data) { throw 'Installation smoke requires a fresh Windows profile.' }
    $requiredFiles = @('evohime-updater.exe', 'evohime.bootstrap.json', 'updater\EvoHimeUpdater.exe', 'updater\resources\app.asar')
    function Install-Setup {
        $p = Start-Process -FilePath $setup -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', ('/DIR="' + $install + '"')) -PassThru -Wait
        if ($p.ExitCode -ne 0) { throw "Installer exit code: $($p.ExitCode)" }
        foreach ($file in $requiredFiles) {
            $expected = (Get-FileHash -LiteralPath (Join-Path $source $file) -Algorithm SHA256).Hash
            $actual = (Get-FileHash -LiteralPath (Join-Path $install $file) -Algorithm SHA256).Hash
            if ($actual -ne $expected) { throw "Installed artifact differs from published updater input: $file" }
        }
        Write-Host "Installed actual setup, verified worker and ASAR hashes."
    }
    function Uninstall-Setup {
        $uninstaller = @(Get-ChildItem -LiteralPath $install -Filter 'unins*.exe' -File)
        if ($uninstaller.Count -ne 1) { throw 'Expected exactly one Inno uninstaller.' }
        $p = Start-Process -FilePath $uninstaller[0].FullName -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -PassThru -Wait
        if ($p.ExitCode -ne 0) { throw "Uninstaller exit code: $($p.ExitCode)" }
    }
    function Invoke-Worker([string]$Mode) {
        $worker = Join-Path $install 'evohime-updater.exe'
        $p = Start-Process -FilePath $worker -ArgumentList @($Mode, '--install-dir', ('"' + $install + '"')) -PassThru -Wait
        $statusPath = Join-Path $data 'update-state\updater.json'
        $status = Get-Content -LiteralPath $statusPath -Raw | ConvertFrom-Json
        if ($p.ExitCode -ne 0 -or $status.phase -eq 'failed') { throw "Worker $Mode failed: $($status.message)" }
        return $status
    }
    Install-Setup
    $null = Invoke-Worker '--check'
    # User data must survive default uninstall, including an actual stale runtime
    # manifest from the old Electron serialization shape.
    $runtimePath = Join-Path $data 'tools\listener\listener-runtime.json'
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $runtimePath) | Out-Null
    $sentinel = Join-Path $data 'installer-smoke-user-sentinel.txt'
    Set-Content -LiteralPath $sentinel -Value 'preserve user data' -Encoding utf8NoBOM
    Uninstall-Setup
    if ((Get-Content -LiteralPath $sentinel -Raw).Trim() -ne 'preserve user data') { throw 'Default uninstall removed user data.' }
    # Recreate an old metadata file as a migration from any prior install which
    # intentionally preserved data; the old format has no module property.
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $runtimePath) | Out-Null
    $legacy = '{"schema":1,"version":"0.0.000047","abi":{},"files":[],"models":[]}'
    Set-Content -LiteralPath $runtimePath -Value $legacy -Encoding utf8NoBOM
    Install-Setup
    if (Test-Path -LiteralPath $runtimePath) { throw 'Repair left the legacy runtime metadata in place.' }
    # The installer removes stale runtime state itself. Recreate the malformed
    # legacy manifest after repair to test the native updater independently.
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $runtimePath) | Out-Null
    Set-Content -LiteralPath $runtimePath -Value $legacy -Encoding utf8NoBOM
    $status = Invoke-Worker '--check'
    $compatible = Get-Content -LiteralPath (Join-Path $data 'update-state\compatible-manifest.json') -Raw | ConvertFrom-Json
    $updater = @($compatible.components | Where-Object { $_.id -eq 'updater' })[0]
    if ([version]$updater.version -lt [version]$marker.updaterVersion) { throw 'Published compatibility would downgrade installer updater.' }
    # Targeted real runtime transaction: use compatibility inventory for the
    # other modules to avoid downloading every unrelated package in CI.
    # This is not a full native-module installation or an application launch.
    $inventory = @{ components = @($compatible.components | Where-Object { $_.id -ne 'listener-runtime' } | ForEach-Object { @{ id = $_.id; version = $_.version; dependencies = @($_.dependencies) } }) }
    $inventory | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $install 'evohime.components.json') -Encoding utf8NoBOM
    $status = Invoke-Worker '--check'
    if (@($status.modules).Count -ne 1 -or $status.modules[0] -ne 'listener-runtime') { throw 'Broken legacy runtime was not selected for isolated recovery.' }
    $null = Invoke-Worker '--apply'
    $runtime = Get-Content -LiteralPath $runtimePath -Raw | ConvertFrom-Json
    if ($runtime.module -ne 'listener-runtime' -or $runtime.schema -ne 1) { throw 'Runtime recovery did not restore the manifest schema.' }
    foreach ($entry in @($runtime.files) + @($runtime.models)) {
        $actualFile = Get-Item -LiteralPath (Join-Path (Split-Path -Parent $runtimePath) $entry.name)
        if ($actualFile.Length -ne [int64]$entry.size -or (Get-FileHash -LiteralPath $actualFile.FullName -Algorithm SHA256).Hash -ne $entry.sha256) { throw "Recovered runtime hash mismatch: $($entry.name)" }
    }
    if ((Get-Content -LiteralPath $sentinel -Raw).Trim() -ne 'preserve user data') { throw 'Reinstallation/runtime recovery removed user data.' }
    Uninstall-Setup
    Write-Host 'Clean installation, default uninstall, residual legacy runtime reinstall and targeted real runtime recovery passed.'
}
Write-Host 'web installer content smoke tests passed.'
