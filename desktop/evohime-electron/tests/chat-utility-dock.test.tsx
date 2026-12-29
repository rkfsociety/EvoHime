// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { ChatUtilityDock } from '../src/renderer/src/ChatUtilityDock'

vi.mock('../src/renderer/src/i18n', () => ({ useT: () => (text: string) => text }))
afterEach(cleanup)

describe('chat right utility dock', () => {
  it('keeps the right rail mounted when collapsed and switches a single content pane', () => {
    const onToggle = vi.fn()
    const { rerender } = render(<ChatUtilityDock active={null} onToggle={onToggle} contextControl={null}>{null}</ChatUtilityDock>)
    const dock = screen.getByRole('complementary', { name: 'Дополнительные панели' })
    const workbench = within(dock).getByRole('button', { name: 'Рабочая панель' })
    const browser = within(dock).getByRole('button', { name: 'Открыть браузер' })
    expect(workbench.getAttribute('aria-expanded')).toBe('false')
    expect(browser.getAttribute('aria-expanded')).toBe('false')
    expect(dock.querySelector('#chat-utility-content')).toBeNull()

    fireEvent.click(workbench)
    expect(onToggle).toHaveBeenLastCalledWith('workbench')
    rerender(<ChatUtilityDock active="workbench" onToggle={onToggle} contextControl={null}><p>Рабочее содержание</p></ChatUtilityDock>)
    expect(screen.getByRole('complementary')).toBe(dock)
    expect(workbench.getAttribute('aria-expanded')).toBe('true')
    expect(workbench.getAttribute('aria-controls')).toBe('chat-utility-content')
    const content = dock.querySelector('#chat-utility-content')
    expect(content?.textContent).toBe('Рабочее содержание')

    fireEvent.click(browser)
    expect(onToggle).toHaveBeenLastCalledWith('browser')
    rerender(<ChatUtilityDock active="browser" onToggle={onToggle} contextControl={null}><p>Браузер</p></ChatUtilityDock>)
    expect(dock.querySelector('#chat-utility-content')).toBe(content)
    expect(workbench.getAttribute('aria-expanded')).toBe('false')
    expect(browser.getAttribute('aria-expanded')).toBe('true')
    expect(content?.textContent).toBe('Браузер')
    fireEvent.click(browser)
    expect(onToggle).toHaveBeenLastCalledWith('browser')
    rerender(<ChatUtilityDock active={null} onToggle={onToggle} contextControl={null}>{null}</ChatUtilityDock>)
    expect(screen.getByRole('complementary')).toBe(dock)
    expect(dock.querySelector('#chat-utility-content')).toBeNull()
  })

  it('only includes the supplied current-chat context control and content', () => {
    const toggleContext = vi.fn()
    const { rerender } = render(<ChatUtilityDock active="context" onToggle={vi.fn()} contextControl={
      <button type="button" onClick={toggleContext}>Контекст</button>
    }><p>Контекст выбранного чата</p></ChatUtilityDock>)
    const dock = screen.getByRole('complementary')
    fireEvent.click(within(dock).getByRole('button', { name: 'Контекст' }))
    expect(toggleContext).toHaveBeenCalledOnce()
    expect(dock.querySelector('#chat-utility-content')?.textContent).toBe('Контекст выбранного чата')
    rerender(<ChatUtilityDock active={null} onToggle={vi.fn()} contextControl={null}>{null}</ChatUtilityDock>)
    expect(within(dock).queryByRole('button', { name: 'Контекст' })).toBeNull()
    expect(dock.querySelector('#chat-utility-content')).toBeNull()
  })
})
