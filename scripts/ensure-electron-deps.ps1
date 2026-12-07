function Invoke-LocalBuildCommand {
    param(
        [Parameter(Mandatory)] [string]$Command,
        [Parameter(Mandatory)] [string[]]$Arguments,
        [Parameter(Mandatory)] [string]$WorkingDirectory
    )

    Push-Location $WorkingDirectory
    try {
        & $Command @Arguments
        if ($LASTEXITCODE -ne 0) {
            throw "Команда '$Command $($Arguments -join ' ')' завершилась с кодом $LASTEXITCODE."
        }
    }
    finally {
        Pop-Location
    }
}

function Get-ElectronDependencyFingerprint {
    param([Parameter(Mandatory)] [string]$ElectronRoot)

    $files = @(
        'package-lock.json',
        'scripts/installer-allowlist.json',
        'scripts/postinstall-allowlist.mjs'
    )
    $parts = foreach ($relativePath in $files) {
        $path = Join-Path $ElectronRoot ($relativePath.Replace('/', [System.IO.Path]::DirectorySeparatorChar))
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Не найден файл Electron-зависимостей: $path"
        }
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        "$relativePath`:$hash"
    }

    $bytes = [System.Text.Encoding]::UTF8.GetBytes(($parts -join "`n"))
    [Convert]::ToHexString([System.Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
}

function Ensure-ElectronDependencies {
    param([Parameter(Mandatory)] [string]$ElectronRoot)

    $electronRootPath = (Resolve-Path -LiteralPath $ElectronRoot).Path
    $nodeModules = Join-Path $electronRootPath 'node_modules'
    $lockPath = Join-Path $electronRootPath 'package-lock.json'
    if (-not (Test-Path -LiteralPath $lockPath -PathType Leaf)) {
        throw "Не найден lock-файл Electron: $lockPath"
    }

    $lockDigest = (Get-FileHash -LiteralPath $lockPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $localDigest = Get-ElectronDependencyFingerprint -ElectronRoot $electronRootPath
    $lockMarker = Join-Path $nodeModules '.evohime-deps'
    $localMarker = Join-Path $nodeModules '.evohime-local-deps'
    $electronVite = Join-Path $nodeModules 'electron-vite\bin\electron-vite.js'
    $installedLockDigest = if (Test-Path -LiteralPath $lockMarker -PathType Leaf) {
        (Get-Content -LiteralPath $lockMarker -Raw).Trim()
    } else { '' }
    $installedLocalDigest = if (Test-Path -LiteralPath $localMarker -PathType Leaf) {
        (Get-Content -LiteralPath $localMarker -Raw).Trim()
    } else { '' }

    $dependenciesNeedInstall = (
        -not (Test-Path -LiteralPath $nodeModules -PathType Container) -or
        -not (Test-Path -LiteralPath $electronVite -PathType Leaf) -or
        $installedLockDigest -ne $lockDigest
    )
    if ($dependenciesNeedInstall) {
        Write-Host 'Electron-зависимости отсутствуют или изменились — выполняю npm ci.'
        Invoke-LocalBuildCommand -Command 'npm' -Arguments @('ci', '--ignore-scripts') -WorkingDirectory $electronRootPath
        Invoke-LocalBuildCommand -Command 'node' -Arguments @('scripts/postinstall-allowlist.mjs') -WorkingDirectory $electronRootPath
        Set-Content -LiteralPath $lockMarker -Value $lockDigest -NoNewline -Encoding ascii
        Set-Content -LiteralPath $localMarker -Value $localDigest -NoNewline -Encoding ascii
        return
    }

    if ($installedLocalDigest -ne $localDigest) {
        Write-Host 'Lock-файл не изменился; повторно применяю только актуальный allow-list установщиков.'
        Invoke-LocalBuildCommand -Command 'node' -Arguments @('scripts/postinstall-allowlist.mjs') -WorkingDirectory $electronRootPath
        Set-Content -LiteralPath $localMarker -Value $localDigest -NoNewline -Encoding ascii
        return
    }

    Write-Host 'Electron-зависимости и allow-list не изменились — npm ci пропущен.'
}
