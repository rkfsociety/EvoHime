import { createHash, randomUUID } from 'node:crypto'
import { mkdir, open, readFile, rename, rm, stat, writeFile } from 'node:fs/promises'
import { basename, dirname, join } from 'node:path'
import { unzipSync } from 'fflate'

import { normalizeCommit, type BuildMarker } from './config'
import { githubApiBase } from './commit-status'

const RELEASE_TAG = 'installer'
const INSTALLER_ASSET = 'EvoHime-Setup.exe'
const MANIFEST_ASSET = 'EvoHime-Setup.json'
const COMPONENT_MANIFEST_ASSET = 'evohime.components.json'
const MAX_MANIFEST_BYTES = 64 * 1024
const MAX_INSTALLER_BYTES = 2 * 1024 * 1024 * 1024
const MAX_UI_FILES = 512
const MAX_UI_BYTES = 512 * 1024 * 1024
const MAX_UI_ARCHIVE_BYTES = 128 * 1024 * 1024
const MAX_RELEASE_PAGES = 10
const REQUEST_TIMEOUT_MS = 120_000

export interface ReleaseInstallerManifest {
  readonly commit: string
  readonly branch: string
  readonly asset: string
  readonly sha256: string
  readonly size: number
}

export interface DownloadedInstaller {
  readonly installer: string
  readonly marker: BuildMarker
}

export interface ReleaseComponentManifest {
  readonly schema: 'evohime.component-manifest.v1'
  /** Retained for diagnostics/backward compatibility; never used for selection. */
  readonly components: readonly {
    readonly id: string
    readonly version: string
    readonly artifact: string
    readonly path: string
    readonly size: number
    readonly sha256: string
    readonly required: boolean
    readonly protocol?: string
  }[]
}

export interface DownloadedComponents {
  readonly manifest: ReleaseComponentManifest
  readonly selected: readonly string[]
  readonly files: readonly string[]
}

export interface ModuleReleaseManifest {
  readonly schema: 'evohime.module-release.v1'
  readonly module: string
  readonly version: string
  readonly artifact: string
  readonly size: number
  readonly sha256: string
  readonly dependencies?: readonly string[]
}

export interface ReleaseInstallerDeps {
  readonly fetch?: typeof globalThis.fetch
  readonly now?: () => number
  readonly onProgress?: (downloadedBytes: number, totalBytes: number) => void
}

/** Reads the commit represented by the currently published installer. */
export async function readReleaseInstallerCommit(
  repositoryUrl: string,
  branch: string,
  token: string | null,
  deps: ReleaseInstallerDeps = {}
): Promise<string> {
  const apiBase = githubApiBase(repositoryUrl)
  if (!apiBase) throw new Error('GitHub installer: поддерживаются только GitHub-репозитории.')
  const request = deps.fetch ?? globalThis.fetch
  const headers = apiHeaders(token)
  const { release, version } = await getCanonicalInstallerRelease(apiBase, request, headers)
  const manifestUrl = releaseAssetUrl(release, MANIFEST_ASSET, apiBase)
  if (!manifestUrl) throw new Error('GitHub installer: релиз ещё не содержит манифест.')
  const manifestText = await downloadText(manifestUrl, request, { ...headers, accept: 'application/octet-stream' })
  const manifest = parseManifest(manifestText, version)
  if (manifest.branch !== branch) {
    throw new Error(`GitHub installer: манифест относится к ветке ${manifest.branch}, ожидалась ${branch}.`)
  }
  return manifest.commit
}

