import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

import { collectRunHistory } from '../src/main/diagnostics/run-history'
import { buildSupportBundleFiles, serializeSupportBundle } from '../src/main/diagnostics/support-bundle'

const now = Date.parse('2026-12-26T12:00:00Z')
const day = '2026-12-26'
const line = (event: string, fields: unknown, timestamp_ms = now - 60_000): string =>
  JSON.stringify({ timestamp_ms, device_id: 'private-device-ID', event, fields }) + '\n'

describe('retained diagnostic runs', () => {
  it('exports observed data directly from dated logs, even without any chat store or live Core', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'evohime-run-history-'))
    try {
      await mkdir(join(dir, day))
      await writeFile(join(dir, day, 'model-trace.jsonl'),
        line('diagnostic.run.lifecycle', { task_id: 'private-task-A', state: 'started' }, now - 100_000) +
        line('model.request.finished', { task_id: 'private-task-A', request_id: 'private-request', requested_model: 'my-secret-model', selected_route: 'private-route', usage: { prompt_tokens: 100, completion_tokens: 20, total_tokens: 120, cache_read_input_tokens: 70 }, error_code: null, duration_ms: 42, prompt: 'private-prompt' }) +
        line('tool.started', { task_id: 'private-task-A', tool_name: 'read', arguments: 'C:\\private.txt' }) +
        line('tool.output', { task_id: 'private-task-A', output: 'private-tool-output' }) +
        line('diagnostic.tool_metric', { task_id: 'private-task-A', tool_name: 'read', ok: false, failure_kind: 'not_found', iteration: 2 }) +
        line('routing.attempt_trace', { task_id: 'private-task-A', selected_route: 'private-route', provider: 'literouter', attempts: ['private'] }) +
        line('diagnostic.run.lifecycle', { task_id: 'private-task-A', state: 'partial' }, now - 10_000) +
        line('model.request.finished', { task_id: 'private-task-B', usage: null, error_code: 'provider_rate_limited' }) +
        line('model.request.finished', { task_id: 'old-task', usage: { prompt_tokens: 9999 } }, now - 7_200_000) +
        line('model.request.finished', { task_id: 'private-task-C', error_code: 'unknown-secret', usage: { prompt_tokens: 'private' } }))
      const first = await collectRunHistory(dir, 1, now)
      const second = await collectRunHistory(dir, 1, now)
      expect(second).toEqual(first) // fresh reader, no chat or in-memory state
      expect(first.runs).toHaveLength(3)
      expect(first.runs[0]?.terminal_state).toBe('partial')
      expect(first.runs[0]?.summary).toMatchObject({ provider_requests_observed:1, tool_results_observed:1, tool_failures:1, usage:{prompt_tokens:{observed_requests:1,sum:100},thinking_tokens:{observed_requests:0,sum:null}} })
      const request = first.runs[0]?.rows.find(row => row.kind === 'model_request_finished')
      expect(request).toMatchObject({ duration_ms: 42, outcome: 'success', usage: { prompt_tokens: 100, cache_read_input_tokens: 70, thinking_tokens: null } })
      expect(first.runs[0]?.rows.find(row => row.kind === 'tool_metric')).toMatchObject({outcome:'failure', tool:'read',failure_kind:'not_found'})
      expect(first.runs.filter(run => run.terminal_state === null)).toHaveLength(2)
      expect(JSON.stringify(first)).not.toMatch(/private|secret|old-task|9999|tool_output|arguments|my-secret-model/)
      const files = buildSupportBundleFiles({ snapshot: {}, runtime: {}, events: [], logs: [], runHistory: first })
      expect(files.manifest['included_sections']).toContain('run-history.json')
      expect(serializeSupportBundle(files).subarray(0, 4).readUInt32LE()).toBe(0x04034b50)
      const publicFiles = buildSupportBundleFiles({ snapshot: {}, runtime: {}, events: [], logs: [] })
      expect(publicFiles.manifest['included_sections']).not.toContain('run-history.json')
    } finally { await rm(dir, { recursive: true, force: true }) }
  })

  it('reports bounded tails and incomplete lines without fabricating a terminal result', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'evohime-run-tail-'))
    try {
      await mkdir(join(dir, day))
      await writeFile(join(dir, day, 'model-trace.8.jsonl'), 'x'.repeat(600 * 1024) + '\n' +
        line('model.request.finished', { task_id: 'task-1', usage: null, error_code: null }) + '{"incomplete"')
      const report = await collectRunHistory(dir, 1, now)
      expect(report.coverage).toMatchObject({ files_read: 1, truncated_segments: 1, malformed_lines: 1 })
      expect(report.runs[0]?.terminal_state).toBeNull()
      expect(report.runs[0]?.rows[0]?.usage?.prompt_tokens).toBeNull()
    } finally { await rm(dir, { recursive: true, force: true }) }
  })
})
