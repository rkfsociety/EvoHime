import { translate } from './i18n'
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type UIEvent } from 'react'

import type { ToolCall } from './transcript'
import { toolLabel } from './tool-names'
import { UiIcon } from './UiIcon'
import { useShellApi } from './shell-api'

/**
 * One stretch of tool work as a stable summary line.
 *
 * The summary line always keeps the count and categories so the header never
 * flickers or jumps in height or width between consecutive tool calls. Details
 * of individual calls are shown only when the user expands the list.
 */

export interface ActivityLineProps {
  readonly calls: readonly ToolCall[]
  readonly running: boolean
  /** True while this activity stretch is still the active tail of a running task. */
  readonly active?: boolean
  /** Task-wide lifecycle details, shown inside this row instead of a second disclosure. */
  readonly executionDetails?: ReactNode
  /** Composer journal keeps its summary beside Eva and expands above her. */
  readonly journal?: boolean
  readonly open?: boolean
  readonly onOpenChange?: (open: boolean) => void
}

export function ActivityLine({ calls, running, active = false, executionDetails, journal = false, open: controlledOpen, onOpenChange }: ActivityLineProps): React.JSX.Element {
  const [localOpen, setLocalOpen] = useState(false)
  const open = controlledOpen ?? localOpen
  const setOpen = onOpenChange ?? setLocalOpen
  const [expandedCalls, setExpandedCalls] = useState<ReadonlySet<number>>(() => new Set())
  const journalContentRef = useRef<HTMLDivElement | null>(null)
  const followJournalTail = useRef(true)
  const inProgress = running || active
  const hasImageGeneration = calls.some((call) => call.tool === 'image_generate')

  useEffect(() => {
    if (hasImageGeneration) setOpen(true)
  }, [hasImageGeneration, setOpen])

  // Match the chat's tail-follow behaviour: opening the journal starts live
  // follow, user scrolling away pauses it, returning to the bottom resumes.
  useLayoutEffect(() => {
    if (!journal || !open) {
      followJournalTail.current = true
      return
    }
    const element = journalContentRef.current
    if (element && followJournalTail.current) element.scrollTop = element.scrollHeight
  }, [journal, open, calls, executionDetails, expandedCalls])

  useEffect(() => {
    const element = journalContentRef.current
    if (!journal || !open || !element || typeof ResizeObserver === 'undefined') return
    const resize = new ResizeObserver(() => {
      if (followJournalTail.current) element.scrollTop = element.scrollHeight
    })
    resize.observe(element)
    for (const child of Array.from(element.children)) resize.observe(child)
    return () => resize.disconnect()
  }, [journal, open, calls, executionDetails])

  function trackJournalScroll(event: UIEvent<HTMLDivElement>): void {
    if (!journal) return
    const element = event.currentTarget
    followJournalTail.current = element.scrollHeight - element.scrollTop - element.clientHeight <= 24
  }

  function toggleCall(index: number): void {
    setExpandedCalls((prev) => {
      const next = new Set(prev)
      if (next.has(index)) {
        next.delete(index)
      } else {
        next.add(index)
      }
      return next
    })
  }

  return (
    <div className={`activity${inProgress ? ' activity--running' : ''}${journal ? ' activity--journal' : ''}`}>
      <button
        type="button"
        className="activity__summary"
        onClick={() => setOpen(!open)}
        aria-expanded={open}
      >
        <span className="activity__icon" aria-hidden="true">
          <UiIcon name={inProgress ? 'loader' : 'check'} size={14} />
        </span>
        <span className="activity__label">
          {translate(calls.length === 0 ? 'Ход выполнения' : summarize(calls))}
        </span>
        <span className="activity__chevron" aria-hidden="true">
          <UiIcon name={open ? 'chevron-down' : 'chevron-right'} size={12} />
        </span>
      </button>

      {open ? (
        <div className="activity__journal-content" ref={journalContentRef} onScroll={trackJournalScroll}
          onWheel={(event) => { if (journal && event.deltaY < 0 && event.currentTarget.scrollTop > 0) followJournalTail.current = false }}>
          {executionDetails}
          <ol className="activity__calls" aria-label={translate("Шаги работы модели")}>
            {(journal ? [...calls.entries()] : [...calls.entries()].sort((a, b) => Number(b[1].running) - Number(a[1].running))).map(([index, call]) => {
              const isExpanded = expandedCalls.has(index) || call.tool === 'image_generate'
              const detail = callDetail(call.output)
              return (
                <li key={`${call.tool}-${index}`} className="activity__call">
                  <button
                    type="button"
                    className="activity__call-toggle"
                    onClick={() => toggleCall(index)}
                    aria-expanded={isExpanded}
                  >
                    <span className="activity__call-icon" aria-hidden="true">{call.running ? '◌' : '·'}</span>
                    <span className="activity__call-copy">
                      <span className="activity__tool">{translate(toolLabel(call.tool))}</span>
                      {detail ? <span className="activity__detail">{translate(detail)}</span> : null}
                    </span>
                    {call.running ? (
                      <span className="activity__pending">{translate("выполняется…")}</span>
                    ) : null}
                    <span className="activity__chevron" aria-hidden="true">
                      <UiIcon name={isExpanded ? 'chevron-down' : 'chevron-right'} size={12} />
                    </span>
                  </button>
                  {isExpanded ? (
                    call.tool === 'image_generate'
                      ? <ImageGenerationToolOutput output={call.output} />
                      : <pre className="activity__output">{call.output || translate("без вывода")}</pre>
                  ) : null}
                </li>
              )
            })}
          </ol>
        </div>
      ) : null}
    </div>
  )
}

