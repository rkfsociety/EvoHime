import { translate } from './i18n'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'

import type { ConnectionState, PermissionMode as SharedPermissionMode } from '@shared/api'

import { useShellApi } from './shell-api'
import { UiIcon } from './UiIcon'

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']
type PermissionMode = SharedPermissionMode

const MODES: readonly {
  value: PermissionMode
  label: string
  compactLabel: string
  description: string
}[] = [
  {
    value: 'ask',
    label: 'Запрашивать разрешение',
    compactLabel: 'Подтверждение',
    description: 'Всегда спрашивать перед изменениями и использованием инструментов'
  },
  {
    value: 'read_only',
    label: 'Только чтение',
    compactLabel: 'Только чтение',
    description: 'Разрешить чтение workspace и Git без записи и запуска команд'
  },
  {
    value: 'full',
    label: 'Полный доступ',
    compactLabel: 'Полный доступ',
    description: 'Разрешить доступ к инструментам без отдельных подтверждений'
  }
]

interface MenuRect { left: number; right: number; top: number; bottom: number }

/** Right-aligned popup constrained to the chat pane and visible viewport. */
export function permissionMenuLayout(anchor: MenuRect, pane: MenuRect | null, viewport: {width: number; height: number}, naturalHeight: number) {
  const edge = 8, gap = 6
  const viewportRight = Math.max(edge + 1, viewport.width - edge)
  const paneLeft = Math.max(edge, (pane?.left ?? 0) + edge)
  const paneRight = Math.min(viewportRight, (pane?.right ?? viewport.width) - edge)
  const minX = paneRight > paneLeft ? paneLeft : edge
  const maxX = paneRight > paneLeft ? paneRight : viewportRight
  const width = Math.min(430, maxX - minX)
  const left = Math.max(minX, Math.min(anchor.right - width, maxX - width))
  const above = Math.max(0, anchor.top - gap - edge)
  const below = Math.max(0, viewport.height - edge - anchor.bottom - gap)
  const opensAbove = above >= naturalHeight || above >= below
  const maxHeight = Math.max(1, opensAbove ? above : below)
  const height = Math.min(naturalHeight, maxHeight)
  const top = Math.max(edge, Math.min(opensAbove ? anchor.top - gap - height : anchor.bottom + gap, viewport.height - edge - height))
  return { left, top, width, maxHeight }
}

export interface PermissionModePickerProps {
  readonly connection: ConnectionState
  readonly workspace?: string | null
  readonly open?: boolean
  readonly onOpenChange?: (open: boolean) => void
  readonly onModeChange?: (mode: PermissionMode) => void
  /** A task-bound mode is display only; never synchronize it into workspace defaults. */
  readonly lockedMode?: PermissionMode
}

