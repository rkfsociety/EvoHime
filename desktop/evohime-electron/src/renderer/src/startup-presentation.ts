import { useEffect, useLayoutEffect, useState } from 'react'
import type { ConnectionState } from '@shared/api'

/** Only the presentation is stabilized; the Core connection and diagnostics stay untouched. */
export const STARTUP_READY_STABLE_MS = 300
export const STARTUP_PROBLEM_STABLE_MS = 1_500

export function useStartupPresentation(connection: ConnectionState, ready: boolean): {
  everConnected: boolean
  displayConnection: ConnectionState
} {
  const [everConnected, setEverConnected] = useState(false)
  const [persistentProblem, setPersistentProblem] = useState<ConnectionState | null>(null)
  const readyToReveal = ready && connection === 'connected'
  const recoveringProblem = connection === 'degraded' || connection === 'state-gap'

  useEffect(() => {
    if (everConnected || !readyToReveal) return
    const timer = window.setTimeout(() => setEverConnected(true), STARTUP_READY_STABLE_MS)
    return () => window.clearTimeout(timer)
  }, [everConnected, readyToReveal])

  useLayoutEffect(() => {
    // Clear the previous observation before paint, even if recovery alternates
    // directly between two problem states.
    setPersistentProblem(null)
    if (everConnected || !recoveringProblem) return
    const timer = window.setTimeout(() => setPersistentProblem(connection), STARTUP_PROBLEM_STABLE_MS)
    return () => window.clearTimeout(timer)
  }, [connection, everConnected, recoveringProblem])

  // Terminal errors are never hidden. Once ready, all true connection states
  // are shown without delay; during cold start only persistent failures surface.
  const terminal = connection === 'fatal' || connection === 'version-mismatch'
  const displayConnection = everConnected || terminal ||
    (recoveringProblem && persistentProblem === connection)
    ? connection
    : 'starting'
  return { everConnected, displayConnection }
}
