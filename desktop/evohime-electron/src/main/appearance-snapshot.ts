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
const MAX_WINDOW_WIDTH = 1280
const MAX_WINDOW_HEIGHT = 800
const MAX_WINDOW_PNG_BYTES = 512 * 1024
const WINDOW_SCALE_TARGETS: ReadonlyArray<readonly [number, number]> = [[1280,800],[960,600],[720,450]]
const PNG_SIGNATURE = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])

export type AppearanceSnapshotRegion = {
  readonly kind: 'appearance_theme_cards'
  readonly navigationOperationId: string
  readonly viewGeneration: string
  /** Changes on navigation, overlay/draft, frame geometry or focus transition. */
  readonly presentationEpoch: string
  readonly rect: Readonly<Rectangle>
}

export type WindowSnapshotRegion = {
  readonly kind: 'app_window'
  readonly navigationOperationId: null
  readonly viewGeneration: null
  readonly presentationEpoch: string
  readonly rect: null
}

export type SnapshotDiagnosticReason = 'window_precondition_rejected' | 'renderer_attestation_rejected'
  | 'presentation_changed' | 'capture_failed' | 'image_too_large'
type Failure = 'blocked' | 'stale' | 'image_too_large' | 'capture_failed'
export type AppearanceSnapshotResult =
  | { readonly state: Failure; readonly diagnosticReason?: SnapshotDiagnosticReason }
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

