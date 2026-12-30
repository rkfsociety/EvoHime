/** Dev-only visual fixture using production chat, composer and project rail.
 * No live Core, credentials, project directory, model or external requests. */
import { StrictMode, useState } from 'react'
import { createRoot } from 'react-dom/client'
import type { ChatMessage, ChatSummary, CoreEvent, ProviderProfileSummary, ProviderSummary } from '@shared/api'
import { TaskTimeline } from './TaskTimeline'
import { ProjectSidebar } from './ProjectSidebar'
import { ChatUtilityDock } from './ChatUtilityDock'
import { BrandLotus } from './BrandLotus'
import { UiIcon } from './UiIcon'
import { ProviderStateProvider } from './provider-state'
import { applyAppearance, DEFAULT_APPEARANCE } from './appearance'
import { setAppLocale } from './i18n'
import './styles.css'
import './window-theme.css'
import './workspace-theme.css'
import './scheduled-observation.css'
import './hive-catalog.css'
import './interface-finish.css'

const workspacePath = 'C:/studio/ExampleProject'
const events: readonly CoreEvent[] = []
const titles = [
  'Проверка состояния проекта', 'Обновление интерфейса', 'Анализ тестовой базы',
  'План развития и улучшения', 'Проверка очень длинного названия недавнего чата', 'Архив работы над проектом'
]
const chats: readonly ChatSummary[] = titles.map((title, index) => ({
  id: `studio-chat-${index + 1}`, title, workspacePath, updatedMs: 100 - index, messageCount: 24
}))
const messages: readonly ChatMessage[] = Array.from({ length: 24 }, (_, index) => ({
  taskId: `studio-message-${index + 1}`, atMs: index + 1,
  prompt: `Синтетическое сообщение ${index + 1}. Проверка независимой прокрутки обычного чата.`
}))
const profile: ProviderProfileSummary = { model: 'qwen/qwen4-35b', baseUrl: '', tier: 'free', configured: true, profileId: 'rout' }
const inactive: ProviderProfileSummary = { model: '', baseUrl: '', tier: 'free', configured: false }
const provider: ProviderSummary = {
  ...profile, provider: 'openai_compatible',
  profiles: { literouter: inactive, openai_compatible: profile, openai_responses: inactive, ollama: inactive },
  compatibleProfiles: { rout: profile }, hiveApiKeyConfigured: false, hiveFallbackApiKeyConfigured: false
}
const appearance = { ...DEFAULT_APPEARANCE, theme: 'dark' as const, locale: 'ru' as const, reduceMotion: true }
const ok = (value: unknown) => ({ ok: true, value })
const unavailable = { ok: false, code: 'not-connected', message: 'Studio fixture: operation unavailable' }
const selection = { selected: workspacePath, options: [{ name: 'ExampleProject', path: workspacePath, available: true, lastUsedMs: 100 }], permissionMode: 'read_only' }

// Deliberately only read fixture data and acknowledge a selection of the
// exact same synthetic project in memory. All other mutations, model requests,
// credential-related or unknown commands fail closed without leaving this page.
Object.defineProperty(window, 'evohime', { configurable: true, value: { v1: {
  apiVersion: 1,
  invoke: async (command: string, payload: { chatId?: string; path?: string | null } = {}) => {
    if (command === 'chat.list' || command === 'chat.listAll') return ok(chats)
    if (command === 'workspace.list' || (command === 'workspace.select' && payload.path === workspacePath)) return ok(selection)
    if (command === 'provider.get') return ok(provider)
    if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: [], protocol: null,
      coreVersion: null, lastSequence: 0, reason: null, availability: null, reconnectAttempts: 0 })
    if (command === 'chat.open') {
      const chat = chats.find(candidate => candidate.id === payload.chatId)
      return chat ? ok({ ...chat, createdMs: 1, taskIds: messages.map(message => message.taskId), messages,
        workbenchPresentation: { activeTab: 'files', splitRatio: .5, collapsed: true } }) : unavailable
    }
    return unavailable
  },
  subscribe: () => () => {}, writeClipboardText: async () => false, openExternal: async () => false,
  setLocale: () => {}, setTheme: () => {}, pathForFile: () => ''
} } })

function ChatWelcomeStudio(): React.JSX.Element {
  const [workspace, setWorkspace] = useState<string | null>(workspacePath)
  const [chatId, setChatId] = useState<string | null>(null)
  return <div className="shell">
    <aside className="sidebar">
      <div className="sidebar__brand"><span className="sidebar__brand-toggle"><span className="sidebar__logo"><BrandLotus size={20} /></span></span></div>
      <nav className="sidebar__nav">
        <button type="button" className="nav-item" aria-label="Новый диалог" onClick={() => setChatId(null)}><UiIcon name="sparkles" size={19} /></button>
      </nav>
      <div className="sidebar__projects" id="sidebar-projects">
        <ProjectSidebar connection="connected" workspace={workspace} chatId={chatId} viewingChatId={chatId}
          onWorkspaceChange={setWorkspace} onChatChange={setChatId} revision={0} events={events} />
      </div>
    </aside>
    <main className="main">
      <header className="topbar"><h2 className="topbar__title">Диалог</h2></header>
      <div className="main__workspace"><div className="main__body main__body--chat">
        <div className="conversation-layout conversation-layout--chat-only">
          <div className="conversation-chat-column">
            <TaskTimeline connection="connected" companionAppearance={appearance} events={events}
              workspace={workspace} chatId={chatId} identityName="Роман" chatRevision={0}
              onChatTouched={() => {}} onChatOpened={setChatId} />
          </div>
          <ChatUtilityDock active={null} onToggle={() => {}} contextControl={null}>{null}</ChatUtilityDock>
        </div>
      </div></div>
    </main>
  </div>
}

// Dedicated synthetic studio origin only; select a realistic configured
// provider so the real composer displays its ordinary model controls.
localStorage.setItem('evohime.chat-provider-mode', 'openai_compatible:rout')
applyAppearance(appearance)
setAppLocale(appearance.locale)
const container = document.getElementById('root')
if (!container) throw new Error('Chat Welcome Studio root element is missing')
createRoot(container).render(<StrictMode><ProviderStateProvider><ChatWelcomeStudio /></ProviderStateProvider></StrictMode>)
