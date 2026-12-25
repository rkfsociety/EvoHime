import type { AppLocale } from '@shared/api'
export type { AppLocale } from '@shared/api'

export type AppearanceTheme = 'system' | 'dark' | 'light'
export type AppearanceDensity = 'comfortable' | 'compact'
export type AppearanceAccent = 'violet' | 'blue' | 'teal' | 'rose'
export type AppearanceScale = '90' | '100' | '110'

export interface ThemeStyle {
  readonly customColor: string | null
  readonly transparency: number
  readonly glow: number
  readonly lotus: 'breathe' | 'float' | 'still'
  readonly wallpaper: string | null
  readonly theme: AppearanceTheme
  readonly density: AppearanceDensity
  readonly accent: AppearanceAccent
  readonly scale: AppearanceScale
  readonly reduceMotion: boolean
  readonly companionEnabled?: boolean
  readonly companionSize?: number
  readonly companionIntensity?: number
}

export interface AppearanceSettings extends ThemeStyle {
  readonly presets: readonly { name: string; style: ThemeStyle }[]
  readonly locale: AppLocale
  /** Global preference, intentionally not part of a saved theme preset. */
  readonly notificationSounds?: boolean
}

export const DEFAULT_APPEARANCE: AppearanceSettings = {
  customColor: null,
  transparency: 20,
  glow: 50,
  lotus: 'breathe',
  wallpaper: null,
  presets: [],
  theme: 'system',
  density: 'comfortable',
  accent: 'violet',
  scale: '100',
  reduceMotion: false,
  companionEnabled: true,
  companionSize: 72,
  companionIntensity: 50,
  locale: 'ru',
  notificationSounds: true
}

const STORAGE_KEY = 'evohime.appearance.v1'
const THEMES: readonly AppearanceTheme[] = ['system', 'dark', 'light']
const DENSITIES: readonly AppearanceDensity[] = ['comfortable', 'compact']
const ACCENTS: readonly AppearanceAccent[] = ['violet', 'blue', 'teal', 'rose']
const SCALES: readonly AppearanceScale[] = ['90', '100', '110']
const LOCALES: readonly AppLocale[] = ['ru', 'en']

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function percent(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? Math.max(0, Math.min(100, Math.round(value))) : fallback
}

export function themeStyle(stored: ThemeStyle): ThemeStyle {
  return {
    customColor: typeof stored.customColor === 'string' && /^#[a-f0-9]{6}$/i.test(stored.customColor) ? stored.customColor : null,
    transparency: percent(stored.transparency, DEFAULT_APPEARANCE.transparency),
    glow: percent(stored.glow, DEFAULT_APPEARANCE.glow),
    lotus: stored.lotus === 'float' || stored.lotus === 'still' ? stored.lotus : 'breathe',
    wallpaper: typeof stored.wallpaper === 'string' && /^data:image\/jpeg;base64,[a-z0-9+/]+=*$/i.test(stored.wallpaper) ? stored.wallpaper : null,
    theme: THEMES.includes(stored['theme'] as AppearanceTheme) ? stored['theme'] as AppearanceTheme : DEFAULT_APPEARANCE.theme,
    density: DENSITIES.includes(stored['density'] as AppearanceDensity) ? stored['density'] as AppearanceDensity : DEFAULT_APPEARANCE.density,
    accent: ACCENTS.includes(stored['accent'] as AppearanceAccent) ? stored['accent'] as AppearanceAccent : DEFAULT_APPEARANCE.accent,
    scale: SCALES.includes(stored['scale'] as AppearanceScale) ? stored['scale'] as AppearanceScale : DEFAULT_APPEARANCE.scale,
    reduceMotion: typeof stored['reduceMotion'] === 'boolean' ? stored['reduceMotion'] : DEFAULT_APPEARANCE.reduceMotion,
    companionEnabled: stored.companionEnabled !== false,
    companionSize: Math.max(48,Math.min(104,typeof stored.companionSize === 'number' && Number.isFinite(stored.companionSize) ? Math.round(stored.companionSize) : 72)),
    companionIntensity: percent(stored.companionIntensity,50),
  }
}

export function loadAppearance(): AppearanceSettings {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? 'null')
    if (!isRecord(stored)) return DEFAULT_APPEARANCE
    const presets = Array.isArray(stored.presets) ? stored.presets.flatMap(item => {
      if (!isRecord(item) || typeof item.name !== 'string' || !item.name.trim() || !isRecord(item.style)) return []
      return [{ name: item.name, style: themeStyle({ ...DEFAULT_APPEARANCE, ...item.style }) }]
    }) : []
    return {
      ...themeStyle({ ...DEFAULT_APPEARANCE, ...stored }),
      presets,
      notificationSounds: typeof stored.notificationSounds === 'boolean' ? stored.notificationSounds : true,
      locale: LOCALES.includes(stored['locale'] as AppLocale) ? stored['locale'] as AppLocale : DEFAULT_APPEARANCE.locale
    }
  } catch {
    return DEFAULT_APPEARANCE
  }
}

export function saveAppearance(settings: AppearanceSettings): boolean {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(settings))
    return true
  } catch {
    return false
  }
}

export const ACCENT_COLORS = { violet: '#a278eb', blue: '#4d8fe8', teal: '#28a995', rose: '#d66d96' }
let lastSignature: string | undefined

export function applyAppearance(settings: AppearanceSettings): void {
  const root = document.documentElement
  const { theme, locale, reduceMotion, glow, lotus, transparency } = settings
  const accent = settings.customColor ?? ACCENT_COLORS[settings.accent]
  const palette = { accent, locale, reduceMotion, glow, lotus, transparency }
  const signature = JSON.stringify({ theme, ...palette })
  root.dataset['theme'] = settings.theme
  root.dataset['lotus'] = settings.lotus
  root.style.setProperty('--chosen-color', accent)
  root.style.setProperty('--surface-opacity', (100 - settings.transparency * 0.55) + '%')
  root.style.setProperty('--lotus-glow', settings.glow + '%')
  root.style.setProperty('--wallpaper', settings.wallpaper ? `url("${settings.wallpaper}")` : 'none')
  root.dataset['density'] = settings.density
  root.dataset['accent'] = settings.accent
  root.dataset['reduceMotion'] = String(settings.reduceMotion)
  root.style.setProperty('--ui-scale', String(Number(settings.scale) / 100))
  root.style.setProperty('--ui-density', settings.density === 'compact' ? '0.96' : '1')
  if (signature !== lastSignature) {
    window.evohime?.v1.setTheme?.(theme, palette)
    lastSignature = signature
  }
}
