import { lazy, Suspense, useEffect, useLayoutEffect, useState } from 'react'

import { ListenerRuntimeSection } from './ListenerRuntimeSection'
import { ProviderForm } from './ProviderForm'
import { CodexPanel } from './CodexPanel'
import { SafetyPanel } from './SafetyPanel'
import { SkillCatalogPanel } from './SkillCatalogPanel'
import { IntegrationProviderPanel } from './IntegrationProviderPanel'
import { EventTriggerRuntimePanel } from './EventTriggerRuntimePanel'
import { AdaptiveToolCatalogPanel } from './AdaptiveToolCatalogPanel'
import { DiagnosticsAndSupportBundlePanel } from './DiagnosticsAndSupportBundlePanel'
import { ExternalCodingAgentAdapterPanel } from './ExternalCodingAgentAdapterPanel'
import { MultiReviewerEnsemblePanel } from './MultiReviewerEnsemblePanel'
import { LanguageIntelligencePanel } from './LanguageIntelligencePanel'
import { PromptStrategyPanel } from './PromptStrategyPanel'
import { ImageGenerationSettingsPanel } from './ImageGenerationSettingsPanel'
import { AntigravityPanel } from './AntigravityPanel'

import type { ConnectionState, CoreEvent, RepairStatus } from '@shared/api'
import { LocalAssistantAccessPanel } from './LocalAssistantAccessPanel'
import type { UpdateStatus } from '@shared/update'
import { AppearanceSettingsPanel } from './AppearanceSettingsPanel'
import { UiIcon, type UiIconName } from './UiIcon'
import type { AppearanceSettings } from './appearance'
import { translate, useT } from './i18n'
import './general-settings-layout.css'

const OperationsDiagnostics = lazy(() => import('./OperationsPanel').then(module => ({ default: module.OperationsPanel })))

export type SettingsTab = 'provider' | 'image_generation' | 'agents' | 'integrations' | 'triggers' | 'speech' | 'skills' | 'tools' | 'diagnostics' | 'appearance' | 'security'

interface SettingsModalProps {
  readonly update?: UpdateStatus | null
  readonly onUpdate?: (status: UpdateStatus) => void
  readonly workspace: string | null
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly repair?: RepairStatus | null
  readonly appearance: AppearanceSettings
  readonly onAppearanceChange: (settings: AppearanceSettings) => void
  readonly saveFailed?: boolean
  readonly initialTab?: SettingsTab
  readonly onTabPresented?: (tab: SettingsTab | null) => void
  readonly onClose: () => void
}

const icons: Record<SettingsTab, UiIconName> = {
  appearance: 'panel-right', provider: 'box', image_generation: 'sparkles', agents: 'workflow',
  integrations: 'link', triggers: 'pulse', speech: 'mic', skills: 'compass', tools: 'terminal',
  diagnostics: 'activity', security: 'lock'
}

interface SettingsTabItem {
  readonly id: SettingsTab
  readonly label: string
  readonly advanced?: boolean
}

const TABS: readonly SettingsTabItem[] = [
  { id: 'appearance', label: 'Внешний вид' },
  { id: 'provider', label: 'Провайдер и модели' },
  { id: 'image_generation', label: 'Генерация изображений' },
  { id: 'speech', label: 'Распознавание речи' },
  { id: 'integrations', label: 'Интеграции' },
  { id: 'security', label: 'Безопасность' },
  { id: 'agents', label: 'Внешние агенты', advanced: true },
  { id: 'triggers', label: 'Триггеры событий', advanced: true },
  { id: 'skills', label: 'Agent Skills', advanced: true },
  { id: 'tools', label: 'Каталог tools', advanced: true },
  { id: 'diagnostics', label: 'Диагностика', advanced: true }
]

function isAdvancedTab(id: SettingsTab): boolean {
  return TABS.some(item => item.id === id && item.advanced === true)
}

