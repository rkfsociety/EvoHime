import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'

const css = readFileSync(new URL('../src/renderer/src/interface-finish.css', import.meta.url), 'utf8')
const home = readFileSync(new URL('../src/renderer/src/HomeScreen.tsx', import.meta.url), 'utf8')
const timeline = readFileSync(new URL('../src/renderer/src/TaskTimeline.tsx', import.meta.url), 'utf8')

function rules(selector: string): string {
  const block = css.split(selector + ' {')[1]?.split('}')[0]
  if (!block) throw new Error('Missing layout rule: ' + selector)
  return block
}

function visibleRecentRows(availableChatHeight: number): number {
  const originalCount = Number(home.match(/outcome\.value\.slice\(0,\s*(\d+)\)/)?.[1])
  let count = originalCount
  // Each size query is deliberately ordered from roomier to more compact.
  // Source contract, not a jsdom geometry measurement (jsdom has no layout).
  for (const match of css.matchAll(/@container empty-chat \(max-height: (\d+)px\)\s*\{[\s\S]*?\.chat--empty \.home__chats > li:nth-child\(n \+ (\d+)\) \{ display: none; \}/g)) {
    if (availableChatHeight <= Number(match[1])) count = Math.min(count, Number(match[2]) - 1)
  }
  return count
}

describe('new chat adaptive layout source contract', () => {
  it('keeps the composer outside the scrolling welcome region at 1282×1032', () => {
    // Observed central cell y=81..925 in the 1282×1032 desktop window.
    const chatHeight = 925 - 81
    expect(visibleRecentRows(chatHeight)).toBe(3)
    expect(rules('.chat--empty')).toContain('container: empty-chat / size')
    expect(rules('.chat--empty')).toContain('overflow-y: auto')
    expect(rules('.chat--empty .chat__scroll')).toContain('flex: 1 1 0')
    expect(rules('.chat--empty .chat__scroll')).toContain('min-height: 0')
    expect(rules('.chat--empty .chat__scroll')).toContain('overflow-y: auto')
    expect(rules('.chat--empty > .composer')).toContain('flex: 0 0 auto')
    expect(rules('.chat--empty > .composer')).toContain('margin-bottom: 0')
    // The modifier is reserved for the unopened start screen, not empty
    // existing or personal conversations; all five chats remain loaded.
    expect(timeline).toContain('const showHome = chatId === null && empty')
    expect(home).toContain('outcome.value.slice(0, 5)')
  })

  it('adapts to actual available height, with a reachable tiny-window fallback', () => {
    expect(visibleRecentRows(1000)).toBe(5)
    expect(visibleRecentRows(640)).toBe(2)
    expect(visibleRecentRows(500)).toBe(1)
    expect(css).toContain('.chat--empty > .home__section--suggestions { display: none; }')
    expect(css).toMatch(/@media \(max-height: 480px\), \(max-width: 700px\) and \(max-height: 600px\)\s*\{\s*\.chat--empty \{ overflow-y: auto; \}\s*\.chat--empty \.chat__scroll \{ flex: 0 0 auto; overflow: visible; \}/)
  })
})
