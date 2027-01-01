import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

const testDirectory = dirname(fileURLToPath(import.meta.url))
const stylesheet = readFileSync(resolve(testDirectory, '../src/renderer/src/styles.css'), 'utf8')
const hiveSettings = readFileSync(resolve(testDirectory, '../src/renderer/src/hive-settings.css'), 'utf8')
const updaterSurface = readFileSync(resolve(testDirectory, '../src/renderer/src/UpdaterSurface.css'), 'utf8')
const workspaceTheme = readFileSync(resolve(testDirectory, '../src/renderer/src/workspace-theme.css'), 'utf8')
const interfaceFinish = readFileSync(resolve(testDirectory, '../src/renderer/src/interface-finish.css'), 'utf8')
const projectSidebar = readFileSync(resolve(testDirectory, '../src/renderer/src/ProjectSidebar.tsx'), 'utf8')
const chatStatusIcon = readFileSync(resolve(testDirectory, '../src/renderer/src/chat-status-icon.css'), 'utf8')
const projectSettingsDialog = readFileSync(resolve(testDirectory, '../src/renderer/src/ProjectSettingsDialog.tsx'), 'utf8')
const taskTimeline = readFileSync(resolve(testDirectory, '../src/renderer/src/TaskTimeline.tsx'), 'utf8')
const appSource = readFileSync(resolve(testDirectory, '../src/renderer/src/App.tsx'), 'utf8')
const chatDock = readFileSync(resolve(testDirectory, '../src/renderer/src/ChatUtilityDock.tsx'), 'utf8')
const sidebarAccount = readFileSync(resolve(testDirectory, '../src/renderer/src/SidebarAccount.tsx'), 'utf8')
const tracePanel = readFileSync(resolve(testDirectory, '../src/renderer/src/TracePanel.tsx'), 'utf8')

describe('updater phase surface contract', () => {
  it('keeps the window wash continuous behind the individual stage cards', () => {
    const group = updaterSurface.match(/^\.updater-steps \{([^}]*)\}/m)?.[1] ?? ''
    const card = updaterSurface.match(/^\.updater-step \{([^}]*)\}/m)?.[1] ?? ''
    expect(group).toContain('background: transparent;')
    expect(group).not.toContain('linear-gradient')
    expect(card).toContain('background: var(--glass);')
  })
})

