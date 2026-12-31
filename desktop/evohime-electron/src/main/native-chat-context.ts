import { lstatSync, mkdirSync, realpathSync } from 'node:fs'
import { isAbsolute, join, resolve } from 'node:path'
import { dataDirectory } from './paths'
import { normalizePath } from './path-utils'

const CHAT_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

// Core's canonicalize may return a Windows verbatim disk path.
function contextPathKey(path: string): string {
  const plain = process.platform === 'win32' && path.startsWith('\\\\?\\') ? path.slice(4) : path
  const normalized = normalizePath(plain)
  return process.platform === 'win32' ? normalized.toLowerCase() : normalized
}

function plainDirectoryAt(path: string): boolean {
  try {
    const info = lstatSync(path)
    return info.isDirectory() && !info.isSymbolicLink() &&
      contextPathKey(realpathSync(path)) === contextPathKey(path)
  } catch { return false }
}

/** Stable private context root for one project-free ordinary chat. */
export function privateNativeChatContextPath(chatId: string, dataRoot = dataDirectory()): string | null {
  if (!CHAT_ID.test(chatId) || !isAbsolute(dataRoot)) return null
  return resolve(dataRoot, 'ordinary-chat-contexts', chatId)
}

/** Create only beneath an existing plain data directory. Core independently
 * pins the directory chain and verifies the native identity before launch. */
export function ensurePrivateNativeChatContext(chatId: string, dataRoot = dataDirectory()): string | null {
  const expected = privateNativeChatContextPath(chatId, dataRoot)
  if (!expected || !plainDirectoryAt(resolve(dataRoot))) return null
  const parent = join(resolve(dataRoot), 'ordinary-chat-contexts')
  try {
    try { mkdirSync(parent, { mode: 0o700 }) } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EEXIST') return null
    }
    if (!plainDirectoryAt(parent)) return null
    try { mkdirSync(expected, { mode: 0o700 }) } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EEXIST') return null
    }
    return plainDirectoryAt(parent) && plainDirectoryAt(expected) ? expected : null
  } catch { return null }
}

/** Check the derived name and each directory without accepting link aliases. */
export function privateNativeChatContextMatches(chatId: string, path: string, dataRoot = dataDirectory()): boolean {
  const expected = privateNativeChatContextPath(chatId, dataRoot)
  if (!expected || !path) return false
  try {
    return contextPathKey(path) === contextPathKey(expected) &&
      plainDirectoryAt(resolve(dataRoot)) &&
      plainDirectoryAt(join(resolve(dataRoot), 'ordinary-chat-contexts')) &&
      plainDirectoryAt(expected)
  } catch { return false }
}
