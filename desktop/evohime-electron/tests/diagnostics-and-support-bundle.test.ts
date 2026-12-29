import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { describe, expect, it } from 'vitest'
import { unzipSync } from 'fflate'

import { buildSupportBundleFiles, claimAutomaticSupportReport, serializeSupportBundle } from '../src/main/diagnostics/support-bundle'

describe('support bundle v2', () => {
  it('pseudonymizes persistent identifiers in public support bundles', () => {
    const device = 'pc-27e7ca8eb1c34865fbf52ee799cad5cb'
    const task = '95e20b75-a193-42d5-a47a-df61eec7d31d'
    const repair = 'e9c63e50-c2b2-40e9-81f9-b01ec681118b'
    const files = buildSupportBundleFiles({
      snapshot: { selectedRun: { run_id: repair } },
      runtime: { activeTaskIds: [task], repairId: repair },
      events: [{ sequenceId: 1, eventType: 'tool.started', payload: JSON.stringify({ taskId: task }) }],
      logs: [JSON.stringify({ device_id: device, fields: { task_id: task, detail: `task ${task}` } })]
    })
    const content = JSON.stringify(files)
    expect(content).not.toContain(device)
    expect(content).not.toContain(task)
    expect(content).not.toContain(repair)
    const runtime = files.runtime as { activeTaskIds: string[] }
    expect(runtime.activeTaskIds[0]).toMatch(/^\[ID:\d+\]$/)
    expect(files.events).toContain(runtime.activeTaskIds[0])
    expect(files.logs).toContain(runtime.activeTaskIds[0])
    expect(files.redactionReport.blocked_sections).toContain('persistent_identifiers')
  })

  it('contains bounded sections, issue draft and redaction metadata in a ZIP', () => {
    const files = buildSupportBundleFiles({
      snapshot: { schema_version: 2, health: [{ id: 'storage', status: 'PASS' }], api_key: 'ghp_should-not-leak' },
      runtime: { platform: 'win32', path: 'C:\\Users\\roman\\repo' },
      events: [{ sequenceId: 1, eventType: 'task.failed', payload: JSON.stringify({ token: 'ghp_should-not-leak' }) }],
      logs: ['safe diagnostic']
    })
    const archive = serializeSupportBundle(files)
    expect(archive.subarray(0, 4).toString('hex')).toBe('504b0304')
    const entries = unzipSync(archive)
    expect(Object.keys(entries).sort()).toEqual([
      'errors.jsonl',
      'events.jsonl',
      'health.json',
      'issue-draft.md',
      'logs.txt',
      'manifest.json',
      'redaction-report.json',
      'runtime.json'
    ])
    // Scan actual ZIP entries after decompression, including the manifest.
    // A plaintext search of compressed bytes can miss a leaked credential.
    for (const [name, bytes] of Object.entries(entries)) {
      expect(Buffer.from(bytes).toString('utf8'), name).not.toContain('ghp_should-not-leak')
    }

    const readEntry = (name: string): string => {
      const bytes = entries[name]
      if (!bytes) throw new Error(`Missing support bundle entry: ${name}`)
      return Buffer.from(bytes).toString('utf8')
    }
    const manifest = JSON.parse(readEntry('manifest.json')) as {
      schema: string
      included_sections: string[]
      file_hashes: Record<string, string>
    }
    expect(manifest.schema).toBe('evohime-support-bundle-v2')
    expect(JSON.parse(readEntry('redaction-report.json'))).toMatchObject({ raw_values_included: false })
    expect(readEntry('issue-draft.md')).toContain('### Problem')

    // Every non-manifest entry must be listed and hashed exactly once.
    // Iterate actual required entries, not a possibly empty manifest map.
    const expectedNames = Object.keys(entries).filter((name) => name !== 'manifest.json').sort()
    expect(manifest.included_sections.slice().sort()).toEqual(expectedNames)
    expect(Object.keys(manifest.file_hashes).sort()).toEqual(expectedNames)
    for (const name of expectedNames) {
      const bytes = entries[name]
      if (!bytes) throw new Error(`Missing support bundle entry: ${name}`)
      expect(manifest.file_hashes[name], name).toBe(createHash('sha256').update(bytes).digest('hex'))
    }
  })

  it('drops opaque conversation bytes and nested tool output while retaining numeric metrics', () => {
    const secret = 'private customer data'
    const bytes = Array.from(Buffer.from(JSON.stringify({ content: secret })))
    const files = buildSupportBundleFiles({snapshot: {}, runtime: {}, logs: [JSON.stringify({event:'safe.event', message:secret, fields:{output:secret, duration_ms:19}})], events: [
      {sequenceId:1,eventType:'conversation.event',payload:JSON.stringify({kind:'assistant_message_delta', payload_json:bytes,task_id:'task-a'})},
      {sequenceId:2,eventType:'tool.output',payload:JSON.stringify({ToolOutput:{output:secret, tool_name:'read', task_id:'task-a'}})},
      {sequenceId:3,eventType:'model.trace',payload:JSON.stringify({ModelTrace:{input_tokens:1234,output_tokens:42,model:'deepseek/deepseek-chat',task_id:'task-a', content:secret}})}
    ]})
    expect(files.events).not.toContain('payload_json')
    expect(files.events).not.toContain(secret)
    expect(files.logs).not.toContain(secret)
    expect(files.events).toContain('"input_tokens":1234')
    expect(files.events).toContain('"output_tokens":42')
    expect(files.events).toContain('"tool_name":"read"')
    expect(files.events).toContain('deepseek/deepseek-chat')
    expect(files.logs).toContain('"duration_ms":19')
  })

  it('fails closed when a final archive still contains a credential', () => {
    const files = buildSupportBundleFiles({ snapshot: {}, runtime: {}, events: [], logs: [] })
    expect(() => serializeSupportBundle({ ...files, issueDraft: 'bearer leaked-value' })).toThrow('final redaction scan')
    expect(() => serializeSupportBundle({ ...files, events: JSON.stringify({payload_json:[1, 2, 3]}) })).toThrow('final redaction scan')
  })

  it('does not include prompts or URLs from structured and malformed event payloads', () => {
    const files = buildSupportBundleFiles({
      snapshot: {},
      runtime: {},
      events: [
        { sequenceId: 1, eventType: 'task.failed', payload: JSON.stringify({ prompt: 'private context', error: 'https://example.test/path' }) },
        { sequenceId: 2, eventType: 'task.failed', payload: 'raw prompt https://example.test/raw' }
      ],
      logs: []
    })

    expect(files.events).not.toContain('private context')
    expect(files.events).not.toContain('example.test')
    expect(files.errors).not.toContain('private context')
    expect(files.errors).not.toContain('example.test')
  })

  it('reads bounded log files and preserves the safe Ollama fallback marker', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-support-logs-'))
    const log = join(directory, 'shell.jsonl')
    try {
      writeFileSync(log, JSON.stringify({
        event: 'shell.ollama_download_fallback',
        error_code: 'client_blocked',
        source: 'electron_transport',
        operation: 'ollama.download',
        url: 'https://ollama.com/download/OllamaSetup.exe',
        prompt: 'private context',
        token: 'ghp_should-not-leak'
      }) + '\n', 'utf8')

      const files = buildSupportBundleFiles({ snapshot: {}, runtime: {}, events: [], logs: [log] })

      expect(files.logs).toContain('shell.ollama_download_fallback')
      expect(files.logs).toContain('client_blocked')
      expect(files.logs).toContain('ollama.download')
      expect(files.redactionReport).toMatchObject({
        observed_markers: { shell_ollama_download_fallback: true }
      })
      expect(files.issueDraft).toContain('Ollama fallback event observed: yes.')
      expect(files.logs).not.toContain('ollama.com')
      expect(files.logs).not.toContain('private context')
      expect(files.logs).not.toContain('ghp_should-not-leak')
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('projects task failures without retaining the raw error field', () => {
    const files = buildSupportBundleFiles({
      snapshot: {},
      runtime: {},
      events: [{
        sequenceId: 3,
        eventType: 'task.failed',
        payload: JSON.stringify({
          error: 'net::ERR_BLOCKED_BY_CLIENT https://provider.test?token=secret',
          prompt: 'private context',
          operation: 'browser.navigate'
        })
      }],
      logs: []
    })

    expect(files.events).toContain('"error_code":"task_failed"')
    expect(files.events).toContain('"source":"core"')
    expect(files.events).toContain('"operation":"browser.navigate"')
    expect(files.events).not.toContain('provider.test')
    expect(files.events).not.toContain('private context')
    expect(files.events).not.toContain('"error"')
    expect(files.redactionReport).toMatchObject({
      observed_markers: { shell_ollama_download_fallback: false }
    })
  })

  it('does not treat a marker-like log field as a fallback event', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-support-marker-'))
    const log = join(directory, 'shell.jsonl')
    try {
      writeFileSync(log, JSON.stringify({ message: 'shell.ollama_download_fallback' }) + '\n', 'utf8')
      const files = buildSupportBundleFiles({ snapshot: {}, runtime: {}, events: [], logs: [log] })
      expect(files.redactionReport).toMatchObject({
        observed_markers: { shell_ollama_download_fallback: false }
      })
      expect(files.issueDraft).toContain('Ollama fallback event observed: no.')
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('reserves log lines for every source instead of letting shell logs evict Core logs', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-support-log-sources-'))
    const paths = ['shell', 'core', 'supervisor'].map((name) => join(directory, `${name}.jsonl`))
    try {
      for (const [index, path] of paths.entries()) {
        writeFileSync(path, Array.from({ length: 100 }, (_, line) => JSON.stringify({ stream: path, line: index * 100 + line })).join('\n') + '\n', 'utf8')
      }
      const files = buildSupportBundleFiles({ snapshot: {}, runtime: {}, events: [], logs: paths })
      expect(files.logs).toContain('"line":99')
      expect(files.logs).toContain('"line":199')
      expect(files.logs).toContain('"line":299')
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('claims only live task failures and deduplicates each task id', () => {
    const claimed = new Set<string>()
    const failure = { eventType: 'task.failed', taskId: 'task-1' }

    expect(claimAutomaticSupportReport(failure, false, claimed)).toBe(false)
    expect(claimAutomaticSupportReport(failure, true, claimed)).toBe(true)
    expect(claimAutomaticSupportReport(failure, true, claimed)).toBe(false)
    expect(claimAutomaticSupportReport({ eventType: 'task.failed', taskId: 'task-2' }, true, claimed)).toBe(true)
    expect(claimed).toEqual(new Set(['task-1', 'task-2']))
  })

  it('skips automatic support reports for provider, permission, and user-side failures', () => {
    const claimed = new Set<string>()

    expect(claimAutomaticSupportReport({
      eventType: 'task.failed',
      taskId: 'task-provider-code',
      payload: JSON.stringify({ error_code: 'provider_unavailable' })
    }, true, claimed)).toBe(false)

    expect(claimAutomaticSupportReport({
      eventType: 'task.failed',
      taskId: 'task-permission',
      payload: JSON.stringify({ error_code: 'permission_denied' })
    }, true, claimed)).toBe(false)

    expect(claimAutomaticSupportReport({
      eventType: 'task.failed',
      taskId: 'task-cancelled',
      payload: JSON.stringify({ error_code: 'cancelled' })
    }, true, claimed)).toBe(false)

    expect(claimAutomaticSupportReport({
      eventType: 'task.failed',
      taskId: 'task-routing-unavailable',
      payload: JSON.stringify({ error_code: 'task_failed' })
    }, true, claimed, [
      {
        eventType: 'routing.terminal',
        taskId: 'task-routing-unavailable',
        payload: JSON.stringify({ terminal_status: 'both_routes_unavailable', reason_code: 'provider_unavailable' })
      }
    ])).toBe(false)

    expect(claimAutomaticSupportReport({
      eventType: 'task.failed',
      taskId: 'task-routing-internal',
      payload: JSON.stringify({ error_code: 'task_failed' })
    }, true, claimed, [
      {
        eventType: 'routing.terminal',
        taskId: 'task-routing-internal',
        payload: JSON.stringify({ terminal_status: 'internal_error', reason_code: 'internal_error' })
      }
    ])).toBe(true)

    expect(claimed).toEqual(new Set(['task-routing-internal']))
  })
})
