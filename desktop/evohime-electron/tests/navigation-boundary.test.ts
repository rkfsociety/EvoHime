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

  it('returns to the chat surface when starting a new chat', () => {
    const app = readFileSync(resolve(__dirname, '../src/renderer/src/App.tsx'), 'utf8')

    expect(app).toMatch(/onChatChange=\{\(id\) => \{\s*setChatId\(id\)\s*\/\/ Starting or picking a chat means going back to the conversation\.\s*setView\('chat'\)\s*\}\}/)
  })
})
