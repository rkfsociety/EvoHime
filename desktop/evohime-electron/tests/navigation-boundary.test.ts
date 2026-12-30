import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

describe('navigation boundary', () => {
  it('exposes only user task surfaces and settings', () => {
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')

    expect(app).not.toContain('Интерфейс разработчика')
    expect(app).not.toContain('DEVELOPER_GROUPS')
    expect(app).not.toContain("id: 'background-execution'")
    expect(app).not.toContain("view === 'background-execution'")
    expect(app).not.toContain("id: 'plan-artifacts'")
    expect(app).not.toContain("view === 'plan-artifacts'")
  })

  it('retires standalone plan review while retaining the ordinary chat surface', () => {
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')

    expect(app).not.toContain("id: 'reviews'")
    expect(app).not.toContain("view === 'reviews'")
    expect(app).not.toContain("import('./PlanReviewPanel')")
    expect(app).not.toContain('Ревью планов')
    expect(app).toContain("id: 'chat'")
    expect(app).toContain('<TaskTimeline')
    expect(app).toContain("id: 'operations', label: 'Состояние Евы'")
    expect(app).toContain("view === 'operations' && !settingsOpen")
    expect(app).toContain("setSettingsTab('diagnostics')")
  })

  it('does not expose Core-only incremental change protocol in the UI', () => {
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')

    expect(app).not.toContain("id: 'incremental-change'")
    expect(app).not.toContain("view === 'incremental-change'")
  })

  it('opens the verified admitted ordinary chat through a live owner-Shell event, not Core replay', () => {
    const main = readFileSync(resolve(__dirname, '../src/main/index.ts'), 'utf8')
    const owner = readFileSync(resolve(__dirname, '../src/main/local-assistant-ordinary-tasks.ts'), 'utf8')
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')
    expect(owner).toContain("if (result !== null && typeof result === 'object') {")
    expect(owner).toContain("if (result.result === 'admitted') this.onAdmitted(lease.chat_id)")
    expect(main).toContain("broadcast({ kind: 'ordinary-chat-admitted', chatId })")
    expect(app).toContain("if (event.kind === 'ordinary-chat-admitted')")
    expect(app).toContain('void ordinaryChatNavigator.open(event.chatId)')
    expect(app).not.toContain('local_assistant.chat_admitted')
  })

  it('locks the composer access picker to the actual admitted chat mode',()=>{
    const timeline=readFileSync(resolve(__dirname,'../src/renderer/src/TaskTimeline.tsx'),'utf8')
    const owner=readFileSync(resolve(__dirname,'../src/main/local-assistant-ordinary-tasks.ts'),'utf8')
    expect(timeline).toContain("chat?.id === chatId && chat.session?.permissionMode === 'read_only'")
    expect(timeline).toContain("lockedMode: 'read_only' as const")
    expect(owner).toContain("this.client.state.capabilities.includes('ordinary_chat_permission_modes_v1')")
    expect(owner).toContain("owner_write_policy:ownerWritePolicy")
    expect(owner).toContain("this.client.ownerSessionGeneration !== generation")
  })

  it('scopes context and ordinary activity to the chat surface and opens Hive through its own drawer', () => {
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')
    expect(app).toContain("const traceOpen = view === 'chat' && chatId !== null && dockPanel === 'context'")
    expect(app).toContain("enabled: view === 'chat' && chatId !== null")
    expect(app).toMatch(/\{view === 'chat' \? \([\s\S]*?<ChatUtilityDock[\s\S]*?contextControl=\{chatId !== null \? <ContextIndicator/)
    expect(app).toContain("onToggle={() => toggleDockPanel('context')}")
    expect(app).toMatch(/\{view !== 'hive' \? <>\s*<div className="topbar__observation"><ActivityIndicator/)
    expect(app).toContain('openChatRequested={hiveChatRequested}')
    expect(app).toContain('onChatRequestHandled={() => setHiveChatRequested(false)}')
  })

  it('returns to the chat surface when starting a new chat', () => {
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')

    // Inspect the sidebar callback itself, not unrelated keyboard or owner
    // navigation handlers. The lifecycle gate must precede all state changes.
    const handler = app.match(/onChatChange=\{\(id, selectedWorkspace\) => \{([\s\S]*?)^\s*\}\}\s*onOpenHiveChat=/m)?.[1] ?? ''
    const statements = handler.replace(/^\s*\/\/[^\n]*$/gm, '').trim()
    expect(statements).toMatch(/^if \(id !== null && !lifecycle\.allowChatAction\(id\)\) return\s*if \(selectedWorkspace !== undefined\) \{\s*workspaceRef\.current = selectedWorkspace\s*setWorkspace\(selectedWorkspace\)\s*\}\s*setChatId\(id\)\s*setView\('chat'\)\s*if \(isNarrowViewport\) setMobileNavOpen\(false\)$/)
  })
})
