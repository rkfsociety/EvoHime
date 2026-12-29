import { useEffect, useLayoutEffect, useRef } from 'react'
import type { EvoHimeApiV1 } from '@shared/api'

import { createAppearanceSnapshotAttestor } from './appearance-snapshot-attestor'
import { createWindowSnapshotAttestor } from './window-snapshot-attestor'

type ShellApi = Pick<EvoHimeApiV1, 'invoke' | 'subscribe'>
type AppearanceAttestor = ReturnType<typeof createAppearanceSnapshotAttestor>
type WindowAttestor = ReturnType<typeof createWindowSnapshotAttestor>
type Attestor = AppearanceAttestor | WindowAttestor
type SnapshotState = ReturnType<Parameters<typeof createAppearanceSnapshotAttestor>[0]>
type Region = Awaited<ReturnType<AppearanceAttestor['attest']>> | Awaited<ReturnType<WindowAttestor['attest']>>
type Request =
  | {
    readonly region: 'appearance_theme_cards'
    readonly operationId: string
    readonly navigationOperationId: string
    readonly viewGeneration: string
    readonly attestationId: string
    readonly expiresAtMs: number
  }
  | {
    readonly region: 'app_window'
    readonly operationId: string
    readonly navigationOperationId: null
    readonly viewGeneration: null
    readonly attestationId: string
    readonly expiresAtMs: number
  }
type DisposeRequest = { readonly operationId: string; readonly viewGeneration: string | null }
type Lifetime = {
  readonly request: Request
  readonly attestor: Attestor
  readonly attestations: Set<string>
  busy: boolean
  deadlineMs: number
  timer: ReturnType<typeof setTimeout> | null
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const MAX_ATTESTATIONS = 3
const MAX_TTL_MS = 20_000
function id(value: unknown): value is string { return typeof value === 'string' && UUID.test(value) }
export function parseSnapshotAttestation(raw: unknown): Request | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const value = raw as Record<string, unknown>
  const keys = Object.keys(value)
  if (!id(value.operationId) || !id(value.attestationId)
    || typeof value.expiresAtMs !== 'number' || !Number.isSafeInteger(value.expiresAtMs) || value.expiresAtMs <= 0) return null
  if (keys.length === 6 && keys.every(key => ['region', 'operationId', 'navigationOperationId', 'viewGeneration', 'attestationId', 'expiresAtMs'].includes(key))) {
    if (value.region === 'app_window' && value.navigationOperationId === null && value.viewGeneration === null) {
      return { region: 'app_window', operationId: value.operationId, navigationOperationId: null,
        viewGeneration: null, attestationId: value.attestationId, expiresAtMs: value.expiresAtMs }
    }
    if (value.region === 'appearance_theme_cards' && id(value.navigationOperationId) && id(value.viewGeneration)) {
      return { region: 'appearance_theme_cards', operationId: value.operationId,
        navigationOperationId: value.navigationOperationId, viewGeneration: value.viewGeneration,
        attestationId: value.attestationId, expiresAtMs: value.expiresAtMs }
    }
    return null
  }
  if (keys.length === 5 && keys.every(key => ['operationId', 'navigationOperationId', 'viewGeneration', 'attestationId', 'expiresAtMs'].includes(key))
    && id(value.navigationOperationId) && id(value.viewGeneration)) {
    return { region: 'appearance_theme_cards', operationId: value.operationId,
      navigationOperationId: value.navigationOperationId, viewGeneration: value.viewGeneration,
      attestationId: value.attestationId, expiresAtMs: value.expiresAtMs }
  }
  return null
}
function parseDispose(raw: unknown): DisposeRequest | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const value = raw as Record<string, unknown>
  if (Object.keys(value).length !== 3 || value.kind !== 'ui-snapshot-dispose'
    || !id(value.operationId) || !(value.viewGeneration === null || id(value.viewGeneration))) return null
  return { operationId: value.operationId, viewGeneration: value.viewGeneration }
}
function sameNavigation(a: Request, b: Request): boolean {
  return a.region === b.region && a.operationId === b.operationId
    && a.navigationOperationId === b.navigationOperationId && a.viewGeneration === b.viewGeneration
}
function requestReady(state: SnapshotState, req: Request): boolean {
  if (document.visibilityState !== 'visible') return false
  if (req.region === 'app_window') return !state.protectedState
  return state.navigationOperationId === req.navigationOperationId && state.viewGeneration === req.viewGeneration
    && state.settingsOpen && state.settingsTab === 'appearance' && !state.protectedState && state.composerSafe && document.hasFocus()
}

