import { useCallback, useEffect, useRef, useState, type CSSProperties, type PointerEvent } from 'react'

import { useT } from './i18n'

const STORAGE_KEY = 'evohime.sidebar-width.v1'
export const MIN_SIDEBAR_WIDTH = 220
export const MAX_SIDEBAR_WIDTH = 560
const MIN_WORKSPACE_WIDTH = 480
const KEY_STEP = 16

/** Mirrors the responsive defaults in styles.css; a preference only overrides
 * them after an explicit resize. The workspace keeps its existing minimum
 * on very narrow windows, and gets at least MIN_WORKSPACE_WIDTH when possible. */
export function sidebarWidthBounds(viewportWidth: number): { defaultWidth: number; maxWidth: number } {
  const defaultWidth = viewportWidth <= 760 ? 248 : viewportWidth <= 980 ? 272 :
    viewportWidth <= 1080 ? 280 : viewportWidth <= 1180 ? 288 : 304
  return {
    defaultWidth,
    maxWidth: Math.min(MAX_SIDEBAR_WIDTH, Math.max(defaultWidth, Math.floor(viewportWidth - MIN_WORKSPACE_WIDTH)))
  }
}

export function clampSidebarWidth(width: number, maxWidth = MAX_SIDEBAR_WIDTH): number {
  return Math.round(Math.max(MIN_SIDEBAR_WIDTH, Math.min(maxWidth, width)))
}

function loadSidebarWidth(): number | null {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY)
    if (raw === null || !/^\d+$/.test(raw)) return null
    const width = Number(raw)
    return Number.isFinite(width) ? clampSidebarWidth(width) : null
  } catch {
    return null
  }
}

/** Window layout is presentation-only and independent of theme presets.
 * Resizing the window clamps just the displayed width, not the preference. */
export function useSidebarWidth() {
  const [preferred, setPreferred] = useState(loadSidebarWidth)
  const [viewport, setViewport] = useState(() => window.innerWidth)
  useEffect(() => {
    const updateViewport = (): void => setViewport(window.innerWidth)
    window.addEventListener('resize', updateViewport)
    updateViewport()
    return () => window.removeEventListener('resize', updateViewport)
  }, [])
  const { defaultWidth, maxWidth } = sidebarWidthBounds(viewport)
  const width = clampSidebarWidth(preferred ?? defaultWidth, maxWidth)
  const changeWidth = useCallback((next: number, persist: boolean): void => {
    if (!Number.isFinite(next)) return
    const bounded = clampSidebarWidth(next)
    setPreferred(bounded)
    if (persist) {
      try { window.localStorage.setItem(STORAGE_KEY, String(bounded)) }
      catch { /* The in-memory width remains usable if storage is unavailable. */ }
    }
  }, [])
  return {
    width, maxWidth, changeWidth,
    style: { '--sidebar-user-width': `${width}px` } as CSSProperties
  }
}

interface ResizeHandleProps {
  readonly width: number
  readonly maxWidth: number
  readonly onWidthChange: (width: number, persist: boolean) => void
}

interface DragState {
  pointerId: number
  startX: number
  startWidth: number
  lastWidth: number
  changed: boolean
}

export function SidebarResizeHandle({ width, maxWidth, onWidthChange }: ResizeHandleProps): React.JSX.Element {
  const t = useT()
  const drag = useRef<DragState | null>(null)
  const [dragging, setDragging] = useState(false)

  const move = (event: PointerEvent<HTMLDivElement>): void => {
    const current = drag.current
    if (!current || current.pointerId !== event.pointerId) return
    const next = clampSidebarWidth(current.startWidth + event.clientX - current.startX, maxWidth)
    if (next === current.lastWidth) return
    current.lastWidth = next
    current.changed = true
    onWidthChange(next, false)
  }

  const finish = (event: PointerEvent<HTMLDivElement>): void => {
    const current = drag.current
    if (!current || current.pointerId !== event.pointerId) return
    drag.current = null
    setDragging(false)
    // A click without movement must not replace a wider saved preference
    // with its temporarily constrained narrow-window width.
    if (current.changed) onWidthChange(clampSidebarWidth(current.lastWidth, maxWidth), true)
  }

  return (
    <div
      className={`sidebar__resize${dragging ? ' sidebar__resize--active' : ''}`}
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-controls="sidebar-projects"
      aria-label={t('Ширина боковой панели')}
      aria-valuemin={MIN_SIDEBAR_WIDTH}
      aria-valuemax={maxWidth}
      aria-valuenow={width}
      aria-valuetext={`${width} px`}
      title={t('Перетащите или используйте стрелки для изменения ширины')}
      onPointerDown={(event) => {
        if (event.button !== 0 || event.isPrimary === false || drag.current) return
        event.preventDefault()
        event.currentTarget.focus({ preventScroll: true })
        event.currentTarget.setPointerCapture(event.pointerId)
        drag.current = {
          pointerId: event.pointerId, startX: event.clientX, startWidth: width,
          lastWidth: width, changed: false
        }
        setDragging(true)
      }}
      onPointerMove={move}
      onPointerUp={(event) => {
        move(event)
        finish(event)
      }}
      onPointerCancel={finish}
      onLostPointerCapture={finish}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey) return
        const step = event.shiftKey ? KEY_STEP * 3 : KEY_STEP
        let next: number
        switch (event.key) {
          case 'ArrowLeft': next = width - step; break
          case 'ArrowRight': next = width + step; break
          case 'Home': next = MIN_SIDEBAR_WIDTH; break
          case 'End': next = maxWidth; break
          default: return
        }
        event.preventDefault()
        const bounded = clampSidebarWidth(next, maxWidth)
        if (bounded !== width) onWidthChange(bounded, true)
      }}
    />
  )
}
