import { createContext, useCallback, useContext, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { parseFileReference } from '@shared/file-reference'
import { useShellApi } from './shell-api'
import { useT } from './i18n'
import './file-reference-preview.css'

interface Preview {
  readonly scope: string
  readonly reference: string
  readonly content?: string
  readonly truncated?: boolean
  readonly error?: boolean
}
interface FileReferenceContextValue {
  readonly open: ((reference: string) => void) | null
  readonly preview: Preview | null
  readonly close: () => void
}
const FileReferenceContext = createContext<FileReferenceContextValue | null>(null)
export const useFileReference = () => useContext(FileReferenceContext)?.open ?? null

/** Presentation state only: the backend binds the actual stored chat and project.
 * Do not key/remount the transcript or its composer when the selected chat changes. */
export function FileReferencePreview({ chatId, workspace, workbenchVisible, onOpenWorkbench, children }: {
  readonly chatId: string | null
  readonly workspace: string | null
  readonly workbenchVisible: boolean
  readonly onOpenWorkbench: () => void
  readonly children: ReactNode
}) {
  const api = useShellApi()
  const scope = JSON.stringify([chatId, workspace])
  const activeScope = useRef(scope)
  const generation = useRef(0)
  const [preview, setPreview] = useState<Preview | null>(null)
  useLayoutEffect(() => {
    activeScope.current = scope
    generation.current++
    setPreview(null)
    return () => { generation.current++ }
  }, [scope])
  const close = useCallback(() => { generation.current++; setPreview(null) }, [])
  useLayoutEffect(() => {
    if (!workbenchVisible) close()
  }, [workbenchVisible, close])
  const open = useCallback((reference: string) => {
    if (!api || !chatId || !workspace || activeScope.current !== scope || !parseFileReference(reference)) return
    const id = ++generation.current
    setPreview({ scope, reference })
    onOpenWorkbench()
    void api.invoke('chat.previewSourceReference', { chatId, reference }).then(result => {
      if (id !== generation.current || activeScope.current !== scope) return
      setPreview(result.ok && result.value.path === parseFileReference(reference)?.path
        ? { scope, reference, content: result.value.content, truncated: result.value.truncated }
        : { scope, reference, error: true })
    }).catch(() => {
      if (id === generation.current && activeScope.current === scope) setPreview({ scope, reference, error: true })
    })
  }, [api, chatId, workspace, scope, onOpenWorkbench])
  return <FileReferenceContext.Provider value={{
    open: chatId && workspace && api ? open : null,
    preview: preview?.scope === scope ? preview : null,
    close
  }}>{children}</FileReferenceContext.Provider>
}

/** Mounted inside the regular right-hand Workbench, not an overlay. */
export function WorkbenchFileReference(): React.JSX.Element | null {
  const state = useContext(FileReferenceContext)
  const t = useT()
  const heading = useRef<HTMLHeadingElement>(null)
  const preview = state?.preview ?? null
  const activeReference = preview?.reference
  useLayoutEffect(() => {
    if (activeReference) heading.current?.focus()
  }, [activeReference])
  if (!preview || !state) return null
  const parsed = parseFileReference(preview.reference)
  const lines = preview.content?.split(/\r?\n/u)
  const first = parsed?.startLine ?? 1
  const last = parsed?.endLine ?? (parsed?.startLine === undefined ? Math.min(lines?.length ?? 0, 1000) : first + 29)
  return <section className="file-reference-preview" aria-label={t('Просмотр файла')} role="region">
    <header>
      <h4 ref={heading} tabIndex={-1}>{t('Просмотр файла')}</h4>
      <button type="button" onClick={state.close}>{t('Закрыть')}</button>
    </header>
    <code className="file-reference-preview__path">{preview.reference}</code>
    {preview.error ? <p role="status">{t('Файл недоступен или не относится к открытому проекту.')}</p> :
      !lines ? <p role="status">{t('Загрузка…')}</p> : first > lines.length ? <p role="status">{t('Указанная строка недоступна.')}</p> :
      <div className="file-reference-preview__lines" tabIndex={0} aria-label={t('Содержимое файла')}>
        {lines.slice(first - 1, last).map((line, index) => <div key={first + index}><span aria-hidden="true">{first + index}</span><code>{line}</code></div>)}
      </div>}
    {(preview.truncated || (parsed?.startLine === undefined && (lines?.length ?? 0) > last)) && <p>{t('Показана только доступная часть файла.')}</p>}
  </section>
}

export const useWorkbenchFileReference = () => useContext(FileReferenceContext)?.preview ?? null
