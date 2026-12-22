import type { ConversationEventProjection, CoreEvent } from '@shared/api'

export type ContextSampleSource = 'actual' | 'estimated'

export interface ContextCategorySource {
  readonly source: string
  readonly tokens: number
  readonly items: number
}

export interface ContextCategory {
  readonly key: string
  readonly tokens: number
  readonly items: number
  readonly sources: readonly ContextCategorySource[]
}

export interface ContextCompression {
  readonly summaryId: string
  readonly sourceCount: number
  readonly ratioPermille: number
  readonly fallback: boolean
}

export interface ContextSnapshot {
  readonly taskId: string | null
  readonly sequence: number
  readonly iteration: number | null
  readonly model: string | null
  readonly usedTokens: number | null
  readonly estimatedTokens: number | null
  readonly limitTokens: number | null
  readonly percent: number | null
  readonly cacheTokens: number | null
  readonly cachePercent: number | null
  readonly source: ContextSampleSource
  readonly categories: readonly ContextCategory[]
  readonly compression: readonly ContextCompression[]
  readonly ladderLevels: readonly string[]
  readonly toolCount: number | null
  readonly schemaTokens: number | null
}

export interface ContextHistorySample {
  readonly key: string
  readonly taskId: string
  readonly sequence: number
  readonly iteration: number | null
  readonly model: string | null
  readonly tokens: number
  readonly limitTokens: number | null
  readonly cachedTokens: number | null
  readonly source: ContextSampleSource
  readonly compressed: boolean
}

export interface HiveAgentContext {
  readonly taskId: string
  readonly parentTaskId: string | null
  readonly role: string
  readonly displayName: string | null
  readonly state: string | null
  readonly calls: number
  readonly inputTokens: number
  readonly outputTokens: number
  readonly cachedTokens: number
  readonly cachePercent: number | null
  readonly latest: ContextSnapshot | null
}

export interface ContextAnalytics {
  readonly taskIds: readonly string[]
  readonly latest: ContextSnapshot | null
  readonly history: readonly ContextHistorySample[]
  readonly agents: readonly HiveAgentContext[]
  readonly totalCalls: number
  readonly totalInputTokens: number
  readonly totalOutputTokens: number
  readonly totalCachedTokens: number
  readonly cachePercent: number | null
}

interface ParsedContextDetails {
  readonly categories: readonly ContextCategory[]
  readonly compression: readonly ContextCompression[]
  readonly ladderLevels: readonly string[]
  readonly limitTokens: number | null
  readonly toolCount: number | null
  readonly schemaTokens: number | null
}

interface ContextEventInput {
  readonly taskId: string
  readonly sequence: number
  readonly iteration: number | null
  readonly model: string | null
  readonly estimatedTokens: number | null
  readonly limitTokens: number | null
  readonly details: ParsedContextDetails
}

interface UsageEventInput {
  readonly taskId: string
  readonly sequence: number
  readonly iteration: number | null
  readonly model: string | null
  readonly inputTokens: number | null
  readonly outputTokens: number | null
  readonly cacheTokens: number | null
}

interface ChildRecord {
  readonly taskId: string
  readonly parentTaskId: string | null
  readonly role: string
  readonly state: string | null
  readonly displayName: string | null
  readonly order: number
}

interface TaskCollection {
  readonly contexts: ContextEventInput[]
  readonly usages: UsageEventInput[]
}

const EMPTY_DETAILS: ParsedContextDetails = {
  categories: [],
  compression: [],
  ladderLevels: [],
  limitTokens: null,
  toolCount: null,
  schemaTokens: null
}

const HISTORY_LIMIT = 32
const CATEGORY_LIMIT = 16

export const CONTEXT_CATEGORY_LABELS: Readonly<Record<string, string>> = {
  files: 'Файлы',
  terminal: 'Терминал',
  reasoning: 'Рассуждения',
  messages: 'Сообщения',
  instructions_tools: 'Инструкции и инструменты',
  memory: 'Память',
  compression: 'Сжатие',
  other_tools: 'Другие инструменты'
}

export const CONTEXT_CATEGORY_ORDER: readonly string[] = [
  'files',
  'terminal',
  'reasoning',
  'messages',
  'instructions_tools',
  'memory',
  'compression',
  'other_tools'
]

