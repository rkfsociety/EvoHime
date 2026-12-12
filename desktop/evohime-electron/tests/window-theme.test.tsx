// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'

import { DEFAULT_APPEARANCE, loadAppearance, saveAppearance, themeStyle } from '../src/renderer/src/appearance'
import { parseWindowTheme, windowPalette } from '../src/shared/window-theme'

afterEach(() => {
  vi.restoreAllMocks()
  localStorage.removeItem('evohime.appearance.v1')
})

describe('window appearance', () => {
  const palette = { accent: '#e467ad', locale: 'ru', reduceMotion: false, lotus: 'float', glow: 45, transparency: 24 }

  it('only forwards the allowed preferences to the updater', () => {
    const stored = { theme: 'light', ...palette, wallpaper: 'local', presets: ['private'] }
    expect(windowPalette(stored)).toEqual(palette)
    expect(parseWindowTheme(JSON.stringify(stored))).toEqual({ theme: 'light', ...palette })
    expect(parseWindowTheme('{')).toBeUndefined()
    expect(parseWindowTheme(JSON.stringify({ ...stored, theme: 'unknown' }))).toBeUndefined()
    expect(windowPalette({ ...palette, accent: 'url(file:///a)' })).toBeUndefined()
    expect(windowPalette({ ...palette, glow: 200 })).toBeUndefined()
  })

  it('loads existing preferences and rejects malformed wallpaper data', () => {
    localStorage.setItem('evohime.appearance.v1', JSON.stringify({ theme: 'dark', locale: 'en', wallpaper: 'https://example.com' }))
    expect(loadAppearance()).toEqual({ ...DEFAULT_APPEARANCE, theme: 'dark', locale: 'en' })
  })

  it('round trips a named style without copying locale or nesting presets', () => {
    const style = themeStyle({ ...DEFAULT_APPEARANCE, customColor: '#123abc', glow: 15 })
    expect(style).not.toHaveProperty('presets')
    expect(style).not.toHaveProperty('locale')
    const settings = { ...DEFAULT_APPEARANCE, presets: [{ name: 'Лотос', style }] }
    expect(saveAppearance(settings)).toBe(true)
    expect(loadAppearance()).toEqual(settings)
  })

  it('reports failed persistence', () => {
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new DOMException('QuotaExceededError') })
    expect(saveAppearance(DEFAULT_APPEARANCE)).toBe(false)
  })
})