describe('responsive shell layout contract', () => {
  it('uses a dedicated icon rail and a separate workspace/chat column', () => {
    expect(stylesheet).toContain('grid-template-columns: 68px minmax(0, 1fr);')
    expect(stylesheet).toContain('.sidebar__nav {')
    expect(stylesheet).toContain('.sidebar__projects {')
    expect(stylesheet).toContain('.sidebar__nav .nav-item__label')
  })

  it('resizes only the expanded sidebar and preserves the fixed icon rail', () => {
    expect(appSource).toContain('style={sidebar.style}')
    expect(appSource).toContain("!sidebarCollapsed && view === 'chat' ? (")
    expect(appSource).toContain('<SidebarResizeHandle width={sidebar.width}')
    expect(stylesheet).toContain('clamp(220px, var(--sidebar-user-width, var(--sidebar-width)), min(560px, max(var(--sidebar-width), calc(100vw - 480px)))) minmax(0, 1fr)')
    expect(stylesheet).toContain('grid-template-columns: 68px minmax(0, 1fr);')
    expect(stylesheet).toMatch(/\.sidebar__resize \{[^}]*cursor: col-resize;[^}]*touch-action: none;[^}]*-webkit-app-region: no-drag;/)
    expect(stylesheet).toMatch(/\.shell--sidebar-collapsed \.sidebar__resize \{[^}]*display: none;/)
  })

  it('animates only the running marker when both motion preferences permit it', () => {
    expect(chatStatusIcon).toMatch(/@media \(prefers-reduced-motion: no-preference\) \{\s*:root\[data-reduce-motion='false'\] \.chat-status-icon__bar \{\s*animation: chat-status-wave/)
    expect(chatStatusIcon).toMatch(/:root\[data-reduce-motion='true'\] \.chat-status-icon__bar \{\s*animation: none;/)
    expect(chatStatusIcon).toMatch(/@media \(prefers-reduced-motion: reduce\) \{\s*\.chat-status-icon__bar \{\s*animation: none;/)
    expect(chatStatusIcon).toMatch(/\.chat-status-icon--queued \{ color: var\(--chat-status-amber,/)
    expect(chatStatusIcon).toMatch(/\.chat-status-icon--failed \{ color: var\(--chat-status-coral,/)
    expect(chatStatusIcon).toMatch(/\.chat-status-icon--completed \{ color: var\(--chat-status-teal,/)
    expect(chatStatusIcon).toMatch(/\.chat-status-icon \{[^}]*flex: 0 0 18px;[^}]*inline-size: 18px;[^}]*block-size: 18px;/)
    expect(chatStatusIcon).not.toMatch(/\.chat-status-icon__(?:sand|queued|failed|completed)\s*\{[^}]*animation:/)
    const wave = chatStatusIcon.match(/@keyframes chat-status-wave \{[\s\S]*?\n\}/)?.[0] ?? ''
    expect(wave).toContain('transform: scaleY')
    expect(wave).not.toMatch(/width:|height:|margin:|padding:/)
    expect(projectSidebar).toContain('<ChatStatusIcon status="running" />')
    expect(projectSidebar).not.toContain('chat-rail__state--running')
    expect(interfaceFinish).toMatch(/\.chat-rail__unread \{[^}]*flex: 0 0 14px;[^}]*background: var\(--fg\);/)
    expect(interfaceFinish).toMatch(/\.chats__item--unread \.chats__item-title \{[^}]*font-weight: 650;/)
  })

  it('keeps scrolling native across the whole chat grid cell while preserving reading width', () => {
    expect(interfaceFinish).toMatch(/\.conversation-chat-column \{[^}]*width: 100%;[^}]*min-width: 0;/)
    expect(interfaceFinish).toMatch(/\.chat__scroll \{[^}]*width: 100%;[^}]*min-width: 0;/)
    expect(interfaceFinish).not.toMatch(/\.conversation-layout--chat-only \.conversation-chat-column \{[^}]*max-width:/)
    expect(stylesheet).toMatch(/\.chat__scroll \{[^}]*overflow-y: auto;/)
    expect(stylesheet).toMatch(/\.chat__stream \{[^}]*max-width: calc\(var\(--chat-column-max\) \+ 2 \* var\(--chat-gutter\)\);/)
    expect(stylesheet).toMatch(/\.composer__inner \{[^}]*max-width: var\(--chat-column-max\);/)
    expect(interfaceFinish).toMatch(/\.conversation-layout--chat-only \{[^}]*grid-template-columns: minmax\(0, 1fr\) var\(--chat-dock-rail\);/)
    expect(interfaceFinish).toMatch(/\.conversation-dock__content \{[^}]*overflow: auto;/)
  })

  it('moves workspace selection into the context rail and removes duplicate composer controls', () => {
    expect(projectSidebar).toContain("api.invoke('workspace.select'")
    expect(projectSidebar).toContain('onClick={() => setProjectSettings({})}')
    expect(projectSidebar).toContain('<ProjectSettingsDialog')
    expect(projectSettingsDialog).toContain("api.invoke('workspace.projectDraft'")
    expect(projectSettingsDialog).toContain("api.invoke('workspace.saveProject'")
    expect(projectSidebar).toContain('chat-rail__workspace-switcher')
    expect(taskTimeline).not.toContain('composer__scope')
    expect(taskTimeline).not.toContain('composer__control-group--project')
  })

  it('keeps the compact composer hierarchy and places empty-chat suggestions below it', () => {
    expect(taskTimeline).toContain('suggestionsPlacement="after-composer"')
    expect(taskTimeline).toContain('className="composer__tools"')
    // The primary action occupies one stable square slot, regardless of state.
    const tools = taskTimeline.match(/<div className="composer__tools"[^>]*>([\s\S]*?)\n\s*<\/div>/)?.[1] ?? ''
    expect(tools.match(/\bcomposer__tool--send\b/g)).toHaveLength(1)
    const action = tools.match(/<span className="composer__send-wrap"[^>]*>\s*<button\b([\s\S]*?)<\/button>\s*<\/span>/)?.[1] ?? ''
    expect(action).toContain("className={`composer__tool composer__tool--send${composerStops ? ' composer__tool--stop' : ''}`}")
    expect(action).toContain('aria-label={composerActionLabel}')
    expect(action).toContain('title={composerActionHint}')
    expect(action).toContain("<UiIcon name={composerStops ? 'stop' : 'arrow-up'}")
    expect(action).not.toContain('<span')
    const actionStyle = interfaceFinish.match(/^\.composer__send-wrap \.composer__tool\.composer__tool--send \{([^}]*)\}/m)?.[1] ?? ''
    for (const declaration of ['display: inline-grid;', 'place-items: center;', 'flex: 0 0 38px;', 'width: 38px;', 'height: 38px;', 'padding: 0;']) {
      expect(actionStyle).toContain(declaration)
    }
    expect(taskTimeline).toContain('composer__footer-start composer__settings-left')
    expect(taskTimeline).toContain('className="composer__footer-end"')
    expect(taskTimeline).not.toContain('className="composer__control-label"')
    expect(stylesheet).toContain('.chat--empty .home__section--suggestions')
    expect(stylesheet).toContain('@media (max-width: 760px)')
    expect(stylesheet).toContain('@media (max-width: 460px)')
  })

  it('centers the welcome within space remaining above the composer and keeps controls readable', () => {
    const home = interfaceFinish.match(/^\.chat--empty \{([^}]*)\}/m)?.[1] ?? ''
    const scroll = interfaceFinish.match(/^\.chat--empty \.chat__scroll \{([^}]*)\}/m)?.[1] ?? ''
    const welcome = interfaceFinish.match(/^\.chat--empty \.home \{([^}]*)\}/m)?.[1] ?? ''
    const composer = interfaceFinish.match(/^\.chat--empty > \.composer \{([^}]*)\}/m)?.[1] ?? ''
    const historyViewport = readFileSync(resolve(testDirectory, '../src/renderer/src/chat-history-navigation.css'), 'utf8')
    // The empty history wrapper creates no layout box. Only the welcome
    // consumes remaining height, and auto margins center its content.
    expect(historyViewport).toMatch(/\.chat-history-viewport--empty \{[^}]*display: contents;/)
    expect(stylesheet).toMatch(/\.chat \{[^}]*display: flex;[^}]*flex-direction: column;[^}]*min-height: 0;/)
    expect(home).toContain('container: empty-chat / size;')
    expect(home).toContain('justify-content: flex-start;')
    expect(home).toContain('padding-bottom: 8px;')
    expect(home).toContain('overflow-y: auto;')
    expect(home).not.toMatch(/padding[^;]*vh/)
    for (const declaration of ['container: welcome-space / size;', 'display: flex;', 'flex-direction: column;', 'flex: 1 1 0;', 'min-height: 0;', 'margin-top: 0;', 'padding: 0;', 'overflow-y: auto;']) expect(scroll).toContain(declaration)
    expect(welcome).toContain('flex: 0 0 auto;')
    expect(welcome).toContain('margin-block: auto;')
    expect(welcome).toContain('padding: 0 var(--chat-gutter) 4px;')
    expect(welcome).not.toMatch(/padding[^;]*vh/)
    expect(composer).toContain('flex: 0 0 auto;')
    expect(composer).toContain('width: 100%;')
    expect(composer).toContain('margin-bottom: 0;')
    expect(interfaceFinish).toMatch(/\.chat--empty > \.home__section--suggestions,\s*\.chat--empty > \.composer__status \{[^}]*flex: 0 0 auto;/)
    // The flex remainder, not the entire empty-chat container, is the
    // actual budget for optional art and recent rows. Tiny windows may
    // still flow the editor and welcome in the outer scroll surface.
    for (const height of [900, 680, 520]) expect(interfaceFinish).toContain(`@container empty-chat (max-height: ${height}px)`)
    for (const height of [570, 480, 390, 310, 260]) expect(interfaceFinish).toContain(`@container welcome-space (max-height: ${height}px)`)
    expect(interfaceFinish).toContain('.chat--empty .home__chats > li:nth-child(n + 5) { display: none; }')
    expect(interfaceFinish).toContain('.chat--empty .home__chats > li:nth-child(n + 4) { display: none; }')
    expect(interfaceFinish).toContain('.chat--empty .home__chats > li:nth-child(n + 3) { display: none; }')
    expect(interfaceFinish).toContain('.chat--empty .home__chats > li:nth-child(n + 2) { display: none; }')
    expect(interfaceFinish).toMatch(/@media \(max-height: 480px\), \(max-width: 700px\) and \(max-height: 600px\) \{\s*\.chat--empty \{ overflow-y: auto; \}\s*\.chat--empty \.chat__scroll \{ container: none; flex: 0 0 auto; overflow: visible; \}/)
    expect(interfaceFinish).toContain('.chat--empty { padding-bottom: 4px; }')
    expect(interfaceFinish).not.toMatch(/\.chat--empty\s*\{[^}]*padding[^;]*vh/)
    expect(interfaceFinish).toContain('flex-direction: row;')
    expect(interfaceFinish).toContain('.composer__control-group .permission-picker__button > span:nth-child(2)')
    expect(interfaceFinish).toContain('font-size: 13px;')
    expect(interfaceFinish).toContain('linear-gradient(135deg, #b08cff 0%, #8b5cf6 46%, #6f7cff 100%)')
  })

  it('compacts all composer settings using the measured editor width when context is open', () => {
    expect(interfaceFinish).toContain('.composer__inner { container: composer-editor / inline-size; }')
    const compact = interfaceFinish.match(/^@container composer-editor \(min-width:640px\) and \(max-width:980px\) \{([\s\S]*?)^\}/m)?.[1] ?? ''
    const narrow = interfaceFinish.match(/^@container composer-editor \(width < 640px\) \{([\s\S]*?)^\}/m)?.[1] ?? ''
    expect(compact).toContain('.composer__footer { flex-direction:row; flex-wrap:nowrap;')
    for (const group of ['provider','model','effort','access','isolation']) {
      expect(taskTimeline).toContain(`composer__control-group--${group}`)
    }
    expect(compact).toContain('.composer__control-group--model { flex:1 1 0; min-width:64px; }')
    expect(compact).toContain('.composer__control-group--effort .thinking-effort-picker__button > span:first-child { display:none; }')
    // Below 640px of measured editor width both settings groups reflow;
    // the desktop viewport is irrelevant when the context rail is open.
    expect(narrow).toContain('.composer__footer { flex-direction: column; align-items: stretch;')
    const settingsGrid = narrow.match(/\.composer__footer-start,\s*\.composer__footer-end \{([^}]*)\}/)?.[1] ?? ''
    for (const declaration of ['display: grid;', 'grid-template-columns: repeat(auto-fit, minmax(min(100%, 148px), 1fr));', 'width: 100%;', 'min-width: 0;']) {
      expect(settingsGrid).toContain(declaration)
    }
    expect(narrow).toMatch(/\.composer__control-group \{[^}]*min-width: 0;[^}]*height: auto;/)
    expect(narrow).toMatch(/\.composer__control-group select \{[^}]*max-width: 100%;[^}]*min-width: 0;/)
    expect(narrow).toMatch(/\.composer__control-group \.model-picker__value,[\s\S]*?\{[^}]*white-space: normal;[^}]*overflow-wrap: anywhere;/)
  })

  it('gives the model catalogue an opaque fixed surface and confines scrolling to the list', () => {
    const menu = stylesheet.match(/^\.model-picker__menu \{([^}]*)\}/m)?.[1]
    expect(menu).toContain('position: fixed;')
    expect(menu).toContain('background: var(--paper, light-dark(#fff, #251e30));')
    expect(menu).not.toContain('transparent')
    expect(menu).not.toContain('backdrop-filter')
    expect(stylesheet).toMatch(/\.model-picker__menu ul \{[^}]*overflow-y: auto;[^}]*overscroll-behavior: contain;/)
  })

  it('leaves the companion outside decorative composer paint', () => {
    expect(interfaceFinish).toMatch(/^\.composer \{[^}]*background: transparent;[^}]*\}/m)
    expect(interfaceFinish).toMatch(/\.composer__content \{[^}]*background: none;[^}]*box-shadow: none;/)
    expect(interfaceFinish).toMatch(/\.composer__content:has\(\.eva-companion\) > \.composer__inner \{[^}]*backdrop-filter: none;[^}]*box-shadow: inset/)
    // The global hover rule is button:hover:not(:disabled), so the
    // companion reset requires its more specific button + class selector.
    const portraitReset = interfaceFinish.match(/button\.eva-companion,\s*button\.eva-companion:hover:not\(:disabled\),\s*button\.eva-companion:active,\s*button\.eva-companion:focus,\s*button\.eva-companion:focus-visible \{([^}]*)\}/)?.[1]
    expect(portraitReset).toBeDefined()
    for (const declaration of ['background: transparent;', 'border: 0;', 'box-shadow: none;', 'outline: none;']) {
      expect(portraitReset).toContain(declaration)
    }
    expect(stylesheet).not.toMatch(/\.eva-companion:focus-visible\s*\{/)
    expect(stylesheet).toMatch(/button\.eva-companion:focus-visible \.eva-companion__state-dot \{ outline:2px solid var\(--accent\); outline-offset:3px;/)
    expect(stylesheet).toMatch(/@media \(forced-colors: active\) \{ button\.eva-companion:focus-visible \.eva-companion__state-dot \{ outline-color:Highlight;/)
  })

  it('stacks Eva above the entire composer and bounds the inline action journal', () => {
    expect(stylesheet).toMatch(/\.composer__content \{[^}]*flex-direction:column;[^}]*max-width:var\(--chat-column-max\)/)
    expect(stylesheet).toContain('.composer__content > .composer__inner { width:100%; min-width:0;')
    expect(stylesheet).toMatch(/\.composer__eva-stage \.activity__journal-content \{[^}]*grid-row:1;[^}]*max-height:min\(280px, 30vh\);[^}]*overflow:auto;/)
    expect(taskTimeline).toMatch(/className="composer__eva-stage"[\s\S]*?className="composer__inner"/)
  })

  it('provides functional new-chat and settings keyboard shortcuts', () => {
    expect(appSource).toContain("event.key.toLowerCase() === 'k'")
    expect(appSource).toContain("api.invoke('workspace.select', { path: null })")
    expect(appSource).toContain("event.code === 'Comma'")
    expect(appSource).toContain("document.getElementById('task-prompt')?.focus()")
  })

  it('keeps settings tabs keyboard-operable and exposes their panel relationship', () => {
    const source = readFileSync(resolve(testDirectory, '../src/renderer/src/SettingsModal.tsx'), 'utf8')
    expect(source).toContain('role="tablist"')
    expect(source).toContain('aria-controls="settings-panel"')
    expect(source).toContain('role="tabpanel"')
    expect(source).toContain("event.key === 'ArrowDown'")
  })
  it('uses the actual viewport as the layout boundary without CSS zoom overflow', () => {
    expect(stylesheet).toContain('width: 100%;\n  height: 100%;\n  min-width: 0;\n  min-height: 0;\n  overflow: hidden;')
    expect(stylesheet).toContain('width: 100%;\n  height: 100%;\n  min-height: 0;\n  min-width: 0;')
    expect(stylesheet).not.toContain('zoom: var(--ui-zoom, 1);')
    expect(stylesheet).not.toContain('min-width: 960px;')
  })

  it('responds to the usable content width after the shell sidebar', () => {
    expect(stylesheet).toContain('container-type: inline-size;')
    expect(stylesheet).toContain('@container (max-width: 1180px)')
    expect(stylesheet).toContain('.hive-stage {')
    expect(stylesheet).toContain('.hive-dock {')
  })

  it('keeps the hive stage scroll-free and overlays HUD above the scene down to minimum desktop width', () => {
    const compactHiveBlock = stylesheet.slice(
      stylesheet.indexOf('@container (max-width: 1180px)'),
      stylesheet.indexOf('@container (max-width: 760px)')
    )
    expect(compactHiveBlock).toContain('display: grid;')
    expect(compactHiveBlock).toContain('overflow: hidden;')
    expect(compactHiveBlock).toContain('.hive-right-rail {')
    expect(compactHiveBlock).not.toContain('overflow-y: auto;')
    expect(compactHiveBlock).not.toContain('flex-direction: column;')
    expect(compactHiveBlock).not.toContain('height: 580px;')
  })

  it('prioritizes the Hive map horizontally and keeps the full roster accessible on narrow windows', () => {
    const overview = stylesheet.slice(stylesheet.indexOf('/* Hive overview: map-first workspace'),
      stylesheet.indexOf('/* Project summary gives task outcomes'))
    expect(overview).toContain('"agents work"')
    expect(overview).toContain('"map work"')
    expect(overview).toContain('grid-auto-flow: column;')
    expect(overview).toContain('overflow-x: auto;')
    expect(overview).toContain('.main__scroll:has(.hive-stage--dashboard) { container-name: hive-dashboard; }')
    expect(overview).toContain('@container hive-dashboard (max-width: 980px)')
    const wide = overview.slice(overview.indexOf('@container hive-dashboard (min-width: 1260px)'),
      overview.indexOf('@container hive-dashboard (max-width: 1160px)'))
    expect(wide).toMatch(/\.hive-toolbar \{[^}]*flex-wrap: nowrap;[^}]*padding: 5px 10px;/)
    expect(wide).toMatch(/\.hive-toolbar__project \{[^}]*flex: 0 1 200px;/)
    expect(wide).toMatch(/\.hive-toolbar__status \{[^}]*flex: 1 1 0;[^}]*order: 0;[^}]*min-width: 0;[^}]*overflow: visible;/)
    expect(wide).toMatch(/\.hive-toolbar__status \{[^}]*grid-template-rows: auto auto auto;/)
    expect(wide).toMatch(/\.hive-toolbar__status > \.hive-toolbar__indicator \{ grid-row: 1; \}/)
    expect(wide).toMatch(/\.hive-toolbar__status > \.hive-toolbar__workers \{ grid-row: 2; \}/)
    expect(wide).toMatch(/\.hive-toolbar__status > \.hive-toolbar__overview \{[^}]*grid-row: 3;[^}]*grid-column: 1 \/ -1;/)
    expect(wide).toMatch(/\.hive-toolbar \.hive-console__controls \{[^}]*min-width: 0;[^}]*max-width: min\(600px, 46%\);[^}]*flex-wrap: wrap;/)
    expect(wide).not.toMatch(/overflow-[xy]:\s*(?:auto|scroll|hidden)/)
    const compact = overview.slice(overview.indexOf('@container hive-dashboard'), overview.indexOf('@media (max-height: 600px)'))
    expect(compact).toMatch(/\.hive-stage--dashboard:not\(\.hive-stage--cinema\) \{[^}]*grid-template-rows: auto auto auto auto minmax\(min-content, 1fr\) auto auto;[^}]*overflow-y: auto;[^}]*scrollbar-gutter: stable;/)
    expect(compact).toMatch(/\.hive-stage--dashboard:not\(\.hive-stage--cinema\) \.hive-stage__departments \{[^}]*min-block-size: 460px;[^}]*grid-template-rows: auto auto minmax\(min-content, 1fr\);/)
    expect(compact).toMatch(/\.hive-stage--dashboard:not\(\.hive-stage--cinema\) \.hive-city-scene \{[^}]*height: auto;[^}]*grid-template-rows: minmax\(220px, 1fr\) auto;/)
    expect(compact).toContain('min-block-size: clamp(390px, 64vh, 560px);')
    expect(compact).toContain('minmax(min-content, 1fr) clamp(350px, 60vh, 460px)')
    expect(compact).toContain('--hive-agent-card-height: 52px;')
    expect(compact).toContain('grid-template-rows: 14px 13px 13px;')
    expect(compact).not.toContain('.hive-agent-button__detail { display: none; }')
    expect(compact).toContain('@container hive-dashboard (max-width: 760px)')
    const wideMap = overview.slice(overview.indexOf('@container hive-dashboard (min-width: 981px)'))
    expect(wideMap).toContain('@media (min-height: 601px)')
    expect(wideMap).toMatch(/\.hive-stage--dashboard:not\(\.hive-stage--cinema\) \{[^}]*grid-template-rows: auto auto auto auto minmax\(min-content, 1fr\) auto auto;[^}]*overflow-y: auto;[^}]*scrollbar-gutter: stable;/)
    expect(wideMap).toMatch(/\.hive-stage--dashboard:not\(\.hive-stage--cinema\) \.hive-stage__departments \{[^}]*grid-template-rows: auto auto minmax\(min-content, 1fr\);/)
    expect(wideMap).toMatch(/\.hive-stage--dashboard:not\(\.hive-stage--cinema\) \.hive-city-scene \{[^}]*grid-template-rows: minmax\(410px, 1fr\) auto;/)
    const midWidth = compact.slice(0, compact.indexOf('@container hive-dashboard (max-width: 760px)'))
    expect(midWidth).not.toContain('grid-template-areas: "toolbar" "alerts"')
    expect(midWidth).toContain('@container hive-dashboard (min-width: 761px) and (max-width: 980px)')
    const compactHeader = midWidth.slice(midWidth.indexOf('@container hive-dashboard (min-width: 761px) and (max-width: 980px)'))
    const status = overview.match(/\.hive-toolbar__status \{([^}]*)\}/)?.[1]
    expect(status).toContain('grid-template-columns: repeat(2, minmax(0, 1fr));')
    expect(status).toContain('grid-template-rows: repeat(2, minmax(24px, auto));')
    expect(status).toContain('min-block-size: 50px;')
    expect(status).toContain('white-space: normal;')
    expect(status).not.toMatch(/(?:^|;\s*)block-size:|overflow-[xy]:\s*(?:auto|scroll|hidden)/)
    expect(compactHeader).toMatch(/\.hive-toolbar__status \{[^}]*flex: 1 1 100%;[^}]*order: 3;[^}]*min-width: 0;[^}]*overflow: visible;/)
    expect(compactHeader).toMatch(/\.hive-map-heading \{[^}]*flex-wrap: nowrap;/)
    expect(compactHeader).toMatch(/\.hive-map-legend \{[^}]*min-width: 0;[^}]*flex-wrap: wrap;[^}]*overflow: visible;/)
    for (const rule of compactHeader.matchAll(/\.(?:hive-toolbar__status|hive-map-legend) \{([^}]*)\}/g)) {
      expect(rule[1]).not.toMatch(/overflow-[xy]:\s*(?:auto|scroll|hidden)/)
    }
    expect(overview).toContain('"toolbar" "alerts" "notices" "agents" "map" "work" "overview" "provider"')
    expect(overview).toContain('"overview overview"')
    expect(overview).toMatch(/\.hive-overview__grid \{[^}]*grid-template-columns: repeat\(3, minmax\(0, 1fr\)\) minmax\(0, 1.25fr\);[^}]*min-width: 0;/)
    expect(compact).toContain('.hive-overview__grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }')
    expect(compact).toContain('.hive-overview[open] > summary { display: list-item; }')
    expect(compact).toContain('.hive-overview__grid { grid-template-columns: minmax(0, 1fr); }')
    expect(overview).toMatch(/\.hive-stage--dashboard\.hive-stage--cinema \.hive-overview,/)
    expect(overview).toContain('grid-template-rows: auto auto minmax(0, 1fr);')
    const mapTheme = workspaceTheme.match(/\.hive-stage--dashboard \.hive-stage__departments \{([^}]*)\}/)?.[1]
    expect(mapTheme).toContain('background: var(--hive-map-background);')
    expect(mapTheme).toContain('--fg: var(--hive-map-text);')
    expect(mapTheme).not.toContain('color-scheme: dark;')
  })

  it('keeps Hive map dimensions independent of selected work pane and temporary provider notices', () => {
    const overview = stylesheet.slice(stylesheet.indexOf('/* Hive overview: map-first workspace'),
      stylesheet.indexOf('/* Project summary gives task outcomes'))
    const goalStyle = readFileSync(resolve(testDirectory, '../src/renderer/src/hive-task-panel.css'), 'utf8')
    const operations = readFileSync(resolve(testDirectory, '../src/renderer/src/OperationsPanel.tsx'), 'utf8')
    expect(overview).toContain('grid-template-columns: minmax(0, 1fr) clamp(248px, 30%, 376px);')
    expect(overview).toMatch(/\.hive-work-panel \{[^}]*contain: size layout paint;/)
    expect(overview).toMatch(/\.hive-work-panel__tabs button \{[^}]*block-size: 32px;[^}]*white-space: nowrap;/)
    expect(overview).toMatch(/\.hive-work-notices \{[^}]*block-size: 24px;/)
    const footer = overview.match(/\.hive-stage--dashboard \.hive-city-scene__footer \{([^}]*)\}/)?.[1]
    expect(footer).toContain('grid-template-columns: max-content minmax(0, 1fr);')
    expect(footer).toContain('min-block-size: 60px;')
    expect(footer).not.toMatch(/(?:^|;\s*)block-size:|overflow-[xy]:\s*(?:auto|scroll|hidden)/)
    const badges = overview.match(/\.hive-stage--dashboard \.hive-city-scene__status-badges \{([^}]*)\}/)?.[1]
    expect(badges).toContain('grid-template-rows: repeat(2, minmax(24px, auto));')
    expect(badges).toContain('overflow: visible;')
    expect(badges).not.toMatch(/(?:^|;\s*)block-size:|overflow-[xy]:\s*(?:auto|scroll|hidden)/)
    expect(overview).toMatch(/\.hive-stage--dashboard \.hive-city-scene__status-badge \{[^}]*white-space: normal;[^}]*overflow-wrap: anywhere;/)
    expect(overview).toMatch(/\.hive-stage--dashboard \.hive-city-scene__footer \{[^}]*min-block-size: 84px;[^}]*grid-template-rows: 28px minmax\(48px, auto\);/)
    // Real geometry is covered by the browser capture, not CSS string checks alone.
    const capture = readFileSync(resolve(testDirectory, '../scripts/capture-desktop-studio.mjs'), 'utf8')
    expect(capture).toContain('!layout.statusNoOverlap || !layout.footerNoOverlap || !layout.toolbarNoOverlap')
    expect(capture).toContain('layout.toolbarTextScrollWidth > layout.toolbarTextWidth + 1')
    expect(capture).toContain('layout.footerScrollWidth > layout.footerWidth + 1')
    expect(capture).toContain('verifyHiveOverviewLayout(page, 1280, 1032)')
    expect(capture).toContain("verifyLocalAssistantConsentLayout(page, origin, 1280, 1032, 'ru')")
    expect(capture).toContain("verifyLocalAssistantConsentLayout(page, origin, 390, 720, 'en')")
    expect(capture).toContain('Consent footer is clipped, overlapping or outside its viewport')
    expect(capture).toContain('layout.toolbarControlsScrollWidth > layout.toolbarControlsWidth + 1')
    expect(capture).toContain('(layout.stageWidth >= 1260 && !layout.toolbarCompactRow)')
    expect(capture).toContain('layout.canvas.height < (width >= 1200 ? 410 : 220)')
    expect(capture).toContain('layout.stageScrollHeight > layout.stageHeight + 1')
    expect(capture).toContain('stageHeight: element.clientHeight, stageScrollHeight: element.scrollHeight')
    expect(capture).toContain('verifyStableHiveLayout(page, 1280, 1032)')
    expect(capture).toContain("toolbarStatus: rect('.hive-toolbar__status')")
    expect(capture).toContain("workers: rects('.hive-toolbar__status > .hive-toolbar__workers')")
    expect(capture).toContain("overview: rect('.hive-toolbar__status > .hive-toolbar__overview')")
    expect(capture).toContain("'workers', 'overview'")
    expect(capture).toContain("'toolbarStatus'")
    expect(capture).toContain('await fit.scrollIntoViewIfNeeded()')
    expect(capture).toContain('Hive Fit control cannot be reached by vertical workspace scroll')
    expect(capture).toContain('element.scrollTop = top')
    expect(stylesheet).toMatch(/\.hive-work-panel__body--settings \{[^}]*justify-content: flex-start;/)
    expect(goalStyle).toMatch(/\.hive-current-goal \{[^}]*block-size: 66px;[^}]*overflow-y: auto;/)
    expect(goalStyle).toContain('.hive-current-goal { block-size: 82px; }')
    expect(goalStyle).toContain('.hive-current-goal { block-size: 98px; }')
    expect(goalStyle).not.toContain('hive-current-goal--link-only')
    expect(operations).not.toContain('summaryMirrorsTask')
    expect(operations).toContain('<div className="hive-work-notices" role="status" aria-live="polite">')
  })

  it('keeps the active-agent strip geometry independent of transient dispatch text and team count', () => {
    const overview = stylesheet.slice(stylesheet.indexOf('/* Hive overview: map-first workspace'),
      stylesheet.indexOf('/* Project summary gives task outcomes'))
    expect(overview).toContain('--hive-agent-card-height: 54px;')
    expect(overview).toContain('--hive-agent-scroll-space: 7px;')
    const strip = overview.match(/\.hive-hud-agents \.hive-agent-list \{([^}]*)\}/)?.[1]
    expect(strip).toContain('block-size: calc(var(--hive-agent-card-height) + var(--hive-agent-scroll-space));')
    expect(strip).toContain('grid-template-rows: var(--hive-agent-card-height);')
    expect(strip).toContain('overflow-x: auto;')
    const empty = overview.match(/\.hive-stage--dashboard \.hive-hud-agents__empty \{([^}]*)\}/)?.[1]
    expect(empty).toContain('block-size: calc(var(--hive-agent-card-height) + var(--hive-agent-scroll-space));')
    expect(overview).toMatch(/\.hive-agent-button__label \{[^}]*grid-template-rows: 14px 13px 13px;/)
    expect(overview).toMatch(/\.hive-agent-button__activity \{[^}]*flex: 0 0 14px;/)
    expect(overview).toMatch(/\.hive-agent-button__label strong \{[^}]*white-space: nowrap;[^}]*text-overflow: ellipsis;/)
    const toolbar = overview.match(/\.hive-stage--dashboard \.hive-hud-agents \{([^}]*)\}/)?.[1]
    expect(toolbar).toContain('background: transparent;')
    expect(toolbar).toContain('border: 0;')
  })

  it('keeps hive activity cards at full content height when the list scrolls', () => {
    const list = stylesheet.match(/^\.hive-activity-list\s*\{([^}]*)\}/m)?.[1]
    expect(list).toContain('grid-auto-rows: max-content;')
    expect(list).toContain('overflow-y: auto;')
  })

  it('reduces sidebar pressure at the supported minimum window width', () => {
    expect(stylesheet).toContain('@media (max-width: 1080px) {\n  :root {\n    --sidebar-width: 200px;')
  })

  it('keeps context inside the same stable dock instead of introducing a third column', () => {
    expect(interfaceFinish).toMatch(/\.conversation-dock__content > \.trace-panel \{[^}]*position: static;[^}]*width: 100%;[^}]*min-width: 0;/)
    expect(appSource).toMatch(/<ChatUtilityDock[\s\S]*?<TracePanel[\s\S]*?<\/ChatUtilityDock>/)
    expect(appSource).toContain("view === 'chat' && chatId !== null && dockPanel === 'context'")
    expect(appSource).toContain("traceOpen ? uiViewMarker('chat_context') : null")
  })

  it('gives the trace transcript its own scroll container', () => {
    expect(stylesheet).toContain('.trace-panel__content {')
    expect(stylesheet).toContain('overflow-y: auto;')
    expect(stylesheet).toContain('scrollbar-gutter: stable;')
    expect(tracePanel).toContain('className="trace-panel__content"')
  })

  it('uses the measured main width for a stable wide dock and a bounded narrow drawer', () => {
    expect(interfaceFinish).toContain('.main__body--chat { container: eva-conversation / inline-size; }')
    expect(interfaceFinish).toMatch(/\.conversation-layout \{[^}]*grid-template-columns: minmax\(0, 1fr\) clamp\(320px, 42%, 440px\);/)
    const narrow = interfaceFinish.slice(interfaceFinish.indexOf('@container eva-conversation (max-width: 760px)'))
    expect(narrow).toMatch(/\.conversation-layout \{[^}]*grid-template-columns: minmax\(0, 1fr\) var\(--chat-dock-rail\);/)
    expect(narrow).toMatch(/\.conversation-dock__content \{[^}]*position: absolute;[^}]*inset: 0 var\(--chat-dock-rail\) 0 auto;[^}]*width: min\(440px, calc\(100% - var\(--chat-dock-rail\)\)\);/)
  })

  it('keeps one dock destination and independent summary state, with no tool buttons in the header', () => {
    expect(appSource).toContain('useState<ChatDockPanel | null>(null)')
    expect(appSource).toContain("const auxPanel: UiViewSnapshot['auxPanel'] = summaryOpen ? 'summary' : dockPanel")
    expect(appSource).toContain('const showSidePanels = workbenchVisible || browserVisible || traceOpen')
    expect(appSource).toContain('setDockPanel(current => current === panel ? null : panel)')
    expect(appSource).toMatch(/<TaskTimeline[\s\S]*?className="conversation-summary-toggle"[\s\S]*?className="conversation-summary-overlay"[\s\S]*?<ChatSummaryPanel[\s\S]*?<ChatUtilityDock/)
    const header = appSource.slice(appSource.indexOf('<header className="topbar">'), appSource.indexOf('</header>', appSource.indexOf('<header className="topbar">')))
    for (const label of ['Сводка', 'Рабочая панель', 'Открыть браузер', 'ContextIndicator']) expect(header).not.toContain(label)
    expect(chatDock).toContain('<aside className="conversation-side-panels"')
    expect(chatDock).toContain('className="conversation-dock__rail"')
    expect(chatDock).toContain("onToggle('workbench')")
    expect(chatDock).toContain("onToggle('browser')")
  })

  it('keeps the summary above the existing chat without claiming a grid column at any window width', () => {
    expect(appSource).toContain("conversation-layout${!showSidePanels ? ' conversation-layout--chat-only' : ''}${summaryVisible ? ' conversation-layout--summary-open' : ''}")
    expect(appSource).toContain("if (target.view === 'chat_summary') setSummaryOpen(true)")
    expect(interfaceFinish).toContain('.conversation-layout--summary-open .conversation-dock__content { visibility: hidden; }')
    expect(interfaceFinish).toMatch(/\.conversation-summary-toggle \{[^}]*position: absolute;[^}]*width: 26px;[^}]*height: 24px;/)
    expect(stylesheet).toMatch(/\.conversation-layout \{[^}]*position: relative;/)
    expect(stylesheet).toMatch(/\.conversation-summary-overlay \{[^}]*position: absolute;[^}]*inset: 8px 8px auto auto;[^}]*width: min\(440px, calc\(100% - 16px\)\);[^}]*max-height: calc\(100% - 16px\);/)
    expect(stylesheet).toMatch(/\.conversation-summary-overlay > \.summary-widget \{[^}]*min-height: 0;/)
    expect(stylesheet).toMatch(/\.summary-widget \{[^}]*overflow: auto;/)
    expect(stylesheet).toMatch(/\.conversation-summary-overlay \.summary-widget__header \{[^}]*position: sticky;/)
  })

  it('opens the summary as a non-modal, keyboard-accessible dialog and restores toggle focus on close', () => {
    expect(appSource).toContain('aria-haspopup="dialog"')
    expect(appSource).toContain("aria-controls={summaryVisible ? 'chat-summary' : undefined}")
    expect(appSource).toMatch(/ref=\{focusSummaryOverlay\}[\s\S]*?id="chat-summary"[\s\S]*?role="dialog"[\s\S]*?aria-modal=\{false\}[\s\S]*?tabIndex=\{-1\}/)
    expect(appSource).toContain('node?.focus({ preventScroll: true })')
    expect(appSource).toContain('summaryToggleRef.current?.focus({ preventScroll: true })')
    expect(appSource).toMatch(/event.key === 'Escape'\) \{\s*event.stopPropagation\(\)\s*closeSummary\(\)/)
    expect(appSource).toMatch(/<ChatSummaryPanel[\s\S]*?telemetry=\{contextTelemetry\}[\s\S]*?events=\{events\}[\s\S]*?onClose=\{closeSummary\}/)
  })

  it('keeps plain assistant answers frameless while retaining user and error styling', () => {
    expect(workspaceTheme).not.toContain('.message--agent .message__bubble:not(:empty)')
    expect(workspaceTheme).toMatch(/\.message--agent:not\(\.message--error\) \.message__bubble \{[^}]*border: 0;[^}]*background: transparent;/)
    expect(workspaceTheme).toContain('.message--agent.message--error .message__bubble:not(:empty)')
    expect(workspaceTheme).toContain('.message--user .message__bubble')
  })

  it('keeps the context treemap visible when the category tables overflow', () => {
    expect(stylesheet).toMatch(/\.context-panel \.trace-panel__content > \* \{ flex-shrink: 0; \}/)
    expect(stylesheet).toMatch(/\.context-treemap \{[^}]*min-height: 152px;/)
    expect(tracePanel).toContain('const t = (text: string) => translate(text, locale)')
    expect(tracePanel).toContain("className=\"context-treemap\" aria-label={t('Карта контекста')}")
    expect(tracePanel).toContain("t('Оценка распределения')")
  })

  it('keeps the title and status in stable, separately bounded groups rather than overflowing or wrapping', () => {
    expect(appSource).toContain('className="topbar__identity"')
    expect(appSource).toContain('className="topbar__status-group"')
    expect(interfaceFinish).toMatch(/\.topbar \{[^}]*flex-wrap: nowrap;[^}]*height: var\(--header-height\);[^}]*container: eva-topbar \/ inline-size;/)
    expect(interfaceFinish).toMatch(/\.topbar__identity \{[^}]*flex: 1 1 0;[^}]*min-width: 0;[^}]*overflow: hidden;/)
    expect(interfaceFinish).toMatch(/\.topbar__identity \.topbar__title \{[^}]*overflow: hidden;[^}]*text-overflow: ellipsis;/)
    expect(interfaceFinish).toMatch(/\.topbar__status-group \{[^}]*min-width: 0;[^}]*max-width: 72%;/)
    expect(interfaceFinish).toContain('@container eva-topbar (max-width: 520px)')
    expect(interfaceFinish).toContain('env(titlebar-area-width, 100vw)')
    expect(stylesheet).toContain('.statusbar {\n    height: auto;\n    min-height: 26px;\n    flex-wrap: wrap;')
  })

  it('uses the compact height for the main top bar', () => {
    expect(stylesheet).toContain('--header-height: 48px;')
  })

  it('uses one dedicated Settings gear in expanded and compact navigation', () => {
    const settingsButton = sidebarAccount.match(/className="account__settings"([\s\S]*?)<\/button>/)?.[1]
    expect(settingsButton).toContain('aria-label={label}')
    expect(settingsButton).toContain('title={label}')
    expect(settingsButton).toContain('aria-haspopup="dialog"')
    expect(settingsButton).toContain('<UiIcon name="settings" size={22} />')
    expect(settingsButton).toContain('onClick={onOpenSettings}')
    expect(sidebarAccount).toContain('<div className="account__identity">')
    expect(sidebarAccount.match(/<button\b/g)).toHaveLength(1)
    expect(appSource).toContain('<SidebarAccount')
    expect(appSource).toMatch(/onOpenSettings=\{\(\) => \{\s*setSettingsTab\('provider'\)\s*;?\s*setSettingsOpen\(true\)/)
    expect(appSource).not.toContain('nav-item nav-settings')
    expect(appSource).not.toContain('account__menu')
    expect(appSource).not.toContain('accountMenuOpen')
    expect(stylesheet).toMatch(/\.shell--sidebar-collapsed \.account \{[^}]*display: flex;/)
    expect(stylesheet).toMatch(/\.shell--sidebar-collapsed \.account__settings \{[^}]*width: 44px;/)
    expect(stylesheet).toMatch(/\.shell--sidebar-collapsed \.account__identity \{[^}]*display: none;/)
    expect(stylesheet).toMatch(/\.shell--hive \.account \{[^}]*display: flex;/)
    expect(stylesheet).toMatch(/\.shell--hive \.account__settings \{[^}]*width: 44px;/)
    expect(stylesheet).not.toContain('.account__menu')
  })

  it('hides program status plates without reserving layout space', () => {
    expect(stylesheet).toContain("grid-template-areas: 'sidebar main';")
    for (const selector of [
      '.status-pill',
      '.listening-pill',
      '.chat-rail__connection',
      '.routing-status',
      '.recovery-banner',
      '.statusbar'
    ]) {
      expect(stylesheet).toContain(`${selector},`)
    }
  })

  it('keeps row actions reachable by keyboard and touch', () => {
    expect(stylesheet).toContain('.chats__row:focus-within .chat-rail__chat-actions')
    expect(stylesheet).toContain('@media (hover: none)')
    expect(stylesheet).toContain('pointer-events: auto;')
  })

  it('provides a visible focus indicator for keyboard navigation', () => {
    expect(stylesheet).toContain(':where(button, a, input, select, textarea, summary, [tabindex]):focus-visible')
    expect(stylesheet).toContain('outline: 2px solid var(--accent);')
  })
})

