import { describe, expect, it } from 'vitest'
import { join, resolve } from 'node:path'

import { updaterInstallDirectory, updaterUserDataDirectory } from '../src/main/updater-instance'

describe('updater Electron identity', () => {
  it('uses a separate user-data directory from the shell', () => {
    expect(updaterUserDataDirectory('C:\\Users\\roman\\AppData\\Roaming'))
      .toBe('C:\\Users\\roman\\AppData\\Roaming\\EvoHimeUpdater')
  })
})

describe('updater installation directory', () => {
  const root = resolve('EvoHime test installation')
  const executable = join(root, 'updater', 'EvoHimeUpdater.exe')

  it('accepts the install flag immediately after the packaged executable', () => {
    expect(updaterInstallDirectory([executable, '--install-dir', root], executable)).toBe(root)
    expect(updaterInstallDirectory([executable, '--evohime-updater', '--install-dir', root], executable)).toBe(root)
  })

  it('resolves the parent installation for an updater launched without arguments', () => {
    expect(updaterInstallDirectory([executable], executable)).toBe(root)
  })

  it('rejects a missing installation directory', () => {
    expect(() => updaterInstallDirectory([executable, '--install-dir'], executable)).toThrow()
  })
})
