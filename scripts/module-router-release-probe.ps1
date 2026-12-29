# Only the fallback for an automatically selected module uses these GETs.
# Never infer absence from a network failure or from the paginated list.
function Get-ModuleRouterApiObject {
    param([string]$Repository, [string]$Path, [string]$Accept = 'application/vnd.github+json', [switch]$AllowNotFound)
    $headers = @{
        Authorization = "Bearer $env:GH_TOKEN"
        Accept = $Accept
        'X-GitHub-Api-Version' = '2022-11-28'
        'User-Agent' = 'EvoHime-module-router'
    }
    # Invoke-WithRetry has its own $AllowNotFound switch. PowerShell's
    # dynamic scope would otherwise read that (unset) switch inside the block.
    $allowMissingModuleRouterResource = $AllowNotFound.IsPresent
    return Invoke-WithRetry -FailureMessage "Не удалось проверить точный ресурс GitHub: $Path." -Command {
        $response = Invoke-WebRequest -Uri "https://api.github.com/repos/$Repository/$Path" -Headers $headers -SkipHttpErrorCheck -TimeoutSec 30 -ErrorAction Stop
        if ([int]$response.StatusCode -eq 404 -and $allowMissingModuleRouterResource) { return $null }
        if ([int]$response.StatusCode -ne 200) { throw "GitHub API HTTP $($response.StatusCode)" }
        $json = if ($response.Content -is [byte[]]) { [System.Text.Encoding]::UTF8.GetString($response.Content) } else { [string]$response.Content }
        if ([string]::IsNullOrWhiteSpace($json)) { throw 'Пустой ответ GitHub API.' }
        $object = $json | ConvertFrom-Json -ErrorAction Stop
        if ($object -isnot [PSCustomObject]) { throw 'Некорректный объект GitHub API.' }
        return $object
    }
}

function Get-ModuleRouterUploadedAsset($Release, [string]$Name) {
    $assets = @($Release.assets | Where-Object { [string]$_.name -ceq $Name })
    if ($assets.Count -ne 1 -or $assets[0].state -cne 'uploaded' -or [int64]$assets[0].id -le 0 -or [int64]$assets[0].size -le 0) {
        throw "В точном релизе $($Release.tag_name) нет единственного загруженного asset $Name."
    }
    return $assets[0]
}

function Assert-ModuleRouterArtifact($Release, [string]$Name, $Size, [string]$Hash) {
    if ([string]::IsNullOrWhiteSpace($Name) -or $Name -match '[\\/:]|\.\.' -or [int64]$Size -le 0 -or $Hash -notmatch '^[0-9a-fA-F]{64}$') {
        throw "Некорректный artifact manifest релиза $($Release.tag_name)."
    }
    $asset = Get-ModuleRouterUploadedAsset $Release $Name
    if ([int64]$asset.size -ne [int64]$Size -or ($asset.digest -and [string]$asset.digest -cne "sha256:$($Hash.ToLowerInvariant())")) {
        throw "Размер или SHA-256 опубликованного asset $Name не совпадает с manifest."
    }
}

function Test-ModuleRouterReleaseAbsent {
    param(
        [string]$Module,
        [string]$Version,
        [string]$ExpectedArtifact,
        [scriptblock]$ReadRelease,
        [scriptblock]$ReadTag,
        [scriptblock]$ReadManifest
    )
    $tag = "module-$Module-v$Version"
    $release = & $ReadRelease $tag
    if ($null -eq $release) {
        if ($null -ne (& $ReadTag $tag)) {
            throw "Тег $tag уже существует, но точный release отсутствует. Автоматический запуск остановлен; тег не изменяется."
        }
        return $true
    }
    # The release is immutable across corrective commits. Do not compare its
    # target commit with the current main SHA or dispatch a duplicate publisher.
    if ([string]$release.tag_name -cne $tag -or $release.draft -isnot [bool] -or $release.draft -or
        $release.prerelease -isnot [bool] -or $release.prerelease -or -not $release.published_at) {
        throw "Точный release $tag не является опубликованным стабильным релизом."
    }
    $manifestName = if ($Module -eq 'listener-runtime') { 'listener-runtime.json' } else { "$Module.manifest.json" }
    $manifestAsset = Get-ModuleRouterUploadedAsset $release $manifestName
    $manifest = & $ReadManifest ([int64]$manifestAsset.id)
    if ($null -eq $manifest -or [string]$manifest.module -cne $Module -or [string]$manifest.version -cne $Version) {
        throw "Manifest точного релиза $tag не соответствует модулю и версии."
    }
    if ($Module -eq 'listener-runtime') {
        # The listener runtime is a set of assets, not a single ZIP.
        if ($manifest.schema -ne 1 -or @($manifest.files | Where-Object { $_.role -eq 'whisper_dll' }).Count -eq 0 -or @($manifest.models | Where-Object { $null -ne $_ }).Count -eq 0) {
            throw "Некорректный listener-runtime manifest релиза $tag."
        }
        $names = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($entry in @($manifest.files) + @($manifest.models)) {
            $name = [string]$entry.name
            if ($name -match '[\\:]|\.\.|^/|/$' -or -not $names.Add($name)) { throw "Некорректное имя listener-runtime asset: $name." }
            Assert-ModuleRouterArtifact $release ($name.Split('/')[-1]) $entry.size ([string]$entry.sha256)
        }
    } else {
        if ([string]$manifest.schema -cne 'evohime.module-release.v1' -or [string]$manifest.release_tag -cne $tag -or
            [string]$manifest.artifact -cne $ExpectedArtifact) {
            throw "Manifest точного релиза $tag не соответствует контракту artifact."
        }
        Assert-ModuleRouterArtifact $release $ExpectedArtifact $manifest.size ([string]$manifest.sha256)
    }
    return $false
}
