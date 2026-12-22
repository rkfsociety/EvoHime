# Windows installer-owned cleanup. Never infer ownership from an image name alone.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$InstallDirectory,
    [ValidateSet('Repair','Uninstall')][string]$Mode = 'Repair',
    [switch]$RemoveUserData,
    [string]$LogPath,
    [switch]$LibraryOnly
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-FullLocalPath([string]$Path) {
    if ($Path -notmatch '^[A-Za-z]:\\') { throw "Expected an absolute local path: $Path" }
    if (@($Path.Substring(3).Split('\') | Where-Object { $_ -match '[. ]$' -or $_ -match '^[^.]*~\d' }).Count -gt 0) {
        throw "Ambiguous Windows cleanup path: $Path"
    }
    $full = [IO.Path]::GetFullPath($Path).TrimEnd('\')
    if ($full -eq [IO.Path]::GetPathRoot($full).TrimEnd('\') -or $full.IndexOf(':', 2) -ge 0) {
        throw "Unsafe cleanup root: $Path"
    }
    return $full
}
function Test-Within([string]$Path, [string]$Root) {
    $Path.Equals($Root, [StringComparison]::OrdinalIgnoreCase) -or
        $Path.StartsWith($Root + '\', [StringComparison]::OrdinalIgnoreCase)
}
function Assert-NoReparseAncestors([string]$Path) {
    $current = $Path
    while ($current) {
        # Get-Item -Force also returns dangling junctions; don't rely on Test-Path.
        $item = Get-Item -LiteralPath $current -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing cleanup through a reparse point: $current"
        }
        $parent = Split-Path -Parent $current
        if ($parent -eq $current) { break }
        $current = $parent
    }
}
function Assert-NoReparseTree([string]$Path) {
    Assert-NoReparseAncestors $Path
    if (-not (Test-Path -LiteralPath $Path -PathType Container)) { return }
    # Walk explicitly; recursive enumeration must never follow a junction.
    foreach ($item in @(Get-ChildItem -LiteralPath $Path -Force)) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Refusing cleanup of a tree containing a reparse point: $($item.FullName)"
        }
        if ($item.PSIsContainer) { Assert-NoReparseTree $item.FullName }
    }
}
function Remove-OwnedPath([string]$Path, [string]$Root) {
    $full = Get-FullLocalPath $Path
    if (-not (Test-Within $full $Root)) { throw "Cleanup path escaped its owner: $full" }
    Assert-NoReparseTree $full
    if (Test-Path -LiteralPath $full) {
        Remove-Item -LiteralPath $full -Recurse -Force -ErrorAction Stop
        if (Test-Path -LiteralPath $full) { throw "Could not remove $full" }
    }
}
function Get-InstallRoots([string]$InstallDirectory, [string]$LocalAppData) {
    $install = Get-FullLocalPath $InstallDirectory
    $local = Get-FullLocalPath $LocalAppData
    $data = Join-Path $local 'EvoHime'
    $default = Join-Path $local 'Programs\EvoHime'
    if ((Test-Within $install $data) -or (Test-Within $data $install)) { throw 'Installation and data directories overlap.' }
    foreach ($system in @($env:SystemRoot, $env:ProgramFiles, [Environment]::GetEnvironmentVariable('ProgramFiles(x86)'), $env:USERPROFILE)) {
        if ($system -and (Test-Within (Get-FullLocalPath $system) $install)) { throw "Unsafe installation location: $install" }
    }
    if ($env:SystemRoot -and (Test-Within $install (Get-FullLocalPath $env:SystemRoot))) {
        throw "Unsafe Windows installation location: $install"
    }
    Assert-NoReparseAncestors $install
    Assert-NoReparseAncestors $data
    $owned = (Test-Path -LiteralPath (Join-Path $install 'evohime.bootstrap.json') -PathType Leaf) -or
        (Test-Path -LiteralPath (Join-Path $install 'evohime.components.json') -PathType Leaf) -or
        ((Test-Path -LiteralPath (Join-Path $install 'EvoHime.exe') -PathType Leaf) -and
         (Test-Path -LiteralPath (Join-Path $install 'evohime-core.exe') -PathType Leaf)) -or
        ((Test-Path -LiteralPath (Join-Path $install 'evohime-updater.exe') -PathType Leaf) -and
         ((Test-Path -LiteralPath (Join-Path $install 'updater\EvoHimeUpdater.exe') -PathType Leaf) -or
          (Test-Path -LiteralPath (Join-Path $install 'EvoHimeUpdater.exe') -PathType Leaf)))
    if (-not $owned -and $install.Equals($default, [StringComparison]::OrdinalIgnoreCase) -and
        (Test-Path -LiteralPath $install -PathType Container)) {
        # Old Inno uninstallers can leave only components downloaded after setup.
        $owned = @(Get-ChildItem -LiteralPath $install -Force | Where-Object {
            $_.Name -match '^(evohime-[a-z0-9-]+\.exe|EvoHime(?:Updater)?\.exe|ui-bundles|core-assets)$'
        }).Count -gt 0
    }
    if (-not $owned -and (Test-Path -LiteralPath $install -PathType Container) -and
        @(Get-ChildItem -LiteralPath $install -Force | Where-Object { $_.Name -notmatch '^(unins\d+\.(exe|dat|msg)|cleanup-runtime\.ps1)$' }).Count -gt 0) {
        throw "The selected directory is not an identified EvoHime installation: $install"
    }
    [pscustomobject]@{ Install = $install; Data = $data; Default = $default; Owned = $owned }
}
function Test-OwnedExecutable([string]$Path, $Roots) {
    if (-not $Path) { return $false }
    try { $full = Get-FullLocalPath $Path } catch { return $false }
    $name = [IO.Path]::GetFileName($full)
    if ($Roots.Owned -and (Test-Within $full $Roots.Install) -and
        $name -match '^(EvoHime(?:Updater)?|evohime-[a-z0-9-]+|eva|chrome_crashpad_handler)\.exe$') {
        return $true
    }
    $state = Join-Path $Roots.Data 'update-state'
    (Test-Within $full $state) -and $name -match '^(updater-(fallback|previous|legacy-previous|recovery-previous-[a-z0-9-]+)|EvoHimeUpdater|evohime-updater)\.exe$'
}
function Get-CommandExecutable([string]$Command) {
    if (-not $Command) { return '' }
    $expanded = [Environment]::ExpandEnvironmentVariables($Command.Trim())
    if ($expanded -match '^"([^"]+\.exe)"(?:\s|$)') { return $Matches[1] }
    if ($expanded -match '^([^\s"]+\.exe)(?:\s|$)') { return $Matches[1] }
    return ''
}
function Stop-OwnedRegistrations($Roots) {
    # Current desktop supervisor runs ordinary child processes, not a Windows
    # service or Task Scheduler task. Clean legacy registrations only when both
    # the product name and every launch target prove ownership.
    foreach ($task in @(Get-ScheduledTask | Where-Object { $_.TaskName -match '^EvoHime(?:Updater|Supervisor|Core|Listener)?(?:$|[-_. ])' })) {
        $actions = @($task.Actions)
        if ($actions.Count -eq 0) { continue }
        $foreign = @($actions | Where-Object {
            -not $_.PSObject.Properties['Execute'] -or -not $_.Execute -or -not (Test-OwnedExecutable ([Environment]::ExpandEnvironmentVariables($_.Execute.Trim('"'))) $Roots)
        })
        if ($foreign.Count -ne 0) { continue }
        Disable-ScheduledTask -InputObject $task | Out-Null
        if ($task.State -eq 'Running') { Stop-ScheduledTask -InputObject $task }
        Unregister-ScheduledTask -InputObject $task -Confirm:$false
    }
    foreach ($service in @(Get-CimInstance Win32_Service | Where-Object { $_.Name -match '^EvoHime(?:Updater|Supervisor|Core|Listener)?(?:$|[-_. ])' })) {
        if (-not (Test-OwnedExecutable (Get-CommandExecutable $service.PathName) $Roots)) { continue }
        if ($service.State -ne 'Stopped') { Stop-Service -Name $service.Name -ErrorAction Stop }
        & "$env:SystemRoot\System32\sc.exe" delete $service.Name | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Unable to unregister service $($service.Name)" }
    }
}
function Test-BootstrapProcess($Process, $Roots) {
    if ($Process.Name -ne 'cmd.exe' -or -not $Process.ExecutablePath -or -not $Process.CommandLine) { return $false }
    if ($Process.ExecutablePath -notin @("$env:SystemRoot\System32\cmd.exe", "$env:SystemRoot\SysWOW64\cmd.exe")) { return $false }
    $state = Join-Path $Roots.Data 'update-state'
    $prefix = [regex]::Escape($state + '\')
    if ($Process.CommandLine -match ('(?i)' + $prefix + 'updater-bootstrap-\d+\.cmd(?=["\s]|$)')) { return $true }
    # The Rust worker launches cmd with update-state as its working directory
    # and only the script basename in its command line. CIM does not expose
    # that working directory. Require the exact relative basename plus both
    # matching owned files instead of guessing process ownership by name.
    if ($Process.CommandLine -match '(?i)(?:^|["\s])(updater-bootstrap-\d+\.cmd)(?=["\s]|$)') {
        $scriptName = $Matches[1]
        return (Test-Path -LiteralPath (Join-Path $state $scriptName) -PathType Leaf) -and
            (Test-Path -LiteralPath (Join-Path $state 'updater-relaunch.pending') -PathType Leaf)
    }
    return $false
}
function Stop-OwnedProcesses($Roots) {
    $deadline = (Get-Date).AddSeconds(30)
    # A legacy bootstrap can rewrite the newly installed updater after setup.
    # Do not race a live .cmd transaction; ask for retry rather than interrupt
    # its moves or rollback in the middle.
    do {
        $bootstrap = @(Get-CimInstance Win32_Process | Where-Object { Test-BootstrapProcess $_ $Roots })
        if ($bootstrap.Count -eq 0) { break }
        Start-Sleep -Milliseconds 500
    } while ((Get-Date) -lt $deadline)
    if ($bootstrap.Count -ne 0) { throw 'An updater bootstrap transaction is active. Wait for it to finish or restart Windows, then retry.' }
    $snapshot = @(Get-CimInstance Win32_Process | Where-Object { Test-OwnedExecutable $_.ExecutablePath $Roots })
    foreach ($process in $snapshot) {
        if ($process.Name -match '^EvoHime(?:Updater)?\.exe$') {
            $live = Get-Process -Id $process.ProcessId -ErrorAction SilentlyContinue
            if ($live -and $live.Path -eq $process.ExecutablePath) { $null = $live.CloseMainWindow() }
        }
    }
    if ($snapshot.Count -gt 0) { Start-Sleep -Seconds 3 }
    for ($round = 0; $round -lt 6; $round++) {
        if (@(Get-CimInstance Win32_Process | Where-Object { Test-BootstrapProcess $_ $Roots }).Count -ne 0) {
            throw 'An updater bootstrap transaction started while closing EvoHime; retry after it finishes.'
        }
        $snapshot = @(Get-CimInstance Win32_Process | Where-Object { Test-OwnedExecutable $_.ExecutablePath $Roots } |
            Sort-Object @{ Expression = { if ($_.Name -match '^EvoHime(?:Updater)?\.exe$') { 0 } elseif ($_.Name -eq 'evohime-supervisor.exe') { 1 } else { 2 } } })
        if ($snapshot.Count -eq 0) {
            if (@(Get-CimInstance Win32_Process | Where-Object { Test-BootstrapProcess $_ $Roots }).Count -ne 0) {
                throw 'An updater bootstrap transaction started while closing EvoHime; retry after it finishes.'
            }
            return
        }
        foreach ($process in $snapshot) {
            $live = Get-CimInstance Win32_Process -Filter "ProcessId = $($process.ProcessId)"
            if ($live -and $live.CreationDate -eq $process.CreationDate -and $live.ExecutablePath -eq $process.ExecutablePath -and
                (Test-OwnedExecutable $live.ExecutablePath $Roots)) {
                Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue
            }
        }
        Start-Sleep -Milliseconds 500
    }
    throw 'EvoHime processes are still active. Close EvoHime or restart Windows, then retry.'
}
function Get-InstallCleanupPaths($Roots) {
    if (-not $Roots.Owned -or -not (Test-Path -LiteralPath $Roots.Install -PathType Container)) { return }
    # Disposable downloaded product components at the install root; leave
    # unrelated files and Inno's active uninstaller alone.
    foreach ($entry in @(Get-ChildItem -LiteralPath $Roots.Install -Force)) {
        if ($entry.Name -match '^(updater|resources|locales|ui-bundles|core-assets|swiftshader|EvoHime(?:Updater)?\.exe|evohime-[a-z0-9-]+\.exe(?:\.(next|part))?|evohime\.(bootstrap|components|manifest)\.json(?:\.(next|tmp|part))?|eva\.exe|elevate\.exe|chrome[^\\]*\.pak|(d3dcompiler_47|dxcompiler|dxil|ffmpeg|libEGL|libGLESv2|vk_swiftshader|vulkan-1)\.dll|icudtl\.dat|[a-z0-9_-]*snapshot\.bin|resources\.pak|LICENSE(?:S\.chromium\.html|\.electron\.txt)|vk_swiftshader_icd\.json|ui-active\.json|(shell-host|ui-bundle|core|core-assets|supervisor|cli|analysis-worker|listener|listener-runtime|transaction|updater|verifier|hive|evals|media-voice|research|remote-a2a|ambient|computer-use|workflow-engine|rag-memory|tools-workspace|tools-exec|model-adapters|model-router)\.zip)$') {
            $entry.FullName
        }
    }
}
function Get-DataCleanupPaths($Roots, [string]$Mode, [bool]$Purge) {
    if ($Purge) { $Roots.Data; return }
    foreach ($name in @('update-state','update-staging','tools\listener')) {
        Join-Path $Roots.Data $name
    }
    if ($Mode -eq 'Uninstall') {
        Join-Path $Roots.Data 'source'
        Join-Path $Roots.Data 'update.json'
    }
}
function Invoke-Cleanup($Roots, [string]$Mode, [bool]$Purge) {
    if ($Purge -and $Mode -ne 'Uninstall') { throw 'User data can only be removed on explicit uninstall.' }
    $installPaths = @(Get-InstallCleanupPaths $Roots)
    $dataPaths = @(Get-DataCleanupPaths $Roots $Mode $Purge)
    # Validate all candidates before modifying anything. In particular never let
    # Inno's normal removal follow a junction in an installed component tree.
    Assert-NoReparseTree $Roots.Install
    foreach ($path in $dataPaths) { Assert-NoReparseTree $path }
    Stop-OwnedRegistrations $Roots
    Stop-OwnedProcesses $Roots
    foreach ($path in $dataPaths) { Remove-OwnedPath $path $Roots.Data }
    foreach ($path in $installPaths) { Remove-OwnedPath $path $Roots.Install }
}
if (-not $LibraryOnly) {
    try {
        $roots = Get-InstallRoots $InstallDirectory $env:LOCALAPPDATA
        Invoke-Cleanup $roots $Mode ([bool]$RemoveUserData)
        exit 0
    } catch {
        if ($LogPath) { Set-Content -LiteralPath $LogPath -Value $_.Exception.Message -Encoding UTF8 }
        Write-Error $_.Exception.Message -ErrorAction Continue
        exit 1
    }
}