// The repository Latest release is the versioned installer. Preserve the old
// fixed tag only for repositories that have not migrated to versioned releases.
async function getCanonicalInstallerRelease(
  apiBase: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>
): Promise<{ readonly release: any; readonly version?: string }> {
  const response = await request(`${apiBase}/releases/latest`, { headers, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) })
  if (response.status !== 404) {
    if (!response.ok) throw new Error(`GitHub installer: API ответил ${response.status}.`)
    const payload: unknown = await response.json()
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      throw new Error('GitHub installer: некорректный ответ Latest.')
    }
    const release = payload as Record<string, unknown>
    const tagName = release['tag_name']
    if (typeof tagName !== 'string') throw new Error('GitHub installer: некорректный ответ Latest.')
    if (/^installer-v\d+\.\d+\.\d+$/.test(tagName)) {
      if (release['draft'] || release['prerelease']) throw new Error('GitHub installer: недопустимый статус релиза.')
      return { release, version: tagName.slice('installer-v'.length) }
    }
  }
  const versioned = await getLatestVersionedRelease(apiBase, 'installer-v', request, headers)
  if (versioned) return versioned
  return { release: await getJson(`${apiBase}/releases/tags/${RELEASE_TAG}`, request, headers) }
}

interface ReleaseAsset {
  readonly name?: unknown
  readonly url?: unknown
}

/** Downloads only the CI installer that corresponds to the already-green commit. */
export async function downloadReleaseInstaller(
  repositoryUrl: string,
  branch: string,
  commit: string,
  destination: string,
  token: string | null,
  deps: ReleaseInstallerDeps = {},
  onProgress?: (downloadedBytes: number, totalBytes: number) => void
): Promise<DownloadedInstaller> {
  const normalized = normalizeCommit(commit)
  if (!normalized) throw new Error('GitHub installer: некорректный commit.')
  const apiBase = githubApiBase(repositoryUrl)
  if (!apiBase) throw new Error('GitHub installer: поддерживаются только GitHub-репозитории.')

  const request = deps.fetch ?? globalThis.fetch
  const headers = apiHeaders(token)
  const { release, version } = await getCanonicalInstallerRelease(apiBase, request, headers)
  const assets: readonly ReleaseAsset[] = Array.isArray(release.assets) ? release.assets : []
  const manifestAsset = assets.find((asset: ReleaseAsset) => asset.name === MANIFEST_ASSET)
  const installerAsset = assets.find((asset: ReleaseAsset) => asset.name === INSTALLER_ASSET)
  const manifestUrl = assetUrl(manifestAsset?.url, apiBase)
  const installerUrl = assetUrl(installerAsset?.url, apiBase)
  if (!manifestAsset || !manifestUrl || !installerAsset || !installerUrl) {
    throw new Error('GitHub installer: релиз ещё не содержит установщик и манифест.')
  }

  const manifestText = await downloadText(manifestUrl, request, { ...headers, accept: 'application/octet-stream' })
  const manifest = parseManifest(manifestText, version)
  if (manifest.commit !== normalized || manifest.branch !== branch) {
    throw new Error(`GitHub installer: манифест относится к ${manifest.commit}, ожидался ${normalized}.`)
  }
  if (manifest.asset !== INSTALLER_ASSET) throw new Error('GitHub installer: неверное имя файла установщика.')

  await mkdir(destination, { recursive: true })
  const installer = join(destination, INSTALLER_ASSET)
  const bytes = await downloadBytes(
    installerUrl,
    installer,
    request,
    { ...headers, accept: 'application/octet-stream' },
    onProgress ?? deps.onProgress,
    manifest.size,
    manifest.sha256
  )
  if (bytes !== manifest.size) throw new Error('GitHub installer: размер установщика не совпадает с манифестом.')

  const marker: BuildMarker = { commit: manifest.commit, branch: manifest.branch, builtAtMs: (deps.now ?? Date.now)() }
  await writeFile(join(destination, 'evohime.build.json'), `${JSON.stringify(marker, null, 2)}\n`, 'utf8')
  return { installer, marker }
}

