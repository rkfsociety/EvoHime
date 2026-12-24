import { describe, expect, it } from 'vitest'
import { isPublicBrowserIp, publicBrowserUrl } from '../src/main/browser-network-policy'

describe('isolated browser egress', () => {
  it.each(['0.0.0.0', '10.0.0.1', '127.1.0.1', '100.64.0.1', '169.254.169.254',
    '172.31.0.1', '192.168.0.1', '198.18.0.1', '203.0.113.1', '224.0.0.1', '::1',
    '::ffff:127.0.0.1', 'fe80::1'])('denies non-public endpoint %s', ip => {
    expect(isPublicBrowserIp(ip)).toBe(false)
  })
  it.each(['http://127.1', 'http://0x7f000001', 'https://localhost.',
    'https://x.local', 'http://metadata.google.internal', 'https://[::ffff:127.0.0.1]',
    'https://example.com:4443', 'https://user:pass@example.com', 'file:///C:/Windows/',
    'javascript:alert(1)'])('denies unsafe URL %s', url => {
    expect(() => publicBrowserUrl(url)).toThrow()
  })
  it('accepts public HTTP(S) addresses on their default ports', () => {
    expect(isPublicBrowserIp('8.8.8.8')).toBe(true)
    expect(publicBrowserUrl('https://example.com:443/a').hostname).toBe('example.com')
  })
})