export function PermissionModePicker({ connection, workspace = null, open: controlledOpen, onOpenChange, onModeChange, lockedMode }: PermissionModePickerProps): React.JSX.Element | null {
  const api = useShellApi()
  const connected = CONNECTED_STATES.includes(connection)
  const [mode, setMode] = useState<PermissionMode>('ask')
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const root = useRef<HTMLDivElement | null>(null)
  const trigger = useRef<HTMLButtonElement | null>(null)
  const menu = useRef<HTMLDivElement | null>(null)
  const displayedMode = lockedMode ?? mode
  const current = MODES.find((item) => item.value === displayedMode) ?? MODES[0]!
  const open = lockedMode === undefined && (controlledOpen ?? uncontrolledOpen)
  const setOpen = (next: boolean): void => {
    if (controlledOpen === undefined) setUncontrolledOpen(next)
    onOpenChange?.(next)
  }

  useEffect(() => {
    if (!api || !connected || lockedMode !== undefined) return
    let cancelled = false
    setMode('ask')
    void api.invoke('workspace.list', {}).then((outcome) => {
      if (cancelled || !outcome.ok) return
      const saved = (workspace === null ? outcome.value.selected === null : outcome.value.selected?.toLowerCase() === workspace.toLowerCase())
        ? outcome.value.permissionMode
        : undefined
      const next = saved ?? 'ask'
      setMode(next)
      onModeChange?.(next)
      if (workspace !== null) void api.invoke('core.setPermissionMode', { mode: next })
    })
    return () => {
      cancelled = true
    }
  }, [api, connected, workspace, lockedMode, onModeChange])

  useEffect(() => {
    if (!open) return
    const onPointerDown = (event: MouseEvent): void => {
      if (!root.current?.contains(event.target as Node) && !menu.current?.contains(event.target as Node)) setOpen(false)
    }
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') { setOpen(false); trigger.current?.focus() }
      if (!menu.current?.contains(document.activeElement)) return
      const items = Array.from(menu.current.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]'))
      if (!items.length) return
      const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement)
      const next = event.key === 'ArrowDown' ? (currentIndex + 1) % items.length
        : event.key === 'ArrowUp' ? (currentIndex - 1 + items.length) % items.length
        : event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : -1
      if (next >= 0) { event.preventDefault(); items[next]?.focus() }
    }
    document.addEventListener('mousedown', onPointerDown)
    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('mousedown', onPointerDown)
      document.removeEventListener('keydown', onKeyDown)
    }
  }, [open])

  useLayoutEffect(() => {
    if (!open || !connected) return
    const reposition = () => {
      const anchor = trigger.current
      const popup = menu.current
      if (!anchor || !popup) return
      const viewport = { width: document.documentElement.clientWidth || window.innerWidth, height: document.documentElement.clientHeight || window.innerHeight }
      const pane = root.current?.closest('.chat')?.getBoundingClientRect() ?? null
      const bounds = pane && pane.width > 0 ? pane : null
      const rect = anchor.getBoundingClientRect()
      const initial = permissionMenuLayout(rect, bounds, viewport, 0)
      popup.style.width = `${initial.width}px`
      const next = permissionMenuLayout(rect, bounds, viewport, popup.scrollHeight + 2)
      popup.style.left = `${next.left}px`
      popup.style.top = `${next.top}px`
      popup.style.maxHeight = `${next.maxHeight}px`
      popup.style.visibility = 'visible'
    }
    reposition()
    window.addEventListener('resize', reposition)
    window.addEventListener('scroll', reposition, true)
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(reposition)
    if (trigger.current) observer?.observe(trigger.current)
    const pane = root.current?.closest('.chat')
    if (pane) observer?.observe(pane)
    return () => {
      window.removeEventListener('resize', reposition)
      window.removeEventListener('scroll', reposition, true)
      observer?.disconnect()
    }
  }, [open, connected, error])

  useEffect(() => {
    if (open && connected) menu.current?.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus()
  }, [open, connected])

  if (!connected) return null

  const select = async (next: PermissionMode): Promise<void> => {
    if (!api || lockedMode !== undefined) return
    const outcome = await api.invoke('core.setPermissionMode', { mode: next })
    if (!outcome.ok) {
      setError(outcome.message)
      return
    }
    setError(null)
    setMode(next)
    onModeChange?.(next)
    setOpen(false)
    trigger.current?.focus()
  }

  return (
    <div className="permission-picker" ref={root}>
      <button
        ref={trigger}
        type="button"
        className={`permission-picker__button permission-picker__button--${displayedMode}`}
        aria-label={translate("Режим доступа")}
        title={current.label}
        aria-expanded={open}
        aria-haspopup={lockedMode === undefined ? "menu" : undefined}
        disabled={lockedMode !== undefined}
        onClick={() => setOpen(!open)}
      >
        <span aria-hidden="true">◉</span>
        <span>{translate(current.compactLabel)}</span>
        <span className="permission-picker__chevron" aria-hidden="true"><UiIcon name="chevron-down" size={12} /></span>
      </button>

      {open ? createPortal(
        <div ref={menu} className="permission-picker__menu" role="menu" aria-label={translate("Режим доступа агента")}>
          <div className="permission-picker__title">{translate("Как подтверждать действия?")}</div>
          {MODES.map((item) => (
            <button
              key={item.value}
              type="button"
              role="menuitemradio"
              aria-checked={item.value === mode}
              className={`permission-picker__option${item.value === mode ? ' permission-picker__option--selected' : ''}`}
              onClick={() => void select(item.value)}
            >
              <span className="permission-picker__option-icon" aria-hidden="true">{translate(item.value === mode ? '✓' : '○')}</span>
              <span>
                <strong>{translate(item.label)}</strong>
                <small>{translate(item.description)}</small>
              </span>
            </button>
          ))}
          {error ? <p className="permission-picker__error" role="alert">{translate(error)}</p> : null}
        </div>, document.body
      ) : null}
    </div>
  )
}
