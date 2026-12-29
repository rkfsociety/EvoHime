// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import type { CommandOutcome, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { PermissionModePicker, permissionMenuLayout } from '../src/renderer/src/PermissionModePicker'

const calls: Array<{ command: string; payload: unknown }> = []

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

beforeEach(() => {
  calls.length = 0
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      return ok({ accepted: true })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => cleanup())

describe('permission mode picker', () => {
  it('clamps a wide popup to its pane without extending horizontal scroll', () => {
    const viewport = {width: 1100, height: 760}
    const anchor = {left: 920, right: 1070, top: 680, bottom: 720}
    expect(permissionMenuLayout(anchor, {left: 300, right: 980, top: 0, bottom: 760}, viewport, 240))
      .toEqual({left: 542, top: 434, width: 430, maxHeight: 666})
    const narrow = permissionMenuLayout({left: 355, right: 390, top: 35, bottom: 73},
      {left: 170, right: 400, top: 0, bottom: 760}, viewport, 300)
    expect(narrow.left).toBe(178)
    expect(narrow.width).toBe(214)
    expect(narrow.top).toBe(79)
  })
  it('shows task-bound read-only mode without loading or changing workspace permissions', async () => {
    render(<PermissionModePicker connection="connected" workspace="C:\\work\\repo" lockedMode="read_only" open />)
    const trigger = screen.getByRole('button', { name: 'Режим доступа' })
    expect(trigger.textContent).toContain('Только чтение')
    expect(trigger.hasAttribute('disabled')).toBe(true)
    await userEvent.click(trigger)
    expect(screen.queryByRole('menu')).toBeNull()
    expect(calls).toEqual([])
  })

  it('shows the current mode and applies a selected mode through Core', async () => {
    render(<PermissionModePicker connection="connected" />)

    await userEvent.click(screen.getByRole('button', { name: 'Режим доступа' }))
    expect(screen.getAllByText('Подтверждение').length).toBe(1)
    expect(screen.getByText('Запрашивать разрешение')).toBeTruthy()
    expect(screen.getByRole('menu').parentElement).toBe(document.body)
    await userEvent.keyboard('{ArrowDown}{Escape}')
    expect(screen.queryByRole('menu')).toBeNull()
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Режим доступа' }))
    await userEvent.click(screen.getByRole('button', { name: 'Режим доступа' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: /Полный доступ/ }))

    expect(screen.queryByRole('menu')).toBeNull()
    expect(calls).toContainEqual({ command: 'core.setPermissionMode', payload: { mode: 'full' } })
    expect(screen.getByRole('button', { name: 'Режим доступа' }).textContent).toContain('Полный доступ')
  })
})
