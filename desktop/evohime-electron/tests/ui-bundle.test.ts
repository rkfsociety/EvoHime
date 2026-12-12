import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { pruneOldUiBundles, resolveUiEntry } from '../src/main/ui-bundle'

const root = join(process.cwd(), '.tmp-ui-bundle-test')
afterEach(() => rmSync(root, { recursive: true, force: true }))

function install(version: string): string {
  const dir = join(root, 'ui-bundles', version)
  mkdirSync(join(dir, 'assets'), { recursive: true })
  writeFileSync(join(dir, 'assets', 'index-12345678.js'), 'ok')
  writeFileSync(join(dir, 'index.html'), 'ok')
  return join(dir, 'index.html')
}

function manifest(version: string): void {
  writeFileSync(join(root, 'evohime.components.json'), JSON.stringify({ components: [{ id: 'ui-bundle', version }] }))
}

describe('resolveUiEntry', () => {
  it('prefers the active pointer during an update', () => {
    install('1.2.2')
    manifest('1.2.2')
    const entry = install('1.2.3')
    writeFileSync(join(root, 'ui-active.json'), JSON.stringify({ version: '1.2.3' }))
    expect(resolveUiEntry(root)).toBe(entry)
  })

  it('recovers the installed version with a missing, corrupt or incomplete pointer', () => {
    const entry = install('0.0.0414')
    install('0.0.0415')
    manifest('0.0.0414')
    expect(resolveUiEntry(root)).toBe(entry)
    for (const pointer of ['{', '{"version":"../secrets"}', '{"version":"missing"}']) {
      writeFileSync(join(root, 'ui-active.json'), pointer)
      expect(resolveUiEntry(root)).toBe(entry)
    }
  })

  it('never loads an arbitrary directory or legacy shell UI', () => {
    install('1.2.3')
    writeFileSync(join(root, 'index.html'), 'legacy')
    manifest('..')
    expect(resolveUiEntry(root)).toBeNull()
  })
})

it('prunes only managed older versions outside a pending transaction', async () => {
  const current = install('0.0.10')
  const old = install('0.0.9')
  const newer = install('0.0.11')
  const custom = install('0.0.8')
  writeFileSync(join(root, 'ui-bundles', '0.0.8', 'assets', 'notes.txt'), 'keep')
  manifest('0.0.10')
  const state = join(root, 'update-state')
  mkdirSync(state)
  const journal = join(state, 'transaction.json')
  writeFileSync(journal, '{}')
  await pruneOldUiBundles(root, root, current)
  expect(existsSync(old)).toBe(true)
  rmSync(journal)
  await pruneOldUiBundles(root, root, newer)
  expect(existsSync(old)).toBe(true)
  await pruneOldUiBundles(root, root, current)
  expect(existsSync(old)).toBe(false)
  for (const path of [current, newer, custom]) expect(existsSync(path)).toBe(true)
})
