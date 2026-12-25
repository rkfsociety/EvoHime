/** Development-only settings preview with no preload bridge, keys or live projects. */
import { StrictMode, useEffect, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { disabledUpdateStatus, type UpdateStatus } from '@shared/update'
import type { CoreEvent } from '@shared/api'
import { SettingsModal, type SettingsTab } from './SettingsModal'
import { ProviderStateProvider } from './provider-state'
import { applyAppearance, DEFAULT_APPEARANCE, type AppearanceSettings } from './appearance'
import { setAppLocale } from './i18n'
import { BrandLotus } from './BrandLotus'
import { UiIcon } from './UiIcon'
import { SidebarAccount } from './SidebarAccount'
import './styles.css'
import './window-theme.css'
import './workspace-theme.css'
import './interface-finish.css'

const query = new URLSearchParams(location.search)
const tabs: readonly SettingsTab[] = ['appearance', 'provider', 'image_generation', 'agents', 'integrations', 'triggers', 'speech', 'skills', 'tools', 'diagnostics', 'security']
const initialTab = tabs.find(id => id === query.get('tab')) ?? 'appearance'
const initialAppearance: AppearanceSettings = {
  ...DEFAULT_APPEARANCE,
  theme: query.get('theme') === 'light' ? 'light' : 'dark',
  locale: query.get('locale') === 'en' ? 'en' : 'ru'
}
const moduleNames = ['updater', 'core', 'supervisor', 'cli', 'analysis-worker', 'listener', 'transaction', 'verifier', 'shell-host', 'ui-bundle', 'hive', 'evals', 'media-voice', 'research', 'remote-a2a', 'ambient', 'computer-use', 'workflow-engine', 'rag-memory', 'tools-workspace', 'tools-exec', 'model-adapters', 'model-router', 'core-assets']
const demoUpdate: UpdateStatus = {
  ...disabledUpdateStatus(),
  phase: 'available',
  message: 'Studio fixture',
  installedModules: Object.fromEntries(moduleNames.map(module => [module, '0.0.100'])),
  availableModules: ['ui-bundle'],
  availableModuleVersions: { 'ui-bundle': '0.0.101' }
}
const demoEvents: readonly CoreEvent[] = []

function SettingsStudio(): React.JSX.Element {
  const [appearance, setAppearance] = useState(initialAppearance)
  const [open, setOpen] = useState(true)
  useEffect(() => {
    applyAppearance(appearance)
    setAppLocale(appearance.locale)
  }, [appearance])
  return (
    <div className={query.get('sidebar') === 'expanded' ? 'shell' : 'shell shell--sidebar-collapsed'}>
      <aside className="sidebar" inert={open}>
        <div className="sidebar__brand"><span className="sidebar__brand-toggle"><span className="sidebar__logo"><BrandLotus size={20} /></span></span></div>
        <div className="sidebar__nav">
          {(['sparkles', 'history', 'check-circle', 'workflow', 'pulse', 'mic'] as const).map(icon => <span className="nav-item" key={icon}><UiIcon name={icon} size={19} /></span>)}
        </div>
        <SidebarAccount name="Studio" identityTooltip="Studio fixture" settingsOpen={open} onOpenSettings={() => setOpen(true)} />
      </aside>
      <main className="main" inert={open}>
        <header className="topbar"><h2 className="topbar__title">Settings Studio</h2></header>
      </main>
      <ProviderStateProvider>
        {open ? <SettingsModal workspace={null} connection="connected" events={demoEvents} appearance={appearance} onAppearanceChange={setAppearance} initialTab={initialTab} update={demoUpdate} onClose={() => setOpen(false)} /> : null}
      </ProviderStateProvider>
    </div>
  )
}

applyAppearance(initialAppearance)
setAppLocale(initialAppearance.locale)
const container = document.getElementById('root')
if (!container) throw new Error('Settings Studio root element is missing')
createRoot(container).render(<StrictMode><SettingsStudio /></StrictMode>)
