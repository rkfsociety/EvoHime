// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { CommandOutcome, CoreEvent, EvoHimeApiV1, RendererCommand, RepairStatus } from '../src/shared/api'
import { OperationsPanel, formatRepairErrors } from '../src/renderer/src/OperationsPanel'
import { setAppLocale } from '../src/renderer/src/i18n'

const calls: Array<{ command: string; payload: unknown }> = []

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

let nextSequence = 1

function event(eventType: string, payload: Record<string, unknown>): CoreEvent {
  return { sequenceId: nextSequence++, taskId: '', eventType, payload: JSON.stringify(payload) }
}

/** Metadata exactly as Core emits it: no statement, no provenance body. */
function metadata(id: string, overrides: Record<string, unknown> = {}) {
  return {
    id,
    kind: 'preference',
    canonical_subject: 'язык интерфейса',
    confirmation_state: 'pending_confirmation',
    privacy_class: 'normal',
    source_trust: 'user',
    model_confidence: 0.9,
    verification_confidence: 0,
    validation_status: 'not_required',
    policy_version: 'extraction-policy-v1',
    expires_at_ms: null,
    ...overrides
  }
}

/** Одна карточка предложения ровно в том виде, в каком её отдаёт ядро. */
function proposal(id: string, overrides: Record<string, unknown> = {}) {
  return {
    proposal_id: id,
    kind: 'reminder',
    subject: 'хлеб',
    title: 'Напомнить купить хлеб',
    source_episode_id: 'ep-1',
    created_at_ms: 1_770_000_000_000,
    expires_at_ms: 1_770_086_400_000,
    occurrences: 1,
    state: 'proposed',
    ...overrides
  }
}

function proposalList(proposals: Array<Record<string, unknown>>) {
  return event('ambient.proposals', {
    proposals,
    max_per_hour: 3,
    max_per_day: 10,
    min_interval_ms: 600_000,
    error_code: ''
  })
}

beforeEach(() => {
  calls.length = 0
  nextSequence = 1
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'workspace.list') {
        return ok({ selected: 'G:/github/EvoHime', options: [] })
      }
      if (command === 'provider.get') {
        return ok({
          provider: 'literouter',
          model: 'gpt-4o-mini:free',
          baseUrl: '',
          tier: 'free',
          configured: true,
          profiles: {
            literouter: { model: 'gpt-4o-mini:free', baseUrl: '', tier: 'free', configured: true },
            openai_compatible: { model: '', baseUrl: '', tier: 'paid', configured: false },
            openai_responses: { model: '', baseUrl: '', tier: 'paid', configured: false }
          }
        })
      }
      if (command === 'codex.getStatus' || command === 'codex.refresh') {
        return ok({
          installed: true,
          installing: false,
          loggingIn: false,
          available: true,
          loggedIn: true,
          selectedModel: 'gpt-5.6-sol',
          models: [{ id: 'gpt-5.6-sol', model: 'gpt-5.6-sol', displayName: '5.6 Sol', description: 'Codex 5.6 Sol.', defaultReasoningEffort: 'medium', supportedReasoningEfforts: ['medium'], isDefault: true }],
          rateLimits: [],
          lastUpdatedMs: 1,
          error: null
        })
      }
      return ok({ accepted: true })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true,
    setLocale: vi.fn(),
    setTheme: vi.fn(),
    pathForFile: () => ''
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => { cleanup(); setAppLocale('ru') })