export function categoryLabelKey(key: string): string {
  return CONTEXT_CATEGORY_LABELS[key] ?? key
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function parseJsonRecord(payload: string): Record<string, unknown> | null {
  try {
    const value: unknown = JSON.parse(payload)
    return isRecord(value) ? value : null
  } catch {
    return null
  }
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null
}

function unwrapRuntimePayload(value: Record<string, unknown>): Record<string, unknown> {
  let current = value
  for (let depth = 0; depth < 3; depth += 1) {
    const nested =
      current['ModelContext'] ??
      current['ModelTrace'] ??
      current['ChildWorkflowProjection'] ??
      current['projection']
    if (!isRecord(nested)) break
    current = nested
  }
  return current
}

function finiteNonNegative(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : null
}

function readNumber(record: Record<string, unknown> | null, keys: readonly string[]): number | null {
  if (!record) return null
  for (const key of keys) {
    const value = finiteNonNegative(record[key])
    if (value !== null) return value
  }
  return null
}

function readString(record: Record<string, unknown> | null, keys: readonly string[]): string | null {
  if (!record) return null
  for (const key of keys) {
    const value = record[key]
    if (typeof value === 'string' && value.trim().length > 0) return value.trim()
  }
  return null
}

function parseCategoryKey(value: unknown): string {
  if (typeof value !== 'string') return 'other_tools'
  const key = value.trim()
  if (key.length === 0 || key.length > 64 || !/^[a-z0-9_]+$/i.test(key)) return 'other_tools'
  return key
}

function categoryOrder(key: string): number {
  const index = CONTEXT_CATEGORY_ORDER.indexOf(key)
  return index >= 0 ? index : CONTEXT_CATEGORY_ORDER.length
}

function parseContextDetails(raw: unknown): ParsedContextDetails {
  const record = asRecord(raw)
  if (!record) return EMPTY_DETAILS
  const categories: ContextCategory[] = []
  const rawCategories = record['categories']
  if (Array.isArray(rawCategories)) {
    for (const item of rawCategories.slice(0, CATEGORY_LIMIT)) {
      const category = asRecord(item)
      if (!category) continue
      const tokens = readNumber(category, ['tokens']) ?? 0
      const items = readNumber(category, ['items']) ?? 0
      if (tokens <= 0 && items <= 0) continue
      const sources: ContextCategorySource[] = []
      const rawSources = category['sources']
      if (Array.isArray(rawSources)) {
        for (const sourceItem of rawSources.slice(0, 16)) {
          const source = asRecord(sourceItem)
          if (!source) continue
          const sourceName = readString(source, ['source'])
          if (!sourceName) continue
          const sourceTokens = readNumber(source, ['tokens']) ?? 0
          const sourceItems = readNumber(source, ['items']) ?? 0
          if (sourceTokens <= 0 && sourceItems <= 0) continue
          sources.push({ source: sourceName, tokens: sourceTokens, items: sourceItems })
        }
      }
      categories.push({
        key: parseCategoryKey(category['key']),
        tokens,
        items,
        sources
      })
    }
  }
  categories.sort(
    (left, right) => right.tokens - left.tokens || categoryOrder(left.key) - categoryOrder(right.key)
  )

  const compression: ContextCompression[] = []
  const rawCompression = record['compression']
  if (Array.isArray(rawCompression)) {
    for (const item of rawCompression.slice(0, 16)) {
      const entry = asRecord(item)
      if (!entry) continue
      const summaryId = readString(entry, ['summary_id']) ?? 'summary'
      const sourceCount = readNumber(entry, ['source_count']) ?? 0
      let ratioPermille = readNumber(entry, ['compression_ratio_permille'])
      if (ratioPermille === null) {
        const ratio = readNumber(entry, ['compression_ratio'])
        ratioPermille = ratio === null ? 0 : Math.round(ratio * 1000)
      }
      const fallback = entry['fallback'] === true
      if (sourceCount === 0 && ratioPermille === 0) continue
      compression.push({ summaryId, sourceCount, ratioPermille, fallback })
    }
  }

  const ladderLevels: string[] = []
  const rawLadder = record['ladder_levels_applied']
  if (Array.isArray(rawLadder)) {
    for (const item of rawLadder.slice(0, 16)) {
      if (typeof item === 'string' && item.trim().length > 0) ladderLevels.push(item.trim())
    }
  }

  const loadout = asRecord(record['loadout'])
  let toolCount = readNumber(loadout, ['tool_count'])
  if (toolCount === null && loadout && Array.isArray(loadout['tool_ids'])) {
    toolCount = loadout['tool_ids'].length
  }
  return {
    categories,
    compression,
    ladderLevels,
    limitTokens: readNumber(record, ['context_limit_tokens', 'hard_limit_tokens']),
    toolCount,
    schemaTokens: readNumber(loadout, ['schema_tokens'])
  }
}

function parseContextPayload(
  taskId: string,
  sequence: number,
  payload: Record<string, unknown>
): ContextEventInput | null {
  const estimatedTokens = readNumber(payload, ['estimated_tokens'])
  const context = asRecord(payload['context'])
  const details = parseContextDetails(context)
  const limitTokens = readNumber(payload, ['context_limit_tokens']) ?? details.limitTokens
  if (estimatedTokens === null && limitTokens === null && context === null) return null
  return {
    taskId,
    sequence,
    iteration: readNumber(payload, ['iteration']),
    model: readString(payload, ['model']),
    estimatedTokens,
    limitTokens,
    details
  }
}

function parseUsagePayload(
  taskId: string,
  sequence: number,
  payload: Record<string, unknown>
): UsageEventInput | null {
  const inputTokens = readNumber(payload, ['input_tokens'])
  const outputTokens = readNumber(payload, ['output_tokens'])
  const cacheTokens = readNumber(payload, ['cache_tokens', 'cached_input_tokens'])
  if (inputTokens === null && outputTokens === null && cacheTokens === null) return null
  return {
    taskId,
    sequence,
    iteration: readNumber(payload, ['iteration']),
    model: readString(payload, ['model']),
    inputTokens,
    outputTokens,
    cacheTokens
  }
}

function parseChildPayload(
  eventTaskId: string,
  order: number,
  payload: Record<string, unknown>
): ChildRecord | null {
  const childTaskId = readString(payload, ['child_task_id', 'child_id'])
  if (!childTaskId) return null
  return {
    taskId: childTaskId,
    parentTaskId: readString(payload, ['parent_task_id']) ?? (eventTaskId.length > 0 ? eventTaskId : null),
    role: readString(payload, ['role']) ?? 'agent',
    state: readString(payload, ['state', 'status', 'report_status']),
    displayName: readString(payload, ['display_name']),
    order
  }
}

function ensureCollection(
  collections: Map<string, TaskCollection>,
  taskId: string
): TaskCollection {
  const existing = collections.get(taskId)
  if (existing) return existing
  const created: TaskCollection = { contexts: [], usages: [] }
  collections.set(taskId, created)
  return created
}

function mergeChildRecord(children: Map<string, ChildRecord>, next: ChildRecord): void {
  const existing = children.get(next.taskId)
  if (!existing) {
    children.set(next.taskId, next)
    return
  }
  children.set(next.taskId, {
    ...existing,
    ...next,
    parentTaskId: next.parentTaskId ?? existing.parentTaskId,
    state: next.state ?? existing.state,
    role: next.role !== 'agent' ? next.role : existing.role,
    displayName: next.displayName ?? existing.displayName,
    order: Math.min(existing.order, next.order)
  })
}

function collectFromRuntime(
  events: readonly CoreEvent[],
  collections: Map<string, TaskCollection>,
  children: Map<string, ChildRecord>
): void {
  for (const event of events) {
    const raw = parseJsonRecord(event.payload)
    if (!raw) continue
    const payload = unwrapRuntimePayload(raw)
    const taskId = event.taskId || readString(payload, ['task_id']) || ''
    if (event.eventType === 'child.workflow') {
      const child = parseChildPayload(taskId, event.sequenceId, payload)
      if (child) mergeChildRecord(children, child)
      continue
    }
    if (event.eventType === 'model.context' || event.eventType === 'model.usage') {
      const context = parseContextPayload(taskId, event.sequenceId, payload)
      if (context) ensureCollection(collections, taskId).contexts.push(context)
      continue
    }
    if (event.eventType === 'model.trace') {
      const phase = readString(payload, ['phase'])
      if (phase === 'request') continue
      const usage = parseUsagePayload(taskId, event.sequenceId, payload)
      if (usage) ensureCollection(collections, taskId).usages.push(usage)
    }
  }
}

function collectFromConversation(
  events: readonly ConversationEventProjection[],
  collections: Map<string, TaskCollection>,
  children: Map<string, ChildRecord>
): void {
  const traceTasks = new Set<string>()
  for (const event of events) {
    if (event.kind !== 'model_trace') continue
    const payload = asRecord(event.payload)
    if (!payload || readString(payload, ['phase']) === 'request') continue
    traceTasks.add(event.taskId)
  }
  for (const event of events) {
    const payload = asRecord(event.payload)
    if (!payload) continue
    if (event.kind === 'usage_snapshot') {
      const looksLikeContext =
        payload['context'] !== undefined ||
        payload['estimated_tokens'] !== undefined ||
        payload['context_limit_tokens'] !== undefined
      if (looksLikeContext) {
        const context = parseContextPayload(event.taskId, event.sequence, payload)
        if (context) ensureCollection(collections, event.taskId).contexts.push(context)
      } else if (!traceTasks.has(event.taskId)) {
        const usage = parseUsagePayload(event.taskId, event.sequence, payload)
        if (usage) ensureCollection(collections, event.taskId).usages.push(usage)
      }
      continue
    }
    if (event.kind === 'model_trace') {
      const phase = readString(payload, ['phase'])
      if (phase === 'request') continue
      const usage = parseUsagePayload(event.taskId, event.sequence, payload)
      if (usage) ensureCollection(collections, event.taskId).usages.push(usage)
      continue
    }
    if (event.kind === 'child_run_summary') {
      const child = parseChildPayload(event.taskId, event.sequence, payload)
      if (child) mergeChildRecord(children, child)
    }
  }
}

function expandScope(
  initial: readonly string[] | null,
  children: ReadonlyMap<string, ChildRecord>
): ReadonlySet<string> | null {
  if (initial === null) return null
  const scope = new Set(initial)
  let changed = true
  while (changed) {
    changed = false
    for (const child of children.values()) {
      if (scope.has(child.taskId)) continue
      if (child.parentTaskId !== null && scope.has(child.parentTaskId)) {
        scope.add(child.taskId)
        changed = true
      }
    }
  }
  return scope
}

function sortCollections(collections: Map<string, TaskCollection>): void {
  for (const collection of collections.values()) {
    collection.contexts.sort((left, right) => left.sequence - right.sequence)
    collection.usages.sort((left, right) => left.sequence - right.sequence)
  }
}

function mergeTaskCollections(collections: ReadonlyMap<string, TaskCollection>): TaskCollection {
  const merged: TaskCollection = { contexts: [], usages: [] }
  for (const collection of collections.values()) {
    merged.contexts.push(...collection.contexts)
    merged.usages.push(...collection.usages)
  }
  merged.contexts.sort((left, right) => left.sequence - right.sequence)
  merged.usages.sort((left, right) => left.sequence - right.sequence)
  return merged
}

function combineTaskCollections(collections: ReadonlyMap<string, TaskCollection>): {
  readonly latest: ContextSnapshot | null
  readonly history: readonly ContextHistorySample[]
  readonly totalCalls: number
  readonly totalInputTokens: number
  readonly totalOutputTokens: number
  readonly totalCachedTokens: number
  readonly cachePercent: number | null
} {
  const merged = mergeTaskCollections(collections)
  const latest = latestSnapshotFromCollections(merged)
  const history = historyFromCollection(merged)
  let totalCalls = 0
  let totalInputTokens = 0
  let totalOutputTokens = 0
  let totalCachedTokens = 0
  let cacheKnown = merged.usages.length > 0
  if (merged.usages.length > 0) {
    for (const usage of merged.usages) {
      totalCalls += 1
      totalInputTokens += usage.inputTokens ?? 0
      totalOutputTokens += usage.outputTokens ?? 0
      if (usage.cacheTokens === null) cacheKnown = false
      else totalCachedTokens += Math.min(usage.cacheTokens, usage.inputTokens ?? usage.cacheTokens)
    }
  } else {
    totalCalls = merged.contexts.length
  }
  const cachePercent =
    cacheKnown && totalInputTokens > 0 ? clampPercent((totalCachedTokens / totalInputTokens) * 100) : null
  return { latest, history, totalCalls, totalInputTokens, totalOutputTokens, totalCachedTokens, cachePercent }
}

function matchUsage(
  context: ContextEventInput,
  usages: readonly UsageEventInput[]
): UsageEventInput | null {
  if (context.iteration !== null) {
    for (let index = usages.length - 1; index >= 0; index -= 1) {
      const usage = usages[index]
      if (usage && usage.taskId === context.taskId && usage.iteration === context.iteration) return usage
    }
  }
  let fallback: UsageEventInput | null = null
  for (const usage of usages) {
    if (usage.taskId !== context.taskId) continue
    if (usage.sequence <= context.sequence) fallback = usage
  }
  if (fallback) return fallback
  for (let index = usages.length - 1; index >= 0; index -= 1) {
    const usage = usages[index]
    if (usage?.taskId === context.taskId) return usage
  }
  return null
}

function buildSnapshot(context: ContextEventInput, usage: UsageEventInput | null): ContextSnapshot {
  const actualInput = usage?.inputTokens ?? null
  const usedTokens = actualInput ?? context.estimatedTokens
  const limitTokens = context.limitTokens ?? context.details.limitTokens
  const percent =
    usedTokens !== null && limitTokens !== null && limitTokens > 0
      ? Math.min(100, Math.max(0, Math.round((usedTokens / limitTokens) * 100)))
      : null
  const cacheTokens = usage?.cacheTokens ?? null
  const cachePercent =
    cacheTokens !== null && actualInput !== null && actualInput > 0
      ? clampPercent((Math.min(cacheTokens, actualInput) / actualInput) * 100)
      : null
  return {
    taskId: context.taskId,
    sequence: context.sequence,
    iteration: context.iteration,
    model: usage?.model ?? context.model,
    usedTokens,
    estimatedTokens: context.estimatedTokens,
    limitTokens,
    percent,
    cacheTokens,
    cachePercent,
    source: actualInput !== null ? 'actual' : 'estimated',
    categories: context.details.categories,
    compression: context.details.compression,
    ladderLevels: context.details.ladderLevels,
    toolCount: context.details.toolCount,
    schemaTokens: context.details.schemaTokens
  }
}

function latestSnapshotFromCollections(collection: TaskCollection): ContextSnapshot | null {
  const lastContext = collection.contexts.at(-1)
  if (lastContext) {
    return buildSnapshot(lastContext, matchUsage(lastContext, collection.usages))
  }
  const lastUsage = collection.usages.at(-1)
  if (!lastUsage) return null
  const inputTokens = lastUsage.inputTokens
  return {
    taskId: lastUsage.taskId,
    sequence: lastUsage.sequence,
    iteration: lastUsage.iteration,
    model: lastUsage.model,
    usedTokens: inputTokens,
    estimatedTokens: null,
    limitTokens: null,
    percent: null,
    cacheTokens: lastUsage.cacheTokens,
    cachePercent:
      lastUsage.cacheTokens !== null && inputTokens !== null && inputTokens > 0
        ? clampPercent((Math.min(lastUsage.cacheTokens, inputTokens) / inputTokens) * 100)
        : null,
    source: inputTokens !== null ? 'actual' : 'estimated',
    categories: [],
    compression: [],
    ladderLevels: [],
    toolCount: null,
    schemaTokens: null
  }
}

function findContext(
  contexts: readonly ContextEventInput[],
  usage: UsageEventInput
): ContextEventInput | null {
  if (usage.iteration !== null) {
    for (let index = contexts.length - 1; index >= 0; index -= 1) {
      const context = contexts[index]
      if (context && context.taskId === usage.taskId && context.iteration === usage.iteration) return context
    }
  }
  for (let index = contexts.length - 1; index >= 0; index -= 1) {
    const context = contexts[index]
    if (context && context.taskId === usage.taskId && context.sequence <= usage.sequence) return context
  }
  for (let index = contexts.length - 1; index >= 0; index -= 1) {
    const context = contexts[index]
    if (context?.taskId === usage.taskId) return context
  }
  return null
}

function historyFromCollection(collection: TaskCollection): readonly ContextHistorySample[] {
  const samples: ContextHistorySample[] = []
  if (collection.usages.length > 0) {
    for (const usage of collection.usages) {
      const context = findContext(collection.contexts, usage)
      const tokens = usage.inputTokens ?? context?.estimatedTokens ?? null
      if (tokens === null || tokens <= 0) continue
      samples.push({
        key: `${usage.taskId}:${usage.sequence}:${usage.iteration ?? 'u'}`,
        taskId: usage.taskId,
        sequence: usage.sequence,
        iteration: usage.iteration,
        model: usage.model ?? context?.model ?? null,
        tokens,
        limitTokens: context?.limitTokens ?? context?.details.limitTokens ?? null,
        cachedTokens: usage.cacheTokens,
        source: usage.inputTokens !== null ? 'actual' : 'estimated',
        compressed:
          (context?.details.compression.length ?? 0) > 0 ||
          (context?.details.ladderLevels.length ?? 0) > 0
      })
    }
  } else {
    for (const context of collection.contexts) {
      const tokens = context.estimatedTokens
      if (tokens === null || tokens <= 0) continue
      samples.push({
        key: `${context.taskId}:${context.sequence}:${context.iteration ?? 'c'}`,
        taskId: context.taskId,
        sequence: context.sequence,
        iteration: context.iteration,
        model: context.model,
        tokens,
        limitTokens: context.limitTokens ?? context.details.limitTokens,
        cachedTokens: null,
        source: 'estimated',
        compressed: context.details.compression.length > 0 || context.details.ladderLevels.length > 0
      })
    }
  }
  samples.sort((left, right) => left.sequence - right.sequence)
  return samples.slice(-HISTORY_LIMIT)
}

function clampPercent(value: number): number {
  return Math.min(100, Math.max(0, value))
}

function buildAgentContexts(
  children: ReadonlyMap<string, ChildRecord>,
  rootScope: ReadonlySet<string> | null,
  expandedScope: ReadonlySet<string> | null,
  runtimeCollections: ReadonlyMap<string, TaskCollection>,
  conversationCollections: ReadonlyMap<string, TaskCollection>
): readonly HiveAgentContext[] {
  const agents: HiveAgentContext[] = []
  for (const child of children.values()) {
    if (rootScope !== null && rootScope.has(child.taskId)) continue
    if (expandedScope !== null && !expandedScope.has(child.taskId)) continue
    const runtime = runtimeCollections.get(child.taskId) ?? { contexts: [], usages: [] }
    const conversation = conversationCollections.get(child.taskId) ?? { contexts: [], usages: [] }
    const collection =
      runtime.contexts.length + runtime.usages.length > 0 ? runtime : conversation
    if (collection.contexts.length === 0 && collection.usages.length === 0) {
      agents.push({
        taskId: child.taskId,
        parentTaskId: child.parentTaskId,
        role: child.role,
        displayName: child.displayName,
        state: child.state,
        calls: 0,
        inputTokens: 0,
        outputTokens: 0,
        cachedTokens: 0,
        cachePercent: null,
        latest: null
      })
      continue
    }
    const summary = combineTaskCollections(new Map([[child.taskId, collection]]))
    agents.push({
      taskId: child.taskId,
      parentTaskId: child.parentTaskId,
      role: child.role,
      displayName: child.displayName,
      state: child.state,
      calls: summary.totalCalls,
      inputTokens: summary.totalInputTokens,
      outputTokens: summary.totalOutputTokens,
      cachedTokens: summary.totalCachedTokens,
      cachePercent: summary.cachePercent,
      latest: summary.latest
    })
  }
  agents.sort((left, right) => {
    const leftOrder = children.get(left.taskId)?.order ?? 0
    const rightOrder = children.get(right.taskId)?.order ?? 0
    return leftOrder - rightOrder
  })
  return agents
}

/**
 * Builds real-time context analytics from Core events. Conversation events are
 * authoritative for the open chat when present; runtime journal events cover
 * Hive child agents and chats whose conversation log is not loaded yet.
 */
export function buildContextAnalytics(input: {
  readonly events: readonly CoreEvent[]
  readonly conversationEvents?: readonly ConversationEventProjection[]
  /** Chat task ids; `null` means the global event scope without filtering. */
  readonly taskIds: readonly string[] | null
}): ContextAnalytics {
  const conversationEvents = input.conversationEvents ?? []
  const children = new Map<string, ChildRecord>()
  const rawRuntime = new Map<string, TaskCollection>()
  const rawConversation = new Map<string, TaskCollection>()
  collectFromRuntime(input.events, rawRuntime, children)
  collectFromConversation(conversationEvents, rawConversation, children)

  const globalScope = input.taskIds === null
  const rootScope = input.taskIds === null ? null : new Set(input.taskIds)
  const expandedScope = expandScope(input.taskIds, children)
  const childTaskIds = new Set(children.keys())

  const runtimeCollections = new Map<string, TaskCollection>()
  for (const [taskId, collection] of rawRuntime) {
    if (expandedScope === null || expandedScope.has(taskId)) runtimeCollections.set(taskId, collection)
  }
  const conversationCollections = new Map<string, TaskCollection>()
  for (const [taskId, collection] of rawConversation) {
    if (rootScope === null || rootScope.has(taskId)) conversationCollections.set(taskId, collection)
  }
  const rootRuntime = new Map<string, TaskCollection>()
  for (const [taskId, collection] of runtimeCollections) {
    if (globalScope) {
      if (!childTaskIds.has(taskId)) rootRuntime.set(taskId, collection)
    } else if (rootScope !== null && rootScope.has(taskId)) {
      rootRuntime.set(taskId, collection)
    }
  }

  const conversationHasData = [...conversationCollections.values()].some(
    (collection) => collection.contexts.length > 0 || collection.usages.length > 0
  )
  const primaryCollections = conversationHasData ? conversationCollections : rootRuntime
  sortCollections(primaryCollections)
  sortCollections(runtimeCollections)
  sortCollections(conversationCollections)

  const primary = combineTaskCollections(primaryCollections)
  const agents = buildAgentContexts(children, rootScope, expandedScope, runtimeCollections, conversationCollections)

  let totalCalls = primary.totalCalls
  let totalInputTokens = primary.totalInputTokens
  let totalOutputTokens = primary.totalOutputTokens
  let totalCachedTokens = primary.totalCachedTokens
  let cacheKnown = primary.cachePercent !== null || primary.totalCalls === 0
  for (const agent of agents) {
    totalCalls += agent.calls
    totalInputTokens += agent.inputTokens
    totalOutputTokens += agent.outputTokens
    totalCachedTokens += agent.cachedTokens
    if (agent.calls > 0 && agent.cachePercent === null) cacheKnown = false
  }
  if (totalInputTokens === 0) cacheKnown = false
  const cachePercent = cacheKnown ? clampPercent((totalCachedTokens / totalInputTokens) * 100) : null

  return {
    taskIds: expandedScope === null ? [] : [...expandedScope],
    latest: primary.latest ?? agents.find((agent) => agent.latest !== null)?.latest ?? null,
    history: primary.history,
    agents,
    totalCalls,
    totalInputTokens,
    totalOutputTokens,
    totalCachedTokens,
    cachePercent
  }
}

export function formatCompactTokens(value: number, locale: 'ru' | 'en' = 'ru'): string {
  const absolute = Math.abs(value)
  const units: readonly { readonly size: number; readonly suffix: string }[] = [
    { size: 1_000_000_000, suffix: 'B' },
    { size: 1_000_000, suffix: 'M' },
    { size: 1_000, suffix: 'k' }
  ]
  for (const unit of units) {
    if (absolute < unit.size) continue
    const scaled = value / unit.size
    const digits = Math.abs(scaled) >= 100 ? 0 : Math.abs(scaled) >= 10 ? 1 : 2
    const fixed = scaled.toFixed(digits)
    const text = digits > 0 ? fixed.replace(/\.?0+$/, '') : fixed
    return `${text}${unit.suffix}`
  }
  return new Intl.NumberFormat(locale === 'en' ? 'en-US' : 'ru-RU', {
    maximumFractionDigits: 2
  }).format(value)
}

export function formatCachePercent(value: number): string {
  return `${value.toFixed(2)}%`
}
