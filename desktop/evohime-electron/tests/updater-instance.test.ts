import { describe, expect, it } from 'vitest'

import { updaterUserDataDirectory } from '../src/main/updater-instance'

describe('updater Electron identity', () => {
  it('uses a separate user-data directory from the shell', () => {
    expect(updaterUserDataDirectory('C:\\Users\\roman\\AppData\\Roaming'))
      .toBe('C:\\Users\\roman\\AppData\\Roaming\\EvoHimeUpdater')
  })
})