/** Downloads only selected bounded component artifacts from the same release. */
export async function downloadReleaseComponents(
  repositoryUrl: string,
  destination: string,
  selected: readonly string[],
  token: string | null,
  deps: ReleaseInstallerDeps = {}
): Promise<DownloadedComponents> {
  const apiBase = githubApiBase(repositoryUrl)
  if (!apiBase) throw new Error('GitHub components: некорректный repository.')
  if (selected.length === 0 || selected.length > 32 || new Set(selected).size !== selected.length || selected.some((id) => !/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(id))) {
    throw new Error('GitHub components: некорректный selected component set.')
  }
  const request = deps.fetch ?? globalThis.fetch
  const headers = apiHeaders(token)
  const release = await getJson(`${apiBase}/releases/tags/${RELEASE_TAG}`, request, headers)
  const assets: readonly ReleaseAsset[] = Array.isArray(release.assets) ? release.assets : []
  const manifestAsset = assets.find((asset) => asset.name === COMPONENT_MANIFEST_ASSET)
  const manifestUrl = assetUrl(manifestAsset?.url, apiBase)
  if (!manifestUrl) throw new Error('GitHub components: component manifest отсутствует.')
  const text = await downloadText(manifestUrl, request, { ...headers, accept: 'application/octet-stream' }, 'GitHub components: манифест слишком большой.')
  const manifest = parseComponentManifest(text)
  const chosen = selected.map((id) => {
    const component = manifest.components.find((candidate) => candidate.id === id)
    if (!component) throw new Error(`GitHub components: компонент не найден: ${id}`)
    return component
  })
  await mkdir(destination, { recursive: true })
  const files: string[] = []
  for (const component of chosen) {
    const asset = assets.find((candidate) => candidate.name === component.artifact)
    const url = assetUrl(asset?.url, apiBase)
    if (!url) throw new Error(`GitHub components: артефакт отсутствует: ${component.artifact}`)
    const target = join(destination, component.path)
    await mkdir(dirname(target), { recursive: true })
    if (component.id === 'ui-bundle' && component.size > MAX_UI_ARCHIVE_BYTES) {
      throw new Error('GitHub components: UI archive is too large before extraction.')
    }
    const bytes = await downloadBytes(url, target, request, { ...headers, accept: 'application/octet-stream' }, deps.onProgress, component.size, component.sha256)
    if (bytes !== component.size) throw new Error(`GitHub components: size mismatch: ${component.id}`)
    if (component.id === 'ui-bundle') await extractUiArchive(target, destination)
    files.push(target)
  }
  await writeFile(join(destination, COMPONENT_MANIFEST_ASSET), `${JSON.stringify(manifest, null, 2)}\n`, 'utf8')
  return { manifest, selected: selected.slice(), files }
}

/** Download one independently versioned module release. */
export async function downloadModuleRelease(
  repositoryUrl: string,
  module: string,
  destination: string,
  token: string | null,
  deps: ReleaseInstallerDeps = {}
): Promise<{ readonly manifest: ModuleReleaseManifest; readonly file: string }> {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(module)) throw new Error('GitHub module: некорректный идентификатор.')
  const apiBase = githubApiBase(repositoryUrl)
  if (!apiBase) throw new Error('GitHub module: некорректный repository.')
  const request = deps.fetch ?? globalThis.fetch
  const headers = apiHeaders(token)
  const selectedRelease = await getLatestModuleRelease(apiBase, module, request, headers)
  const assets: readonly ReleaseAsset[] = Array.isArray(selectedRelease.release.assets) ? selectedRelease.release.assets : []
  const manifest = await readModuleReleaseManifestFromAssets(module, assets, apiBase, request, headers, selectedRelease.version)
  const artifact = assets.find((asset) => asset.name === manifest.artifact)
  const artifactUrl = assetUrl(artifact?.url, apiBase)
  if (!artifactUrl) throw new Error(`GitHub module: артефакт ${manifest.artifact} отсутствует.`)
  if (module === 'ui-bundle' && manifest.size > MAX_UI_ARCHIVE_BYTES) {
    throw new Error('GitHub module: UI archive is too large before extraction.')
  }
  await mkdir(destination, { recursive: true })
  const target = join(destination, manifest.artifact)
  const bytes = await downloadBytes(artifactUrl, target, request, { ...headers, accept: 'application/octet-stream' }, deps.onProgress, manifest.size, manifest.sha256)
  if (bytes !== manifest.size) throw new Error(`GitHub module: size mismatch: ${module}`)
  if (module === 'ui-bundle') await extractUiArchive(target, destination)
  return { manifest, file: target }
}

