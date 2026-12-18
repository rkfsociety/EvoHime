import { describe, expect, it } from 'vitest'

import { DEFAULT_PULSE_PALETTE, readPulsePalette } from '../src/renderer/src/components/hive/pulse-palette'

describe('Hive canvas theme', () => {
  it('uses the current theme and resolved accent for canvas colors', () => {
    const values: Record<string, string> = {
      '--hive-map-background': '#eeedf4',
      '--hive-map-text': '#25212e',
      '--hive-map-queen-core': '#a18bc9'
    }
    const palette = readPulsePalette({ getPropertyValue: (name) => values[name] ?? '' }, '#654abc')
    expect(palette.background).toBe('#eeedf4')
    expect(palette.text).toBe('#25212e')
    expect(palette.queenCore).toBe('#a18bc9')
    expect(palette.accent).toBe('#654abc')
  })

  it('keeps canvas colors usable when CSS values are missing or invalid', () => {
    const palette = readPulsePalette({ getPropertyValue: () => 'invalid' }, 'invalid')
    expect(palette).toEqual(DEFAULT_PULSE_PALETTE)
  })
})
