import type { AppLocale, AppTheme } from './api'

/** Small, non-sensitive subset shared with the standalone updater. */
export interface WindowPalette {
  readonly accent: string
  readonly locale: AppLocale
  readonly reduceMotion: boolean
  readonly lotus: 'breathe' | 'float' | 'still'
  readonly glow: number
  readonly transparency: number
}

function percentage(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 100
}

export function windowPalette(value: unknown): WindowPalette | undefined {
  if (!value || typeof value !== 'object') return
  const { accent, locale, reduceMotion, lotus, glow, transparency } = value as Record<string, unknown>
  if (typeof accent !== 'string' || !/^#[0-9a-f]{6}$/i.test(accent) ||
    (locale !== 'ru' && locale !== 'en') || typeof reduceMotion !== 'boolean' ||
    (lotus !== 'breathe' && lotus !== 'float' && lotus !== 'still') ||
    !percentage(glow) || !percentage(transparency)) return
  return { accent, locale, reduceMotion, lotus, glow, transparency }
}

export function parseWindowTheme(json: string): (WindowPalette & { theme: AppTheme }) | undefined {
  if (!json || json.length > 512) return
  try {
    const data: unknown = JSON.parse(json)
    const palette = windowPalette(data)
    if (!palette || !data || typeof data !== 'object' || !('theme' in data)) return
    const theme = data.theme
    if (theme === 'system' || theme === 'light' || theme === 'dark') return { theme, ...palette }
  } catch {
    // A missing or malformed optional preference must never prevent updates.
    return undefined
  }
}
