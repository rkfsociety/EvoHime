/**
 * Transient, non-destructive secret-redaction shield for the full Eva window
 * snapshot protocol. Applies CSS masking and opaque overlays only for the
 * duration of one capture, including inside top-layer HTML `<dialog>` modals.
 * No input values or React state are mutated, and every artifact is removed
 * immediately on dispose.
 */
export type WindowSnapshotRegion = {
  readonly kind: 'app_window'
  readonly navigationOperationId: null
  readonly viewGeneration: null
  readonly presentationEpoch: string
  readonly rect: null
}

const REDACT_STYLE_ATTR = 'data-eva-snapshot-style'
const REDACT_ROOT_ATTR = 'data-eva-snapshot-redacting'
const REDACT_TEMP_ATTR = 'data-eva-snapshot-redact-temp'
const REDACT_OVERLAY_ATTR = 'data-eva-snapshot-shield'
const SHIELD_COLOR = '#141923'

const REDACT_CSS = `
html[${REDACT_ROOT_ATTR}="true"] input[type="password"],
html[${REDACT_ROOT_ATTR}="true"] input[autocomplete="new-password"],
html[${REDACT_ROOT_ATTR}="true"] input[autocomplete="current-password"],
html[${REDACT_ROOT_ATTR}="true"] .local-assistant-fingerprint,
html[${REDACT_ROOT_ATTR}="true"] [data-eva-snapshot-redact],
html[${REDACT_ROOT_ATTR}="true"] [${REDACT_TEMP_ATTR}="true"] {
  color: transparent !important;
  -webkit-text-fill-color: transparent !important;
  text-shadow: none !important;
  background: ${SHIELD_COLOR} !important;
  background-image: none !important;
  caret-color: transparent !important;
}
html[${REDACT_ROOT_ATTR}="true"] input[type="password"]::placeholder,
html[${REDACT_ROOT_ATTR}="true"] input[autocomplete="new-password"]::placeholder,
html[${REDACT_ROOT_ATTR}="true"] input[autocomplete="current-password"]::placeholder,
html[${REDACT_ROOT_ATTR}="true"] [${REDACT_TEMP_ATTR}="true"]::placeholder {
  color: transparent !important;
  -webkit-text-fill-color: transparent !important;
}
`

// High-confidence secret formats for non-password inputs and rendered text.
const SECRET_VALUE_PATTERN =
  /(?:sk-[A-Za-z0-9_-]{16,}|lr_[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{22,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16}|xox[baprs]-[0-9A-Za-z-]{16,}|Bearer\s+[A-Za-z0-9._~+/=-]{16,}|-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----|eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,})/
const HEX_SECRET_INPUT_PATTERN = /(?<![0-9a-fA-F])[0-9a-fA-F]{64}(?![0-9a-fA-F])/
const SECRET_TEXT_GLOBAL_PATTERN =
  /(?:sk-[A-Za-z0-9_-]{16,}|lr_[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{22,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16}|xox[baprs]-[0-9A-Za-z-]{16,}|Bearer\s+[A-Za-z0-9._~+/=-]{16,}|-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----|eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,})/g

function elementVisible(element: HTMLElement): boolean {
  const style = getComputedStyle(element)
  return style.display !== 'none' && style.visibility === 'visible' && Number(style.opacity) !== 0
}

function insideExplicitlyRedacted(element: HTMLElement | null): boolean {
  if (!element) return false
  return Boolean(element.closest(
    `input[type="password"],input[autocomplete="new-password"],input[autocomplete="current-password"],.local-assistant-fingerprint,[data-eva-snapshot-redact],[${REDACT_TEMP_ATTR}="true"]`
  ))
}

function waitAnimationFrames(): Promise<void> {
  return new Promise<void>(resolve => {
    requestAnimationFrame(() => {
      requestAnimationFrame(() => resolve())
    })
  })
}