export function SettingsModal({ workspace, connection, events, repair, appearance, onAppearanceChange, update, onUpdate, saveFailed, initialTab = 'provider', onTabPresented, onClose }: SettingsModalProps): React.JSX.Element {
  const t = useT()
  const [tab, setTab] = useState<SettingsTab>(initialTab)
  useLayoutEffect(() => {
    onTabPresented?.(tab)
    return () => onTabPresented?.(null)
  }, [tab, onTabPresented])
  const [advancedOpen, setAdvancedOpen] = useState(() => isAdvancedTab(initialTab))
  const [lastBasicTab, setLastBasicTab] = useState<SettingsTab>(() => isAdvancedTab(initialTab) ? 'provider' : initialTab)
  const [search, setSearch] = useState('')
  const query = search.trim().toLowerCase()
  const matches = TABS.filter(item => {
    const labels = item.id === 'appearance'
      ? [item.label, 'Тема', 'Язык', 'Размер интерфейса', 'Цвет акцента', 'Плотность', 'Уменьшить анимацию', 'Звук', 'Звуковые уведомления', 'Фон окна', 'Свечение лотоса', 'Анимация лотоса', 'Живая Ева', 'Показывать Еву', 'Размер персонажа', 'Интенсивность движения', 'Прозрачность панелей', 'Мои темы']
      : [item.label]
    return labels.some(label => t(label).toLowerCase().includes(query))
  })
  const searching = query.length > 0
  const showAdvanced = searching || advancedOpen || isAdvancedTab(tab)
  const basicMatches = matches.filter(item => !item.advanced)
  const advancedMatches = matches.filter(item => item.advanced)
  const visibleTabs = showAdvanced ? matches : basicMatches
  const focusTab = visibleTabs.find(item => item.id === tab) ?? visibleTabs[0]
  const [providerSurface, setProviderSurface] = useState<'api' | 'codex' | 'antigravity'>('api')

  function selectTab(next: SettingsTab): void {
    if (isAdvancedTab(next)) setAdvancedOpen(true)
    else setLastBasicTab(next)
    setTab(next)
  }

  useEffect(() => {
    setTab(initialTab)
    if (isAdvancedTab(initialTab)) setAdvancedOpen(true)
    else setLastBasicTab(initialTab)
  }, [initialTab])

  function toggleAdvanced(): void {
    if (showAdvanced) {
      setAdvancedOpen(false)
      if (isAdvancedTab(tab)) setTab(lastBasicTab)
    } else {
      setAdvancedOpen(true)
    }
  }

  function renderTab(item: SettingsTabItem): React.JSX.Element {
    return (
      <button
        key={item.id}
        id={`settings-tab-${item.id}`}
        type="button"
        className="settings-tabs__item"
        aria-selected={tab === item.id}
        aria-controls="settings-panel"
        tabIndex={focusTab?.id === item.id ? 0 : -1}
        role="tab"
        onClick={() => selectTab(item.id)}
        onKeyDown={(event) => {
          const direction = event.key === 'ArrowDown' || event.key === 'ArrowRight' ? 1 : event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 0
          if (direction === 0 && event.key !== 'Home' && event.key !== 'End') return
          event.preventDefault()
          const index = visibleTabs.findIndex(candidate => candidate.id === item.id)
          const nextTab = event.key === 'Home' ? visibleTabs[0]
            : event.key === 'End' ? visibleTabs[visibleTabs.length - 1]
            : visibleTabs[(index + direction + visibleTabs.length) % visibleTabs.length]
          if (!nextTab) return
          selectTab(nextTab.id)
          document.getElementById(`settings-tab-${nextTab.id}`)?.focus()
        }}
      >
        <UiIcon name={icons[item.id]} size={17} /> {t(item.label)}
      </button>
    )
  }

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [onClose])

  return (
    <div className="settings-modal" role="presentation" onMouseDown={(event) => {
      if (event.target === event.currentTarget) onClose()
    }}>
      <section className="settings-modal__window" role="dialog" aria-modal="true" aria-labelledby="settings-title">
        <header className="settings-modal__header">
          <div>
            <p className="settings-modal__eyebrow">EvoHime</p>
            <h2 id="settings-title">{t('Настройки')}</h2>
          </div>
          <button type="button" className="settings-modal__close" aria-label={t('Закрыть настройки')} onClick={onClose}>
            <UiIcon name="x" size={18} />
          </button>
        </header>

        <div className="settings-modal__body">
          <div className="settings-directory">
            <input autoFocus type="search" placeholder={t('Поиск настроек')} aria-label={t('Поиск настроек')}
              value={search} onChange={event => setSearch(event.target.value)}
              onKeyDown={event => {
                if (event.key === 'Enter' && focusTab) {
                  selectTab(focusTab.id)
                  document.getElementById(`settings-tab-${focusTab.id}`)?.focus()
                }
              }} />
            {matches.length === 0 && <p role="status">{t('Ничего не найдено')}</p>}
            <div className="settings-tabs settings-directory__groups">
              {basicMatches.length > 0 ? (
                <nav className="settings-tab-group" aria-label={t('Разделы настроек')} role="tablist" aria-orientation="vertical">
                  {basicMatches.map(renderTab)}
                </nav>
              ) : null}
              {!searching ? (
                <button
                  type="button"
                  className="settings-directory__advanced-toggle"
                  aria-expanded={showAdvanced}
                  aria-controls="settings-advanced-tabs"
                  onClick={toggleAdvanced}
                >
                  <UiIcon name={showAdvanced ? 'chevron-down' : 'chevron-right'} size={16} />
                  <span>{t('Расширенные настройки')}</span>
                </button>
              ) : null}
              <nav
                id="settings-advanced-tabs"
                className="settings-tab-group settings-tab-group--advanced"
                aria-label={t('Расширенные настройки')}
                role="tablist"
                aria-orientation="vertical"
                hidden={!showAdvanced || advancedMatches.length === 0}
              >
                {showAdvanced ? advancedMatches.map(renderTab) : null}
              </nav>
            </div>
          </div>

          <div
            id="settings-panel"
            className="settings-modal__content"
            role="tabpanel"
            aria-label={t(TABS.find(item => item.id === tab)?.label ?? 'Настройки')}
            key={tab}
            tabIndex={0}
          >
            <div className={`settings-page settings-page--${tab}`}>
              {saveFailed && <p role="alert">{t('Оформление не сохранено. Убери фон или освободи место в хранилище.')}</p>}
              {tab === 'provider' ? (
                <section className="provider-hub" aria-label={translate("Провайдер и модели")}>
                  <h3 className="settings-page__title">{t('Провайдер и модели')}</h3>
                  <div className="provider-hub__tabs" role="tablist" aria-label={translate("Источник моделей")}>
                    <button type="button" role="tab" aria-selected={providerSurface === 'api'} onClick={() => setProviderSurface('api')}>
                      {translate("API-провайдеры")}</button>
                    <button type="button" role="tab" aria-selected={providerSurface === 'codex'} onClick={() => setProviderSurface('codex')}>
                      Codex CLI
                    </button>
                    <button type="button" role="tab" aria-selected={providerSurface === 'antigravity'} onClick={() => setProviderSurface('antigravity')}>
                      Antigravity CLI
                    </button>
                  </div>
                  {translate(providerSurface === 'api' ? <ProviderForm connection={connection} events={events} />
                    : providerSurface === 'codex' ? <CodexPanel /> : <AntigravityPanel connection={connection} workspace={workspace} />)}
                </section>
              ) : null}
              {tab === 'image_generation' ? <ImageGenerationSettingsPanel connection={connection} /> : null}
              {tab === 'agents' ? <>
                <ExternalCodingAgentAdapterPanel />
                <details className="settings-advanced">
                  <summary>{t('Проверка несколькими агентами')}</summary>
                  <MultiReviewerEnsemblePanel connection={connection} />
                </details>
                <details className="settings-advanced">
                  <summary>{t('Языковые инструменты')}</summary>
                  <LanguageIntelligencePanel connection={connection} />
                </details>
                <details className="settings-advanced">
                  <summary>{t('Стратегии промптов')}</summary>
                  <PromptStrategyPanel events={events} />
                </details>
              </> : null}
              {tab === 'integrations' ? <>{translate(<IntegrationProviderPanel />)}<LocalAssistantAccessPanel /></> : null}
              {translate(tab === 'triggers' ? <EventTriggerRuntimePanel workspace={workspace} /> : null)}
              {translate(tab === 'speech' ? <ListenerRuntimeSection /> : null)}
              {translate(tab === 'skills' ? <SkillCatalogPanel workspace={workspace} connection={connection} events={events} /> : null)}
              {translate(tab === 'tools' ? <AdaptiveToolCatalogPanel connection={connection} events={events} /> : null)}
              {tab === 'diagnostics' ? <>
                {translate(<DiagnosticsAndSupportBundlePanel connection={connection} events={events} update={update ?? null} onUpdate={onUpdate} />)}
                <Suspense fallback={<p role="status">{t('Загрузка')}</p>}>
                  <OperationsDiagnostics mode="diagnostics" connection={connection} events={events} repair={repair ?? null} />
                </Suspense>
              </> : null}
              {translate(tab === 'appearance' ? <AppearanceSettingsPanel settings={appearance} onChange={onAppearanceChange} /> : null)}
              {translate(tab === 'security' ? <SafetyPanel connection={connection} events={events} /> : null)}
            </div>
          </div>
        </div>
      </section>
    </div>
  )
}
