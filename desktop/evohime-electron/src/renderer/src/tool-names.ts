/**
 * Human-readable names for Core tools.
 *
 * The transcript is read by a person, not by an operator: `read` says little to
 * someone watching the agent work, so every known id gets a Russian action
 * label. An unknown identifier falls through unchanged, so a newly added tool
 * shows up as itself rather than disappearing behind a wrong label.
 *
 * Transcripts recorded before the ids were renamed still carry the long
 * namespaced spelling (`filesystem_read`, `shell_execute: cargo test`). The
 * lookup reduces such an id to its canonical short form on the fly instead of
 * keeping a table of retired ids, so history keeps its labels and the shipped
 * code names only the current surface.
 */

const TOOL_LABELS: Record<string, string> = {
  agent_run: 'Запускаю подзадачу',
  analysis_run: 'Считаю во встроенном вычислителе',
  bash: 'Выполняю команду',
  browser_extract: 'Извлекаю данные со страницы',
  browser_open: 'Открываю страницу',
  browser_session_click: 'Нажимаю на странице',
  browser_session_close: 'Закрываю вкладку',
  browser_session_navigate: 'Перехожу по адресу',
  browser_session_read: 'Читаю страницу',
  browser_session_screenshot: 'Делаю снимок страницы',
  browser_session_type: 'Ввожу текст на странице',
  edit: 'Правлю файл',
  file_copy: 'Копирую файл',
  file_delete: 'Удаляю файл',
  file_move: 'Перемещаю файл',
  file_stat: 'Проверяю свойства файла',
  git_blame: 'Смотрю авторство строк',
  git_branch: 'Работаю с ветками',
  git_changed_files: 'Смотрю изменённые файлы',
  git_commit: 'Создаю коммит',
  git_diff: 'Смотрю изменения',
  git_log: 'Смотрю историю коммитов',
  git_merge: 'Объединяю ветки',
  git_pull: 'Забираю изменения из репозитория',
  git_push: 'Отправляю коммиты',
  git_rebase: 'Перебазирую ветку',
  git_remote: 'Проверяю удалённый репозиторий',
  git_reset: 'Сбрасываю изменения',
  git_revert: 'Откатываю коммит',
  git_show: 'Смотрю детали коммита',
  git_stash: 'Убираю изменения во временное хранилище',
  git_status: 'Проверяю состояние репозитория',
  git_tag: 'Работаю с тегами',
  git_worktree_create: 'Создаю рабочую копию',
  git_worktree_preflight: 'Проверяю рабочую копию',
  git_worktree_remove: 'Удаляю рабочую копию',
  glob: 'Смотрю содержимое папки',
  grep: 'Ищу по файлам',
  logs_grep: 'Ищу в логах',
  logs_tail: 'Читаю последние логи',
  mcp_call: 'Обращаюсь к внешнему сервису',
  memory_search: 'Ищу в памяти',
  mkdir: 'Создаю папку',
  read: 'Читаю файл',
  script_execute: 'Запускаю скрипт',
  web_fetch: 'Запрашиваю данные по сети',
  write: 'Записываю файл'
}

const SHELL_COMMAND_PREFIX = 'bash: '

/**
 * Reduces a stored tool id to its canonical short form.
 *
 * Only the id is rewritten, never the command text after `: `: a transcript may
 * contain `shell.execute: pwsh -File check.ps1`, and rewriting every dot would
 * corrupt the file name inside the command. The pre-rename namespaced spelling
 * (`filesystem_read`) is translated segment by segment into the short id the
 * runtime uses now, so history keeps its labels.
 */
function canonicalToolId(id: string): string {
  const normalized = id.replace(/\./g, '_')
  const separator = normalized.indexOf('_')
  if (separator === -1) return normalized
  const namespace = normalized.slice(0, separator)
  const action = normalized.slice(separator + 1)
  switch (namespace) {
    case 'filesystem':
      switch (action) {
        case 'patch':
          return 'edit'
        case 'search':
          return 'grep'
        case 'list':
          return 'glob'
        case 'delete':
        case 'move':
        case 'copy':
        case 'stat':
          return `file_${action}`
        default:
          return action
      }
    case 'shell':
    case 'process':
      return 'bash'
    case 'http':
      return 'web_fetch'
    default:
      return normalized
  }
}

function canonicalToolName(tool: string): string {
  const separator = tool.indexOf(': ')
  if (separator === -1) return canonicalToolId(tool)
  return `${canonicalToolId(tool.slice(0, separator))}${tool.slice(separator)}`
}

/**
 * Returns the canonical id of a tool recorded in a transcript.
 *
 * Event projections may carry an id written by an older build; callers that
 * branch on the tool family should compare the result, not the raw text.
 */
export function canonicalTool(tool: string): string {
  return canonicalToolName(tool)
}

export function toolLabel(tool: string): string {
  const canonical = canonicalToolName(tool)
  if (canonical.startsWith(SHELL_COMMAND_PREFIX)) {
    return `Выполняю команду: ${canonical.slice(SHELL_COMMAND_PREFIX.length)}`
  }
  return TOOL_LABELS[canonical] ?? tool
}