describe('Hive settings panel layout contract', () => {
  it('pins the same desktop window geometry across tabs and scrolls only its content', () => {
    const modal = hiveSettings.match(/\.settings-modal\.hive-settings-overlay \.hive-settings-modal\.hive-settings-redesign \{([^}]*)\}/)?.[1] ?? ''
    const content = hiveSettings.match(/\.hive-settings-redesign \.hive-settings-modal__body \{([^}]*)\}/)?.[1] ?? ''
    expect(modal).toContain('height: min(820px, 100%);')
    expect(modal).toContain('max-height: 100%;')
    expect(content).toContain('flex: 1 1 0;')
    expect(content).toContain('overflow: auto;')
    expect(hiveSettings).toContain('scrollbar-gutter: stable;')
    expect(hiveSettings).toContain('.hive-settings-modal__body > *')
  })

  it('keeps form controls full-width and compacts route cards without changing shared provider styles', () => {
    expect(hiveSettings).toMatch(/\.hive-settings-redesign \.hive-limit-route \.provider-form__grid \{[^}]*margin: 0;[^}]*grid-template-columns: repeat\(2, minmax\(0, 1fr\)\);/)
    expect(hiveSettings).toContain('.hive-settings-redesign .hive-limit-route__reset .provider-form__grid > label:first-child')
    expect(hiveSettings).toContain('.hive-settings-redesign .hive-settings-modal__body input:not([type=\'checkbox\'])')
    expect(hiveSettings).toContain('height: 38px;')
    expect(hiveSettings).toContain('@media (max-width: 620px)')
  })
})

