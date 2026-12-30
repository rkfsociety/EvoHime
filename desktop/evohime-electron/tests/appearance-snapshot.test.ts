import type { BrowserWindow, WebFrameMain } from 'electron'
import { describe, expect, it, vi } from 'vitest'
import { captureAppearanceSnapshot, captureWindowSnapshot, type AppearanceSnapshotRegion, type WindowSnapshotRegion } from '../src/main/appearance-snapshot'

const NAV = '12345678-1234-4234-8234-123456789abc'
const GEN = '12345678-1234-4234-8234-123456789abd'
const rect = { x: 8, y: 10, width: 400, height: 120 }
const region: AppearanceSnapshotRegion = { kind: 'appearance_theme_cards', navigationOperationId: NAV,
  viewGeneration: GEN, presentationEpoch: 'opaque:1', rect }

function fixture() {
  const frame = {frames: []} as unknown as WebFrameMain
  const png = Buffer.alloc(33)
  Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]).copy(png)
  png.writeUInt32BE(13, 8)
  png.write('IHDR', 12, 'ascii')
  png.writeUInt32BE(rect.width, 16)
  png.writeUInt32BE(rect.height, 20)
  const image = { isEmpty: () => false, getSize: () => ({ width: rect.width, height: rect.height }),
    resize: vi.fn(), toPNG: vi.fn(() => png) }
  const contents = { capturePage: vi.fn(async () => image), mainFrame: frame,
    isDestroyed: () => false, isCrashed: () => false, isLoadingMainFrame: () => false,
    isDevToolsOpened: () => false, getZoomFactor: () => 1, getType: () => 'window' }
  let focused = true
  const window = { webContents: contents, getContentSize: () => [900, 720], isDestroyed: () => false,
    isMinimized: () => false, isVisible: () => true, isFocused: () => focused,
    isEnabled: () => true, getChildWindows: () => [], getBrowserViews: () => [], contentView: {children: []} } as unknown as BrowserWindow
  let valid = true
  const attest = vi.fn(async (): Promise<AppearanceSnapshotRegion | null> => region)
  const input = { window, frame, navigationOperationId: NAV, viewGeneration: GEN,
    getOwnerWindow: () => window, leaseStillValid: () => valid, attest }
  return { input, contents, image, attest, setFocused: (value: boolean) => { focused = value },
    setValid: (value: boolean) => { valid = value } }
}

describe('allowlisted appearance snapshot primitive', () => {
  it('captures precisely the opaque bounded renderer region with three matching attestations', async () => {
    const f = fixture()
    expect(await captureAppearanceSnapshot(f.input)).toMatchObject({ state: 'captured', mimeType: 'image/png', width: 400, height: 120 })
    expect(f.attest).toHaveBeenCalledTimes(3)
    expect(f.contents.capturePage).toHaveBeenCalledOnce()
    expect(f.contents.capturePage).toHaveBeenCalledWith(rect)
  })
  it('rejects a hidden/foreign/expired or malformed region before capture', async () => {
    const f = fixture()
    f.setFocused(false)
    expect(await captureAppearanceSnapshot(f.input)).toEqual({ state: 'blocked' })
    f.setFocused(true)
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

describe('own window screenshot primitive', () => {
  const full: WindowSnapshotRegion = {kind:'app_window',navigationOperationId:null,viewGeneration:null,presentationEpoch:'mask:1',rect:null}
  it('captures only own webContents with no focus or caller rectangle and three stable attestations', async () => {
    const f=fixture()
    f.setFocused(false)
    const attest=vi.fn(async () => full)
    expect(await captureWindowSnapshot({...f.input,attest})).toMatchObject({state:'captured',width:400,height:120})
    expect(f.contents.capturePage).toHaveBeenCalledWith()
    expect(attest).toHaveBeenCalledTimes(3)
  })
  it('blocks nested frames or native child windows and discards changing presentation', async () => {
    const f=fixture()
    const attest=vi.fn(async () => full)
    Object.defineProperty(f.input.frame,'frames',{value:[{}],configurable:true})
    expect(await captureWindowSnapshot({...f.input,attest})).toEqual({state:'blocked',diagnosticReason:'window_precondition_rejected'})
    Object.defineProperty(f.input.frame,'frames',{value:[],configurable:true})
    const unstable=vi.fn(async () => full).mockResolvedValueOnce(full).mockResolvedValueOnce({...full,presentationEpoch:'mask:2'})
    expect(await captureWindowSnapshot({...f.input,attest:unstable})).toEqual({state:'stale',diagnosticReason:'presentation_changed'})
  })
  it('reports only the exact fail-closed stage for hidden, revoked and renderer-rejected fixtures',async()=>{
    const hidden=fixture()
    hidden.input.window.isVisible=()=>false
    expect(await captureWindowSnapshot({...hidden.input,attest:vi.fn(async()=>full)})).toMatchObject({state:'blocked',diagnosticReason:'window_precondition_rejected'})
    const revoked=fixture()
    revoked.setValid(false)
    expect(await captureWindowSnapshot({...revoked.input,attest:vi.fn(async()=>full)})).toMatchObject({state:'blocked',diagnosticReason:'window_precondition_rejected'})
    const protectedRenderer=fixture()
    expect(await captureWindowSnapshot({...protectedRenderer.input,attest:vi.fn(async()=>null)})).toMatchObject({state:'blocked',diagnosticReason:'renderer_attestation_rejected'})
  })
})