/** Reads only the current module metadata; no binary is downloaded. */
export async function readModuleReleaseManifest(
  repositoryUrl: string,
  module: string,
  token: string | null,
  deps: ReleaseInstallerDeps = {}
): Promise<ModuleReleaseManifest> {
  const apiBase = githubApiBase(repositoryUrl)
  if (!apiBase) throw new Error('GitHub module: некорректный repository.')
  const request = deps.fetch ?? globalThis.fetch
  const headers = apiHeaders(token)
  const selectedRelease = await getLatestModuleRelease(apiBase, module, request, headers)
  const assets: readonly ReleaseAsset[] = Array.isArray(selectedRelease.release.assets) ? selectedRelease.release.assets : []
  return readModuleReleaseManifestFromAssets(module, assets, apiBase, request, headers, selectedRelease.version)
}

async function readModuleReleaseManifestFromAssets(
  module: string,
  assets: readonly ReleaseAsset[],
  apiBase: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>,
  expectedVersion: string
): Promise<ModuleReleaseManifest> {
  const manifestAsset = assets.find((asset) => asset.name === `${module}.manifest.json`)
  const manifestUrl = assetUrl(manifestAsset?.url, apiBase)
  if (!manifestUrl) throw new Error(`GitHub module: manifest ${module} отсутствует.`)
  const manifest = parseModuleManifest(await downloadText(manifestUrl, request, { ...headers, accept: 'application/octet-stream' }, 'GitHub module: manifest слишком большой.'), module)
  if (manifest.version !== expectedVersion) throw new Error(`GitHub module: версия manifest ${manifest.version} не совпадает с release tag ${expectedVersion}.`)
  return manifest
}

async function getLatestModuleRelease(
  apiBase: string,
  module: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>
): Promise<{ readonly release: any; readonly version: string }> {
  const selected = await getLatestVersionedRelease(apiBase, `module-${module}-v`, request, headers)
  if (!selected) throw new Error(`GitHub module: релиз ${module} отсутствует.`)
  return selected
}

async function getLatestVersionedRelease(
  apiBase: string,
  prefix: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>
): Promise<{ readonly release: any; readonly version: string } | null> {
  const releases: any[] = []
  let nextUrl: string | null = `${apiBase}/releases?per_page=100`
  for (let page = 0; nextUrl; page += 1) {
    if (page >= MAX_RELEASE_PAGES) throw new Error('GitHub module: список релизов слишком большой.')
    const result = await getJsonPage(nextUrl, request, headers)
    if (!Array.isArray(result.value)) throw new Error('GitHub module: некорректный список релизов.')
    releases.push(...result.value)
    nextUrl = result.nextUrl
  }
  const candidates = releases.filter((release) => {
    if (release?.draft === true || release?.prerelease === true) return false
    if (typeof release?.tag_name !== 'string' || !release.tag_name.startsWith(prefix)) return false
    return /^\d+\.\d+\.\d+$/.test(release.tag_name.slice(prefix.length))
  })
  candidates.sort((left, right) => compareModuleVersions(String(right.tag_name).slice(prefix.length), String(left.tag_name).slice(prefix.length)))
  if (candidates.length === 0) return null
  const release = candidates[0]
  return { release, version: String(release.tag_name).slice(prefix.length) }
}

function compareModuleVersions(left: string, right: string): number {
  const a = left.split('.').map(Number)
  const b = right.split('.').map(Number)
  for (let index = 0; index < 3; index += 1) {
    if ((a[index] ?? -1) !== (b[index] ?? -1)) return (a[index] ?? -1) - (b[index] ?? -1)
  }
  return 0
}

