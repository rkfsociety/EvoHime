/** Serializes supervisor recovery attempts and bounds retries after completion. */
export class SupervisorRecovery {
  private running: Promise<boolean> | null = null
  private runningExplicit = false
  private nextAttemptAt = 0
  private stopped = false

  constructor(private readonly cooldownMs = 45_000, private readonly now = Date.now) {}

  stop(): void {
    this.stopped = true
  }

  get isStopped(): boolean {
    return this.stopped
  }

  get canAttempt(): boolean {
    return !this.stopped && !this.running && this.now() >= this.nextAttemptAt
  }

  async attempt(restart: () => Promise<boolean>, explicit = false): Promise<boolean | null> {
    if (this.stopped) return null
    if (this.running) {
      // A settings change may arrive after an automatic restart captured the
      // old environment. Apply it in a subsequent, serialized restart.
      if (explicit && !this.runningExplicit) {
        await this.running.catch(() => false)
        return this.attempt(restart, true)
      }
      return this.running
    }
    if (!explicit && !this.canAttempt) return null
    this.runningExplicit = explicit
    this.running = Promise.resolve().then(() => this.stopped ? false : restart()).finally(() => {
      this.running = null
      this.nextAttemptAt = this.now() + this.cooldownMs
    })
    return this.running
  }
}

/** A restart succeeds only after the new Core handshake completes. */
export async function confirmCoreRestart(ready: Promise<boolean>, onFailure: () => void): Promise<boolean> {
  const connected = await ready
  if (!connected) onFailure()
  return connected
}

/** A missing context is recoverable only when this shell expects a supervisor. */
export function missingSupervisorContext(expected: boolean, context: { developerLaunch: boolean; supervisorPid?: number }): boolean {
  return expected && (context.developerLaunch || context.supervisorPid === undefined)
}
