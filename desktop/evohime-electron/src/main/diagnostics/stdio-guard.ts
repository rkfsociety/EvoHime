/**
 * Windows supervisors and launchers can close inherited console pipes while
 * Electron's internal diagnostics (including safeStorage) are still writing.
 * Only a broken standard-output pipe is recoverable. Named-pipe IPC, the
 * keychain operation itself and all other exceptions retain their semantics.
 */
type Channel = 'stdout' | 'stderr'
type ConsoleMethod = 'log' | 'info' | 'debug' | 'warn' | 'error'
type ConsoleSink = Record<ConsoleMethod, (...args: unknown[]) => void>
interface StandardStream {
  on(event: 'error', listener: (error: Error) => void): unknown
  write(value: string): unknown
}

function errorCode(error: unknown): string | undefined {
  if (typeof error !== 'object' || error === null || !('code' in error)) return undefined
  return typeof error.code === 'string' ? error.code : undefined
}

/** Guard only diagnostic operations on stdout/stderr; do not install a global uncaught handler. */
export function guardDiagnosticStdio(
  stdout: StandardStream,
  stderr: StandardStream,
  consoleSink: ConsoleSink,
  onClosed: (channel: Channel, code: string) => void
): { writeStderr: (message: string) => void } {
  const closed = new Set<Channel>()
  function handle(channel: Channel, error: unknown): void {
    const code = errorCode(error)
    if (code !== 'EPIPE' && !(closed.has(channel) && code === 'ERR_STREAM_DESTROYED')) throw error
    if (!closed.has(channel)) {
      closed.add(channel)
      onClosed(channel, 'EPIPE')
    }
  }

  stdout.on('error', (error) => handle('stdout', error))
  stderr.on('error', (error) => handle('stderr', error))

  const methods: ReadonlyArray<[ConsoleMethod, Channel]> = [
    ['log', 'stdout'], ['info', 'stdout'], ['debug', 'stdout'],
    ['warn', 'stderr'], ['error', 'stderr']
  ]
  for (const [method, channel] of methods) {
    const original = consoleSink[method]
    consoleSink[method] = (...args) => {
      if (closed.has(channel)) return
      try {
        original.apply(consoleSink, args)
      } catch (error) {
        handle(channel, error)
      }
    }
  }

  return {
    writeStderr: (message) => {
      if (closed.has('stderr')) return
      try {
        stderr.write(message)
      } catch (error) {
        handle('stderr', error)
      }
    }
  }
}
