/**
 * Narrow visual capture primitive for the separately approved local-assistant
 * snapshot protocol. This module has no IPC entry point, timer, file output,
 * or authority to mint/extend a grant. Do not expose it until a signed,
 * single-use owner lease and trusted renderer attestation are wired.
 */
import type { BrowserWindow, Rectangle, WebFrameMain } from 'electron'

const MAX_SOURCE_WIDTH = 1600
const MAX_SOURCE_HEIGHT = 1200
const MAX_WIDTH = 960
const MAX_HEIGHT = 720
const MAX_PNG_BYTES = 160 * 1024
const PNG_SIGNATURE = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])

export type AppearanceSnapshotRegion = {
  readonly kind: 'appearance_theme_cards'
  readonly navigationOperationId: string
  readonly viewGeneration: string
  /** Changes on navigation, overlay/draft, frame geometry or focus transition. */
  readonly presentationEpoch: string
  readonly rect: Readonly<Rectangle>
}

type Failure = 'blocked' | 'stale' | 'image_too_large' | 'capture_failed'
export type AppearanceSnapshotResult =
  | { readonly state: Failure }
  | { readonly state: 'captured'; readonly mimeType: 'image/png'; readonly width: number; readonly height: number; readonly bytes: Buffer }

type Input = {
  readonly window: BrowserWindow
  readonly frame: WebFrameMain
  readonly navigationOperationId: string
  readonly viewGeneration: string
  readonly getOwnerWindow: () => BrowserWindow | null
  /** Supplied only by the authenticated, redeemed one-shot owner request. */
  readonly leaseStillValid: () => boolean
  /** Must be supplied by the trusted renderer worker, not by an API caller.
   * It returns null unless the exact allowlisted opaque theme card area is
   * fully visible, foreground, and no protected overlay or draft is present. */
  readonly attest: () => Promise<AppearanceSnapshotRegion | null>
}

function ready(input: Input): boolean {
  const window = input.window
  try {
    return input.leaseStillValid() && window === input.getOwnerWindow()
      && !window.isDestroyed() && !window.isMinimized() && window.isVisible()
      && window.isFocused() && window.isEnabled()
      && !window.webContents.isDestroyed() && !window.webContents.isCrashed()
      && !window.webContents.isLoadingMainFrame() && !window.webContents.isDevToolsOpened()
      && window.webContents.mainFrame === input.frame && window.webContents.getZoomFactor() === 1
      && !window.getChildWindows().some(child => !child.isDestroyed() && child.isVisible() && child.isModal())
  } catch { return false }
}

function validRegion(input: Input, region: AppearanceSnapshotRegion): boolean {
  const rect = region.rect
  const [width, height] = input.window.getContentSize()
  return region.kind === 'appearance_theme_cards'
    && region.navigationOperationId === input.navigationOperationId
    && region.viewGeneration === input.viewGeneration
    && typeof region.presentationEpoch === 'string' && region.presentationEpoch.length > 0
    && region.presentationEpoch.length <= 128
    && typeof width === 'number' && typeof height === 'number'
    && [rect.x, rect.y, rect.width, rect.height, width, height].every(Number.isSafeInteger)
    && rect.x >= 0 && rect.y >= 0 && rect.width >= 32 && rect.height >= 32
    && rect.width <= MAX_SOURCE_WIDTH && rect.height <= MAX_SOURCE_HEIGHT
    && rect.x + rect.width <= width && rect.y + rect.height <= height
}

function matches(a: AppearanceSnapshotRegion, b: AppearanceSnapshotRegion): boolean {
  return a.kind === b.kind && a.navigationOperationId === b.navigationOperationId
    && a.viewGeneration === b.viewGeneration && a.presentationEpoch === b.presentationEpoch
    && a.rect.x === b.rect.x && a.rect.y === b.rect.y
    && a.rect.width === b.rect.width && a.rect.height === b.rect.height
}

/**
 * Captures pixels of the single opaque settings theme-card region from Eva's
 * own WebContents. Never captures the OS desktop or another window. The
 * caller must consume the authorization before calling this function;
 * every failure is terminal for that authorization (no automatic retry).
 */
export async function captureAppearanceSnapshot(input: Input): Promise<AppearanceSnapshotResult> {
  if (!ready(input)) return { state: 'blocked' }
  try {
    const before = await input.attest()
    if (!before || !ready(input) || !validRegion(input, before)) return { state: 'blocked' }
    let image = await input.window.webContents.capturePage({ ...before.rect })
    const after = await input.attest()
    if (!after || !ready(input) || !validRegion(input, after) || !matches(before, after)) return { state: 'stale' }
    if (image.isEmpty()) return { state: 'capture_failed' }
    const original = image.getSize()
    if (!Number.isSafeInteger(original.width) || !Number.isSafeInteger(original.height)
      || original.width <= 0 || original.height <= 0
      || original.width > MAX_SOURCE_WIDTH * 4 || original.height > MAX_SOURCE_HEIGHT * 4) return { state: 'capture_failed' }
    const scale = Math.min(1, MAX_WIDTH / original.width, MAX_HEIGHT / original.height)
    if (scale < 1) image = image.resize({
      width: Math.max(1, Math.floor(original.width * scale)),
      height: Math.max(1, Math.floor(original.height * scale)),
      quality: 'best'
    })
    const bytes = image.toPNG()
    if (bytes.length > MAX_PNG_BYTES) return { state: 'image_too_large' }
    if (bytes.length < 33 || !bytes.subarray(0, 8).equals(PNG_SIGNATURE)
      || bytes.readUInt32BE(8) !== 13 || bytes.toString('ascii', 12, 16) !== 'IHDR') return { state: 'capture_failed' }
    const width = bytes.readUInt32BE(16)
    const height = bytes.readUInt32BE(20)
    if (width <= 0 || width > MAX_WIDTH || height <= 0 || height > MAX_HEIGHT) return { state: 'capture_failed' }
    // Encoding can take time: repeat the signed scope/owner/foreground and
    // renderer stability check immediately before bytes leave this primitive.
    const final = await input.attest()
    if (!final || !ready(input) || !validRegion(input, final) || !matches(before, final)) return { state: 'stale' }
    return { state: 'captured', mimeType: 'image/png', width, height, bytes }
  } catch {
    // No raw exceptions or image bytes leave the failure branch.
    return { state: 'capture_failed' }
  }
}
