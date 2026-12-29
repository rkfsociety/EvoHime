/**
 * Trusted renderer half of the narrow appearance snapshot protocol.
 * No IPC listener is registered here. Only the authenticated owner worker may
 * request one attestation, using state from App's real navigation reducer.
 */
type SnapshotState = {
  readonly navigationOperationId: string | null
  readonly viewGeneration: string | null
  readonly settingsOpen: boolean
  readonly settingsTab: string
  readonly protectedState: boolean
  readonly composerSafe: boolean
}

type Region = {
  readonly kind: 'appearance_theme_cards'
  readonly navigationOperationId: string
  readonly viewGeneration: string
  readonly presentationEpoch: string
  readonly rect: Readonly<{ x: number; y: number; width: number; height: number }>
}

function visible(element: HTMLElement): boolean {
  const style = getComputedStyle(element)
  return style.display !== 'none' && style.visibility === 'visible' && Number(style.opacity) === 1
    && element.getClientRects().length === 1
}

function ready(state: SnapshotState): state is SnapshotState & { navigationOperationId: string; viewGeneration: string } {
  return typeof state.navigationOperationId === 'string' && typeof state.viewGeneration === 'string'
    && state.settingsOpen && state.settingsTab === 'appearance' && !state.protectedState && state.composerSafe
    && document.visibilityState === 'visible' && document.hasFocus()
}

const EXTERNAL_OVERLAYS = [
  '[role="alert"]', '[role="status"]', '[role="tooltip"]', '[role="dialog"]', 'dialog[open]',
  '.local-assistant-dialog', '.update-confirm', '.topbar-activity__details',
  '.hive-settings-overlay', '.boot-splash', '.conversation-summary-overlay',
  '.chat-rail__project-menu--floating'
].join(',')

function overlayVisible(candidate: HTMLElement): boolean {
  if (candidate.getClientRects().length === 0) return false
  for (let node: HTMLElement | null = candidate; node; node = node.parentElement) {
    const style = getComputedStyle(node)
    if (style.display === 'none' || style.visibility !== 'visible' || Number(style.opacity) === 0) return false
  }
  return true
}

/** Known external overlays must not intersect the allowlisted crop, including
 * pointer-events:none notices that hit testing would miss. Inert background
 * chat elements under the opaque full settings surface are not overlays. */
export function hasIntersectingAppearanceOverlay(element: HTMLElement, dialog: HTMLElement, rect: Region['rect']): boolean {
  return Array.from(document.querySelectorAll<HTMLElement>(EXTERNAL_OVERLAYS)).some(candidate => {
    if (candidate === dialog || candidate.contains(element) || element.contains(candidate)) return false
    const insideDialog = dialog.contains(candidate)
    if (!insideDialog && candidate.closest('[inert]') && !candidate.matches('dialog[open]')) return false
    if (!overlayVisible(candidate)) return false
    const box = candidate.getBoundingClientRect()
    return box.right > rect.x && box.left < rect.x + rect.width
      && box.bottom > rect.y && box.top < rect.y + rect.height
  })
}

function regionRect(element: HTMLElement): Region['rect'] | null {
  const box = element.getBoundingClientRect()
  // Capture an inward-rounded pixel rectangle, never adjacent controls or
  // content outside a clipped scroll container.
  const x = Math.ceil(box.left)
  const y = Math.ceil(box.top)
  const right = Math.floor(box.right)
  const bottom = Math.floor(box.bottom)
  if (x < 0 || y < 0 || right > window.innerWidth || bottom > window.innerHeight
    || right - x < 32 || bottom - y < 32 || right - x > 1600 || bottom - y > 1200) return null
  for (let ancestor = element.parentElement; ancestor; ancestor = ancestor.parentElement) {
    const style = getComputedStyle(ancestor)
    if (Number(style.opacity) !== 1 || style.visibility !== 'visible' || style.filter !== 'none'
      || style.mixBlendMode !== 'normal' || style.transform !== 'none') return null
    if (['hidden', 'clip', 'scroll', 'auto'].includes(style.overflowX)
      || ['hidden', 'clip', 'scroll', 'auto'].includes(style.overflowY)) {
      const parent = ancestor.getBoundingClientRect()
      if (x < parent.left || y < parent.top || right > parent.right || bottom > parent.bottom) return null
    }
  }
  // Reject overlaid controls or clipped/hidden theme cards. This check is
  // additional to App's protected-state gate and the mutation epoch; it is
  // not a general-purpose screen redaction mechanism.
  for (let row = y; row < bottom; row += 8) for (let col = x; col < right; col += 8) {
    const top = document.elementFromPoint(col + 0.5, row + 0.5)
    if (top !== element && !element.contains(top)) return null
  }
  return { x, y, width: right - x, height: bottom - y }
}

/**
 * One-shot lifetime, span attestation/capture/attestation. Any document
 * mutation, window focus/resize/scroll, or protected state change invalidates
 * the epoch. The worker must dispose after one attempt, even if blocked.
 */
export function createAppearanceSnapshotAttestor(getState: () => SnapshotState): {
  readonly attest: () => Promise<Region | null>
  readonly dispose: () => void
} {
  const token = globalThis.crypto.randomUUID()
  let epoch = 0
  let disposed = false
  const changed = (): void => { epoch++ }
  const observer = new MutationObserver(changed)
  observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true })
  const eventNames = ['scroll', 'resize', 'blur', 'focus', 'pointerdown', 'keydown'] as const
  for (const event of eventNames) window.addEventListener(event, changed, true)
  document.addEventListener('visibilitychange', changed)

  const current = (): Region | null => {
    if (disposed) return null
    if (observer.takeRecords().length > 0) changed()
    const state = getState()
    if (!ready(state)) return null
    // Exact allowlisted element and exact real settings tab, no caller selector.
    const all = document.querySelectorAll<HTMLElement>('[data-eva-snapshot-region="appearance_theme_cards"]')
    if (all.length !== 1) return null
    const element = all[0]!
    const dialog = element.closest<HTMLElement>('.settings-modal__window[role="dialog"]')
    if (!dialog || !visible(dialog) || !visible(element)
      || !element.closest('.settings-page--appearance')
      || document.querySelectorAll('[role="dialog"][aria-modal="true"]').length !== 1) return null
    const style = getComputedStyle(element)
    // Only the explicit opaque CSS colors of the fixed Theme cards container.
    // Unknown themes/transparent backgrounds fail closed; no private wallpaper.
    if (!['rgb(247, 248, 251)', 'rgb(21, 27, 38)'].includes(style.backgroundColor)
      || style.backgroundImage !== 'none' || style.filter !== 'none' || style.mixBlendMode !== 'normal') return null
    const rect = regionRect(element)
    if (!rect || hasIntersectingAppearanceOverlay(element, dialog, rect)) return null
    return { kind: 'appearance_theme_cards', navigationOperationId: state.navigationOperationId,
      viewGeneration: state.viewGeneration, presentationEpoch: token + ':' + epoch, rect }
  }

  return {
    attest: async () => {
      const before = current()
      if (!before) return null
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()))
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()))
      const after = current()
      return after && JSON.stringify(before) === JSON.stringify(after) ? after : null
    },
    dispose: () => {
      if (disposed) return
      disposed = true
      observer.disconnect()
      for (const event of eventNames) window.removeEventListener(event, changed, true)
      document.removeEventListener('visibilitychange', changed)
    }
  }
}
