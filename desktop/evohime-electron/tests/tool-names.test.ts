import { describe, expect, it } from 'vitest'

import { canonicalTool, toolLabel } from '../src/renderer/src/tool-names'

describe('tool names', () => {
  it('maps renamed script and analysis ids to their verb-first tools', () => {
    expect(canonicalTool('script_execute')).toBe('run_script')
    expect(canonicalTool('analysis_run')).toBe('run_analysis')
    expect(toolLabel('script_execute')).toBe('Запускаю скрипт')
    expect(toolLabel('analysis_run')).toBe('Считаю во встроенном вычислителе')
  })

  it('maps the historical filesystem listing to list_dir', () => {
    expect(canonicalTool('filesystem_list')).toBe('list_dir')
    expect(toolLabel('filesystem_list')).toBe('Смотрю содержимое папки')
  })
})
