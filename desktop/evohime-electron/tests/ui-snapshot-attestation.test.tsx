// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { EvoHimeApiV1, ShellEvent } from '../src/shared/api'
import { parseSnapshotAttestation, useUiSnapshotAttestation } from '../src/renderer/src/ui-snapshot-attestation'

const mock = vi.hoisted(() => ({
  create: vi.fn(), attest: vi.fn(), dispose: vi.fn(),
  createWindow: vi.fn(), attestWindow: vi.fn(), disposeWindow: vi.fn()
}))
vi.mock('../src/renderer/src/appearance-snapshot-attestor', () => ({createAppearanceSnapshotAttestor: mock.create}))
vi.mock('../src/renderer/src/window-snapshot-attestor', () => ({createWindowSnapshotAttestor: mock.createWindow}))
const operationId='12345678-1234-4234-8234-123456789abc'
const navigationOperationId='12345678-1234-4234-8234-123456789abd'
const viewGeneration='12345678-1234-4234-8234-123456789abe'
const state={navigationOperationId,viewGeneration,settingsOpen:true,settingsTab:'appearance',protectedState:false,composerSafe:true}
const region={kind:'appearance_theme_cards',navigationOperationId,viewGeneration,presentationEpoch:'lifetime:0',rect:{x:10,y:20,width:200,height:100}}
const windowRegion={kind:'app_window',navigationOperationId:null,viewGeneration:null,presentationEpoch:'window:0',rect:null}
let leaseDeadline=0
const request=(suffix:string)=>({operationId,navigationOperationId,viewGeneration,
  attestationId:'12345678-1234-4234-8234-123456789ab'+suffix,expiresAtMs:leaseDeadline})
function setup(){
  let listener:((event:ShellEvent)=>void)|null=null
  const invoke=vi.fn(async()=>({ok:true,value:{accepted:true}}))
  const api={invoke,subscribe:(receive:(event:ShellEvent)=>void)=>{listener=receive;return()=>{listener=null}}} as unknown as Pick<EvoHimeApiV1,'invoke'|'subscribe'>
  return {api,invoke,emit:(event:ShellEvent)=>listener?.(event)}
}
beforeEach(()=>{
  leaseDeadline=Date.now()+5000
  vi.spyOn(document,'visibilityState','get').mockReturnValue('visible')
  vi.spyOn(document,'hasFocus').mockReturnValue(true)
  mock.create.mockReset();mock.attest.mockReset();mock.dispose.mockReset()
  mock.attest.mockResolvedValue(region)
  mock.create.mockReturnValue({attest:mock.attest,dispose:mock.dispose})
  mock.createWindow.mockReset();mock.attestWindow.mockReset();mock.disposeWindow.mockReset()
  mock.attestWindow.mockResolvedValue(windowRegion)
  mock.createWindow.mockReturnValue({attest:mock.attestWindow,dispose:mock.disposeWindow})
})
afterEach(()=>{cleanup();vi.restoreAllMocks()})

