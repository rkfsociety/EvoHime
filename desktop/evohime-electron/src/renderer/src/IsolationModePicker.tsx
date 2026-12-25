import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'

import type { ChatIsolationMode } from '@shared/api'
import { translate } from './i18n'
import { UiIcon } from './UiIcon'
import { permissionMenuLayout } from './PermissionModePicker'

export interface IsolationModePickerProps {
  readonly value: ChatIsolationMode
  readonly onChange: (mode: ChatIsolationMode) => void
  readonly disabled?: boolean
}

interface IsolationOption {
  readonly value: ChatIsolationMode
  readonly label: string
  readonly description: string
  readonly icon: 'folder' | 'git-branch'
}

const ISOLATION_OPTIONS: readonly IsolationOption[] = [
  {
    value: 'shared_workspace',
    label: 'Общая папка',
    description: 'Правки выполняются прямо в открытой папке проекта',
    icon: 'folder'
  },
  {
    value: 'isolated_worktree',
    label: 'Изолированный worktree',
    description: 'Отдельная рабочая копия без изменения текущей папки',
    icon: 'git-branch'
  }
]

export function IsolationModePicker({
  value,
  onChange,
  disabled = false
}: IsolationModePickerProps): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const root = useRef<HTMLDivElement | null>(null)
  const trigger = useRef<HTMLButtonElement | null>(null)
  const menu = useRef<HTMLDivElement | null>(null)
  const current = ISOLATION_OPTIONS.find((item) => item.value === value) ?? ISOLATION_OPTIONS[0]!

  useEffect(() => {
    if (!open) return
    const onPointerDown = (event: MouseEvent): void => {
      if (!root.current?.contains(event.target as Node) && !menu.current?.contains(event.target as Node)) setOpen(false)
    }
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        setOpen(false)
        trigger.current?.focus()
        return
      }
      if (!menu.current?.contains(document.activeElement)) return
      const items = Array.from(menu.current.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]'))
      if (!items.length) return
      const index = items.indexOf(document.activeElement as HTMLButtonElement)
      const next = event.key === 'ArrowDown' ? (index + 1) % items.length
        : event.key === 'ArrowUp' ? (index - 1 + items.length) % items.length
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

  // The shared permission popup is fixed and initially hidden. Render outside
  // the composer (which is an inline-size container), then apply its actual
  // measured geometry before painting. Otherwise the rightmost menu is both
  // invisible and capable of expanding the chat's horizontal scroll area.
  useLayoutEffect(() => {
    if (!open) return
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
  }, [open])

  useEffect(() => {
    if (open) menu.current?.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus()
  }, [open])

  return (
    <div className="permission-picker" ref={root}>
      <button
        ref={trigger}
        type="button"
        className="permission-picker__button"
        aria-label={translate('Изоляция файлов')}
        aria-expanded={open}
        aria-haspopup="menu"
        title={`${translate('Изоляция файлов')}: ${translate(current.label)}`}
        disabled={disabled}
        onClick={() => setOpen((prev) => !prev)}
      >
        <span className="composer__control-icon" aria-hidden="true">
          <UiIcon name={current.icon} size={14} />
        </span>
        <span>{translate(current.label)}</span>
        <span className="permission-picker__chevron" aria-hidden="true">
          <UiIcon name="chevron-down" size={12} />
        </span>
      </button>

      {open ? createPortal(
        <div ref={menu} className="permission-picker__menu" role="menu" aria-label={translate('Изоляция файлов')}>
          <div className="permission-picker__title">{translate('Режим работы с файлами')}</div>
          {ISOLATION_OPTIONS.map((item) => (
            <button
              key={item.value}
              type="button"
              role="menuitemradio"
              aria-checked={item.value === value}
              className={`permission-picker__option${item.value === value ? ' permission-picker__option--selected' : ''}`}
              onClick={() => {
                onChange(item.value)
                setOpen(false)
                trigger.current?.focus()
              }}
            >
              <span className="permission-picker__option-icon" aria-hidden="true">
                <UiIcon name={item.icon} size={14} />
              </span>
              <span>
                <strong>{translate(item.label)}</strong>
                <small>{translate(item.description)}</small>
              </span>
            </button>
          ))}
        </div>, document.body
      ) : null}
    </div>
  )
}
