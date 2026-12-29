import type { BrowserWindow, WebFrameMain } from 'electron'
import { describe, expect, it, vi } from 'vitest'
import {
  captureAppearanceSnapshot,
  captureWindowSnapshot,
  type AppearanceSnapshotRegion,
  type WindowSnapshotRegion
} from '../src/main/appearance-snapshot'

const NAV = '12345678-1234-4234-8234-123456789abc'
const GEN = '12345678-1234-4234-8234-123456789abd'
const rect = { x: 8, y: 10, width: 400, height: 120 }
const region: AppearanceSnapshotRegion = { kind: 'appearance_theme_cards', navigationOperationId: NAV,
  viewGeneration: GEN, presentationEpoch: 'opaque:1', rect }
const windowRegion: WindowSnapshotRegion = { kind: 'app_window', navigationOperationId: null,
  viewGeneration: null, presentationEpoch: 'shield:1', rect: null }

function makePng(width: number, height: number): Buffer {
  const png = Buffer.alloc(33)
  Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]).copy(png)
  png.writeUInt32BE(13, 8)
  png.write('IHDR', 12, 'ascii')
  png.writeUInt32BE(width, 16)
  png.writeUInt32BE(height, 20)
  return png
}

function fixture(width = rect.width, height = rect.height) {
  const frame = {} as WebFrameMain
  const png = makePng(width, height)
  const image = { isEmpty: () => false, getSize: () => ({ width, height }),
    resize: vi.fn(() => image), toPNG: vi.fn(() => png) }
  const contents = { capturePage: vi.fn(async () => image), mainFrame: frame,
    isDestroyed: () => false, isCrashed: () => false, isLoadingMainFrame: () => false,
    isDevToolsOpened: () => false, getZoomFactor: () => 1 }
  let visible = true
  let minimized = false
  let focused = true
  const window = { webContents: contents, getContentSize: () => [900, 720], isDestroyed: () => false,
    isMinimized: () => minimized, isVisible: () => visible, isFocused: () => focused,
    isEnabled: () => true, getChildWindows: () => [] } as unknown as BrowserWindow
  let valid = true
  const attest = vi.fn(async (): Promise<AppearanceSnapshotRegion | null> => region)
  const windowAttest = vi.fn(async (): Promise<WindowSnapshotRegion | null> => windowRegion)
  const input = { window, frame, navigationOperationId: NAV, viewGeneration: GEN,
    getOwnerWindow: () => window, leaseStillValid: () => valid, attest }
  const windowInput = { window, frame, getOwnerWindow: () => window, leaseStillValid: () => valid, attest: windowAttest }
  return { input, windowInput, contents, image, attest, windowAttest,
    setVisible: (value: boolean) => { visible = value },
    setMinimized: (value: boolean) => { minimized = value },
    setFocused: (value: boolean) => { focused = value },
    setValid: (value: boolean) => { valid = value } }
}

describe('allowlisted appearance snapshot primitive', () => {
  it('captures precisely the opaque bounded renderer region with three matching attestations even when unfocused', async () => {
    const f = fixture()
    f.setFocused(false)
    expect(await captureAppearanceSnapshot(f.input)).toMatchObject({ state: 'captured', mimeType: 'image/png', width: 400, height: 120 })
    expect(f.attest).toHaveBeenCalledTimes(3)
    expect(f.contents.capturePage).toHaveBeenCalledOnce()
    expect(f.contents.capturePage).toHaveBeenCalledWith(rect)
  })
  it('rejects a hidden/minimized/expired or malformed region before capture', async () => {
    const f = fixture()
    f.setVisible(false)
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'blocked' })
    f.setVisible(true)
    f.setMinimized(true)
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'blocked' })
    f.setMinimized(false)
    f.attest.mockResolvedValueOnce({ ...region, rect: { ...rect, x: -1 } })
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'blocked' })
    f.setValid(false)
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'blocked' })
    expect(f.contents.capturePage).not.toHaveBeenCalled()
  })
  it('discards bytes when presentation epoch changes during or after capture', async () => {
    for (const phase of [2, 3]) {
      const f = fixture()
      for (let i = 1; i < phase; i++) f.attest.mockResolvedValueOnce(region)
      f.attest.mockResolvedValueOnce({ ...region, presentationEpoch: 'opaque:2' })
      expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'stale' })
      expect(f.contents.capturePage).toHaveBeenCalledOnce()
    }
  })
  it('rejects oversized or malformed PNGs instead of returning source pixels', async () => {
    const f = fixture()
    f.image.toPNG.mockReturnValueOnce(Buffer.alloc(160 * 1024 + 1))
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'image_too_large' })
    f.image.toPNG.mockReturnValueOnce(Buffer.alloc(33))
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'capture_failed' })
  })
})

describe('full Eva window snapshot primitive', () => {
  it('captures the full WebContents without a crop rect even when unfocused', async () => {
    const f = fixture(1280, 800)
    f.setFocused(false)
    expect(await captureWindowSnapshot(f.windowInput)).toMatchObject({ state: 'captured', mimeType: 'image/png', width: 1280, height: 800 })
    expect(f.contents.capturePage).toHaveBeenCalledOnce()
    expect(f.contents.capturePage).toHaveBeenCalledWith()
    expect(f.windowAttest).toHaveBeenCalledTimes(3)
  })
  it('downscales oversized PNG payloads to fit the bounded window cap and blocks hidden windows', async () => {
    const f = fixture(1600, 1000)
    const oversized = Buffer.alloc(512 * 1024 + 1)
    const compact = makePng(960, 600)
    f.image.toPNG.mockReturnValueOnce(oversized).mockReturnValueOnce(compact)
    expect(await captureWindowSnapshot(f.windowInput)).toMatchObject({ state: 'captured', width: 960, height: 600 })
    expect(f.image.resize).toHaveBeenCalledTimes(2)
    expect(oversized.every(value => value === 0)).toBe(true)

    f.setMinimized(true)
    expect(await captureWindowSnapshot(f.windowInput)).toEqual({ state: 'blocked' })
    f.setMinimized(false)
    f.setVisible(false)
    expect(await captureWindowSnapshot(f.windowInput)).toEqual({ state: 'blocked' })
  })
  it('rejects bytes if the redaction shield epoch changes during capture', async () => {
    const f = fixture(1280, 800)
    f.windowAttest.mockResolvedValueOnce(windowRegion).mockResolvedValueOnce({ ...windowRegion, presentationEpoch: 'shield:2' })
    expect(await captureWindowSnapshot(f.windowInput)).toEqual({ state: 'stale' })
  })
})