export function createWindowSnapshotAttestor(): {
  readonly attest: () => Promise<WindowSnapshotRegion | null>
  readonly dispose: () => void
} {
  const token = `window:${globalThis.crypto.randomUUID()}`
  let disposed = false
  let styleEl: HTMLStyleElement | null = null
  const tempMarked = new Set<HTMLElement>()
  const overlays = new Set<HTMLElement>()

  const clearOverlays = (): void => {
    for (const overlay of overlays) overlay.remove()
    overlays.clear()
  }

  const clearTempMarks = (): void => {
    for (const element of tempMarked) element.removeAttribute(REDACT_TEMP_ATTR)
    tempMarked.clear()
  }

  const ensureStyle = (): void => {
    if (!styleEl) {
      const style = document.createElement('style')
      style.setAttribute(REDACT_STYLE_ATTR, 'true')
      style.textContent = REDACT_CSS
      ;(document.head ?? document.documentElement).appendChild(style)
      styleEl = style
    }
    document.documentElement.setAttribute(REDACT_ROOT_ATTR, 'true')
  }

  const markTemp = (element: HTMLElement): void => {
    element.setAttribute(REDACT_TEMP_ATTR, 'true')
    tempMarked.add(element)
  }

  const placeOverlay = (host: HTMLElement, rect: DOMRect): void => {
    if (rect.width <= 0 || rect.height <= 0) return
    const cover = document.createElement('div')
    cover.setAttribute(REDACT_OVERLAY_ATTR, 'true')
    cover.setAttribute('aria-hidden', 'true')
    cover.style.position = 'fixed'
    cover.style.left = `${Math.floor(rect.left)}px`
    cover.style.top = `${Math.floor(rect.top)}px`
    cover.style.width = `${Math.ceil(rect.width)}px`
    cover.style.height = `${Math.ceil(rect.height)}px`
    cover.style.background = SHIELD_COLOR
    cover.style.borderRadius = '3px'
    cover.style.pointerEvents = 'none'
    cover.style.zIndex = '2147483647'
    host.appendChild(cover)
    overlays.add(cover)
  }

  const scanAndRedact = (): void => {
    ensureStyle()
    clearOverlays()
    const inputs = document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input,textarea')
    for (const input of inputs) {
      if (input.type === 'password') continue
      const value = input.value
      if (!value) continue
      if (SECRET_VALUE_PATTERN.test(value) || HEX_SECRET_INPUT_PATTERN.test(value)) {
        markTemp(input)
      }
    }
    const root = document.body
    if (!root) return
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
    let current = walker.nextNode()
    while (current) {
      const node = current as Text
      current = walker.nextNode()
      const text = node.nodeValue
      if (!text || text.length < 16) continue
      const parent = node.parentElement
      if (!parent || parent.tagName === 'STYLE' || parent.tagName === 'SCRIPT'
        || parent.hasAttribute(REDACT_OVERLAY_ATTR)
        || insideExplicitlyRedacted(parent)
        || !elementVisible(parent)) continue
      SECRET_TEXT_GLOBAL_PATTERN.lastIndex = 0
      const matches: Array<[number, number]> = []
      let match = SECRET_TEXT_GLOBAL_PATTERN.exec(text)
      while (match) {
        matches.push([match.index, match.index + match[0].length])
        match = SECRET_TEXT_GLOBAL_PATTERN.exec(text)
      }
      if (matches.length === 0) continue
      // Place overlays inside an enclosing open <dialog> so they paint in the
      // same top layer above modal backdrops.
      const dialog = parent.closest<HTMLElement>('dialog[open]')
      const host = dialog ?? document.body
      let covered = false
      if (typeof document.createRange === 'function') {
        for (const [start, end] of matches) {
          try {
            const range = document.createRange()
            range.setStart(node, start)
            range.setEnd(node, end)
            const rects = typeof range.getClientRects === 'function' ? Array.from(range.getClientRects()) : []
            for (const rect of rects) {
              if (rect.width > 0 && rect.height > 0) {
                placeOverlay(host, rect)
                covered = true
              }
            }
          } catch { /* fall back to element masking below */ }
        }
      }
      if (!covered) {
        markTemp(parent)
      }
    }
  }

  const dispose = (): void => {
    if (disposed) return
    disposed = true
    clearOverlays()
    clearTempMarks()
    document.documentElement.removeAttribute(REDACT_ROOT_ATTR)
    styleEl?.remove()
    styleEl = null
  }

  return {
    attest: async () => {
      if (disposed || document.visibilityState !== 'visible') return null
      try {
        scanAndRedact()
        await waitAnimationFrames()
        if (disposed || document.visibilityState !== 'visible') return null
        // Re-scan once after repaint so newly rendered secrets are covered before capture.
        scanAndRedact()
        if (disposed || document.documentElement.getAttribute(REDACT_ROOT_ATTR) !== 'true') return null
        return {
          kind: 'app_window',
          navigationOperationId: null,
          viewGeneration: null,
          presentationEpoch: token,
          rect: null
        }
      } catch {
        dispose()
        return null
      }
    },
    dispose
  }
}
