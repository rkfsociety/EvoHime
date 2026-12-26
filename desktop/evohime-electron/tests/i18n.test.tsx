// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest'

import { formatDateTime, formatNumber, hiveAgentDisplayName, setAppLocale, translate } from '../src/renderer/src/i18n'

afterEach(() => setAppLocale('ru'))

describe('renderer localization', () => {
  it('translates interface copy and preserves unknown content', () => {
    setAppLocale('en')

    expect(translate('Настройки')).toBe('Settings')
    expect(translate('Выполняю команду оболочки')).toBe('Running a shell command')
    expect(translate('user supplied content')).toBe('user supplied content')
  })

  it('normalizes only known Hive display aliases in both languages', () => {
    expect(hiveAgentDisplayName('Архитектор города', 'ru')).toBe('Архитектор системы')
    expect(hiveAgentDisplayName('City Architect', 'ru')).toBe('Архитектор системы')
    expect(hiveAgentDisplayName('Архитектор города', 'en')).toBe('System architect')
    expect(hiveAgentDisplayName('Архитектор системы', 'en')).toBe('System architect')
    expect(hiveAgentDisplayName('Архитектор города N', 'ru')).toBe('Архитектор города N')
    expect(translate('Архитектор города', 'en')).toBe('Архитектор города')
    expect(translate('Карта выбранного проекта не найдена', 'en')).toBe('Selected project map not found')
  })

  it('formats dates and numbers using the selected locale', () => {
    setAppLocale('en')

    expect(formatNumber(1234.5)).toBe('1,234.5')
    expect(formatDateTime(new Date('2026-10-06T12:00:00Z'))).toContain('Oct')
  })
})
