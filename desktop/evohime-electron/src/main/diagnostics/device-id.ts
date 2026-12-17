import { randomBytes } from 'node:crypto'
import { closeSync, existsSync, linkSync, mkdirSync, openSync, readSync, unlinkSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const ID_FILE = 'diagnostic-device-id'
const VALID_ID = /^pc-[0-9a-f]{32}$/

/** Only this bounded, non-secret format is accepted in diagnostics. */
export function safeDiagnosticDeviceId(value: unknown): string {
  return typeof value === 'string' && value.length === 35 && VALID_ID.test(value) ? value : 'unknown'
}

function readId(path: string): string {
  try {
    const fd = openSync(path, 'r')
    try {
      const buffer = Buffer.alloc(64)
      const length = readSync(fd, buffer, 0, buffer.length, 0)
      return safeDiagnosticDeviceId(buffer.subarray(0, length).toString('utf8'))
    } finally {
      closeSync(fd)
    }
  } catch {
    return 'unknown'
  }
}

/** Same on-disk contract as desktop-ipc::diagnostic_identity. */
export function diagnosticDeviceId(directory: string): string {
  const target = join(directory, ID_FILE)
  try {
    if (existsSync(target)) return readId(target)
    mkdirSync(directory, { recursive: true })
    const id = 'pc-' + randomBytes(16).toString('hex')
    const temporary = join(directory, '.' + ID_FILE + '-' + id + '.tmp')
    try {
      writeFileSync(temporary, id, { encoding: 'utf8', flag: 'wx' })
      try {
        // Never replace a complete ID published by another process.
        linkSync(temporary, target)
      } finally {
        unlinkSync(temporary)
      }
    } catch {
      // Concurrent creation or unavailable storage; use the winner if present.
    }
    return readId(target)
  } catch {
    return 'unknown'
  }
}
