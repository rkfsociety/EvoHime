// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { SettingsModal } from '../src/renderer/src/SettingsModal'
import { SidebarAccount } from '../src/renderer/src/SidebarAccount'
import { DEFAULT_APPEARANCE, loadAppearance, saveAppearance } from '../src/renderer/src/appearance'
import { setAppLocale } from '../src/renderer/src/i18n'

afterEach(() => {
  cleanup()
  setAppLocale('ru')
})

describe('settings modal', () => {
  it('does not show the redundant workspace tab', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={'C:\\work\\repo'} onClose={vi.fn()} appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)

    expect(screen.getByRole('dialog', { name: 'Настройки' })).toBeTruthy()
    expect(screen.getByText('Доступ к моделям')).toBeTruthy()
    expect(screen.queryByRole('tab', { name: 'Рабочая область' })).toBeNull()
  })

  it('separates API providers, Codex CLI and Antigravity CLI settings', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={'C:\\work\\repo'} onClose={vi.fn()}
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    const panel = screen.getByRole('tabpanel', { name: 'Провайдер и модели' })
    expect(panel.querySelectorAll('[role=tab]')).toHaveLength(3)
    await userEvent.click(screen.getByRole('tab', { name: 'Antigravity CLI' }))
    expect(screen.getByRole('heading', { name: 'Antigravity CLI' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Проверить авторизацию' })).toBeTruthy()
    expect(screen.getByRole('status').textContent).toContain('Проверка ещё не выполнялась.')
    expect(screen.queryByRole('button', { name: 'Войти через ChatGPT' })).toBeNull()
    expect(screen.queryByRole('combobox', { name: 'Модели Antigravity' })).toBeNull()
  })

  it('shows the six ordinary tabs and discloses all five specialist tabs on demand', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    const directory = document.querySelector('.settings-directory__groups')!
    expect(directory.querySelectorAll('[role=tab]')).toHaveLength(6)
    const disclosure = screen.getByRole('button', { name: 'Расширенные настройки' })
    expect(disclosure.getAttribute('aria-expanded')).toBe('false')
    expect(disclosure.getAttribute('aria-controls')).toBe('settings-advanced-tabs')
    expect(screen.queryByRole('tab', { name: 'Диагностика' })).toBeNull()
    await userEvent.click(disclosure)
    expect(disclosure.getAttribute('aria-expanded')).toBe('true')
    expect(directory.querySelectorAll('[role=tab]')).toHaveLength(11)
    const security = screen.getByRole('tab', { name: 'Безопасность' })
    await userEvent.click(security)
    await userEvent.keyboard('{ArrowDown}')
    const agents = screen.getByRole('tab', { name: 'Внешние агенты', selected: true })
    expect(document.activeElement).toBe(agents)
    await userEvent.click(disclosure)
    expect(disclosure.getAttribute('aria-expanded')).toBe('false')
    expect(screen.getByRole('tab', { name: 'Безопасность', selected: true })).toBeTruthy()
    expect(document.activeElement).toBe(disclosure)
    expect(directory.querySelectorAll('[role=tab]')).toHaveLength(6)
  })

  it('finds a collapsed advanced result in search, opens it and preserves selection after clearing', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    expect(screen.queryByRole('tab', { name: 'Диагностика' })).toBeNull()
    const search = screen.getByRole('searchbox', { name: 'Поиск настроек' })
    await userEvent.type(search, 'Диагностика{Enter}')
    expect(screen.getByRole('tab', { name: 'Диагностика', selected: true })).toBe(document.activeElement)
    expect(screen.getByRole('tabpanel', { name: 'Диагностика' })).toBeTruthy()
    await userEvent.clear(search)
    expect(screen.getByRole('button', { name: 'Расширенные настройки' }).getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByRole('tab', { name: 'Диагностика', selected: true })).toBeTruthy()
  })

  it('loads Eva technical information only in the existing diagnostics settings tab', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    expect(screen.queryByRole('heading', { name: 'Технические сведения Евы' })).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Расширенные настройки' }))
    await userEvent.click(screen.getByRole('tab', { name: 'Диагностика' }))
    expect(await screen.findByRole('heading', { name: 'Технические сведения Евы' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Пересобрать полностью' })).toBeTruthy()
    await userEvent.click(screen.getByRole('tab', { name: 'Внешний вид' }))
    expect(screen.queryByRole('heading', { name: 'Технические сведения Евы' })).toBeNull()
  })

  it('opens the advanced group when Settings is deep-linked to an expert tab', () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      initialTab="agents" appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    expect(screen.getByRole('button', { name: 'Расширенные настройки' }).getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByRole('tab', { name: 'Внешние агенты', selected: true })).toBeTruthy()
  })

  it('closes from the close button and Escape', async () => {
    const onClose = vi.fn()
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={onClose} appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)

    await userEvent.click(screen.getByRole('button', { name: 'Закрыть настройки' }))
    expect(onClose).toHaveBeenCalledTimes(1)

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    expect(onClose).toHaveBeenCalledTimes(2)
  })

  it('shows live appearance controls and applies reset through the owner', async () => {
    const onAppearanceChange = vi.fn()
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()} initialTab="appearance" appearance={{ ...DEFAULT_APPEARANCE, theme: 'light' }} onAppearanceChange={onAppearanceChange} />)

    expect(screen.getByRole('button', { name: 'Светлая', pressed: true })).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Тёмная' }))
    expect(onAppearanceChange).toHaveBeenLastCalledWith({ ...DEFAULT_APPEARANCE, theme: 'dark' })
    await userEvent.click(screen.getByRole('button', { name: 'Синий' }))
    expect(onAppearanceChange).toHaveBeenLastCalledWith({ ...DEFAULT_APPEARANCE, theme: 'light', accent: 'blue' })
    await userEvent.click(screen.getByRole('button', { name: 'Сбросить' }))
    expect(onAppearanceChange).toHaveBeenCalledWith(DEFAULT_APPEARANCE)
  })

  it('finds appearance by setting name and keeps keyboard navigation scoped to matches', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    await userEvent.type(screen.getByRole('searchbox', { name: 'Поиск настроек' }), 'анимация{Enter}')
    const selected = screen.getByRole('tab', { name: 'Внешний вид', selected: true })
    expect(document.activeElement).toBe(selected)
    await userEvent.keyboard('{ArrowDown}')
    expect(document.activeElement).toBe(selected)
    for (const name of ['Уменьшить анимацию', 'Звуковые уведомления', 'Показывать Еву']) {
      const control = screen.getByRole('switch', { name })
      expect(control.closest('.theme-switch')).toBeTruthy()
      expect(control.nextElementSibling?.classList.contains('theme-switch__track')).toBe(true)
      expect(control.nextElementSibling?.getAttribute('aria-hidden')).toBe('true')
    }
  })

  it('finds and persists notification sounds without altering theme presets', async () => {
    const key = 'evohime.appearance.v1'
    const original = window.localStorage.getItem(key)
    try {
      window.localStorage.removeItem(key)
      expect(loadAppearance().notificationSounds).toBe(true)
      const onAppearanceChange = vi.fn()
      render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
        appearance={DEFAULT_APPEARANCE} onAppearanceChange={onAppearanceChange} />)
      await userEvent.type(screen.getByRole('searchbox', { name: 'Поиск настроек' }), 'Звуковые уведомления{Enter}')
      const toggle = screen.getByRole('switch', { name: 'Звуковые уведомления' })
      await userEvent.click(toggle)
      expect(onAppearanceChange).toHaveBeenLastCalledWith({ ...DEFAULT_APPEARANCE, notificationSounds: false })
      expect(saveAppearance({ ...DEFAULT_APPEARANCE, notificationSounds: false })).toBe(true)
      expect(loadAppearance().notificationSounds).toBe(false)
    } finally {
      if (original === null) window.localStorage.removeItem(key)
      else window.localStorage.setItem(key, original)
    }
  })

  it('keeps diagnostic identifiers in a separate full-width form row from its actions', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      initialTab="diagnostics" appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    await userEvent.click(screen.getByText('Дополнительные сведения и отправка'))
    const conversation = screen.getByRole('textbox', { name: 'Идентификатор conversation' })
    const run = screen.getByRole('textbox', { name: 'Идентификатор failed run' })
    expect(conversation.closest('.diagnostics-settings__filters')).toBe(run.closest('.diagnostics-settings__filters'))
    expect(conversation.closest('.diagnostics-settings__actions')).toBeNull()
    expect(screen.getByRole('button', { name: 'Обновить preview' }).closest('.diagnostics-settings__actions')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Сохранить диагностический отчёт' }).closest('.diagnostics-settings__actions')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Отправить в GitHub issue' }).closest('.diagnostics-settings__actions')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Скопировать issue draft' }).closest('.diagnostics-settings__actions')).toBeTruthy()
  })

  it('localizes sound preferences in English', () => {
    setAppLocale('en')
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()}
      initialTab="appearance" appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    expect(screen.getByRole('switch', { name: 'Notification sounds' })).toBeTruthy()
    expect(screen.getByText('Final reply, error and approval request. Volume follows Windows sound settings.')).toBeTruthy()
  })

  it('stores the selected interface language in appearance settings', async () => {
    const onAppearanceChange = vi.fn()
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()} initialTab="appearance" appearance={DEFAULT_APPEARANCE} onAppearanceChange={onAppearanceChange} />)

    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Язык' }), 'en')

    expect(onAppearanceChange).toHaveBeenCalledWith({ ...DEFAULT_APPEARANCE, locale: 'en' })
  })
  it('keeps technical agent controls in expandable groups on the shared settings page', async () => {
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()} initialTab="agents"
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    const panel = screen.getByRole('tabpanel', { name: 'Внешние агенты' })
    expect(panel.querySelector('.settings-page--agents')).toBeTruthy()
    const summary = screen.getByText('Проверка несколькими агентами')
    const details = summary.closest('details')
    expect(details?.open).toBe(false)
    await userEvent.click(summary)
    expect(details?.open).toBe(true)
    expect(screen.getByText('Multi-Reviewer Ensemble')).toBeTruthy()
  })

  it('localizes the new technical section headings', () => {
    setAppLocale('en')
    render(<SettingsModal connection="connected" events={[]} workspace={null} onClose={vi.fn()} initialTab="agents"
      appearance={DEFAULT_APPEARANCE} onAppearanceChange={vi.fn()} />)
    expect(screen.getByText('Multi-agent review')).toBeTruthy()
    expect(screen.getByText('Language tools')).toBeTruthy()
    expect(screen.getByText('Technical details')).toBeTruthy()
  })

})

describe('sidebar settings entry', () => {
  it('opens Settings through one gear and leaves the identity non-interactive', async () => {
    const open = vi.fn()
    render(<SidebarAccount name="Roman" identityTooltip="Roman" settingsOpen={false} onOpenSettings={open} />)
    const gear = screen.getByRole('button', { name: 'Настройки' })
    expect(screen.getAllByRole('button')).toHaveLength(1)
    expect(gear.querySelector('svg')).toBeTruthy()
    expect(gear.getAttribute('aria-haspopup')).toBe('dialog')
    expect(screen.getByText('Roman').closest('button')).toBeNull()
    await userEvent.click(gear)
    expect(open).toHaveBeenCalledTimes(1)
  })
})
