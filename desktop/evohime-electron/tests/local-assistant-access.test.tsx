/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { CoreEvent } from '../src/shared/api'
import { LocalAssistantAccessPanel, LocalAssistantAccessProvider, LocalAssistantHiveProposals } from '../src/renderer/src/LocalAssistantAccessPanel'
const { invoke, locale } = vi.hoisted(() => ({invoke:vi.fn(async (_command:string,_payload:unknown) => ({ok:true,value:{accepted:true}})), locale:{value:'ru'}}))
vi.mock('../src/renderer/src/shell-api',()=>({useShellApi:()=>({invoke})}))
vi.mock('../src/renderer/src/i18n',()=>({useAppLocale:()=> locale.value}))
const connectionId='local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
const fingerprint='a'.repeat(64)
const grant={connection_id:connectionId,fingerprint,state:'pairing',version:1,expires_at_ms:Date.now()+86_400_000,project_id:null,allow_proposals:false}
const projects=[{project_id:'project-a',label:'Project A'}]
const proposalId='cccccccc-cccc-4ccc-8ccc-cccccccccccc'
function surface(events: readonly CoreEvent[], hiveOpen = true, enabled = true, connection: 'connected' | 'reconnecting' = 'connected', settingsOpen = true) {
  return <LocalAssistantAccessProvider connection={connection} events={events} enabled={enabled}>
    {settingsOpen ? <LocalAssistantAccessPanel/> : null}{hiveOpen ? <LocalAssistantHiveProposals/> : <main>Chat route</main>}
  </LocalAssistantAccessProvider>
}
function response(result: unknown): CoreEvent {
  const requestId=(invoke.mock.calls.at(-1)?.[1] as {idempotencyKey:string}).idempotencyKey
  return {sequenceId:0,taskId:'',eventType:'local_assistant_bridge.result',executionEvent:null,
    payload:JSON.stringify({request_id:requestId,accepted:true,result})}
}
const operations = () => invoke.mock.calls.map(call => (call[1] as {operation:string}).operation)
describe('local assistant owner consent',()=>{
  beforeEach(()=>{
    invoke.mockClear()
    locale.value = 'ru'
    vi.useFakeTimers()
    vi.spyOn(document,'visibilityState','get').mockReturnValue('visible')
    Object.defineProperty(HTMLDialogElement.prototype, 'showModal', {configurable:true,value:function(this:HTMLDialogElement){this.open=true}})
    Object.defineProperty(HTMLDialogElement.prototype, 'close', {configurable:true,value:function(this:HTMLDialogElement){this.open=false}})
  })
  afterEach(()=>{cleanup();vi.useRealTimers();vi.restoreAllMocks()})
  it('detects requests automatically and requires explicit fingerprint and project approval; only sends grant metadata',()=>{
    const {rerender}=render(surface([]))
    expect(operations()).toEqual(['local_bridge.owner_list'])
    rerender(surface([response({grants:[grant],projects})]))
    expect(screen.getByRole('dialog',{name:'Подключить локального ассистента?'})).toBeTruthy()
    expect(screen.getAllByText(fingerprint)).toHaveLength(2)
    const button=screen.getByRole('button',{name:'Разрешить чтение статуса'}) as HTMLButtonElement
    expect(button.disabled).toBe(true)
    fireEvent.change(screen.getByRole('combobox'),{target:{value:'project-a'}})
    expect(button.disabled).toBe(true)
    fireEvent.click(screen.getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    expect(button.disabled).toBe(false)
    fireEvent.click(button)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,project_id:'project-a',allow_proposals:false})
    }))
    expect(screen.queryByRole('button',{name:/запустить задачу/i})).toBeNull()
  })
  it('requires explicit inventory consent, resets fingerprint on scope changes, and never enables proposals for that scope',()=>{
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[grant],projects})]))
    fireEvent.change(screen.getByRole('combobox'),{target:{value:'project-a'}})
    fireEvent.click(screen.getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(screen.getByRole('radio',{name:/всех текущих и будущих зарегистрированных проектов/i}))
    const allow=screen.getByRole('button',{name:'Разрешить список проектов'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    expect(screen.queryByRole('checkbox',{name:'Разрешить предложения задач для этого проекта'})).toBeNull()
    fireEvent.click(screen.getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'hive_inventory'})
    }))
    rerender(surface([response({...grant,state:'active',version:2,scope_kind:'hive_inventory'})]))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(operations()).not.toContain('local_bridge.owner_proposals')
  })
  it('shows proposals automatically in Hive, requires separate opt-in, and never launches a task',()=>{
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[grant],projects})]))
    const check=screen.getByRole('checkbox',{name:'Разрешить предложения задач для этого проекта'}) as HTMLInputElement
    expect(check.disabled).toBe(true)
    fireEvent.change(screen.getByRole('combobox'),{target:{value:'project-a'}})
    fireEvent.click(screen.getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(check)
    fireEvent.click(screen.getByRole('button',{name:'Разрешить статус и предложения'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.approve',connectionId,
      payload:JSON.stringify({fingerprint,project_id:'project-a',allow_proposals:true})}))
    const active={...grant,state:'active',version:2,project_id:'project-a',allow_proposals:true}
    rerender(surface([response(active)]))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.owner_proposals',connectionId:'local-assistant-list',expectedVersion:0,payload:''}))
    const proposal={connection_id:connectionId,grant_version:2,proposal_id:proposalId,project_id:'project-a',state:'pending',goal:'Проверить проект',created_at_ms:1000,updated_at_ms:1001}
    rerender(surface([response({proposals:[proposal,{...proposal,project_id:'wrong-project',goal:'Чужое предложение'}],bounded:true})]))
    const modal=screen.getByRole('dialog',{name:'Новое предложение задачи'})
    expect(within(modal).getByText('Проверить проект')).toBeTruthy()
    expect(screen.queryByText('Чужое предложение')).toBeNull()
    fireEvent.click(within(modal).getByRole('button',{name:'Подтвердить просмотр'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.owner_review_proposal',connectionId,expectedVersion:2,payload:JSON.stringify({proposal_id:proposalId})}))
    rerender(surface([response({proposal_id:proposalId,project_id:'project-a',state:'reviewed',created_at_ms:1000,updated_at_ms:1002})]))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByRole('button',{name:'Отметить просмотренным'})).toBeNull()
    expect(screen.queryByRole('button',{name:/запустить задачу/i})).toBeNull()
    fireEvent.click(screen.getByRole('button',{name:'Отозвать локальный доступ'}))
    rerender(surface([response({...active,state:'revoked',version:3})]))
    expect(screen.queryByText('Проверить проект')).toBeNull()
  })
  it('does not re-open a deferred request on each poll and stops polling if UI is hidden or unmounted',()=>{
    const {rerender,unmount}=render(surface([],false))
    rerender(surface([response({grants:[grant],projects})],false))
    fireEvent.click(screen.getByRole('button',{name:'Позже'}))
    expect(screen.queryByRole('dialog')).toBeNull()
    act(()=>vi.advanceTimersByTime(5_000))
    expect(operations()).toEqual(['local_bridge.owner_list','local_bridge.owner_list'])
    rerender(surface([response({grants:[grant],projects})],false))
    expect(screen.queryByRole('dialog')).toBeNull()
    fireEvent.click(screen.getByRole('button',{name:'Рассмотреть запрос'}))
    expect(screen.getByRole('dialog')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Позже'}))
    vi.spyOn(document,'visibilityState','get').mockReturnValue('hidden')
    act(()=>vi.advanceTimersByTime(20_000))
    expect(operations()).toHaveLength(2)
    unmount()
    act(()=>vi.advanceTimersByTime(20_000))
    expect(operations()).toHaveLength(2)
  })

  it('displays and explicitly declines a proposal over a non-Hive route in English',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,project_id:'project-a',allow_proposals:true}
    const proposal={connection_id:connectionId,grant_version:2,proposal_id:proposalId,project_id:'project-a',state:'pending',goal:'Check the project',created_at_ms:1000,updated_at_ms:1001}
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[active],projects})],false,true,'connected',false))
    expect(operations()).toEqual(['local_bridge.owner_list','local_bridge.owner_proposals'])
    rerender(surface([response({proposals:[proposal]})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'New task proposal'})
    expect(within(modal).getByText('Check the project')).toBeTruthy()
    expect(within(modal).getByText(/does not start a task/i)).toBeTruthy()
    expect(screen.queryByRole('region',{name:'Task proposals'})).toBeNull()
    expect(operations()).toEqual(['local_bridge.owner_list','local_bridge.owner_proposals'])
    fireEvent.click(within(modal).getByRole('button',{name:'Decline proposal'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.owner_dismiss_proposal',connectionId,expectedVersion:2,payload:JSON.stringify({proposal_id:proposalId})}))
    rerender(surface([response({proposal_id:proposalId,project_id:'project-a',state:'dismissed',updated_at_ms:1002})],false,true,'connected',false))
    expect(screen.queryByRole('dialog')).toBeNull()
  })
  it('keeps one dialog, defers without changing Core state, and does not reopen the same request after navigation or reconnect',()=>{
    const active={...grant,state:'active',version:2,project_id:'project-a',allow_proposals:true}
    const otherPairing={...grant,connection_id:'local-assistant-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',fingerprint:'b'.repeat(64)}
    const proposal={connection_id:connectionId,grant_version:2,proposal_id:proposalId,project_id:'project-a',state:'pending',goal:'Проверить проект',created_at_ms:1000,updated_at_ms:1001}
    const {rerender}=render(surface([],false))
    rerender(surface([response({grants:[active,otherPairing],projects})],false))
    expect(screen.getByRole('dialog',{name:'Подключить локального ассистента?'})).toBeTruthy()
    rerender(surface([response({proposals:[proposal]})],false))
    expect(screen.getAllByRole('dialog')).toHaveLength(1)
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button',{name:'Позже'}))
    expect(screen.getByRole('dialog',{name:'Новое предложение задачи'})).toBeTruthy()
    rerender(surface([],true))
    expect(screen.getAllByRole('dialog')).toHaveLength(1)
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button',{name:'Позже'}))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByRole('region',{name:'Предложения задач'})).toBeTruthy()
    expect(operations()).toEqual(['local_bridge.owner_list','local_bridge.owner_proposals'])
    rerender(surface([],false,true,'reconnecting'))
    rerender(surface([],false))
    rerender(surface([response({grants:[active,otherPairing],projects})],false))
    rerender(surface([response({proposals:[proposal]})],false))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(operations()).toEqual(['local_bridge.owner_list','local_bridge.owner_proposals','local_bridge.owner_list','local_bridge.owner_proposals'])
    act(()=>vi.advanceTimersByTime(5_000))
    rerender(surface([response({grants:[active,otherPairing],projects})],false))
    rerender(surface([response({proposals:[{...proposal,proposal_id:'dddddddd-dddd-4ddd-8ddd-dddddddddddd',goal:'Новое предложение'}]})],false))
    expect(within(screen.getByRole('dialog',{name:'Новое предложение задачи'})).getByText('Новое предложение')).toBeTruthy()
  })
})
