import { lstat, open } from 'node:fs/promises'
import { join } from 'node:path'

export interface UpdaterApplyBlock {
  readonly message: string
  readonly detail: string
}

export const WAITING_FOR_SHELL_FILE = 'Проверяю, что EvoHime закрыта…'
export const SHELL_FILE_IN_USE = 'Файл EvoHime.exe ещё используется. Если Ева запущена, закройте её обычным способом (в том числе из трея), затем нажмите «Повторить».'
export const SHELL_FILE_ACCESS_DENIED = 'Нет доступа к EvoHime.exe. Если Ева запущена, закройте её обычным способом, затем нажмите «Повторить».'
export const SHELL_FILE_CHECK_CANCELLED = 'Проверка обновления отменена.'
export const SHELL_FILE_UNAVAILABLE = 'Не удалось проверить доступ к EvoHime.exe. Применение обновления не началось; повторите попытку.'

const SHELL_ACCESS_ATTEMPTS = 40
const SHELL_ACCESS_RETRY_MS = 250

type ShellAccess = 'ready' | 'missing' | 'sharing' | 'denied' | 'unavailable'

/** Only classify what the filesystem reported; a sharing violation does not identify its owner. */
export function classifyShellAccessError(error: unknown): ShellAccess {
  const code = error !== null && typeof error === 'object' && 'code' in error ? error.code : undefined
  switch (code) {
    case 'ENOENT': return 'missing'
    case 'EBUSY':
    case 'ETXTBSY': return 'sharing'
    case 'EACCES':
    case 'EPERM': return 'denied'
    default: return 'unavailable'
  }
}

async function probeExistingShell(path: string): Promise<ShellAccess> {
  try {
    // Match the native updater's regular-file boundary. A symlink or
    // other special object is not the installed shell and must not be opened.
    const entry = await lstat(path)
    if (!entry.isFile() || entry.isSymbolicLink()) return 'unavailable'
    // r+ requires write access to an existing file but never creates,
    // truncates or writes it. Closing immediately is the entire probe.
    const handle = await open(path, 'r+')
    await handle.close()
    return 'ready'
  } catch (error) {
    return classifyShellAccessError(error)
  }
}

interface ShellAccessProbeOptions {
  readonly probe?: (path: string) => Promise<ShellAccess>
  readonly sleep?: (milliseconds: number) => Promise<void>
  readonly attempts?: number
  readonly isCancelled?: () => boolean
}

/**
 * Standalone UI only: give the old shell a short grace period for its normal
 * in-app quit handoff before spawning the native apply worker. Missing shell
 * is legitimate bootstrap; access and sharing failures are not. This is a
 * non-mutating early check, not a transaction lock or process identity test.
 * The native updater's full-tree preflight still owns the final safety gate.
 */
export async function preflightStandaloneApply(
  installDirectory: string,
  options: ShellAccessProbeOptions = {}
): Promise<UpdaterApplyBlock | null> {
  const probe = options.probe ?? probeExistingShell
  const sleep = options.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)))
  const attempts = Math.max(1, Math.min(SHELL_ACCESS_ATTEMPTS, options.attempts ?? SHELL_ACCESS_ATTEMPTS))
  const shell = join(installDirectory, 'EvoHime.exe')
  for (let attempt = 0; attempt < attempts; attempt++) {
    if (options.isCancelled?.()) return { message: SHELL_FILE_CHECK_CANCELLED, detail: '' }
    const access = await probe(shell)
    if (options.isCancelled?.()) return { message: SHELL_FILE_CHECK_CANCELLED, detail: '' }
    if (access === 'ready' || access === 'missing') return null
    if (access === 'unavailable') {
      return { message: SHELL_FILE_UNAVAILABLE, detail: 'EvoHime.exe · unavailable' }
    }
    // Windows may report a loaded image as sharing failure or access denied.
    // Retry both only for the same bounded grace period. Do not infer a process.
    if (attempt + 1 < attempts) {
      await sleep(SHELL_ACCESS_RETRY_MS)
      continue
    }
    return {
      message: access === 'sharing' ? SHELL_FILE_IN_USE : SHELL_FILE_ACCESS_DENIED,
      detail: access === 'sharing' ? 'EvoHime.exe · sharing violation' : 'EvoHime.exe · access denied'
    }
  }
  return { message: SHELL_FILE_UNAVAILABLE, detail: 'EvoHime.exe · unavailable' }
}
