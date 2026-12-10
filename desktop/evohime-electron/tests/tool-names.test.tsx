import { describe, expect, it } from 'vitest'

import { canonicalTool, toolLabel } from '../src/renderer/src/tool-names'

describe('tool names', () => {
  it('maps renamed script and analysis ids to their verb-first tools', () => {
    expect(canonicalTool('script_execute')).toBe('run_script')
    expect(canonicalTool('analysis_run')).toBe('run_analysis')
    expect(toolLabel('script_execute')).toBe('Запускаю скрипт')
    expect(toolLabel('analysis_run')).toBe('Считаю во встроенном вычислителе')
  })

  it('maps noun-only ids to the verb-based tools', () => {
    expect(canonicalTool('agent_run')).toBe('run_agent')
    expect(canonicalTool('git_changed_files')).toBe('git_list_changed_files')
    expect(canonicalTool('workflow_status')).toBe('workflow_get_status')
    expect(canonicalTool('workflow_catalog')).toBe('workflow_get_catalog')
    expect(toolLabel('agent_run')).toBe('Запускаю подзадачу')
  })

  it('maps the historical browser_open id to browser_open_page', () => {
    expect(canonicalTool('browser_open')).toBe('browser_open_page')
    expect(toolLabel('browser_open')).toBe('Открываю страницу')
    expect(toolLabel('browser_extract')).toBe('Извлекаю данные со страницы')
  })

  it('maps the historical filesystem listing to list_dir', () => {
    expect(canonicalTool('filesystem_list')).toBe('list_dir')
    expect(toolLabel('filesystem_list')).toBe('Смотрю содержимое папки')
  })

  it('names the platform shell separately from the direct command runner', () => {
    expect(canonicalTool('shell')).toBe('shell')
    expect(toolLabel('shell')).toBe('Выполняю команду оболочки')
    expect(toolLabel('bash')).toBe('Выполняю команду')
  })
})
