import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'

export interface WindowBounds {
  /** Screen coordinates of the window; dimensions are its content area. */
  readonly x: number
  readonly y: number
  readonly width: number
  readonly height: number
}

export interface WindowState {
  readonly bounds: WindowBounds
  readonly maximized: boolean
}

const WINDOW_STATE_VERSION = 1
const MAX_WINDOW_DIMENSION = 16_384

/** Stores the Electron shell's last usable position, size, and maximized state. */
export class WindowStateStore {
  constructor(private readonly filePath: string) {}

  static defaultPath(dataDirectory: string): string {
    return join(dataDirectory, 'shell', 'window-state.json')
  }

  read(): WindowState | null {
    let raw: string
    try {
      raw = readFileSync(this.filePath, 'utf8')
    } catch (error) {
      if (
        typeof error === 'object' && error !== null &&
        'code' in error && error.code === 'ENOENT'
      ) {
        return null
      }
      throw error
    }

    let document: unknown
    try {
      document = JSON.parse(raw) as unknown
    } catch {
      return null
    }
    if (typeof document !== 'object' || document === null || Array.isArray(document)) {
      return null
    }

    const record = document as Record<string, unknown>
    const bounds = record['bounds']
    const maximized = record['maximized']
    if (
      record['version'] !== WINDOW_STATE_VERSION ||
      typeof bounds !== 'object' || bounds === null || Array.isArray(bounds) ||
      typeof maximized !== 'boolean'
    ) {
      return null
    }

    const values = bounds as Record<string, unknown>
    const x = values['x']
    const y = values['y']
    const width = values['width']
    const height = values['height']
    if (
      !Number.isSafeInteger(x) || !Number.isSafeInteger(y) ||
      !Number.isSafeInteger(width) || !Number.isSafeInteger(height) ||
      (width as number) < 1 || (width as number) > MAX_WINDOW_DIMENSION ||
      (height as number) < 1 || (height as number) > MAX_WINDOW_DIMENSION
    ) {
      return null
    }

    return {
      bounds: { x: x as number, y: y as number, width: width as number, height: height as number },
      maximized
    }
  }

  write(state: WindowState): void {
    const temporary = `${this.filePath}.${process.pid}.${Date.now()}.tmp`
    try {
      mkdirSync(dirname(this.filePath), { recursive: true })
      writeFileSync(temporary, JSON.stringify({
        version: WINDOW_STATE_VERSION,
        bounds: state.bounds,
        maximized: state.maximized
      }), 'utf8')
      renameSync(temporary, this.filePath)
    } catch (error) {
      rmSync(temporary, { force: true })
      throw error
    }
  }
}
