# Windows-only regression test for installer cleanup. Uses isolated fixtures and
# same-name sacrificial processes; never touches the runner's installed apps.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('evohime-installer-tests-' + [guid]::NewGuid().ToString('N'))
$local = Join-Path $root 'local'
$install = Join-Path $local 'Programs\EvoHime'
$data = Join-Path $local 'EvoHime'
$foreign = Join-Path $root 'unrelated'
function New-Fixture([string]$Path) {
    $null = New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path)
    Set-Content -LiteralPath $Path -Value 'fixture'
}
function Assert-Exists([string]$Path) { if (-not (Test-Path -LiteralPath $Path)) { throw "Expected preserved: $Path" } }
function Assert-Absent([string]$Path) { if (Test-Path -LiteralPath $Path) { throw "Expected removed: $Path" } }
function Assert-Throws([scriptblock]$Action) {
    $threw = $false
    try { & $Action } catch { $threw = $true }
    if (-not $threw) { throw 'Expected safe refusal.' }
}
$ownedProcess = $null
$foreignProcess = $null
try {
    New-Fixture (Join-Path $foreign 'unrelated.txt')
    . (Join-Path $PSScriptRoot '..\installer\cleanup-runtime.ps1') -InstallDirectory $install -LibraryOnly
    $fresh = Get-InstallRoots $install $local
    if ($fresh.Owned) { throw 'Clean install incorrectly recognized as existing.' }
    New-Fixture (Join-Path $install 'evohime.bootstrap.json')
    New-Fixture (Join-Path $install 'evohime.components.json')
    New-Fixture (Join-Path $install 'updater\EvoHimeUpdater.exe')
    New-Fixture (Join-Path $install 'evohime-updater.exe')
    New-Fixture (Join-Path $install 'ui-bundles\old\index.html')
    New-Fixture (Join-Path $install 'unrelated.txt')
    New-Fixture (Join-Path $data 'tools\listener\listener-runtime.json')
    New-Fixture (Join-Path $data 'update-state\updater-fallback.exe')
    New-Fixture (Join-Path $data 'update-state\updater-bootstrap-123.cmd')
    New-Fixture (Join-Path $data 'update-state\updater-relaunch.pending')
    New-Fixture (Join-Path $data 'update-staging\transaction.json')
    foreach ($path in @('chats\db.sqlite','settings.json','memory\db.sqlite','providers.json','tools\other\user.txt','update.json')) {
        New-Fixture (Join-Path $data $path)
    }
    $roots = Get-InstallRoots $install $local
    if (-not $roots.Owned) { throw 'Existing installation not recognized.' }
    # A relative bootstrap basename is how the native worker actually invokes
    # cmd.exe. It is recognized only with the matching owned script and marker.
    $relativeBootstrap = [pscustomobject]@{
        Name = 'cmd.exe'
        ExecutablePath = "$env:SystemRoot\System32\cmd.exe"
        CommandLine = '"cmd.exe" /D /C updater-bootstrap-123.cmd'
    }
    if (-not (Test-BootstrapProcess $relativeBootstrap $roots)) { throw 'Owned relative bootstrap was not detected.' }
    $absoluteBootstrap = [pscustomobject]@{
        Name = 'cmd.exe'
        ExecutablePath = "$env:SystemRoot\System32\cmd.exe"
        CommandLine = ('"cmd.exe" /D /C "' + (Join-Path $data 'update-state\updater-bootstrap-123.cmd') + '"')
    }
    if (-not (Test-BootstrapProcess $absoluteBootstrap $roots)) { throw 'Owned absolute bootstrap was not detected.' }
    $relativeBootstrap.CommandLine = '"cmd.exe" /D /C updater-bootstrap-456.cmd'
    if (Test-BootstrapProcess $relativeBootstrap $roots) { throw 'Unowned relative bootstrap was detected.' }
    $relativeBootstrap.CommandLine = '"cmd.exe" /D /C updater-bootstrap-123.cmd'
    Remove-Item -LiteralPath (Join-Path $data 'update-state\updater-relaunch.pending')
    if (Test-BootstrapProcess $relativeBootstrap $roots) { throw 'Relative bootstrap without owned pending marker was detected.' }
    New-Fixture (Join-Path $data 'update-state\updater-relaunch.pending')
    $relativeBootstrap.ExecutablePath = Join-Path $foreign 'cmd.exe'
    if (Test-BootstrapProcess $relativeBootstrap $roots) { throw 'Foreign command executable was detected.' }
    Assert-Throws { Get-InstallRoots $data $local }
    Assert-Throws { Get-InstallRoots $local $local }
    Assert-Throws { Get-InstallRoots $foreign $local }
    Assert-Throws { Remove-OwnedPath (Join-Path $foreign 'unrelated.txt') $install }

    Copy-Item "$env:SystemRoot\System32\ping.exe" (Join-Path $install 'evohime-core.exe')
    Copy-Item "$env:SystemRoot\System32\ping.exe" (Join-Path $foreign 'evohime-core.exe')
    $ownedProcess = Start-Process -FilePath (Join-Path $install 'evohime-core.exe') -ArgumentList '-t','127.0.0.1' -WindowStyle Hidden -PassThru
    $foreignProcess = Start-Process -FilePath (Join-Path $foreign 'evohime-core.exe') -ArgumentList '-t','127.0.0.1' -WindowStyle Hidden -PassThru
    Start-Sleep -Seconds 1
    if ($ownedProcess.HasExited -or $foreignProcess.HasExited) { throw 'Process fixture could not start.' }
    Stop-OwnedProcesses $roots
    if (-not $ownedProcess.WaitForExit(5000)) { throw 'Owned Core process survived cleanup.' }
    if ($foreignProcess.HasExited) { throw 'Unrelated same-name process was terminated.' }

    # Never invoke task/service removal against real registrations in this fixture.
    function Stop-OwnedRegistrations($Roots) {}
    function Stop-OwnedProcesses($Roots) {}
    Invoke-Cleanup $roots 'Repair' $false
    foreach ($path in @('evohime.components.json','evohime-updater.exe','updater','ui-bundles')) { Assert-Absent (Join-Path $install $path) }
    foreach ($path in @('tools\listener','update-state','update-staging')) { Assert-Absent (Join-Path $data $path) }
    foreach ($path in @('chats\db.sqlite','settings.json','memory\db.sqlite','providers.json','tools\other\user.txt','update.json')) { Assert-Exists (Join-Path $data $path) }
    Assert-Exists (Join-Path $install 'unrelated.txt')
    New-Fixture (Join-Path $install 'evohime.bootstrap.json')
    New-Fixture (Join-Path $install 'evohime-updater.exe')
    New-Fixture (Join-Path $data 'source\managed.txt')
    New-Fixture (Join-Path $data 'tools\listener\listener-runtime.json')
    $roots = Get-InstallRoots $install $local
    Invoke-Cleanup $roots 'Uninstall' $false
    Assert-Absent (Join-Path $data 'source')
    Assert-Absent (Join-Path $data 'tools\listener')
    Assert-Absent (Join-Path $data 'update.json')
    Assert-Exists (Join-Path $data 'chats\db.sqlite')
    Assert-Exists (Join-Path $data 'providers.json')

    New-Fixture (Join-Path $install 'evohime.bootstrap.json')
    New-Fixture (Join-Path $data 'update-state\pending.txt')
    $roots = Get-InstallRoots $install $local
    $locked = [IO.File]::Open((Join-Path $data 'update-state\pending.txt'), 'Open', 'ReadWrite', 'None')
    try { Assert-Throws { Invoke-Cleanup $roots 'Repair' $false } }
    finally { $locked.Dispose() }
    Assert-Exists (Join-Path $install 'evohime.bootstrap.json')
    Assert-Exists (Join-Path $data 'providers.json')
    $junction = Join-Path $data 'update-state\junction'
    $null = New-Item -ItemType Junction -Path $junction -Target $foreign
    try {
        Assert-Throws { Invoke-Cleanup $roots 'Repair' $false }
        Assert-Exists (Join-Path $foreign 'unrelated.txt')
    } finally { [IO.Directory]::Delete($junction) }

    Assert-Throws { Invoke-Cleanup $roots 'Repair' $true }
    Invoke-Cleanup $roots 'Uninstall' $true
    Assert-Absent $data
    Assert-Exists (Join-Path $foreign 'unrelated.txt')
    Write-Host 'installer cleanup regression tests passed.'
} finally {
    foreach ($process in @($ownedProcess, $foreignProcess)) {
        if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
