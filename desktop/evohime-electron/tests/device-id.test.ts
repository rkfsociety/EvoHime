import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

import { diagnosticDeviceId, safeDiagnosticDeviceId } from '../src/main/diagnostics/device-id'

describe('diagnostic device identity', () => {
  it('is stable for a data directory and distinct for another one', () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-device-'))
    try {
      const first = join(root, 'first')
      const second = join(root, 'second')
      const id = diagnosticDeviceId(first)
      expect(id).toMatch(/^pc-[0-9a-f]{32}$/)
      expect(diagnosticDeviceId(first)).toBe(id)
      expect(diagnosticDeviceId(second)).not.toBe(id)
      writeFileSync(join(first, 'diagnostic-device-id'), 'private name')
      expect(diagnosticDeviceId(first)).toBe('unknown')
      expect(safeDiagnosticDeviceId('private name')).toBe('unknown')
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })
})
