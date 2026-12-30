import { useState } from 'react'
import { createRoot } from 'react-dom/client'

import type { CoreEvent, EvoHimeApiV1 } from '@shared/api'
import { LocalAssistantAccessPanel, LocalAssistantAccessProvider } from './LocalAssistantAccessPanel'
import { setAppLocale } from './i18n'
import './styles.css'
import './window-theme.css'
import './workspace-theme.css'

const en = new URLSearchParams(window.location.search).get('lang') === 'en'
setAppLocale(en ? 'en' : 'ru')
document.documentElement.lang = en ? 'en' : 'ru'

const connectionId = 'local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
const fingerprint = '0123456789abcdef'.repeat(4)
const grant = {
  connection_id: connectionId,
  fingerprint,
  state: 'pairing',
  version: 1,
  expires_at_ms: Date.now() + 86_400_000,
  project_id: null,
  allow_proposals: false,
  allow_ordinary_task_selected: false,
  allow_ui_snapshot: false,
  allow_ui_window_snapshot: false,
  allow_chat_management: false,
  allow_chat_deletion: false
}

let publishFixtureEvent: (event: CoreEvent) => void = () => undefined
let sequenceId = 0
const fixtureApi = {
  apiVersion: 1,
  invoke: async (_command: unknown, payload: unknown) => {
    const request = payload as { operation?: string; idempotencyKey?: string }
    if (request.operation === 'local_bridge.owner_list' && request.idempotencyKey) {
      const event: CoreEvent = {
        sequenceId: ++sequenceId,
        taskId: 'consent-layout-fixture',
        eventType: 'local_assistant_bridge.result',
        executionEvent: null,
        payload: JSON.stringify({
          request_id: request.idempotencyKey,
          accepted: true,
          result: { grants: [grant], projects: [] }
        })
      }
      queueMicrotask(() => publishFixtureEvent(event))
    }
    return { ok: true, value: { accepted: true } }
  },
  subscribe: () => () => undefined,
  writeClipboardText: async () => true,
  openExternal: async () => true,
  setLocale: () => undefined,
  setTheme: () => undefined,
  pathForFile: () => ''
} as unknown as EvoHimeApiV1

Object.defineProperty(window, 'evohime', {
  configurable: true,
  value: { v1: fixtureApi }
})

function ConsentLayoutFixture(): React.JSX.Element {
  const [events, setEvents] = useState<readonly CoreEvent[]>([])
  publishFixtureEvent = event => setEvents(previous => [...previous.slice(-3), event])
  return <main className="consent-layout-fixture">
    <LocalAssistantAccessProvider connection="connected" events={events} enabled>
      <LocalAssistantAccessPanel />
    </LocalAssistantAccessProvider>
  </main>
}

const root = document.getElementById('root')
if (!root) throw new Error('consent fixture root is missing')
createRoot(root).render(<ConsentLayoutFixture />)