async function extractUiArchive(archivePath: string, destination: string): Promise<void> {
  const archiveSize = (await stat(archivePath)).size
  if (archiveSize > MAX_UI_ARCHIVE_BYTES) throw new Error('GitHub components: UI archive is too large before extraction.')
  let fileCount = 0
  let declaredBytes = 0
  const archive = unzipSync(await readFile(archivePath), {
    filter: ({ name, originalSize }) => {
      fileCount += 1
      if (fileCount > MAX_UI_FILES) throw new Error('GitHub components: UI archive file count is outside bounds.')
      if (!isSafeUiArchivePath(name)) throw new Error('GitHub components: unsafe UI archive path.')
      if (!Number.isSafeInteger(originalSize) || originalSize < 0 || originalSize > MAX_UI_BYTES - declaredBytes) {
        throw new Error('GitHub components: UI archive is too large after extraction.')
      }
      declaredBytes += originalSize
      return true
    }
  })
  const entries = Object.entries(archive)
  if (entries.length === 0 || entries.length > MAX_UI_FILES) throw new Error('GitHub components: UI archive file count is outside bounds.')
  let hasIndex = false
  const extractionRoot = join(destination, `.ui-bundle-extract-${process.pid}-${randomUUID()}`)
  const publishedRoot = join(destination, 'ui-bundle')
  const previousRoot = join(destination, `.ui-bundle-previous-${process.pid}-${randomUUID()}`)
  let previousMoved = false
  await mkdir(extractionRoot, { recursive: true })
  try {
    for (const [name, bytes] of entries) {
      if (!isSafeUiArchivePath(name)) throw new Error('GitHub components: unsafe UI archive path.')
      const relativeName = name.startsWith('ui-bundle/') ? name.slice('ui-bundle/'.length) : name
      if (relativeName === 'index.html') hasIndex = true
      const target = join(extractionRoot, relativeName)
      await mkdir(dirname(target), { recursive: true })
      await writeFile(target, bytes)
    }
    if (!hasIndex) throw new Error('GitHub components: UI archive has no index.html.')
    await rm(previousRoot, { recursive: true, force: true })
    try {
      await rename(publishedRoot, previousRoot)
      previousMoved = true
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error
    }
    await rename(extractionRoot, publishedRoot)
    await rm(previousRoot, { recursive: true, force: true })
  } catch (error) {
    await rm(extractionRoot, { recursive: true, force: true }).catch(() => {})
    if (previousMoved) {
      await rm(publishedRoot, { recursive: true, force: true }).catch(() => {})
      await rename(previousRoot, publishedRoot).catch(() => {})
    }
    throw error
  }
}

function isSafeUiArchivePath(name: string): boolean {
  return /^[A-Za-z0-9][A-Za-z0-9._/-]{0,259}$/.test(name)
    && !name.includes('..')
    && !name.includes('//')
    && !name.endsWith('/')
}

function releaseAssetUrl(release: any, name: string, apiBase: string): string | null {
  const assets: readonly ReleaseAsset[] = Array.isArray(release?.assets) ? release.assets : []
  const asset = assets.find((candidate: ReleaseAsset) => candidate.name === name)
  return assetUrl(asset?.url, apiBase)
}

function apiHeaders(token: string | null): Record<string, string> {
  const headers: Record<string, string> = {
    accept: 'application/vnd.github+json',
    'user-agent': 'EvoHime-Updater',
    'x-github-api-version': '2022-11-28'
  }
  if (token) headers.authorization = `Bearer ${token}`
  return headers
}

function assetUrl(value: unknown, apiBase: string): string | null {
  if (typeof value !== 'string') return null
  try {
    const candidate = new URL(value)
    const apiOrigin = new URL(apiBase).origin
    return candidate.protocol === 'https:' && candidate.origin === apiOrigin ? candidate.toString() : null
  } catch {
    return null
  }
}

async function getJson(url: string, request: typeof globalThis.fetch, headers: Record<string, string>): Promise<any> {
  return (await getJsonPage(url, request, headers)).value
}

