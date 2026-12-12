import { parseWindowTheme } from '@shared/window-theme'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'

import { UpdaterApp } from './UpdaterApp'
import { applyAppearance, DEFAULT_APPEARANCE, loadAppearance } from './appearance'
import { setAppLocale } from './i18n'

const systemLocale = navigator.language.toLowerCase().startsWith('en') ? 'en' : 'ru'
const shared = parseWindowTheme(new URLSearchParams(window.location.search).get('appearance') ?? '')
const appearance = shared
  ? { ...DEFAULT_APPEARANCE, ...shared, accent: DEFAULT_APPEARANCE.accent, customColor: shared.accent }
  : loadAppearance()
applyAppearance(appearance)
setAppLocale(appearance === DEFAULT_APPEARANCE ? systemLocale : appearance.locale)

const container = document.getElementById('root')
if (!container) throw new Error('updater renderer root element is missing')

document.getElementById('boot-fallback')?.remove()

createRoot(container).render(
  <StrictMode>
    <UpdaterApp />
  </StrictMode>
)
