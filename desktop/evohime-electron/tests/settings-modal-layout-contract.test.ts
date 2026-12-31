import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

const testDirectory = dirname(fileURLToPath(import.meta.url))
const stylesheet = readFileSync(resolve(testDirectory, '../src/renderer/src/general-settings-layout.css'), 'utf8')
const workspaceTheme = readFileSync(resolve(testDirectory, '../src/renderer/src/workspace-theme.css'), 'utf8')
const modal = readFileSync(resolve(testDirectory, '../src/renderer/src/SettingsModal.tsx'), 'utf8')
const provider = readFileSync(resolve(testDirectory, '../src/renderer/src/ProviderBaseFields.tsx'), 'utf8')

describe('general settings layout contract', () => {
  it('positions the visual switch thumb inside its independent 44x24 track', () => {
    expect(stylesheet).toMatch(/\.theme-switch \{[^}]*width: 44px;[^}]*height: 24px;/)
    expect(stylesheet).toMatch(/\.theme-switch__track::before \{[^}]*inset: 3px auto auto 3px;[^}]*width: 18px;[^}]*height: 18px;/)
    expect(stylesheet).toContain('transform: translateX(20px);')
    expect(stylesheet).toContain('input:focus-visible + .theme-switch__track')
  })

  it('keeps the advanced disclosure and inner groups inside a single scrollable directory', () => {
    expect(modal).toContain('aria-controls="settings-advanced-tabs"')
    expect(modal).toContain('hidden={!showAdvanced || advancedMatches.length === 0}')
    expect(stylesheet).toMatch(/\.settings-directory \.settings-directory__groups \{[^}]*overflow-y: auto;/)
    expect(stylesheet).toMatch(/\.settings-tab-group\[hidden\] \{[^}]*display: none;/)
  })

  it('gives the provider address a full-width row and stacks diagnostic filters on narrow windows', () => {
    expect(provider).toContain('provider-form__grid--credentials')
    expect(stylesheet).toMatch(/\.provider-form__grid--credentials > \.provider-form__disclosure \{[^}]*grid-column: 1 \/ -1;/)
    expect(stylesheet).toContain('.diagnostics-settings__filters')
    expect(stylesheet).toContain('grid-template-columns: repeat(auto-fit, minmax(min(100%, 180px), 1fr));')
    expect(stylesheet).toContain('@media (max-width: 760px)')
  })

  it('keeps the three executor settings tabs wrap-safe and catalog metadata readable', () => {
    expect(modal).toContain("useState<'api' | 'codex' | 'antigravity'>('api')")
    expect(modal).toContain("providerSurface === 'antigravity'")
    expect(workspaceTheme).toMatch(/\.settings-modal \.provider-hub__tabs \{[^}]*flex-wrap: wrap;/)
    expect(stylesheet).toMatch(/\.antigravity-settings__diagnostics dd \{[^}]*overflow-wrap: anywhere;/)
    expect(stylesheet).toContain('grid-template-columns: max-content minmax(0, 1fr);')
  })
})