async function getJsonPage(
  url: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>
): Promise<{ readonly value: any; readonly nextUrl: string | null }> {
  const response = await request(url, { headers, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) })
  if (!response.ok) throw new Error(`GitHub installer: API ответил ${response.status}.`)
  return { value: await response.json(), nextUrl: nextPageUrl(response.headers.get('link'), url) }
}

function nextPageUrl(linkHeader: string | null, currentUrl: string): string | null {
  if (!linkHeader) return null
  const origin = new URL(currentUrl).origin
  for (const entry of linkHeader.split(',')) {
    const match = /^<([^>]+)>\s*;\s*rel="([^"]+)"$/.exec(entry.trim())
    const target = match?.[1]
    const relation = match?.[2]
    if (!target || !relation || !relation.split(/\s+/).includes('next')) continue
    try {
      const next = new URL(target, currentUrl)
      if (next.protocol !== 'https:' || next.origin !== origin) throw new Error('origin')
      return next.toString()
    } catch {
      throw new Error('GitHub module: некорректная pagination link.')
    }
  }
  return null
}

async function downloadText(
  url: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>,
  tooLargeMessage = 'GitHub installer: манифест слишком большой.'
): Promise<string> {
  const response = await request(url, { headers, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) })
  if (!response.ok) throw new Error(`GitHub installer: не удалось скачать манифест (${response.status}).`)
  const contentLength = Number(response.headers.get('content-length'))
  if (Number.isFinite(contentLength) && contentLength > MAX_MANIFEST_BYTES) throw new Error(tooLargeMessage)
  if (!response.body) throw new Error('GitHub installer: ответ манифеста не содержит body.')
  const reader = response.body.getReader()
  const decoder = new TextDecoder('utf-8', { fatal: true })
  let downloadedBytes = 0
  let text = ''
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      downloadedBytes += value.byteLength
      if (downloadedBytes > MAX_MANIFEST_BYTES) throw new Error(tooLargeMessage)
      text += decoder.decode(value, { stream: true })
    }
    text += decoder.decode()
    return text
  } catch (error) {
    if (error instanceof TypeError) throw new Error('GitHub installer: манифест содержит некорректный UTF-8.')
    throw error
  } finally {
    await reader.cancel().catch(() => {})
  }
}

async function downloadBytes(
  url: string,
  path: string,
  request: typeof globalThis.fetch,
  headers: Record<string, string>,
  onProgress?: (downloadedBytes: number, totalBytes: number) => void,
  expectedBytes?: number,
  expectedSha256?: string
): Promise<number> {
  if (expectedBytes !== undefined && (expectedBytes <= 0 || expectedBytes > MAX_INSTALLER_BYTES)) {
    throw new Error('GitHub installer: установщик слишком большой.')
  }
  const response = await request(url, { headers, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) })
  if (!response.ok || !response.body) throw new Error(`GitHub installer: не удалось скачать установщик (${response.status}).`)
  const totalBytes = Number(response.headers.get('content-length')) || expectedBytes || 0
  if (totalBytes > MAX_INSTALLER_BYTES) throw new Error('GitHub installer: установщик слишком большой.')
  const temporaryPath = join(dirname(path), `.${basename(path)}.part-${process.pid}-${randomUUID()}`)
  const digest = createHash('sha256')
  let file: Awaited<ReturnType<typeof open>> | undefined = await open(temporaryPath, 'wx')
  let downloadedBytes = 0
  try {
    const reader = response.body.getReader()
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      const chunk = Buffer.from(value)
      downloadedBytes += chunk.byteLength
      if (downloadedBytes > MAX_INSTALLER_BYTES) throw new Error('GitHub installer: установщик слишком большой.')
      if (expectedBytes !== undefined && downloadedBytes > expectedBytes) {
        throw new Error('GitHub installer: размер загруженного файла не совпадает с манифестом.')
      }
      await file.write(chunk)
      digest.update(chunk)
      onProgress?.(downloadedBytes, totalBytes)
    }
    if (expectedBytes !== undefined && downloadedBytes !== expectedBytes) {
      throw new Error('GitHub installer: размер загруженного файла не совпадает с манифестом.')
    }
    if (expectedSha256 !== undefined && digest.digest('hex') !== expectedSha256) {
      throw new Error('GitHub installer: SHA-256 загруженного файла не совпадает с манифестом.')
    }
    await file.sync()
    await file.close()
    file = undefined
    await rename(temporaryPath, path)
  } finally {
    await file?.close().catch(() => {})
    await rm(temporaryPath, { force: true }).catch(() => {})
  }
  return downloadedBytes
}

