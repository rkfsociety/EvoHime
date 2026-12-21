import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'

import { App } from './App'
import { applyAppearance, loadAppearance } from './appearance'
import { setAppLocale } from './i18n'
import './styles.css'
import './window-theme.css'
import './workspace-theme.css'
import './scheduled-observation.css'
import './hive-catalog.css'
import './interface-finish.css'

const appearance = loadAppearance()
applyAppearance(appearance)
setAppLocale(appearance.locale)

const container = document.getElementById('root')
if (!container) {
  throw new Error('renderer root element is missing')
}

createRoot(container).render(
  <StrictMode>
    <App />
  </StrictMode>
)
