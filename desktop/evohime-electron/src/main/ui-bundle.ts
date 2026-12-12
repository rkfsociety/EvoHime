import { existsSync, readFileSync, statSync } from 'node:fs'
import { lstat, readdir, rm } from 'node:fs/promises'
import { join } from 'node:path'

import { readInstalledModules } from './update/installed-modules'

function bundleEntry(root: string, version: unknown): string | null {
  if (typeof version !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(version)) return null
  const entry = join(root, 'ui-bundles', version, 'index.html')
  return statSync(entry, { throwIfNoEntry: false })?.isFile() ? entry : null
}

/** A pending update can activate its version before committing the component manifest. */
export function resolveUiEntry(root: string): string | null {
  const pointer = join(root, 'ui-active.json')
  if (existsSync(pointer)) {
    try {
      const value = JSON.parse(readFileSync(pointer, 'utf8')) as { version?: unknown }
      const active = bundleEntry(root, value.version)
      if (active) return active
    } catch {
      // Recover from the installed manifest below, never from an arbitrary directory.
    }
  }
  return bundleEntry(root, readInstalledModules(root)['ui-bundle'])
}

const releaseVersion = /^\d+\.\d+\.\d+$/
const bundleFiles = new Set(['index.html', 'evohime-agent.ico', 'evohime-agent-listening.ico'])

/** Only prune older releases after loading the committed UI outside an update. */
export async function pruneOldUiBundles(root: string, data: string, loaded: string): Promise<void> {
  const journal = join(data, 'update-state', 'transaction.json')
  if (existsSync(journal)) return
  const version = readInstalledModules(root)['ui-bundle']
  if (!version || !releaseVersion.test(version) || bundleEntry(root, version) !== loaded) return
  const bundles = join(root, 'ui-bundles')
  if (!(await lstat(bundles)).isDirectory()) return
  for (const dir of await readdir(bundles, { withFileTypes: true })) {
    if (!dir.isDirectory() || !releaseVersion.test(dir.name)) continue
    if (dir.name.localeCompare(version, 'en', { numeric: true }) >= 0) continue
    const path = join(bundles, dir.name)
    const files = await readdir(path, { withFileTypes: true })
    if (!files.some(file => file.name === 'index.html' && file.isFile()) ||
        !files.some(file => file.name === 'assets' && file.isDirectory()) ||
        !files.every(file => file.name === 'assets' || (file.isFile() && bundleFiles.has(file.name)))) continue
    const assets = await readdir(join(path, 'assets'), { withFileTypes: true })
    if (!assets.every(file => file.isFile() && /-[\w-]{8}\.(css|js|jpg)$/.test(file.name))) continue
    if (existsSync(journal) || resolveUiEntry(root) !== loaded) return
    await rm(path, { recursive: true })
  }
}