interface GeneratedImageArtifact {
  readonly index: number
  readonly mime_type: string
  readonly width: number
  readonly height: number
}

interface GeneratedImageResult {
  readonly task_id: string
  readonly job_id: string
  readonly artifacts: readonly GeneratedImageArtifact[]
}

function parseGeneratedImageResult(output: string | null): GeneratedImageResult | null {
  if (!output) return null
  try {
    const value: unknown = JSON.parse(output)
    if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
    const row = value as Record<string, unknown>
    if (row['status'] !== 'completed' || typeof row['task_id'] !== 'string' || typeof row['job_id'] !== 'string' || !Array.isArray(row['artifacts'])) return null
    const artifacts = row['artifacts'].flatMap((entry): GeneratedImageArtifact[] => {
      if (typeof entry !== 'object' || entry === null || Array.isArray(entry)) return []
      const artifact = entry as Record<string, unknown>
      if (typeof artifact['index'] !== 'number' || !Number.isInteger(artifact['index']) || artifact['index'] < 0) return []
      if (artifact['mime_type'] !== 'image/png' && artifact['mime_type'] !== 'image/jpeg') return []
      return [{
        index: artifact['index'],
        mime_type: artifact['mime_type'],
        width: typeof artifact['width'] === 'number' ? artifact['width'] : 0,
        height: typeof artifact['height'] === 'number' ? artifact['height'] : 0
      }]
    })
    return artifacts.length > 0 && artifacts.length <= 4
      ? { task_id: row['task_id'], job_id: row['job_id'], artifacts }
      : null
  } catch {
    return null
  }
}

function ImageGenerationToolOutput({ output }: { readonly output: string | null }): React.JSX.Element {
  const result = parseGeneratedImageResult(output)
  if (!result) return <pre className="activity__output">{output || translate("без вывода")}</pre>
  return (
    <div className="image-generation-result">
      {result.artifacts.map((artifact) => (
        <GeneratedImagePreview
          key={artifact.index}
          taskId={result.task_id}
          jobId={result.job_id}
          artifact={artifact}
        />
      ))}
    </div>
  )
}

