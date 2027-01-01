// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ChatLifecycleReadinessRequest, EvoHimeApiV1, ShellEvent } from '../src/shared/api'
import { lifecycleUiReady, parseChatLifecycleReadiness, useChatLifecycleReadiness } from '../src/renderer/src/chat-lifecycle-readiness'
import type { UiViewSnapshot } from '../src/renderer/src/ui-view-navigation'

const chatId = 'local-assistant-chat-12345678-1234-4234-8234-123456789abc'
const selected = 'other-chat'
const snapshot: UiViewSnapshot = {view:'chat',chatId:selected,workspace:'C:\\work',auxPanel:null,settingsOpen:false,
  settingsTab:'appearance',protectedState:false,composerSafe:true}
const request = (phase: ChatLifecycleReadinessRequest['phase']): ChatLifecycleReadinessRequest => ({
  operationId:'12345678-1234-4234-8234-123456789abc',generation:'12345678-1234-4234-8234-123456789abd',
  chatId,phase,action:'archive',expiresAtMs:Date.now()+5000
})
function setup() {
  let listener: ((event: ShellEvent) => void) | null = null
  const invoke = vi.fn(async () => ({ok:true,value:{accepted:true}}))
  const api = {invoke,subscribe:(receive:(event:ShellEvent)=>void)=>{listener=receive;return()=>{listener=null}}} as unknown as Pick<EvoHimeApiV1,'invoke'|'subscribe'>
  return {api,invoke,emit:(req:ChatLifecycleReadinessRequest)=>listener?.({kind:'chat-lifecycle-readiness',request:req})}
}
beforeEach(()=>{vi.useFakeTimers();vi.spyOn(document,'visibilityState','get').mockReturnValue('visible')})
afterEach(()=>{cleanup();vi.useRealTimers();vi.restoreAllMocks()})

describe('private chat lifecycle readiness',()=>{
  it('only accepts exact finite requests and a clean, inactive target',()=>{
    expect(parseChatLifecycleReadiness(request('reserve'))).not.toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),chatId:'12345678-1234-4234-8234-123456789abc'})).not.toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),chatId:'12345678-1234-4234-8234-123456789abc',action:'delete'})).toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),chatId:'other-chat'})).toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),phase:'delete'})).toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),action:'delete'})).not.toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),action:'remove-files'})).toBeNull()
    expect(parseChatLifecycleReadiness({...request('reserve'),draft:'secret'})).toBeNull()
    expect(lifecycleUiReady(snapshot,chatId)).toBe(true)
    expect(lifecycleUiReady({...snapshot,chatId},chatId)).toBe(false)
    expect(lifecycleUiReady({...snapshot,composerSafe:false},chatId)).toBe(false)
    expect(lifecycleUiReady({...snapshot,settingsOpen:true},chatId)).toBe(false)
    expect(lifecycleUiReady({...snapshot,auxPanel:'context'},chatId)).toBe(false)
  })
  it('fences exact target before ready, aborts on a user attempt and only releases exact generation',()=>{
    const {api,invoke,emit}=setup();const refresh=vi.fn()
    const {result}=renderHook(()=>useChatLifecycleReadiness(api,snapshot,refresh))
    act(()=>emit(request('reserve')))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'reserve',outcome:'ready',chatId}))
    expect(result.current.reservedChatId).toBe(chatId)
    expect(result.current.allowChatAction(selected)).toBe(true)
    act(()=>{expect(result.current.allowChatAction(chatId)).toBe(false)})
    expect(result.current.blockedAttempt).toBe(true)
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'reserve',outcome:'stale'}))
    act(()=>emit(request('commit')))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'commit',outcome:'stale'}))
    act(()=>emit({...request('release'),generation:'12345678-1234-4234-8234-123456789abe'}))
    expect(result.current.reservedChatId).toBe(chatId)
    act(()=>emit({...request('release'),expiresAtMs:1}))
    expect(result.current.reservedChatId).toBeNull()
    expect(result.current.blockedAttempt).toBe(false)
    expect(refresh).toHaveBeenCalledOnce()
  })
  it('rechecks commit state, then never unlocks the target on expiry or user attempt until release',()=>{
    const {api,invoke,emit}=setup();const refresh=vi.fn()
    const {result}=renderHook(()=>useChatLifecycleReadiness(api,snapshot,refresh))
    act(()=>emit(request('reserve')))
    act(()=>emit(request('commit')))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'commit',outcome:'ready'}))
    act(()=>vi.advanceTimersByTime(6000))
    act(()=>{expect(result.current.allowChatAction(chatId)).toBe(false)})
    expect(result.current.reservedChatId).toBe(chatId)
    expect(refresh).not.toHaveBeenCalled()
    act(()=>emit(request('release')))
    expect(result.current.allowChatAction(chatId)).toBe(true)
    expect(refresh).toHaveBeenCalledOnce()
  })
  it('binds delete to its exact action across reserve, commit and release',()=>{
    const {api,invoke,emit}=setup();const refresh=vi.fn()
    const {result}=renderHook(()=>useChatLifecycleReadiness(api,snapshot,refresh))
    act(()=>emit({...request('reserve'),action:'delete'}))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'reserve',action:'delete',outcome:'ready'}))
    act(()=>emit(request('commit')))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'commit',action:'archive',outcome:'stale'}))
    act(()=>emit({...request('commit'),action:'delete'}))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({phase:'commit',action:'delete',outcome:'ready'}))
    act(()=>emit(request('release')))
    expect(result.current.reservedChatId).toBe(chatId)
    expect(refresh).not.toHaveBeenCalled()
    act(()=>emit({...request('release'),action:'delete'}))
    expect(result.current.reservedChatId).toBeNull()
    expect(refresh).toHaveBeenCalledOnce()
  })
  it('refuses selected or dirty state and does not reserve anything',()=>{
    const {api,invoke,emit}=setup()
    const {result,rerender}=renderHook(({state}:{state:UiViewSnapshot})=>useChatLifecycleReadiness(api,state,()=>{}),{initialProps:{state:{...snapshot,chatId}}})
    act(()=>emit(request('reserve')))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({outcome:'blocked'}))
    rerender({state:{...snapshot,composerSafe:false}})
    act(()=>emit(request('reserve')))
    expect(invoke).toHaveBeenLastCalledWith('chatLifecycle.ready',expect.objectContaining({outcome:'blocked'}))
    expect(result.current.reservedChatId).toBeNull()
  })
})