type WindowInput = {
  readonly window: BrowserWindow
  readonly frame: WebFrameMain
  readonly getOwnerWindow: () => BrowserWindow | null
  /** Supplied only by the authenticated, redeemed one-shot owner request. */
  readonly leaseStillValid: () => boolean
  /** Activates and verifies the renderer's transient secret-redaction shield.
   * Returns null if redaction could not be guaranteed or the view is hidden. */
  readonly attest: () => Promise<WindowSnapshotRegion | null>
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

function windowReady(input: WindowInput): boolean {
  try {
    const w = input.window, wc = w.webContents
    const [width, height] = w.getContentSize()
    return input.leaseStillValid() && w === input.getOwnerWindow() && !w.isDestroyed()
      && !w.isMinimized() && w.isVisible() && w.isEnabled()
      && !wc.isDestroyed() && !wc.isCrashed() && !wc.isLoadingMainFrame() && !wc.isDevToolsOpened()
      && wc.mainFrame === input.frame && wc.getZoomFactor() === 1
      && input.frame.frames.length === 0 && wc.getType() === 'window'
      && ((w as BrowserWindow & {getBrowserViews?: () => unknown[]}).getBrowserViews?.().length ?? 0) === 0
      && w.contentView.children.length <= 1
      && w.contentView.children.every(view => 'webContents' in view && view.webContents === wc)
      && !w.getChildWindows().some(child => !child.isDestroyed() && child.isVisible())
      && [width,height].every(x => typeof x === 'number' && Number.isSafeInteger(x) && x >= 32 && x <= 4096)
  } catch { return false }
}
function windowSize(input: WindowInput): string { return input.window.getContentSize().join(':') }
function validWindowRegion(region: WindowSnapshotRegion): boolean {
  return region.kind === 'app_window'
    && region.navigationOperationId === null
    && region.viewGeneration === null
    && region.rect === null
    && typeof region.presentationEpoch === 'string' && region.presentationEpoch.length > 0
    && region.presentationEpoch.length <= 128
}

function matchesWindow(a: WindowSnapshotRegion, b: WindowSnapshotRegion): boolean {
  return a.kind === b.kind && a.presentationEpoch === b.presentationEpoch
}

function validPng(bytes: Buffer, maxBytes: number, maxWidth: number, maxHeight: number): { width: number; height: number } | 'too_large' | 'invalid' {
  if (bytes.length > maxBytes) return 'too_large'
  if (bytes.length < 33 || !bytes.subarray(0, 8).equals(PNG_SIGNATURE)
    || bytes.readUInt32BE(8) !== 13 || bytes.toString('ascii', 12, 16) !== 'IHDR') return 'invalid'
  const width = bytes.readUInt32BE(16)
  const height = bytes.readUInt32BE(20)
  if (width <= 0 || width > maxWidth || height <= 0 || height > maxHeight) return 'invalid'
  return { width, height }
}

/**
 * Captures Eva's own full BrowserWindow WebContents — including open tabs,
 * settings, and in-DOM modal dialogs — while the renderer's transient secret
 * redaction shield is active. Never captures the OS desktop or other apps.
 */
export async function captureWindowSnapshot(input: WindowInput): Promise<AppearanceSnapshotResult> {
  if (!windowReady(input)) return { state: 'blocked', diagnosticReason: 'window_precondition_rejected' }
  try {
    const size = windowSize(input)
    const before = await input.attest()
    if (!before) return { state: 'blocked', diagnosticReason: 'renderer_attestation_rejected' }
    if (!windowReady(input)) return { state: 'blocked', diagnosticReason: 'window_precondition_rejected' }
    if (!validWindowRegion(before) || windowSize(input) !== size) return { state: 'blocked', diagnosticReason: 'presentation_changed' }
    const image = await input.window.webContents.capturePage()
    const after = await input.attest()
    if (!after) return { state: 'stale', diagnosticReason: 'renderer_attestation_rejected' }
    if (!windowReady(input)) return { state: 'stale', diagnosticReason: 'window_precondition_rejected' }
    if (!validWindowRegion(after) || !matchesWindow(before, after) || windowSize(input) !== size) return { state: 'stale', diagnosticReason: 'presentation_changed' }
    if (image.isEmpty()) return { state: 'capture_failed' }
    const original = image.getSize()
    if (!Number.isSafeInteger(original.width) || !Number.isSafeInteger(original.height)
      || original.width <= 0 || original.height <= 0
      || original.width > 8192 || original.height > 8192 || original.width * original.height > 16_777_216) return { state: 'capture_failed', diagnosticReason: 'capture_failed' }
    let encoded: { width: number; height: number; bytes: Buffer } | null = null
    let sawTooLarge = false
    for (const [targetWidth, targetHeight] of WINDOW_SCALE_TARGETS) {
      const scale = Math.min(1, targetWidth / original.width, targetHeight / original.height)
      const candidate = scale < 1
        ? image.resize({
          width: Math.max(1, Math.floor(original.width * scale)),
          height: Math.max(1, Math.floor(original.height * scale)),
          quality: 'best'
        })
        : image
      const bytes = candidate.toPNG()
      const check = validPng(bytes, MAX_WINDOW_PNG_BYTES, MAX_WINDOW_WIDTH, MAX_WINDOW_HEIGHT)
      if (check === 'too_large') {
        sawTooLarge = true
        bytes.fill(0)
        continue
      }
      if (check === 'invalid') {
        bytes.fill(0)
        return { state: 'capture_failed', diagnosticReason: 'capture_failed' }
      }
      encoded = { width: check.width, height: check.height, bytes }
      break
    }
    if (!encoded) return sawTooLarge
      ? { state: 'image_too_large', diagnosticReason: 'image_too_large' }
      : { state: 'capture_failed', diagnosticReason: 'capture_failed' }
    // Verify grant, window state, and active secret shield before releasing bytes.
    const final = await input.attest()
    if (!final || !windowReady(input) || !validWindowRegion(final) || !matchesWindow(before, final) || windowSize(input) !== size) {
      encoded.bytes.fill(0)
      return { state: 'stale', diagnosticReason: !final ? 'renderer_attestation_rejected'
        : !windowReady(input) ? 'window_precondition_rejected' : 'presentation_changed' }
    }
    return { state: 'captured', mimeType: 'image/png', width: encoded.width, height: encoded.height, bytes: encoded.bytes }
  } catch {
    return { state: 'capture_failed', diagnosticReason: 'capture_failed' }
  }
}