/** Private handshake for Eva's own snapshot worker. For full-window snapshots
 * the renderer activates a transient secret-redaction shield without blocking
 * open tabs, settings, or modals. The renderer never captures or transmits
 * pixels directly. */
export function useUiSnapshotAttestation(api: ShellApi | null, getState: () => SnapshotState): void {
  const stateRef = useRef(getState)
  const protectedEpoch = useRef(0)
  const lastProtectedState = useRef<boolean | null>(null)
  useLayoutEffect(() => {
    stateRef.current = getState
    // A Core/lifecycle protection fence can appear and clear without changing
    // the DOM. Never let a restored boolean revalidate an old window image.
    const protectedState = getState().protectedState
    if (lastProtectedState.current !== null && lastProtectedState.current !== protectedState) protectedEpoch.current += 1
    lastProtectedState.current = protectedState
  })
  useEffect(() => {
    if (!api) return
    const seen = new Set<string>()
    let lifetime: Lifetime | null = null
    const dispose = (record: Lifetime) => {
      if (lifetime !== record) return
      lifetime = null
      if (record.timer !== null) clearTimeout(record.timer)
      record.attestor.dispose()
    }
    const send = (request: Request, region: Region) => {
      void api.invoke('uiSnapshot.attest', {
        operationId: request.operationId, navigationOperationId: request.navigationOperationId,
        viewGeneration: request.viewGeneration, attestationId: request.attestationId, region
      }).catch(() => undefined)
    }
    const remember = (operation: string) => {
      seen.add(operation)
      if (seen.size > 128) {
        const first = seen.values().next()
        if (!first.done) seen.delete(first.value)
      }
    }
    const unsubscribe = api.subscribe(event => {
      if (event.kind === 'ui-snapshot-dispose') {
        const request = parseDispose(event)
        if (request && lifetime && request.operationId === lifetime.request.operationId
          && request.viewGeneration === lifetime.request.viewGeneration) dispose(lifetime)
        return
      }
      if (event.kind !== 'ui-snapshot-attest') return
      const request = parseSnapshotAttestation(event.request)
      if (!request) return
      const remaining = request.expiresAtMs - Date.now()
      if (remaining <= 0 || remaining > (request.region === 'app_window' ? MAX_TTL_MS : 5_000) || !requestReady(stateRef.current(), request)) {
        remember(request.operationId)
        if (lifetime && sameNavigation(lifetime.request, request)) dispose(lifetime)
        send(request, null)
        return
      }
      if (!lifetime) {
        if (seen.has(request.operationId)) { send(request, null); return }
        remember(request.operationId)
        try {
          const protection = protectedEpoch.current
          const attestor: Attestor = request.region === 'app_window'
            ? createWindowSnapshotAttestor(() => protection === protectedEpoch.current && !stateRef.current().protectedState)
            : createAppearanceSnapshotAttestor(() => stateRef.current())
          const record: Lifetime = { request, attestor,
            attestations: new Set(), busy: false, deadlineMs: request.expiresAtMs, timer: null }
          lifetime = record
        } catch { send(request, null); return }
      }
      const record = lifetime
      if (!sameNavigation(record.request, request)) { send(request, null); return }
      if (request.expiresAtMs > record.deadlineMs || record.busy
        || record.attestations.has(request.attestationId) || record.attestations.size >= MAX_ATTESTATIONS) {
        dispose(record)
        send(request, null)
        return
      }
      record.attestations.add(request.attestationId)
      record.deadlineMs = request.expiresAtMs
      record.busy = true
      if (record.timer !== null) clearTimeout(record.timer)
      record.timer = setTimeout(() => dispose(record), remaining)
      void (async () => {
        let region: Region = null
        try {
          const attested = await record.attestor.attest()
          if (lifetime === record && Date.now() < request.expiresAtMs
            && requestReady(stateRef.current(), request) && attested
            && attested.kind === request.region
            && attested.navigationOperationId === request.navigationOperationId
            && attested.viewGeneration === request.viewGeneration) region = attested
        } catch { /* a failed attestation never becomes a region */ }
        finally { record.busy = false }
        if (region === null) dispose(record)
        send(request, region)
      })()
    })
    return () => {
      unsubscribe()
      if (lifetime) dispose(lifetime)
    }
  }, [api])
}
