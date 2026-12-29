import { useEffect, useLayoutEffect, useRef } from 'react'
import type { EvoHimeApiV1 } from '@shared/api'

import { createAppearanceSnapshotAttestor } from './appearance-snapshot-attestor'

type ShellApi = Pick<EvoHimeApiV1, 'invoke' | 'subscribe'>
type Attestor = ReturnType<typeof createAppearanceSnapshotAttestor>
type SnapshotState = ReturnType<Parameters<typeof createAppearanceSnapshotAttestor>[0]>
type Region = Awaited<ReturnType<Attestor['attest']>>
type Request = {
  readonly operationId: string
  readonly navigationOperationId: string
  readonly viewGeneration: string
  readonly attestationId: string
  readonly expiresAtMs: number
}
type DisposeRequest = { readonly operationId: string; readonly viewGeneration: string }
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
function id(value: unknown): value is string { return typeof value === 'string' && UUID.test(value) }
export function parseSnapshotAttestation(raw: unknown): Request | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const value = raw as Record<string, unknown>
  if (Object.keys(value).length !== 5
    || !Object.keys(value).every(key => ['operationId','navigationOperationId','viewGeneration','attestationId','expiresAtMs'].includes(key))
    || !id(value.operationId) || !id(value.navigationOperationId) || !id(value.viewGeneration) || !id(value.attestationId)
    || typeof value.expiresAtMs !== 'number' || !Number.isSafeInteger(value.expiresAtMs) || value.expiresAtMs <= 0) return null
  return { operationId: value.operationId, navigationOperationId: value.navigationOperationId,
    viewGeneration: value.viewGeneration, attestationId: value.attestationId, expiresAtMs: value.expiresAtMs }
}
function parseDispose(raw: unknown): DisposeRequest | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const value = raw as Record<string, unknown>
  if (Object.keys(value).length !== 3 || value.kind !== 'ui-snapshot-dispose'
    || !id(value.operationId) || !id(value.viewGeneration)) return null
  return { operationId: value.operationId, viewGeneration: value.viewGeneration }
}
function sameNavigation(a: Request, b: Request): boolean {
  return a.operationId === b.operationId && a.navigationOperationId === b.navigationOperationId && a.viewGeneration === b.viewGeneration
}
function navigationReady(state: SnapshotState, req: Request): boolean {
  return state.navigationOperationId === req.navigationOperationId && state.viewGeneration === req.viewGeneration
    && state.settingsOpen && state.settingsTab === 'appearance' && !state.protectedState && state.composerSafe
    && document.visibilityState === 'visible' && document.hasFocus()
}

/** Private geometry-only handshake. The renderer never captures or transmits
 * an image, reads a raw DOM snapshot, or accepts a caller-provided selector. */
export function useUiSnapshotAttestation(api: ShellApi | null, getState: () => SnapshotState): void {
  const stateRef = useRef(getState)
  useLayoutEffect(() => { stateRef.current = getState }, [getState])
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
      if (remaining <= 0 || remaining > 5_000 || !navigationReady(stateRef.current(), request)) {
        remember(request.operationId)
        if (lifetime && sameNavigation(lifetime.request, request)) dispose(lifetime)
        send(request, null)
        return
      }
      if (!lifetime) {
        if (seen.has(request.operationId)) { send(request, null); return }
        remember(request.operationId)
        try {
          const record: Lifetime = { request, attestor: createAppearanceSnapshotAttestor(() => stateRef.current()),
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
            && navigationReady(stateRef.current(), request) && attested?.navigationOperationId === request.navigationOperationId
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
