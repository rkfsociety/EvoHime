// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createWindowSnapshotAttestor } from '../src/renderer/src/window-snapshot-attestor'

beforeEach(() => {
  vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible')
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    callback(0)
    return 1
  })
  document.body.innerHTML = ''
})

afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
  document.head.querySelectorAll('[data-eva-snapshot-style]').forEach(node => node.remove())
  document.documentElement.removeAttribute('data-eva-snapshot-redacting')
})

describe('window snapshot secret-redaction shield', () => {
  it('activates CSS shield, masks secrets in inputs and text nodes non-destructively, and cleans up on dispose', async () => {
    document.body.innerHTML = `
      <input id="pw" type="password" value="super-secret-password" />
      <input id="plain-key" type="text" value="sk-1234567890abcdef123456" />
      <input id="normal" type="text" value="hello world" />
      <dialog open>
        <code class="local-assistant-fingerprint">aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</code>
        <p id="secret-text">Token: lr_1234567890abcdef123456</p>
      </dialog>
    `
    const attestor = createWindowSnapshotAttestor()
    const result = await attestor.attest()
    expect(result).toMatchObject({
      kind: 'app_window',
      navigationOperationId: null,
      viewGeneration: null,
      rect: null
    })
    expect(document.documentElement.getAttribute('data-eva-snapshot-redacting')).toBe('true')
    expect(document.head.querySelector('[data-eva-snapshot-style="true"]')).not.toBeNull()
    const styleText = document.head.querySelector('[data-eva-snapshot-style="true"]')?.textContent ?? ''
    expect(styleText).toContain('input[type="password"]')
    expect(styleText).toContain('.local-assistant-fingerprint')
    expect(styleText).toContain('[data-eva-snapshot-redact]')
    // Non-password input holding an API key is temporarily redacted without mutating value.
    const plainKey = document.getElementById('plain-key') as HTMLInputElement
    expect(plainKey.getAttribute('data-eva-snapshot-redact-temp')).toBe('true')
    expect(plainKey.value).toBe('sk-1234567890abcdef123456')
    const normal = document.getElementById('normal') as HTMLInputElement
    expect(normal.hasAttribute('data-eva-snapshot-redact-temp')).toBe(false)
    // Text node secret inside an open <dialog> is redacted (either overlay or parent mark in jsdom).
    const secretText = document.getElementById('secret-text')!
    const redactedInDialog = secretText.getAttribute('data-eva-snapshot-redact-temp') === 'true'
      || document.querySelectorAll('[data-eva-snapshot-shield="true"]').length > 0
    expect(redactedInDialog).toBe(true)

    attestor.dispose()
    expect(document.documentElement.hasAttribute('data-eva-snapshot-redacting')).toBe(false)
    expect(document.head.querySelector('[data-eva-snapshot-style="true"]')).toBeNull()
    expect(plainKey.hasAttribute('data-eva-snapshot-redact-temp')).toBe(false)
    expect(document.querySelectorAll('[data-eva-snapshot-shield="true"]')).toHaveLength(0)
  })

  it('fails closed when the document is hidden', async () => {
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    const attestor = createWindowSnapshotAttestor()
    expect(await attestor.attest()).toBeNull()
    expect(document.documentElement.hasAttribute('data-eva-snapshot-redacting')).toBe(false)
    attestor.dispose()
  })
})