function parseManifest(text: string, expectedVersion?: string): ReleaseInstallerManifest {
  let value: any
  try { value = JSON.parse(text) } catch { throw new Error('GitHub installer: повреждённый манифест.') }
  if (expectedVersion !== undefined && value?.installerVersion !== expectedVersion) {
    throw new Error(`GitHub installer: версия манифеста не совпадает с release tag ${expectedVersion}.`)
  }
  const commit = normalizeCommit(value?.commit)
  const branch = typeof value?.branch === 'string' ? value.branch : null
  const sha256 = typeof value?.sha256 === 'string' && /^[0-9a-f]{64}$/.test(value.sha256) ? value.sha256 : null
  if (!commit || !branch || value?.asset !== INSTALLER_ASSET || !sha256 || !Number.isSafeInteger(value?.size) || value.size <= 0) {
    throw new Error('GitHub installer: некорректный манифест.')
  }
  return { commit, branch, asset: value.asset, sha256, size: value.size }
}

function parseComponentManifest(text: string): ReleaseComponentManifest {
  let value: any
  try { value = JSON.parse(text) } catch { throw new Error('GitHub components: повреждённый манифест.') }
  const components = Array.isArray(value?.components) ? value.components : []
  if (value?.schema !== 'evohime.component-manifest.v1' || components.length === 0 || components.length > 32) {
    throw new Error('GitHub components: некорректный манифест.')
  }
  const ids = new Set<string>()
  const artifacts = new Set<string>()
  const paths = new Set<string>()
  for (const component of components) {
    if (typeof component?.id !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(component.id) || typeof component?.version !== 'string' || !/^\d+\.\d+\.\d+$/.test(component.version) || typeof component?.artifact !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(component.artifact) || typeof component?.path !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._/-]{0,259}$/.test(component.path) || component.path.includes('..') || component.path.includes('//') || !Number.isSafeInteger(component.size) || component.size <= 0 || component.size > MAX_INSTALLER_BYTES || typeof component.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(component.sha256) || (component?.protocol !== undefined && (typeof component.protocol !== 'string' || component.protocol.length > 64))) {
      throw new Error('GitHub components: небезопасная запись компонента.')
    }
    if (ids.has(component.id) || artifacts.has(component.artifact) || paths.has(component.path)) {
      throw new Error('GitHub components: duplicate component id, artifact or path.')
    }
    ids.add(component.id)
    artifacts.add(component.artifact)
    paths.add(component.path)
  }
  return {
    ...value,
    components: components.map((component: Record<string, unknown>) => ({
      ...component,
      protocol: typeof component.protocol === 'string' ? component.protocol : 'desktop-ipc-v1'
    }))
  } as ReleaseComponentManifest
}

function parseModuleManifest(text: string, module: string): ModuleReleaseManifest {
  let value: any
  try { value = JSON.parse(text) } catch { throw new Error('GitHub module: повреждённый manifest.') }
  if (value?.schema !== 'evohime.module-release.v1' || value.module !== module || typeof value.version !== 'string' || !/^\d+\.\d+\.\d+$/.test(value.version) || typeof value.artifact !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(value.artifact) || !Number.isSafeInteger(value.size) || value.size <= 0 || typeof value.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(value.sha256)) {
    throw new Error('GitHub module: некорректный manifest.')
  }
  return value as ModuleReleaseManifest
}
