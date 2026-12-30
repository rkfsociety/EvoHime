import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'

const css = readFileSync(new URL('../src/renderer/src/interface-finish.css', import.meta.url), 'utf8')
const home = readFileSync(new URL('../src/renderer/src/HomeScreen.tsx', import.meta.url), 'utf8')
const timeline = readFileSync(new URL('../src/renderer/src/TaskTimeline.tsx', import.meta.url), 'utf8')
const capture = readFileSync(new URL('../scripts/capture-desktop-studio.mjs', import.meta.url), 'utf8')

function rules(selector: string): string {
  const block = css.split(selector + ' {')[1]?.split('}')[0]
  if (!block) throw new Error('Missing layout rule: ' + selector)
  return block
}

function visibleRecentRows(availableWelcomeHeight: number): number {
  const originalCount = Number(home.match(/outcome\.value\.slice\(0,\s*(\d+)\)/)?.[1])
  let count = originalCount
  // Each size query is deliberately ordered from roomier to more compact.
  // Source contract, not a jsdom geometry measurement (jsdom has no layout).
  for (const match of css.matchAll(/@container welcome-space \(max-height: (\d+)px\)\s*\{((?:[^{}]|\{[^{}]*\})*)\}/g)) {
    if (availableWelcomeHeight > Number(match[1])) continue
    const block = match[2] ?? ''
    const cap = block.match(/\.chat--empty \.home__chats > li:nth-child\(n \+ (\d+)\) \{ display: none; \}/)
    if (cap) count = Math.min(count, Number(cap[1]) - 1)
    if (block.includes('.chat--empty .home__section--recents { display: none; }')) count = 0
  }
  return count
}

describe('new chat adaptive layout source contract', () => {
  it('keeps the composer outside the scrolling welcome region at 1282×1032', () => {
    // Total chat height is not the welcome budget; composer and suggestions
    // consume some of it. Actual geometry is checked in Desktop Studio.
    expect(visibleRecentRows(1000)).toBe(5)
    expect(visibleRecentRows(450)).toBe(3)
    expect(rules('.chat--empty')).toContain('container: empty-chat / size')
    expect(rules('.chat--empty')).toContain('overflow-y: auto')
    expect(rules('.chat--empty .chat__scroll')).toContain('container: welcome-space / size')
    expect(rules('.chat--empty .chat__scroll')).toContain('flex: 1 1 0')
    expect(rules('.chat--empty .chat__scroll')).toContain('min-height: 0')
    expect(rules('.chat--empty .chat__scroll')).toContain('overflow-y: auto')
    expect(rules('.chat--empty > .composer')).toContain('flex: 0 0 auto')
    expect(rules('.chat--empty > .composer')).toContain('margin-bottom: 0')
    // The modifier is reserved for the unopened start screen, not empty
    // existing or personal conversations; all five chats remain loaded.
    expect(timeline).toContain('const showHome = chatId === null && empty')
    expect(home).toContain('outcome.value.slice(0, 5)')
    expect(capture).toContain('captureChatWelcome(page, origin, 1280, 1032)')
    expect(capture).toContain('layout.scrollHeight > layout.height + 1')
    expect(capture).toContain('layout.loadedRows !== 5 || layout.sidebarRows !== 6')
    expect(capture).toContain('!layout.headingVisible || !layout.welcomeFits || !layout.ordered')
    expect(capture).toContain('Opening a sidebar-only chat lost native history scrolling')
  })

  it('adapts to actual available height, with a reachable tiny-window fallback', () => {
    expect(visibleRecentRows(1000)).toBe(5)
    expect(visibleRecentRows(640)).toBe(5)
    expect(visibleRecentRows(500)).toBe(4)
    expect(visibleRecentRows(350)).toBe(2)
    expect(visibleRecentRows(290)).toBe(1)
    expect(visibleRecentRows(250)).toBe(0)
    expect(css).toContain('.chat--empty > .home__section--suggestions { display: none; }')
    expect(css).toMatch(/@media \(max-height: 480px\), \(max-width: 700px\) and \(max-height: 600px\)\s*\{\s*\.chat--empty \{ overflow-y: auto; \}\s*\.chat--empty \.chat__scroll \{ container: none; flex: 0 0 auto; overflow: visible; \}/)
  })
})
