import { describe, expect, it } from 'vitest'
import { projectBrowserPreview } from '../src/renderer/src/AgenticBrowserSessionPanel'

describe('scoped browser preview', () => {
  const projection = {
    request_id: 'request-1', status: 'ok', projection_json: {
      owner_scope: 'chat-1', session_id: 'session-1', revision: 5, state: 'ready',
      control_owner: 'agent', url: 'https://example.org/a?token=secret#fragment',
      operation: { preview_jpeg: '/9j/AA==', snapshot: { text: 'page text' } }
    }
  }
  it('rejects another chat or a previous request', () => {
    const payload = JSON.stringify(projection)
    expect(projectBrowserPreview(payload, 'chat-2', 'request-1')).toBeNull()
    expect(projectBrowserPreview(payload, 'chat-1', 'old-request')).toBeNull()
  })
  it('projects only bounded visual data and strips query/fragment', () => {
    const result = projectBrowserPreview(JSON.stringify(projection), 'chat-1', 'request-1')
    expect(result?.url).toBe('https://example.org/a')
    expect(result?.operation).toEqual({ preview_jpeg: '/9j/AA==' })
    expect(JSON.stringify(result)).not.toContain('secret')
    expect(JSON.stringify(result)).not.toContain('page text')
  })
  it('rejects injected data URLs and invalid image encoding', () => {
    const result = projectBrowserPreview(JSON.stringify({
      ...projection,
      projection_json: { ...projection.projection_json, url: 'javascript:alert(1)', operation: { preview_jpeg: 'data:image/svg+xml,<svg>' } }
    }), 'chat-1', 'request-1')
    expect(result?.url).toBeUndefined()
    expect(result?.operation).toBeUndefined()
  })
})