describe('operations panel', () => {

  it('keeps an idle user page compact and does not ask for retained child diagnostics', async () => {
    render(<OperationsPanel connection="connected" events={[]} />)
    expect(screen.getByRole('heading', { name: 'Состояние Евы' })).toBeTruthy()
    expect(screen.getByText('Нет полученных запросов')).toBeTruthy()
    expect(screen.queryByText('Child jobs')).toBeNull()
    expect(screen.queryByText('Локальные знания workspace')).toBeNull()
    expect(screen.queryByText('Аналитические ядра')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Пересобрать полностью' })).toBeNull()
    await waitFor(() => expect(calls.some(call => call.command === 'core.listMemoryPending')).toBe(true))
    expect(calls.some(call => call.command === 'core.listRetainedChildren')).toBe(false)
  })

  it('reports observed issues on the user page without exposing raw diagnostics or pretending health', () => {
    const view = render(<OperationsPanel connection="connected" events={[
      event('runtime.schedule_failed', {}),
      event('child.workflow', { child_task_id: 'private-id', dead_letter: true, extension_requested: true })
    ]} />)
    expect(screen.getByText('Есть технические замечания')).toBeTruthy()
    expect(screen.getByText('В журнале есть ошибки расписаний.')).toBeTruthy()
    expect(screen.getByText('В журнале есть необработанные ошибки подзадач.')).toBeTruthy()
    expect(screen.getByText('Подробности: Настройки → Расширенные настройки → Диагностика.')).toBeTruthy()
    expect(screen.queryByText(/private-id/)).toBeNull()
    view.rerender(<OperationsPanel connection="reconnecting" events={[]} />)
    expect(screen.getByText('Состояние уточняется')).toBeTruthy()
    expect(screen.queryByText('ошибок не обнаружено')).toBeNull()
  })

  it('shows technical controls in diagnostics without starting a task or asking for voice proposals', async () => {
    render(<OperationsPanel mode="diagnostics" connection="connected" events={[]} />)
    expect(screen.getByRole('heading', { name: 'Технические сведения Евы' })).toBeTruthy()
    expect(screen.getByText('Child jobs')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Пересобрать полностью' })).toBeTruthy()
    expect(screen.queryByRole('heading', { name: 'Состояние Евы' })).toBeNull()
    await waitFor(() => expect(calls.some(call => call.command === 'core.listRetainedChildren')).toBe(true))
    expect(calls.some(call => call.command === 'ambient.listProposals')).toBe(false)
    expect(calls.some(call => ['repair.start', 'core.rebuildIndex', 'core.indexWorkspace', 'core.refinementAction'].includes(call.command))).toBe(false)
  })

  it('localizes the everyday page in English', () => {
    setAppLocale('en')
    expect(window.evohime?.v1.setLocale).toHaveBeenCalledWith('en')
    render(<OperationsPanel connection="connected" events={[]} />)
    expect(screen.getByRole('heading', { name: 'Eva status' })).toBeTruthy()
    expect(screen.getByText('No requests received')).toBeTruthy()
    expect(screen.queryByText('Child jobs')).toBeNull()
  })

  it('preserves active improvement decisions while keeping technical hashes in Settings', async () => {
    const candidate = {
      schemaVersion: 1, candidateId: 'ref-1', revision: 1, ownerScope: 'workspace',
      kind: 'tool', target: '', status: 'proposed', patternKey: 'pattern',
      title: 'Улучшить обращение', evidenceCount: 2, conflictCount: 0, confidence: 90,
      contentHash: '1234567890abcdef', policySnapshotHash: 'abcdef1234567890',
      version: 1, errorCode: '', updatedAtMs: 1
    }
    const e: CoreEvent = { ...event('refinement.list', {}), refinementList: { candidates: [candidate], truncated: false, errorCode: '' } }
    render(<OperationsPanel connection="connected" events={[e]} />)
    expect(screen.getByText('Улучшить обращение')).toBeTruthy()
    expect(screen.queryByText(/1234567890ab/)).toBeNull()
    expect(calls.some(call => call.command === 'core.refinementAction')).toBe(false)
    await userEvent.click(screen.getByRole('button', { name: 'Одобрить' }))
    expect(calls.find(call => call.command === 'core.refinementAction')?.payload).toMatchObject({ candidateId: 'ref-1', action: 'approve', expectedVersion: 1 })
  })

  it('позволяет повторить repair-run после recoverable failure без workspace', async () => {
    const repair: RepairStatus = {
      phase: 'failed',
      repairId: 'repair-1',
      workspacePath: 'C:\\repair',
      baseCommit: null,
      branch: 'main',
      taskId: null,
      errorCount: 36,
      repeatedPatterns: 1,
      summary: 'Repair-run не запустился.',
      diffStat: '',
      tests: [],
      commit: null,
      ciState: 'unknown',
      error: 'Выбранный workspace не является исходным репозиторием EvoHime.',
      updatedAtMs: 1
    }
    const openDiagnostics = vi.fn()
    const user = render(
      <OperationsPanel connection="connected" events={[]} repair={repair} onOpenDiagnostics={openDiagnostics} />
    )
    expect(screen.getByText('Исправление ошибок')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Экспорт ошибок' })).toBeNull()
    expect(screen.queryByRole('combobox', { name: 'Провайдер самоисправления' })).toBeNull()
    expect(screen.queryByText('Выбранный workspace не является исходным репозиторием EvoHime.')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Открыть диагностику' }))
    expect(openDiagnostics).toHaveBeenCalledOnce()
    user.unmount()
    render(
      <OperationsPanel mode="diagnostics"
        connection="connected"
        events={[
          event('model.catalog', { models: ['gpt-4o-mini:free'] }),
          event('model.config', { model: 'gpt-4o-mini:free' })
        ]}
        repair={repair}
      />
    )

    const providerPicker = await screen.findByRole('combobox', { name: 'Провайдер самоисправления' })
    expect((providerPicker as HTMLSelectElement).value).toBe('codex_cli')
    expect(providerPicker.querySelectorAll('option')).toHaveLength(1)
    expect((providerPicker as HTMLSelectElement).disabled).toBe(true)

    const exportButton = await screen.findByRole('button', { name: 'Экспорт ошибок' })
    await userEvent.click(exportButton)
    expect(calls.find((call) => call.command === 'trace.export')?.payload).toMatchObject({
      kind: 'repair', content: expect.stringContaining('Pending candidates: 36')
    })
    expect(formatRepairErrors(repair, '2026-12-16T12:00:00Z')).not.toContain('C:\\repair')
    const archive = await screen.findByRole('button', { name: 'Архивировать очередь' })
    await userEvent.click(archive)
    expect(calls.some((call) => call.command === 'repair.archive')).toBe(false)
    await userEvent.click(await screen.findByRole('button', { name: 'Отмена' }))

    const button = await screen.findByRole('button', { name: 'Повторить' })
    await userEvent.click(button)

    expect(calls.find((call) => call.command === 'repair.start')?.payload).toEqual({
      workspacePath: '',
      provider: 'codex_cli',
      model: 'gpt-5.6-sol'
    })
  })

  it('asks Core for the pending queue and conflicts once the workspace is known', async () => {
    render(<OperationsPanel connection="connected" events={[]} />)
    await waitFor(() => {
      expect(calls.map((call) => call.command)).toContain('core.listMemoryPending')
    })
    const request = calls.find((call) => call.command === 'core.listMemoryPending')?.payload
    expect(request).toMatchObject({ scopeKind: 'project', workspacePath: 'G:/github/EvoHime' })
    expect(calls.map((call) => call.command)).toContain('core.getMemoryConflicts')
  })

  it('shows pending decisions without technical counters and confirms a selected candidate with an approval token', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.pending', {
            records: [metadata('cand-1')],
            counts: { pending_confirmation: 1, confirmed: 4, expired: 2 }
          })
        ]}
      />
    )
    expect(await screen.findByText(/Записи для подтверждения: 1/)).toBeTruthy()
    expect(screen.queryByText(/4 активных · 2 истекло/)).toBeNull()

    await userEvent.click(screen.getByRole('checkbox', { name: 'предпочтение' }))
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить выбранные' }))

    const confirm = calls.find((call) => call.command === 'core.confirmMemory')
    expect(confirm).toBeTruthy()
    const payload = confirm?.payload as { ids: string[]; approvalId: string; idempotencyKey: string }
    expect(payload.ids).toEqual(['cand-1'])
    expect(payload.approvalId.length).toBeGreaterThan(0)
    expect(payload.idempotencyKey.length).toBeGreaterThan(0)
  })

  it('берёт счётчики из самого нового memory.pending, а не из самого старого в буфере', async () => {
    // App.tsx кладёт новое событие в начало events, так что первое
    // совпадение — самое свежее. Раньше latest() брал .filter().at(-1) —
    // самое старое ещё не вытесненное совпадение — и на длинной сессии с
    // несколькими memory.pending показывал протухшие счётчики.
    render(
      <OperationsPanel mode="diagnostics"
        connection="connected"
        events={[
          event('memory.pending', {
            records: [metadata('cand-fresh')],
            counts: { pending_confirmation: 3, confirmed: 9, expired: 1 }
          }),
          event('memory.pending', {
            records: [metadata('cand-stale')],
            counts: { pending_confirmation: 1, confirmed: 4, expired: 2 }
          })
        ]}
      />
    )
    expect(await screen.findByText('ждут решения')).toBeTruthy()
    expect(screen.getByText('3')).toBeTruthy()
    expect(screen.getByText(/9 активных · 1 истекло/)).toBeTruthy()
  })

  it('показывает bounded extraction lifecycle diagnostics без текста памяти', () => {
    render(
      <OperationsPanel mode="diagnostics"
        connection="connected"
        events={[
          event('memory.extraction', {
            MemoryExtractionDiagnostic: {
              task_id: 'task-1',
              source_id: 'sha256:abcd',
              origin: 'dialog',
              stage: 'finalization',
              status: 'deferred',
              reason_code: 'lease_busy',
              backlog: 2,
              conflict_count: 1,
              suppressed_reentry_count: 0,
              prompt: 'private prompt',
              statement: 'private memory body'
            }
          }),
          event('memory.extraction', {
            MemoryExtractionDiagnostic: {
              task_id: 'task-old',
              source_id: 'sha256:old',
              origin: 'dialog',
              stage: 'extractor',
              status: 'skipped',
              reason_code: 'memory_extraction_reentrant',
              backlog: 0,
              conflict_count: 0,
              suppressed_reentry_count: 1
            }
          }),
          event('memory.extraction', {
            MemoryExtractionDiagnostic: {
              task_id: 'task-failed',
              source_id: 'sha256:failed',
              origin: 'ambient',
              stage: 'extractor',
              status: 'failed',
              reason_code: 'extractor_unavailable',
              backlog: 0,
              conflict_count: 0,
              suppressed_reentry_count: 0
            }
          })
        ]}
      />
    )

    expect(screen.getByText('отложено')).toBeTruthy()
    expect(screen.getByText('2 в очереди восстановления · 1 конфликтов в последнем проходе · 1 подавлено как повторный запуск')).toBeTruthy()
    expect(screen.getByText('Последний сбой: extractor_unavailable · extractor')).toBeTruthy()
    expect(screen.queryByText('private prompt')).toBeNull()
    expect(screen.queryByText('private memory body')).toBeNull()
  })

  it('fails closed when a memory extraction event has an unknown major payload', () => {
    render(
      <OperationsPanel mode="diagnostics"
        connection="connected"
        events={[event('memory.extraction', {
          MemoryExtractionDiagnostic: {
            origin: 'dialog',
            stage: 'future_stage',
            status: 'committed',
            backlog: 0,
            conflict_count: 0,
            suppressed_reentry_count: 0
          }
        })]}
      />
    )

    expect(screen.getByText('состояние ещё не получено')).toBeTruthy()
    expect(screen.queryByText('зафиксировано')).toBeNull()
  })

  it('не объявляет Наблюдение исправным во время переподключения Core', () => {
    render(
      <OperationsPanel mode="diagnostics"
        connection="reconnecting"
        events={[event('runtime.schedule_completed', {}), event('runtime.schedule_failed', {})]}
      />
    )

    expect(screen.getByText('состояние цикла не подтверждено')).toBeTruthy()
    expect(screen.getAllByText('Core недоступен — ожидается актуальная проекция').length).toBeGreaterThan(0)
    expect(screen.queryByText('ошибок не обнаружено')).toBeNull()
  })

  it('never renders a body and marks sensitive candidates as hidden', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.pending', {
            records: [metadata('cand-2', { privacy_class: 'sensitive' })],
            counts: { pending_confirmation: 1 }
          })
        ]}
      />
    )
    expect(await screen.findByText(/содержимое скрыто/)).toBeTruthy()
    // The panel only ever receives metadata, so nothing statement-shaped can
    // appear even for a normal-privacy record.
    expect(screen.queryByText(/statement/i)).toBeNull()
  })

  it('edits a candidate without confirming it', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.pending', { records: [metadata('cand-3')], counts: { pending_confirmation: 1 } })
        ]}
      />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Изменить' }))
    await userEvent.type(screen.getByLabelText('Новая формулировка'), 'уточнённая формулировка')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить правку' }))

    const revise = calls.find((call) => call.command === 'core.reviseMemoryCandidate')
    expect(revise?.payload).toMatchObject({
      id: 'cand-3',
      statement: 'уточнённая формулировка',
      sessionOnly: false
    })
    // Editing must not smuggle in a confirmation.
    expect(calls.some((call) => call.command === 'core.confirmMemory')).toBe(false)
  })

  it('keeps a candidate for this session only, with a session id', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.pending', { records: [metadata('cand-4')], counts: { pending_confirmation: 1 } })
        ]}
      />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Только на эту сессию' }))
    const revise = calls.find((call) => call.command === 'core.reviseMemoryCandidate')
    const payload = revise?.payload as { sessionOnly: boolean; sessionId: string }
    expect(payload.sessionOnly).toBe(true)
    expect(payload.sessionId.length).toBeGreaterThan(0)
  })

  it('marks an ambient candidate as heard and says the speaker is unverified', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.pending', {
            records: [metadata('cand-5', { source_trust: 'ambient', validation_status: 'unknown' })],
            counts: { pending_confirmation: 1 }
          })
        ]}
      />
    )
    expect(await screen.findByText('услышано')).toBeTruthy()
    expect(screen.getByText(/говорящий не подтверждён/)).toBeTruthy()
  })

  it('filters the queue by source without confirming anything hidden', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.pending', {
            records: [
              metadata('cand-dialog'),
              metadata('cand-ambient', { source_trust: 'ambient', kind: 'entity' })
            ],
            counts: { pending_confirmation: 2 }
          })
        ]}
      />
    )
    // Выбираем услышанного кандидата, затем прячем его фильтром: скрытая
    // строка не должна уехать в подтверждение вместе с видимыми.
    await userEvent.click(await screen.findByRole('checkbox', { name: 'факт' }))
    await userEvent.selectOptions(screen.getByLabelText('Источник'), 'dialog')
    expect(screen.queryByRole('checkbox', { name: 'факт' })).toBeNull()
    expect(screen.getByRole('checkbox', { name: 'предпочтение' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Сохранить выбранные' })).toHaveProperty(
      'disabled',
      true
    )

    await userEvent.selectOptions(screen.getByLabelText('Источник'), 'ambient')
    expect(screen.queryByRole('checkbox', { name: 'предпочтение' })).toBeNull()
    expect(screen.getByRole('checkbox', { name: 'факт' })).toBeTruthy()
  })

  it('resolves a conflict only through an explicit supersede', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          event('memory.conflicts', {
            conflicts: [
              {
                pending: metadata('new-1'),
                active: metadata('old-1', { confirmation_state: 'confirmed' }),
                conflict_key: 'preference|язык интерфейса|project',
                supersession_chain: ['old-1']
              }
            ]
          })
        ]}
      />
    )
    expect(await screen.findByRole('heading', { name: 'Конфликты памяти' })).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Заменить новой записью' }))
    const supersede = calls.find((call) => call.command === 'core.supersedeMemory')
    expect(supersede?.payload).toMatchObject({
      oldId: 'old-1',
      newId: 'new-1',
      reason: 'user_choice'
    })
  })

  /**
   * Карточка приходит отдельным списком, а не подмешивается в `memory.pending`:
   * это разные очереди с разными решениями.
   */
  it('shows a heard proposal as a card with the ceiling spelled out', async () => {
    render(<OperationsPanel connection="connected" events={[proposalList([proposal('p-1')])]} />)
    await waitFor(() => {
      expect(screen.getByText('Напомнить купить хлеб')).toBeTruthy()
    })
    expect(screen.getByText(/не больше 3 в час и 10 в сутки/)).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Напомнить' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Больше не предлагать такое' })).toBeTruthy()
  })

  /**
   * Повтор не плодит карточки: одна строка со счётчиком, а не две одинаковые.
   */
  it('renders a repeated proposal once, with its counter', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[proposalList([proposal('p-1', { occurrences: 3 })])]}
      />
    )
    await waitFor(() => {
      expect(screen.getByText(/упомянуто 3 раза/)).toBeTruthy()
    })
    expect(screen.getAllByText(/Напомнить купить хлеб/)).toHaveLength(1)
  })

  /**
   * Каждое решение уходит в ядро с ключом идемпотентности: без него двойной
   * клик по карточке породил бы две задачи.
   */
  it('sends every decision with an idempotency key and the mute flag', async () => {
    render(<OperationsPanel connection="connected" events={[proposalList([proposal('p-1')])]} />)
    await waitFor(() => {
      expect(screen.getByRole('button', { name: 'Напомнить' })).toBeTruthy()
    })
    await userEvent.click(screen.getByRole('button', { name: 'Напомнить' }))
    await waitFor(() => {
      expect(calls.some((call) => call.command === 'ambient.resolveProposal')).toBe(true)
    })
    const decision = calls.find((call) => call.command === 'ambient.resolveProposal')
    expect(decision?.payload).toMatchObject({
      proposalId: 'p-1',
      accepted: true,
      mute: false
    })
    expect(
      typeof (decision?.payload as { idempotencyKey?: string }).idempotencyKey === 'string' &&
        (decision?.payload as { idempotencyKey: string }).idempotencyKey.length > 0
    ).toBe(true)
  })

  it('sends the mute flag when the user asks not to be offered this again', async () => {
    render(<OperationsPanel connection="connected" events={[proposalList([proposal('p-1')])]} />)
    await waitFor(() => {
      expect(screen.getByRole('button', { name: 'Больше не предлагать такое' })).toBeTruthy()
    })
    await userEvent.click(screen.getByRole('button', { name: 'Больше не предлагать такое' }))
    await waitFor(() => {
      expect(calls.some((call) => call.command === 'ambient.resolveProposal')).toBe(true)
    })
    expect(calls.find((call) => call.command === 'ambient.resolveProposal')?.payload).toMatchObject({
      accepted: false,
      mute: true
    })
  })

  /** Решённое и просроченное в очереди не висит. */
  it('never shows a resolved or expired proposal as waiting', async () => {
    render(
      <OperationsPanel
        connection="connected"
        events={[
          proposalList([
            proposal('p-accepted', { state: 'accepted' }),
            proposal('p-expired', { state: 'expired', title: 'Старое предложение' })
          ])
        ]}
      />
    )
    await waitFor(() => {
      expect(screen.getByText('Нет полученных запросов')).toBeTruthy()
      expect(screen.queryByRole('heading', { name: 'Предложения по услышанному' })).toBeNull()
    })
    expect(screen.queryByText('Старое предложение')).toBeNull()
  })

  it('показывает глубину child-задачи и отдельный hop 2 в существующем timeline', async () => {
    render(
      <OperationsPanel mode="diagnostics"
        connection="connected"
        events={[
          event('child.workflow', {
            child_task_id: 'run-1:worker',
            role: 'researcher',
            state: 'accepted',
            depth: 1,
            report_status: 'complete',
            report_summary: 'worker result'
          }),
          event('child.workflow', {
            child_task_id: 'run-1:worker:hop2',
            role: 'researcher',
            state: 'accepted',
            depth: 2,
            report_status: 'partial',
            report_summary: 'sub-agent result'
          })
        ]}
      />
    )
    await waitFor(() => {
      expect(screen.getByText(/depth=1/)).toBeTruthy()
    })
    expect(screen.getByText(/depth=2 · hop 2/)).toBeTruthy()
    expect(screen.getByText(/partial/)).toBeTruthy()
    expect(screen.getByText('sub-agent result')).toBeTruthy()
  })

  it('показывает ленивое порождение подагентов и ожидание расширения grant', async () => {
    render(
      <OperationsPanel mode="diagnostics"
        connection="connected"
        events={[
          event('child.workflow', {
            child_task_id: 'run-1:worker',
            role: 'researcher',
            state: 'running',
            depth: 1,
            planned_ceiling: 8,
            spawned_subagents: 3,
            extensions_granted: 0,
            lazy_waiting: 2,
            in_flight_subagents: 0,
            extension_requested: true
          })
        ]}
      />
    )
    await waitFor(() => {
      expect(screen.getByText(/подагенты 3 \/ 8/)).toBeTruthy()
    })
    expect(screen.getByText(/ожиданий 2/)).toBeTruthy()
    expect(screen.getByText(/ожидает решения/)).toBeTruthy()
    expect(screen.getByText(/расширение grant'а запрошено/)).toBeTruthy()
  })
})
