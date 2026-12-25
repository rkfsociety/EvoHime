import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

const renderer = resolve(dirname(fileURLToPath(import.meta.url)), '../src/renderer/src')
const stylesheet = readFileSync(resolve(renderer, 'styles.css'), 'utf8')
const operations = readFileSync(resolve(renderer, 'OperationsPanel.tsx'), 'utf8')

describe('Hive provider limits flyout layout contract', () => {
  it('keeps the native disclosure next to the model on the left even when the status bar wraps', () => {
    expect(operations).toMatch(/<footer className="hive-provider-bar">[\s\S]*?<details className="hive-provider-bar__details">\s*<summary>/)
    const details = stylesheet.match(/^\.hive-provider-bar__details \{([^}]*)\}/m)?.[1] ?? ''
    expect(details).toContain('margin-inline-start: 0;')
    expect(details).toContain('max-width: 100%;')
    // Narrow layouts must not move this final flex item away from the model.
    expect(stylesheet).not.toMatch(/\.hive-provider-bar__details\s*\{[^}]*margin-inline-start:\s*auto/)
  })

  it('keeps the existing left-side budget flyout and clamps it to the inner bar width', () => {
    const bar = stylesheet.match(/^\.hive-provider-bar \{([^}]*--hive-provider-inline-inset:[^}]*)\}/m)?.[1] ?? ''
    expect(bar).toContain('position: relative;')
    expect(bar).toContain('padding-inline: var(--hive-provider-inline-inset);')

    const flyout = stylesheet.match(/^\.hive-provider-bar__details \.hive-dock__card--budget \{([^}]*)\}/m)?.[1] ?? ''
    expect(flyout).toContain('bottom: calc(100% + 6px);')
    expect(flyout).toContain('inset-inline-start: var(--hive-provider-inline-inset);')
    expect(flyout).toContain('width: min(460px, calc(100% - var(--hive-provider-inline-inset) - var(--hive-provider-inline-inset)));')
    expect(flyout).not.toMatch(/right:|inset-inline-end:/)
    expect(flyout).toContain('overflow-y: auto;')
  })
})