describe('private snapshot attestation lifetime',()=>{
  it('accepts only exact UUID selectors with no caller region or raw data',()=>{
    expect(parseSnapshotAttestation(request('1'))).not.toBeNull()
    expect(parseSnapshotAttestation({region:'app_window',operationId,navigationOperationId:null,viewGeneration:null,
      attestationId:'12345678-1234-4234-8234-123456789ab1',expiresAtMs:leaseDeadline})).not.toBeNull()
    expect(parseSnapshotAttestation({region:'desktop',operationId,navigationOperationId:null,viewGeneration:null,
      attestationId:'12345678-1234-4234-8234-123456789ab1',expiresAtMs:leaseDeadline})).toBeNull()
    expect(parseSnapshotAttestation({...request('1'),cssSelector:'body'})).toBeNull()
    expect(parseSnapshotAttestation({...request('1'),viewGeneration:'any'})).toBeNull()
  })

  it('allows full-window redaction attestation even while modals/settings are open and unfocused',async()=>{
    vi.spyOn(document,'hasFocus').mockReturnValue(false)
    const {api,invoke,emit}=setup()
    const protectedState={navigationOperationId:null,viewGeneration:null,settingsOpen:true,settingsTab:'provider',protectedState:true,composerSafe:false}
    renderHook(()=>useUiSnapshotAttestation(api,()=>protectedState))
    const req={region:'app_window' as const,operationId,navigationOperationId:null,viewGeneration:null,
      attestationId:'12345678-1234-4234-8234-123456789ab1',expiresAtMs:leaseDeadline}
    act(()=>emit({kind:'ui-snapshot-attest',request:req}))
    await waitFor(()=>expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',{
      operationId,navigationOperationId:null,viewGeneration:null,attestationId:req.attestationId,region:windowRegion
    }))
    act(()=>emit({kind:'ui-snapshot-dispose',operationId,viewGeneration:null}))
    expect(mock.disposeWindow).toHaveBeenCalledOnce()
  })

  it('uses the same one-shot representative for all three attestations and rejects a fourth',async()=>{
    const {api,invoke,emit}=setup()
    renderHook(()=>useUiSnapshotAttestation(api,()=>state))
    for(const suffix of ['1','2','3']){
      const req=request(suffix)
      act(()=>emit({kind:'ui-snapshot-attest',request:req}))
      await waitFor(()=>expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',{
        operationId,navigationOperationId,viewGeneration,attestationId:req.attestationId,region
      }))
    }
    expect(mock.create).toHaveBeenCalledOnce()
    expect(mock.attest).toHaveBeenCalledTimes(3)
    const fourth=request('4')
    act(()=>emit({kind:'ui-snapshot-attest',request:fourth}))
    expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',expect.objectContaining({attestationId:fourth.attestationId,region:null}))
    expect(mock.dispose).toHaveBeenCalledOnce()
    expect(mock.create).toHaveBeenCalledOnce()
  })

  it('rejects stale navigation, disposes exact operation and never recreates it after release',async()=>{
    const {api,invoke,emit}=setup()
    renderHook(()=>useUiSnapshotAttestation(api,()=>state))
    const wrong={...request('1'),navigationOperationId:'12345678-1234-4234-8234-123456789aba',operationId:'12345678-1234-4234-8234-123456789ab7'}
    act(()=>emit({kind:'ui-snapshot-attest',request:wrong}))
    expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',expect.objectContaining({region:null}))
    expect(mock.create).not.toHaveBeenCalled()
    const first=request('1')
    act(()=>emit({kind:'ui-snapshot-attest',request:first}))
    await waitFor(()=>expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',expect.objectContaining({region})))
    act(()=>emit({kind:'ui-snapshot-dispose',operationId,viewGeneration:'12345678-1234-4234-8234-123456789ab7'}))
    expect(mock.dispose).not.toHaveBeenCalled()
    act(()=>emit({kind:'ui-snapshot-dispose',operationId,viewGeneration}))
    expect(mock.dispose).toHaveBeenCalledOnce()
    act(()=>emit({kind:'ui-snapshot-attest',request:request('2')}))
    expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',expect.objectContaining({region:null}))
    expect(mock.create).toHaveBeenCalledOnce()
  })

  it('refuses and disposes if the actual appearance presentation becomes protected during attestation',async()=>{
    const {api,invoke,emit}=setup()
    let current=state
    let finish:(value:unknown)=>void=()=>{}
    mock.attest.mockImplementationOnce(()=>new Promise(resolve=>{finish=resolve}))
    renderHook(()=>useUiSnapshotAttestation(api,()=>current))
    act(()=>emit({kind:'ui-snapshot-attest',request:request('1')}))
    current={...state,protectedState:true}
    await act(async()=>finish(region))
    expect(invoke).toHaveBeenLastCalledWith('uiSnapshot.attest',expect.objectContaining({region:null}))
    expect(mock.dispose).toHaveBeenCalledOnce()
  })
})
