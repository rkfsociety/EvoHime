import { mkdtempSync, mkdirSync, rmSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'

import { ensurePrivateNativeChatContext, privateNativeChatContextMatches, privateNativeChatContextPath } from '../src/main/native-chat-context'

const roots: string[] = []
const chatId = '11111111-1111-4111-8111-111111111111'
function newRoot(): string {
  const root = mkdtempSync(join(tmpdir(), 'evohime-native-chat-context-'))
  roots.push(root)
  return root
}
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }) })

describe('private native ordinary-chat context', () => {
  it('reconstructs a stable context only for its owning ordinary chat ID', () => {
    const root = newRoot()
    const context = ensurePrivateNativeChatContext(chatId, root)
    expect(context).toBe(privateNativeChatContextPath(chatId, root))
    expect(privateNativeChatContextMatches(chatId, context!, root)).toBe(true)
    expect(privateNativeChatContextMatches('22222222-2222-4222-8222-222222222222', context!, root)).toBe(false)
    expect(privateNativeChatContextPath('../../project', root)).toBeNull()
  })

  it('accepts the Core verbatim disk spelling and rejects other names', () => {
    const root = newRoot()
    const context = ensurePrivateNativeChatContext(chatId, root)!
    expect(privateNativeChatContextMatches(chatId, context + '-other', root)).toBe(false)
    if (process.platform === 'win32') {
      expect(privateNativeChatContextMatches(chatId, '\\\\?\\' + context, root)).toBe(true)
    }
  })

  it('does not create a context through a linked data root', () => {
    const root = newRoot()
    const target = join(root, 'outside')
    const link = join(root, 'linked')
    mkdirSync(target)
    symlinkSync(target, link, process.platform === 'win32' ? 'junction' : 'dir')
    expect(ensurePrivateNativeChatContext(chatId, link)).toBeNull()
  })

  it('rejects a directory junction at the private chat leaf and parent', () => {
    const root = newRoot()
    const outside = join(root, 'outside')
    const parent = join(root, 'ordinary-chat-contexts')
    mkdirSync(outside)
    mkdirSync(parent)
    symlinkSync(outside, join(parent, chatId), process.platform === 'win32' ? 'junction' : 'dir')
    expect(ensurePrivateNativeChatContext(chatId, root)).toBeNull()
    expect(privateNativeChatContextMatches(chatId, join(parent, chatId), root)).toBe(false)

    const parentLinkRoot = newRoot()
    const parentLinkTarget = join(parentLinkRoot, 'external-parent')
    mkdirSync(parentLinkTarget)
    symlinkSync(parentLinkTarget, join(parentLinkRoot, 'ordinary-chat-contexts'), process.platform === 'win32' ? 'junction' : 'dir')
    expect(ensurePrivateNativeChatContext(chatId, parentLinkRoot)).toBeNull()
  })
})