describe('narrow window and Windows Snap Layouts contract', () => {
  const windowSource = readFileSync(resolve(testDirectory, '../src/main/window.ts'), 'utf8')

  it('allows resizing down to 480x560 DIP for narrow Snap zones', () => {
    expect(windowSource).toContain('minWidth: 480')
    expect(windowSource).toContain('minHeight: 560')
    expect(windowSource).not.toContain('minWidth: 1_280')
    expect(windowSource).not.toContain('minHeight: 800')
  })

  it('switches navigation to an overlay drawer below 760 DIP without losing wide-window state', () => {
    expect(appSource).toContain('const NARROW_WINDOW_BREAKPOINT = 760')
    expect(appSource).toContain('window.matchMedia(NARROW_WINDOW_QUERY)')
    expect(appSource).toContain('const [mobileNavOpen, setMobileNavOpen] = useState(false)')
    expect(appSource).toContain('if (!narrow) setMobileNavOpen(false)')
    expect(appSource).toContain("shell--narrow")
    expect(appSource).toContain("shell--mobile-nav-open")
    expect(appSource).toContain('const mobileNavVisible = isNarrowViewport && mobileNavOpen && !settingsOpen')
    expect(appSource).toContain('className="sidebar-backdrop"')
    expect(appSource).toContain('className="topbar__menu-btn"')
    expect(appSource).toContain('className="sidebar__mobile-close"')
    // TaskTimeline stays in the same tree branch across resize events.
    expect(appSource.match(/<TaskTimeline\b/g)).toHaveLength(1)
  })

  it('gives main content full width in narrow windows and keeps overlays below modals and approvals', () => {
    expect(interfaceFinish).toMatch(/\.shell--narrow[^{]*\{[^}]*grid-template-columns: minmax\(0, 1fr\);[^}]*grid-template-areas: 'main';/)
    expect(interfaceFinish).toMatch(/\.shell--narrow \.sidebar \{[^}]*position: fixed;[^}]*z-index: 48;/)
    expect(interfaceFinish).toMatch(/\.sidebar-backdrop \{[^}]*position: fixed;[^}]*z-index: 47;/)
    expect(interfaceFinish).toContain('.shell--narrow.shell--mobile-nav-open .sidebar {')
    expect(interfaceFinish).toContain('.shell--narrow .sidebar__resize {')
    expect(interfaceFinish).not.toMatch(/zoom:\s*var\(--ui-zoom/)
  })

  it('keeps chat tables, code blocks, approvals, settings and cards bounded in narrow windows', () => {
    expect(interfaceFinish).toMatch(/\.chat__scroll pre,\s*\.markdown-message pre \{[^}]*max-width: 100%;[^}]*overflow-x: auto;/)
    // The global main layout must not become a stack of nested scrollports.
    const mainAncestors = interfaceFinish.match(/\.main,\s*\.main__workspace,\s*\.main__body \{([^}]*)\}/)?.[1] ?? ''
    expect(mainAncestors).toContain('min-width: 0;')
    expect(mainAncestors).not.toContain('overflow')
    // New horizontally scrollable table layout applies only in narrow chat.
    expect(interfaceFinish).toMatch(/@container eva-conversation \(max-width: 560px\) \{[\s\S]*?\.chat__scroll table,\s*\.markdown-message table \{[^}]*display: block;[^}]*max-width: 100%;[^}]*overflow-x: auto;/)
    expect(interfaceFinish).toMatch(/\.conversation-chat-column > \.conversation-summary-overlay \{[^}]*width: min\(440px, calc\(100% - 12px\)\);[^}]*inset: 30px 6px auto 6px;/)
    expect(interfaceFinish).toMatch(/\.shell--narrow \.topbar-activity \{[^}]*position: static;/)
    expect(interfaceFinish).toMatch(/\.shell--narrow \.topbar-activity__details \{[^}]*width: min\(320px, calc\(100% - 24px\)\);/)
    expect(interfaceFinish).toMatch(/\.listening__modal-window \{[^}]*max-height: calc\(100vh - 24px\);[^}]*overflow: auto;/)
    expect(interfaceFinish).toMatch(/\.approval \{[^}]*max-width: min\(780px, 100%\);[^}]*overflow-wrap: anywhere;/)
    expect(interfaceFinish).toMatch(/\.approval div \{[^}]*flex-wrap: wrap;/)
    expect(interfaceFinish).toContain('@container eva-conversation (max-width: 560px)')
    expect(interfaceFinish).toContain('@media (max-width: 1024px)')
    expect(interfaceFinish).toContain('.settings-modal__window {')
    expect(interfaceFinish).toContain('.operations-grid,')
    expect(interfaceFinish).toContain('.overview-grid {')
  })

  it('respects reduced motion for the mobile navigation drawer', () => {
    expect(interfaceFinish).toMatch(/@media \(prefers-reduced-motion: reduce\) \{\s*\.shell--narrow \.sidebar \{\s*transition: none;/)
    expect(interfaceFinish).toMatch(/:root\[data-reduce-motion='true'\] \.shell--narrow \.sidebar \{\s*transition: none;/)
  })
})

describe('local keyboard navigation and shortcut overview', () => {
  it('toggles mobile drawer independently and preserves chat/non-chat desktop preferences across resize', () => {
    expect(appSource).toContain("const desktopSidebarCollapsed = view === 'chat' ? sidebarCollapsed : nonChatSidebarCollapsed")
    expect(appSource).toContain("if (isNarrowViewport) { setMobileNavOpen(open => !open); return }")
    expect(appSource).toContain("if (view === 'chat') setSidebarCollapsed(collapsed => !collapsed)")
    expect(appSource).toContain("else setNonChatSidebarCollapsed(collapsed => !collapsed)")
    expect(appSource).toContain("view === 'hive' && desktopSidebarCollapsed ? ' shell--hive' : ''")
    expect(appSource).toContain("if (!narrow) setMobileNavOpen(false)")
    expect(appSource).toContain('aria-keyshortcuts="Control+B Control+Shift+S"')
  })
  it('preserves ordinary composer identity when a narrow layout shortcut temporarily moves focus', () => {
    expect(appSource).toContain('mobileComposerOriginRef.current = { element: event.target, chatId, workspace }')
    expect(appSource).toContain('origin.chatId === chatId && origin.workspace === workspace && origin.element.isConnected')
    expect(appSource).toContain('isOrdinaryComposerTarget(origin.element)) origin.element.focus({ preventScroll: true })')
    expect(appSource).toContain('mobileComposerOriginRef.current = null')
  })
  it('requires an exact safe composer before either new-chat shortcut can change chat identity', () => {
    const branch = appSource.match(/if \(action === 'new_chat'\) \{([\s\S]*?)\n      \}/)?.[1] ?? ''
    expect(branch).toContain('event.preventDefault()')
    expect(branch).toContain('if (!composerSafe) return')
    expect(branch.indexOf('if (!composerSafe) return')).toBeLessThan(branch.indexOf('setChatId(null)'))
    expect(appSource).not.toContain('Ctrl+Alt+U')
  })
  it('keeps the shortcut overview modal isolated and focusable without replacing chat content', () => {
    expect(appSource).toContain('inert={settingsOpen || shortcutsOpen || mobileNavVisible}')
    expect(appSource).toContain('|| mobileNavVisible || shortcutsOpen || hiveChatRequested')
    expect(appSource).toContain('aria-modal="true" aria-labelledby="shortcuts-title"')
    expect(appSource).toContain('shortcutHelpCloseRef.current?.focus({ preventScroll: true })')
    expect(appSource).toContain('origin?.isConnected && !origin.closest(\'[inert]\')')
    expect(appSource.match(/<TaskTimeline\b/g)).toHaveLength(1)
  })
})