function GeneratedImagePreview({
  taskId,
  jobId,
  artifact
}: {
  readonly taskId: string
  readonly jobId: string
  readonly artifact: GeneratedImageArtifact
}): React.JSX.Element {
  const api = useShellApi()
  const [src, setSrc] = useState<string | null>(null)
  const [error, setError] = useState('')

  useEffect(() => {
    if (!api) {
      setError(translate('Изображение сейчас недоступно.'))
      return
    }
    let disposed = false
    let expectedOffset = 0
    let totalBytes: number | null = null
    let timer: ReturnType<typeof window.setTimeout> | null = null
    const chunks: Uint8Array[] = []
    const requestChunk = async (offset: number): Promise<void> => {
      if (disposed) return
      timer = window.setTimeout(() => {
        if (!disposed) setError(translate('Не удалось прочитать созданное изображение.'))
      }, 30_000)
      try {
        const outcome = await api.invoke('imageGeneration.read', {
          taskId,
          jobId,
          artifactIndex: artifact.index,
          offset
        })
        if (!outcome.ok && !disposed) {
          if (timer !== null) window.clearTimeout(timer)
          setError(outcome.message)
        }
      } catch {
        if (!disposed) {
          if (timer !== null) window.clearTimeout(timer)
          setError(translate('Не удалось прочитать созданное изображение.'))
        }
      }
    }
    const unsubscribe = api.subscribe((event) => {
      if (disposed) return
      if (event.kind !== 'core-event' || event.event.eventType !== 'image_generation.result') return
      let projection: Record<string, unknown>
      try {
        const parsed: unknown = JSON.parse(event.event.imageGeneration ?? event.event.payload)
        if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) return
        projection = parsed as Record<string, unknown>
      } catch {
        return
      }
      if (projection['operation'] !== 'artifact.read'
          || projection['job_id'] !== jobId
          || projection['task_id'] !== taskId
          || projection['artifact_index'] !== artifact.index
          || projection['offset'] !== expectedOffset) return
      if (timer !== null) window.clearTimeout(timer)
      const status = projection['status']
      if (status !== 'chunk' || typeof projection['chunk_base64'] !== 'string'
          || typeof projection['total_bytes'] !== 'number' || projection['total_bytes'] < 1
          || projection['total_bytes'] > 8 * 1024 * 1024
          || projection['mime_type'] !== artifact.mime_type
          || typeof projection['next_offset'] !== 'number'
          || typeof projection['complete'] !== 'boolean') {
        setError(translate('Не удалось прочитать созданное изображение.'))
        return
      }
      try {
        const decoded = window.atob(projection['chunk_base64'])
        if (totalBytes !== null && totalBytes !== projection['total_bytes']) throw new Error('inconsistent image length')
        totalBytes = projection['total_bytes']
        if (decoded.length === 0 || decoded.length > 128 * 1024
            || expectedOffset + decoded.length !== projection['next_offset']
            || projection['next_offset'] > totalBytes
            || projection['complete'] !== (projection['next_offset'] === totalBytes)) {
          throw new Error('invalid image chunk bounds')
        }
        chunks.push(Uint8Array.from(decoded, (character) => character.charCodeAt(0)))
        expectedOffset = projection['next_offset']
        if (projection['complete']) {
          if (expectedOffset !== projection['total_bytes']) throw new Error('incomplete image bytes')
          const imageBuffer = new ArrayBuffer(expectedOffset)
          const imageView = new Uint8Array(imageBuffer)
          let imageOffset = 0
          for (const chunk of chunks) {
            imageView.set(chunk, imageOffset)
            imageOffset += chunk.byteLength
          }
          if (imageOffset !== expectedOffset) throw new Error('incomplete image bytes')
          const blob = new Blob([imageBuffer], { type: artifact.mime_type })
          const url = URL.createObjectURL(blob)
          setSrc(url)
          return
        }
        void requestChunk(expectedOffset)
      } catch {
        setError(translate('Не удалось прочитать созданное изображение.'))
      }
    })

    void requestChunk(0)
    return () => {
      disposed = true
      if (timer !== null) window.clearTimeout(timer)
      unsubscribe()
    }
  }, [api, artifact.index, artifact.mime_type, jobId, taskId])

  useEffect(() => () => {
    if (src) URL.revokeObjectURL(src)
  }, [src])

  return (
    <figure className="image-generation-result__artifact">
      {src ? <img src={src} alt={translate('Созданное изображение')} /> : <div className="image-generation-result__status" role="status">{error || translate('Загружаю изображение…')}</div>}
      {error ? <figcaption>{error}</figcaption> : null}
      {src ? <figcaption>{artifact.width} × {artifact.height}</figcaption> : null}
    </figure>
  )
}

/** Extract only useful navigation metadata for the always-visible progress row. */
function callDetail(output: string | null): string {
  if (!output) return ''
  const lines = output.split(/\r?\n/).reverse()
  for (const line of lines) {
    const trimmed = line.trim()
    if (!trimmed) continue
    try {
      const event = JSON.parse(trimmed) as Record<string, unknown>
      const item = event.item && typeof event.item === 'object' ? event.item as Record<string, unknown> : event
      for (const key of ['path', 'pattern', 'include', 'command', 'query']) {
        const value = item[key]
        if (typeof value === 'string' && value.trim()) return shorten(value)
      }
    } catch {
      // Tool output is commonly JSONL; ignore partial records and keep the row compact.
    }
  }
  return ''
}

function shorten(value: string): string {
  const compact = value.replace(/\s+/g, ' ').trim()
  return compact.length > 140 ? `${compact.slice(0, 137)}…` : compact
}

/** "3 действия · читаю файл, ищу по файлам" */
function summarize(calls: readonly ToolCall[]): string {
  const names = [...new Set(calls.map((call) => toolLabel(call.tool).toLowerCase()))]
  const shown = names.slice(0, 3).join(', ')
  const rest = names.length > 3 ? ` и ещё ${names.length - 3}` : ''
  return `${plural(calls.length)} · ${shown}${rest}`
}

function plural(count: number): string {
  const tail = count % 10
  const teen = count % 100
  if (teen >= 11 && teen <= 14) return `${count} действий`
  if (tail === 1) return `${count} действие`
  if (tail >= 2 && tail <= 4) return `${count} действия`
  return `${count} действий`
}
