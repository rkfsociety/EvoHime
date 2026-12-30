#Requires -Version 7.0
param(
  # Итоговая точка сравнения. По умолчанию origin/main; конкретный коммит или
  # HEAD~1 удобны для локальной проверки отдельных уходящих коммитов.
  [string]$BaseRef = 'origin/main'
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Некомпилирующая проверка релизных метаданных перед push:
# - исходники публикуемого модуля изменены -> его версия обязана быть поднята;
# - поднятая версия требует секции в release-notes/<module>.md;
# - поднятая версия требует свободного тега module-<module>-v<версия> в origin.
# Сборка, тесты и typecheck выполняются только в CI.
# Статический rustfmt --check повторяет CI-format gate, не меняет исходники.

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
  $baseRef = $BaseRef
  git rev-parse --verify $baseRef *> $null
  if ($LASTEXITCODE -ne 0) {
    $baseRef = 'HEAD~1'
  }

  $changedFiles = @(git diff --name-only "${baseRef}..HEAD")
  if ($LASTEXITCODE -ne 0) {
    throw "Failed to collect changed files against $baseRef"
  }
  if ($changedFiles.Count -eq 0) {
    Write-Host "pre-push-check: no outgoing changes against $baseRef."
    exit 0
  }

  # Проверяем именно отправляемые Rust-исходники и конфигурацию форматтера.
  # Нельзя подтвердить HEAD по другому состоянию рабочей копии.
  $rustFormatPaths = '(^|/)(Cargo\.toml|\.?rustfmt\.toml|rust-toolchain(\.toml)?)$|\.rs$|(^|/)\.cargo/(config(\.toml)?)$'
  if ($changedFiles | Where-Object { $_ -match $rustFormatPaths }) {
    $dirtyTracked = @(git diff --name-only HEAD)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot verify committed Rust source against the working tree.' }
    $untracked = @(git ls-files --others --exclude-standard)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot verify untracked Rust source before format check.' }
    $dirtyRust = @($dirtyTracked + $untracked | Where-Object { $_ -match $rustFormatPaths })
    if ($dirtyRust.Count -gt 0) {
      throw 'Rust worktree differs from the outgoing commit. Preserve existing changes and verify the exact committed Rust state before push.'
    }
    if (-not (Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue)) {
      throw 'Rust format check unavailable: cargo/rustfmt required. Use an already installed toolchain or report the blocker; do not skip formatting or run a build.'
    }
    Write-Host 'pre-push-check: checking Rust formatting (no build/tests)...'
    # Rustup may otherwise install an absent active toolchain implicitly.
    # Scope the opt-out to this read-only formatter invocation.
    $previousAutoInstall = $env:RUSTUP_AUTO_INSTALL
    try {
      $env:RUSTUP_AUTO_INSTALL = '0'
      & cargo fmt --all -- --check
      if ($LASTEXITCODE -ne 0) {
        throw 'Rust format check failed or rustfmt is unavailable. Correct the reported formatting, or use an already installed Rust formatter; commit the verified changes before push.'
      }
    } finally {
      $env:RUSTUP_AUTO_INSTALL = $previousAutoInstall
    }
    Write-Host 'pre-push-check: Rust formatting passed.'
  }

  $manifest = Get-Content -LiteralPath (Join-Path $repoRoot 'modules.manifest.json') -Raw | ConvertFrom-Json

  # --- 1. Исходные области модулей: пути из `paths:` их workflow -------------
  function Get-WorkflowSourcePaths([string]$workflowRel) {
    $wfPath = Join-Path $repoRoot $workflowRel
    if (-not (Test-Path -LiteralPath $wfPath -PathType Leaf)) { return @() }
    $wfRaw = Get-Content -LiteralPath $wfPath -Raw
    $entries = @()
    if ($wfRaw -match '(?s)paths:\s*\[([^\]]*)\]') {
      $entries = @($Matches[1] -split ',' | ForEach-Object { $_.Trim().Trim('"', "'") } | Where-Object { $_ })
    } elseif ($wfRaw -match '(?ms)paths:\s*\r?\n((?:[ \t]*-[ \t]*[^\r\n]+\r?\n)+)') {
      $entries = @($Matches[1] -split '\r?\n' | ForEach-Object {
        if ($_ -match '^[ \t]*-[ \t]*(.+?)\s*$') { $Matches[1].Trim('"', "'") }
      } | Where-Object { $_ })
    }
    # Релизные метаданные и сами workflow не считаются исходниками модуля.
    return @($entries | Where-Object { $_ -notmatch '^(release-versions/|release-notes/|\.github/)' })
  }

  # Пути, встречающиеся в нескольких модулях (общие контракты, Cargo.lock,
  # общие каталоги тестов), не требуют автоподъятия версий: владелец решает,
  # для каких модулей изменение значимо, а пути существуют ради PR-триггеров CI.
  $pathOwners = @{}
  foreach ($mod in $manifest.modules) {
    foreach ($entry in (Get-WorkflowSourcePaths $mod.workflow)) {
      if (-not $pathOwners.ContainsKey($entry)) {
        $pathOwners[$entry] = [System.Collections.Generic.List[string]]::new()
      }
      $pathOwners[$entry].Add([string]$mod.id)
    }
  }

  function ConvertTo-GlobRegex([string]$pattern) {
    $sb = [System.Text.StringBuilder]::new()
    [void]$sb.Append('^')
    for ($i = 0; $i -lt $pattern.Length; $i++) {
      $c = $pattern[$i]
      if ($c -eq '*') {
        if ($i + 1 -lt $pattern.Length -and $pattern[$i + 1] -eq '*') {
          [void]$sb.Append('.*')
          $i++
        } else {
          [void]$sb.Append('[^/]*')
        }
      } elseif ($c -match '[\\\.\+\?\(\)\[\]\{\}\|\^\$]') {
        [void]$sb.Append('\').Append($c)
      } else {
        [void]$sb.Append($c)
      }
    }
    [void]$sb.Append('$')
    return $sb.ToString()
  }

  $dedicated = @{}
  $sharedGlobs = [System.Collections.Generic.List[string]]::new()
  foreach ($glob in $pathOwners.Keys) {
    if ($pathOwners[$glob].Count -eq 1) {
      $dedicated[$glob] = ConvertTo-GlobRegex $glob
    } else {
      $sharedGlobs.Add($glob)
    }
  }

  $touchedModules = [System.Collections.Generic.HashSet[string]]::new()
  $touchedShared = [System.Collections.Generic.List[string]]::new()
  foreach ($file in $changedFiles) {
    # This separate source is included solely by a cfg(test) module. Verify
    # the declaration remains present on both sides before classifying it.
    if ($file -ceq 'crates/evohime-local-storage/src/hive_project_specialist_store_tests.rs') {
      $modulePath = 'crates/evohime-local-storage/src/hive_project_specialist_store.rs'
      $before = @(git show "${baseRef}:${modulePath}" 2>$null) -join "`n"
      $beforeOk = $LASTEXITCODE -eq 0
      $after = @(git show "HEAD:${modulePath}" 2>$null) -join "`n"
      $afterOk = $LASTEXITCODE -eq 0
      $testOnly = [regex]::new('(?m)^#\[cfg\(test\)\]\r?\n#\[path = "hive_project_specialist_store_tests\.rs"\]\r?\nmod tests;\s*$')
      if ($beforeOk -and $afterOk -and $before -ceq $after -and $testOnly.IsMatch($before)) { continue }
    }
    # These files end with a test module. Changes confined to that module
    # do not change the published production code.
    if ($file -in @(
      'crates/evohime-core/src/core_agent.rs',
      'crates/evohime-core/src/hive_delegation/manual_specialists.rs',
      'crates/evohime-hive/src/settings.rs',
      'crates/evohime-hive-contract/src/settings.rs',
      'crates/evohime-model-router/src/local_inference_scheduler.rs'
    )) {
      $before = @(git show "${baseRef}:${file}" 2>$null) -join "`n"
      $beforeOk = $LASTEXITCODE -eq 0
      $after = @(git show "HEAD:${file}" 2>$null) -join "`n"
      $afterOk = $LASTEXITCODE -eq 0
      $testModule = [regex]::new($(if ($file -ceq 'crates/evohime-core/src/core_agent.rs') { '(?m)^#\[cfg\(test\)\]\r?\nmod hive_specialist_pin_tests \{' } else { '(?m)^#\[cfg\(test\)\]\r?\nmod tests \{' }))
      $oldMarker = $testModule.Match($before)
      $newMarker = $testModule.Match($after)
      if ($beforeOk -and $afterOk -and $oldMarker.Success -and $newMarker.Success -and
          $before.Substring(0, $oldMarker.Index) -ceq $after.Substring(0, $newMarker.Index)) {
        continue
      }
    }
    $matched = $false
    foreach ($glob in $dedicated.Keys) {
      $isDirPattern = $glob.EndsWith('/')
      if (($isDirPattern -and $file.StartsWith($glob)) -or
          (-not $isDirPattern -and $file -match $dedicated[$glob])) {
        [void]$touchedModules.Add($pathOwners[$glob][0])
        $matched = $true
        break
      }
    }
    if (-not $matched) {
      foreach ($glob in $sharedGlobs) {
        $isDirPattern = $glob.EndsWith('/')
        if (($isDirPattern -and $file.StartsWith($glob)) -or
            (-not $isDirPattern -and $file -match (ConvertTo-GlobRegex $glob))) {
          $touchedShared.Add($file)
          break
        }
      }
    }
  }

  if ($touchedShared.Count -gt 0) {
    $sample = (($touchedShared | Sort-Object -Unique) | Select-Object -First 3) -join ', '
    Write-Host ("pre-push-check: note - {0} changed file(s) match shared module paths ({1}...); bump versions only for modules where the change is meaningful." -f $touchedShared.Count, $sample)
  }

  # --- 2. Версии и заметки затронутых модулей --------------------------------
  function ConvertTo-ReleaseVersion([string]$text) {
    if ($text -notmatch '^(\d+)\.(\d+)\.(\d+)$') { return $null }
    return [pscustomobject]@{
      Text = $Matches[0]
      Parts = @([int]$Matches[1], [int]$Matches[2], [int]$Matches[3])
    }
  }

  $failures = [System.Collections.Generic.List[string]]::new()
  $raisedModules = [System.Collections.Generic.List[string]]::new()

  foreach ($mod in $manifest.modules) {
    $id = [string]$mod.id
    $versionFile = [string]$mod.version_file
    $versionPath = Join-Path $repoRoot $versionFile
    if (-not (Test-Path -LiteralPath $versionPath -PathType Leaf)) {
      $failures.Add("Missing version file for '$id': $versionFile")
      continue
    }
    $headText = (Get-Content -LiteralPath $versionPath -Raw).Trim()
    $headVersion = ConvertTo-ReleaseVersion $headText
    if ($null -eq $headVersion) {
      $failures.Add("Invalid version in ${versionFile}: '$headText'")
      continue
    }

    $baseOutput = @(git show "${baseRef}:$versionFile" 2>$null)
    $baseVersion = $null
    if ($LASTEXITCODE -eq 0 -and $baseOutput.Count -gt 0) {
      $baseVersion = ConvertTo-ReleaseVersion (($baseOutput -join '').Trim())
    }

    $raised = if ($null -eq $baseVersion) {
      $true
    } else {
      $cmp = 0
      for ($i = 0; $i -lt 3; $i++) {
        if ($headVersion.Parts[$i] -gt $baseVersion.Parts[$i]) { $cmp = 1; break }
        if ($headVersion.Parts[$i] -lt $baseVersion.Parts[$i]) { $cmp = -1; break }
      }
      $cmp -gt 0
    }

    $isTouched = $touchedModules.Contains($id)
    if ($isTouched -and -not $raised) {
      $failures.Add("Sources of module '$id' changed in outgoing commits, but $versionFile was not raised (still $($headVersion.Text)). Bump the version per project rule 14.")
    }
    if ($raised -and -not $isTouched) {
      Write-Host "pre-push-check: note - version of '$id' raised without dedicated source changes; the module workflow will rebuild."
    }
    if (-not $raised) { continue }

    $raisedModules.Add("${id}@$($headVersion.Text)")
    $notesPath = Join-Path $repoRoot "release-notes/$id.md"
    if (Test-Path -LiteralPath $notesPath -PathType Leaf) {
      $notes = Get-Content -LiteralPath $notesPath -Raw
      $versionHeaders = @([regex]::Matches($notes, '(?m)^##\s+(\d+\.\d+\.\d+)\s*$') | ForEach-Object { $_.Groups[1].Value })
      $sectionCount = @($versionHeaders | Where-Object { $_ -eq $headVersion.Text }).Count
      if ($sectionCount -eq 0) {
        $failures.Add("release-notes/$id.md has no '## $($headVersion.Text)' section for the raised version (project rule 14).")
      } elseif ($sectionCount -gt 1) {
        $failures.Add("release-notes/$id.md has $sectionCount '## $($headVersion.Text)' sections; expected exactly one.")
      }
      # Публикуются только свежие релизы, поэтому в заметках хранится единственная
      # секция текущей версии; секции прошлых версий никуда не попадают.
      $staleHeaders = @($versionHeaders | Where-Object { $_ -ne $headVersion.Text })
      if ($staleHeaders.Count -gt 0) {
        $failures.Add("release-notes/$id.md has stale version sections ($($staleHeaders -join ', ')); keep only the '## $($headVersion.Text)' section — old module releases are deleted, so old notes are never used.")
      }
    } else {
      Write-Host "pre-push-check: note - no release-notes/$id.md; skipped notes check for '$id'."
    }
  }

  # --- 3. Теги: поднятая версия должна иметь свободный тег в origin ----------
  if ($raisedModules.Count -gt 0) {
    $remoteTags = @(git ls-remote origin 'refs/tags/module-*')
    if ($LASTEXITCODE -ne 0) {
      $failures.Add('git ls-remote failed; cannot verify release tags in origin.')
    } else {
      foreach ($entry in $raisedModules) {
        $entryParts = $entry -split '@', 2
        $tag = "module-$($entryParts[0])-v$($entryParts[1])"
        if (@($remoteTags) -match [regex]::Escape("refs/tags/$tag")) {
          $failures.Add("Tag '$tag' already exists in origin; raise the version of '$($entryParts[0])' further or the release build will not start.")
        }
      }
    }
  }

  # Web installer embeds the updater package. Router rebuilds it when the updater
  # changes, so an unchanged installer tag would bind new bytes to an old commit.
  $installerVersionFile = 'release-versions/installer.txt'
  $updaterRaised = @($raisedModules | Where-Object { $_ -like 'updater@*' }).Count -gt 0
  $installerRaised = $changedFiles -contains $installerVersionFile
  if ($updaterRaised -and -not $installerRaised) {
    $failures.Add('Updater version was raised; also raise installer.txt and update installer release notes.')
  }
  if ($installerRaised) {
    $installerHead = ConvertTo-ReleaseVersion ((Get-Content -LiteralPath (Join-Path $repoRoot $installerVersionFile) -Raw).Trim())
    $installerBaseText = @(git show "${baseRef}:$installerVersionFile" 2>$null)
    $installerBaseVersion = if ($LASTEXITCODE -eq 0) { ConvertTo-ReleaseVersion (($installerBaseText -join '').Trim()) } else { $null }
    if ($null -eq $installerHead -or $null -eq $installerBaseVersion -or
        $installerHead.Parts[0] -ne $installerBaseVersion.Parts[0] -or
        $installerHead.Parts[1] -ne $installerBaseVersion.Parts[1] -or
        $installerHead.Parts[2] -ne ($installerBaseVersion.Parts[2] + 1)) {
      $failures.Add('Installer version must increase by exactly one in the final component.')
    } else {
      $installerNotes = Join-Path $repoRoot 'release-notes/installer.md'
      $installerHeaders = if (Test-Path -LiteralPath $installerNotes -PathType Leaf) {
        @([regex]::Matches((Get-Content -LiteralPath $installerNotes -Raw), '(?m)^##\s+(\d+\.\d+\.\d+)\s*$') | ForEach-Object { $_.Groups[1].Value })
      } else { @() }
      if (@($installerHeaders).Count -ne 1 -or @($installerHeaders)[0] -ne $installerHead.Text) {
        $failures.Add("Installer notes must contain only '## $($installerHead.Text)'.")
      }
      $installerTag = "installer-v$($installerHead.Text)"
      $installerTags = @(git ls-remote origin "refs/tags/$installerTag")
      if ($LASTEXITCODE -ne 0 -or $installerTags.Count -gt 0) {
        $failures.Add("Installer tag '$installerTag' is not verified free in origin.")
      }
    }
  }

  # Согласованность реестра с маркерами и workflow — только при изменении метаданных.
  if ($changedFiles | Where-Object { $_ -match '^(release-versions/|release-notes/|modules\.manifest\.json)' }) {
    Write-Host 'pre-push-check: validating modules.manifest.json...'
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'check-modules-manifest.ps1')
    if ($LASTEXITCODE -ne 0) {
      throw 'check-modules-manifest.ps1 failed.'
    }
  }

  if ($failures.Count -gt 0) {
    Write-Host 'pre-push-check: FAILED:'
    foreach ($failure in $failures) {
      Write-Host ("  - " + $failure)
    }
    exit 1
  }

  Write-Host 'pre-push-check: version and release-notes checks passed.'
} finally {
  Pop-Location
}
