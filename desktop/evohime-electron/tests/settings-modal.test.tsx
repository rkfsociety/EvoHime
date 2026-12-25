// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { SettingsModal } from '../src/renderer/src/SettingsModal'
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
    expect(screen.getByRole('switch', { name: 'Уменьшить анимацию' })).toBeTruthy()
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
