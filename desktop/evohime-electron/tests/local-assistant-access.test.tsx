/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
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
function surface(events: readonly CoreEvent[], hiveOpen = true, enabled = true, connection: 'connected' | 'reconnecting' = 'connected', settingsOpen = true, projectCreateRootSupported=false) {
  return <LocalAssistantAccessProvider connection={connection} events={events} enabled={enabled} projectCreateRootSupported={projectCreateRootSupported}>
    {settingsOpen ? <LocalAssistantAccessPanel/> : null}{hiveOpen ? <LocalAssistantHiveProposals/> : <main>Chat route</main>}
  </LocalAssistantAccessProvider>
}
function response(result: unknown, errorCode?: string): CoreEvent {
  const requestId=(invoke.mock.calls.at(-1)?.[1] as {idempotencyKey:string}).idempotencyKey
  return {sequenceId:0,taskId:'',eventType:'local_assistant_bridge.result',executionEvent:null,
    payload:JSON.stringify(errorCode ? {request_id:requestId,accepted:false,error_code:errorCode} : {request_id:requestId,accepted:true,result})}
}
function summaryParagraphText(container: HTMLElement, label: string): string {
  return within(container).getByText(label,{exact:true}).closest('p')?.textContent ?? ''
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
    fireEvent.click(screen.getByRole('radio',{name:'Список проектов'}))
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

  it('preserves the optional combined scope only after explicit fingerprint, project and proposal opt-in in English',()=>{
    locale.value='en'
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[grant],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Connect a local assistant?'})
    const projectCheck=within(modal).getByRole('radio',{name:'Status of one Hive project'}) as HTMLInputElement
    const inventoryCheck=within(modal).getByRole('checkbox',{name:/also include names and status of all registered Hive projects/i}) as HTMLInputElement
    expect(projectCheck.checked).toBe(true)
    expect(inventoryCheck.checked).toBe(false)
    fireEvent.change(within(modal).getByRole('combobox'),{target:{value:'project-a'}})
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(inventoryCheck)
    const allow=within(modal).getByRole('button',{name:'Allow selected permissions'}) as HTMLButtonElement
    expect(projectCheck.checked && inventoryCheck.checked).toBe(true)
    expect(within(modal).getAllByRole('radio').filter(input => (input as HTMLInputElement).checked)).toHaveLength(1)
    expect(allow.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    const proposals=within(modal).getByRole('checkbox',{name:'Allow task proposals for this project'}) as HTMLInputElement
    expect(proposals.checked).toBe(false)
    fireEvent.click(proposals)
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'project_and_hive_inventory',project_id:'project-a',allow_proposals:true})
    }))
    expect(operations()).toEqual(['local_bridge.owner_list','local_bridge.approve'])
  })
  it('updates current scope explicitly and keeps deferred proposals reviewable at the new revision even when new submissions are disabled',()=>{
    const active={...grant,state:'active',version:2,scope_kind:'project',project_id:'project-a',allow_proposals:true}
    const proposal={connection_id:connectionId,grant_version:2,proposal_id:proposalId,project_id:'project-a',state:'pending',goal:'Проверить проект',created_at_ms:1000,updated_at_ms:1001}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[proposal]})]))
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button',{name:'Позже'}))
    fireEvent.click(screen.getByRole('button',{name:'Изменить разрешения'}))
    const modal=screen.getByRole('dialog',{name:'Изменить доступ локального ассистента'})
    const allow=within(modal).getByRole('button',{name:'Сохранить разрешения'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    expect((within(modal).getByRole('combobox') as HTMLSelectElement).value).toBe('project-a')
    expect((within(modal).getByRole('checkbox',{name:'Разрешить предложения задач для этого проекта'}) as HTMLInputElement).checked).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:/также названия и статус всех зарегистрированных проектов/i}))
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Разрешить предложения задач для этого проекта'}))
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'project_and_hive_inventory',project_id:'project-a',allow_proposals:false})
    }))
    const updated={...active,version:3,scope_kind:'project_and_hive_inventory',allow_proposals:false}
    rerender(surface([response(updated)]))
    expect(operations().at(-1)).toBe('local_bridge.owner_proposals')
    rerender(surface([response({proposals:[{...proposal,grant_version:3}]})]))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByText('Проверить проект')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Отметить просмотренным'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_review_proposal',connectionId,expectedVersion:3,payload:JSON.stringify({proposal_id:proposalId})
    }))
  })
  it('does not silently apply locked or stale scope edits, and waits for a new owner snapshot',()=>{
    const active={...grant,state:'active',version:2,scope_kind:'project_and_hive_inventory',project_id:'project-a',allow_proposals:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    fireEvent.click(screen.getByRole('button',{name:'Изменить разрешения'}))
    const modal=screen.getByRole('dialog',{name:'Изменить доступ локального ассистента'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Список проектов'}))
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(within(modal).getByRole('button',{name:'Сохранить разрешения'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'hive_inventory'})
    }))
    rerender(surface([response(undefined,'proposal_binding_locked')]))
    expect(within(modal).getByRole('status').textContent).toContain('Нельзя убрать или заменить проект')
    expect(screen.getByText('Project A · Только статус')).toBeTruthy()
    fireEvent.click(within(modal).getByRole('button',{name:'Сохранить разрешения'}))
    rerender(surface([response(undefined,'revision_conflict')]))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByRole('button',{name:'Изменить разрешения'})).toBeNull()
    expect(screen.getByRole('status').textContent).toContain('Доступ изменился')
    act(()=>vi.advanceTimersByTime(5_000))
    rerender(surface([response({grants:[{...active,version:3}],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByRole('button',{name:'Изменить разрешения'})).toBeTruthy()
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(operations().filter(operation=>operation==='local_bridge.owner_update_scope')).toHaveLength(2)
  })

  it('requires explicit full-Hive opt-in and fingerprint; reviews proposals against their exact registered project',()=>{
    const {rerender}=render(surface([],false,true,'connected',false))
    const allProjects=[...projects,{project_id:'project-b',label:'Project B'}]
    rerender(surface([response({grants:[{...grant,allow_global_autonomy:false}],projects:allProjects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Подключить локального ассистента?'})
    const full=within(modal).getByRole('radio',{name:'Полный доступ'}) as HTMLInputElement
    expect(full.checked).toBe(false)
    fireEvent.change(within(modal).getByRole('combobox'),{target:{value:'project-a'}})
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(full)
    expect(within(modal).queryByRole('combobox')).toBeNull()
    expect(within(modal).getByText(/пауза и возобновление без повторного согласия/i)).toBeTruthy()
    expect(summaryParagraphText(modal,'В это разрешение входят:')).toContain('run и drain глобальной автономности')
    expect(within(modal).getByText(/Управление интерфейсом:.*не делает скриншоты/)).toBeTruthy()
    const allow=within(modal).getByRole('button',{name:'Разрешить полный доступ'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_global_autonomy:true,allow_ordinary_tasks:true})
    }))
    const active={...grant,state:'active',version:2,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_global_autonomy:true,allow_ordinary_tasks:true}
    rerender(surface([response(active)],false,true,'connected',false))
    expect(operations().at(-1)).toBe('local_bridge.owner_proposals')
    const proposal={connection_id:connectionId,grant_version:2,proposal_id:proposalId,project_id:'project-b',state:'pending',goal:'Проверить другой проект',created_at_ms:1000,updated_at_ms:1001}
    rerender(surface([response({proposals:[proposal]})],false,true,'connected',false))
    const incoming=screen.getByRole('dialog',{name:'Новое предложение задачи'})
    expect(within(incoming).getByText('Project B')).toBeTruthy()
    fireEvent.click(within(incoming).getByRole('button',{name:'Подтвердить просмотр'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_review_proposal',connectionId,expectedVersion:2,
      payload:JSON.stringify({proposal_id:proposalId,project_id:'project-b'})
    }))
    rerender(surface([response({proposal_id:proposalId,project_id:'project-b',state:'reviewed',updated_at_ms:1002})],false,true,'connected',false))
    expect(screen.queryByRole('dialog')).toBeNull()
  })
  it('includes theme-card snapshots in one full-access choice and requires fingerprint on every scope change',()=>{
    locale.value='en'
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[{...grant,allow_ui_snapshot:false}],projects})]))
    const modal=screen.getByRole('dialog',{name:'Connect a local assistant?'})
    const snapshots='Theme snapshots show appearance cards only.'
    expect(within(modal).queryByText(snapshots)).toBeNull()
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    fireEvent.click(within(modal).getByText('All permissions and limits'))
    expect(within(modal).getByText(snapshots)).toBeTruthy()
    expect(within(modal).queryByText(/Eva window screenshots may show permitted information visible in Eva/)).toBeNull()
    expect(within(modal).getAllByRole('checkbox')).toHaveLength(1)
    const verified=within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement
    const allow=within(modal).getByRole('button',{name:'Allow full access'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(within(modal).getByRole('radio',{name:'Read-only project list'}))
    expect(within(modal).queryByText(snapshots)).toBeNull()
    expect(verified.checked).toBe(false)
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    expect(verified.checked).toBe(false)
    expect(allow.disabled).toBe(true)
    expect(operations()).toEqual(['local_bridge.owner_list'])
    fireEvent.click(verified)
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true})
    }))
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true}
    rerender(surface([response(active)]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Appearance theme-card snapshots allowed')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const edit=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    fireEvent.click(within(edit).getByText('All permissions and limits'))
    expect(within(edit).getByText(snapshots)).toBeTruthy()
    fireEvent.click(within(edit).getByRole('radio',{name:'Read-only project list'}))
    fireEvent.click(within(edit).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(within(edit).getByRole('button',{name:'Save permissions'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'hive_inventory'})
    }))
  })
  it('explicitly lists and grants full Eva window snapshots only after new owner verification',()=>{
    locale.value='en'
    const {rerender}=render(surface([]))
    const pending={...grant,allow_ui_snapshot:false,allow_ui_window_snapshot:false}
    rerender(surface([response({grants:[pending],projects})]))
    const modal=screen.getByRole('dialog',{name:'Connect a local assistant?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    fireEvent.click(within(modal).getByText('All permissions and limits'))
    expect(within(modal).getByText(/Eva window screenshots may show permitted information visible in Eva. Sensitive content may be masked./)).toBeTruthy()
    expect(within(modal).getByText(/They do not grant access to private history, logs, files or credentials/)).toBeTruthy()
    const allow=within(modal).getByRole('button',{name:'Allow full access'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    expect(operations()).toEqual(['local_bridge.owner_list'])
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true,allow_ui_window_snapshot:true})
    }))
    const active={...pending,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true,allow_ui_window_snapshot:true}
    rerender(surface([response(active)]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Eva window screenshots allowed')).toBeTruthy()
  })

  it('does not broaden old full access without new consent and rejects an ACK that omits the requested window scope',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true,allow_ui_window_snapshot:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Eva window screenshots not granted')).toBeTruthy()
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    expect(save.disabled).toBe(true)
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    expect((within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement).checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true,allow_ui_window_snapshot:true})
    }))
    rerender(surface([response({...active,version:3})]))
    expect(within(modal).getByText('Invalid local assistant response.')).toBeTruthy()
    expect(screen.queryByText('Eva window screenshots allowed')).toBeNull()
  })

  it('includes a supported verified-free route in a new Full access choice',()=>{
    locale.value='en'
    const {rerender}=render(surface([]))
    const pending={...grant,allow_ordinary_task_selected:false}
    rerender(surface([response({grants:[pending],projects})]))
    const modal=screen.getByRole('dialog',{name:'Connect a local assistant?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    expect(within(modal).queryByRole('checkbox',{name:'Separately allow verified-free route selection for new read-only tasks'})).toBeNull()
    expect(summaryParagraphText(modal,'Included in this approval:')).toContain('verified-free route selection')
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(within(modal).getByRole('button',{name:'Allow full access'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_ordinary_tasks:true,allow_ordinary_task_selected:true})
    }))
  })

  it('adds selected-route consent only in Custom mode after fresh verification and rejects an ACK without it',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,
      allow_app_updates:true,allow_ordinary_tasks:true,allow_ordinary_task_selected:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Explicit task selection not granted')).toBeTruthy()
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    expect(summaryParagraphText(modal,'Supported but not granted:')).toContain('verified-free route selection')
    fireEvent.click(within(modal).getByRole('radio',{name:'Custom full access'}))
    const selected=within(modal).getByRole('checkbox',{name:'Allow verified-free route selection'}) as HTMLInputElement
    const verified=within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(selected.checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(verified)
    expect(save.disabled).toBe(true) // No changed capability.
    fireEvent.click(selected)
    expect(verified.checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_ordinary_tasks:true,allow_ordinary_task_selected:true})
    }))
    rerender(surface([response({...active,version:3})]))
    expect(within(modal).getByText('Invalid local assistant response.')).toBeTruthy()
    expect(screen.queryByText('Explicit verified-free task selection granted')).toBeNull()
  })

  it('revokes selected route permission in Custom mode while preserving other full-scope grants',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,
      allow_app_updates:true,allow_ordinary_tasks:true,allow_ordinary_task_selected:true}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Explicit verified-free task selection granted')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Custom full access'}))
    const selected=within(modal).getByRole('checkbox',{name:'Allow verified-free route selection'}) as HTMLInputElement
    const verified=within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(selected.checked).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(selected)
    expect(verified.checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_ordinary_tasks:true,allow_ordinary_task_selected:false})
    }))
    rerender(surface([response({...active,version:3,allow_ordinary_task_selected:false})]))
    expect(screen.getByText('Explicit task selection not granted')).toBeTruthy()
  })

  it('preserves ungranted update and task permissions during a Custom edit',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,
      allow_app_updates:false,allow_ordinary_tasks:false,allow_global_autonomy:false,allow_ordinary_task_selected:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Custom full access'}))
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Allow global autonomy run and drain'}))
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(within(modal).getByRole('button',{name:'Save permissions'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:false,
        allow_global_autonomy:true,allow_ordinary_tasks:false,allow_ordinary_task_selected:false})
    }))
    rerender(surface([response({...active,version:3,allow_global_autonomy:true})]))
    expect(screen.getByText('Global Hive autonomy run/drain allowed; stop requires durable idle evidence')).toBeTruthy()
    expect(screen.queryByText('Invalid local assistant response.')).toBeNull()
  })

  it('keeps existing update and task grants exact until the owner explicitly includes all capabilities',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_app_updates:false,allow_ordinary_tasks:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText(/Update access not granted/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    fireEvent.click(within(modal).getByText('All permissions and limits'))
    expect(within(modal).getByText(/installation and restart are not available remotely/)).toBeTruthy()
    expect(within(modal).getByText(/Interface navigation:.*or take screenshots/)).toBeTruthy()
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    expect(save.disabled).toBe(true)
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    expect((within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement).checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true})
    }))
  })
  it('changes an existing fixed grant to full Hive only with explicit owner confirmation and keeps revoke available',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'project',project_id:'project-a',allow_proposals:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    const full=within(modal).getByRole('radio',{name:'Full access'}) as HTMLInputElement
    expect(full.checked).toBe(false)
    fireEvent.click(full)
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true})
    }))
    const updated={...active,version:3,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true}
    rerender(surface([response(updated)]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.queryByRole('dialog')).toBeNull()
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const reopened=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    expect((within(reopened).getByRole('radio',{name:'Full access'}) as HTMLInputElement).checked).toBe(true)
    fireEvent.click(within(reopened).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    expect((within(reopened).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(within(reopened).getByRole('button',{name:'Cancel'}))
    fireEvent.click(screen.getByRole('button',{name:'Revoke local access'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.revoke',connectionId,expectedVersion:3}))
    rerender(surface([response({...updated,state:'revoked',version:4})]))
    expect(screen.queryByRole('button',{name:'Change permissions'})).toBeNull()
  })

  it('uses four exclusive scope choices, distinguishes included and missing rights, and keeps identity visible',()=>{
    const {rerender}=render(surface([],false,true,'connected',false))
    const supported={...grant,allow_global_autonomy:false,allow_ordinary_task_selected:false,
      allow_ui_snapshot:false,allow_ui_window_snapshot:false,allow_chat_management:false,allow_chat_deletion:false}
    rerender(surface([response({grants:[supported],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Подключить локального ассистента?'})
    const choices=within(modal).getAllByRole('radio') as HTMLInputElement[]
    expect(choices).toHaveLength(4)
    expect(choices.filter(input=>input.checked)).toHaveLength(1)
    expect(within(modal).getByText(fingerprint)).toBeTruthy()
    expect(within(modal).getByText('Доступ действует 24 часа.')).toBeTruthy()
    fireEvent.change(within(modal).getByRole('combobox'),{target:{value:'project-a'}})
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(within(modal).getByRole('radio',{name:'Полный доступ'}))
    expect(choices.filter(input=>input.checked)).toHaveLength(1)
    expect(within(modal).queryByRole('combobox')).toBeNull()
    expect(within(modal).getByText(/В это разрешение входят:/)).toBeTruthy()
    expect(within(modal).queryByText(/Поддерживается, но не разрешено:/)).toBeNull()
    expect(within(modal).getByText(/Недоступно:/)).toBeTruthy()
    expect(within(modal).getByText(/удалённая установка и перезапуск\./)).toBeTruthy()
    const detail=within(modal).getByText('Все разрешения и ограничения').closest('details') as HTMLDetailsElement
    expect(detail.open).toBe(false)
    fireEvent.click(within(modal).getByText('Все разрешения и ограничения'))
    expect(detail.open).toBe(true)
    expect((within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}) as HTMLInputElement).checked).toBe(false)
    expect((within(modal).getByRole('button',{name:'Разрешить полный доступ'}) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('radio',{name:'Список проектов'}))
    expect(choices.filter(input=>input.checked)).toHaveLength(1)
    expect(within(modal).queryByText('Все разрешения и ограничения')).toBeNull()
    expect((within(modal).getByRole('button',{name:'Разрешить список проектов'}) as HTMLButtonElement).disabled).toBe(true)
    expect(operations()).toEqual(['local_bridge.owner_list'])
  })

  it('keeps fingerprint review and decisions pinned outside the scrolling consent details',()=>{
    const css=readFileSync(resolve(__dirname,'../src/renderer/src/local-assistant-pairing.css'),'utf8')
    expect(css).toMatch(/\.local-assistant-pairing-dialog\[open\]\s*\{[^}]*height:\s*min\(700px, calc\(100dvh - 24px\)\)/)
    expect(css).toMatch(/\.local-assistant-pairing-dialog\[open\]\s*\{[^}]*max-height:\s*min\(700px, calc\(100dvh - 24px\)\)/)
    expect(css).toMatch(/\.local-assistant-pairing-dialog\s+\.local-assistant-pairing-content\s*\{[^}]*min-height:\s*0;[^}]*overflow:\s*auto;/)
    expect(css).toMatch(/\.local-assistant-pairing-sticky\s*\{[^}]*position:\s*sticky;[^}]*bottom:\s*0;/)
    expect(css).toMatch(/@media\s*\(max-width:\s*560px\)[\s\S]*grid-template-columns:\s*minmax\(0, 1fr\)/)
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[grant],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Подключить локального ассистента?'})
    const content=modal.querySelector('.local-assistant-pairing-content')
    const sticky=modal.querySelector('[data-testid="local-assistant-pairing-sticky"]')
    const footer=sticky?.querySelector('.local-assistant-pairing-footer')
    const verify=within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}) as HTMLInputElement
    expect(content?.contains(within(modal).getByText(fingerprint))).toBe(false)
    expect(sticky?.contains(within(modal).getByText(fingerprint))).toBe(true)
    expect(sticky?.contains(verify)).toBe(true)
    expect(verify.checked).toBe(false)
    expect(footer?.contains(within(modal).getByRole('button',{name:'Разрешить чтение статуса'}))).toBe(true)
    expect(footer?.contains(within(modal).getByRole('button',{name:'Отклонить'}))).toBe(true)
    expect(content?.contains(footer)).toBe(false)
  })
  it('lists archive and exact removal limits and grants supported options only through full access plus explicit consent',()=>{
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[{...grant,allow_ui_snapshot:false,allow_chat_management:false,allow_chat_deletion:false}],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Подключить локального ассистента?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Полный доступ'}))
    fireEvent.click(within(modal).getByText('Все разрешения и ограничения'))
    expect(within(modal).getByText('Снимки оформления показывают только карточки тем.')).toBeTruthy()
    expect(within(modal).getByText(/Архивируются и восстанавливаются только новые завершённые тестовые API-чаты/)).toBeTruthy()
    expect(within(modal).getByText(/Удаление скрывает из списка только явно выбранный завершённый API-тест-чат/)).toBeTruthy()
    expect(within(modal).getByText(/технические журналы сохраняются\. Обычные чаты не включены\./)).toBeTruthy()
    expect(within(modal).getAllByRole('checkbox')).toHaveLength(1)
    const verified=within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}) as HTMLInputElement
    const allow=within(modal).getByRole('button',{name:'Разрешить полный доступ'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    expect(operations()).toEqual(['local_bridge.owner_list'])
    fireEvent.click(verified)
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,allow_ui_snapshot:true,allow_chat_management:true,allow_chat_deletion:true})
    }))
  })

  it('includes every supported optional capability with one Full access choice and keeps the separate fingerprint check',()=>{
    const supported={...grant,allow_global_autonomy:false,allow_ordinary_task_selected:false,
      allow_ui_snapshot:false,allow_ui_window_snapshot:false,allow_chat_management:false,allow_chat_deletion:false,allow_project_create:false,allow_project_specialists:false}
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[supported],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Подключить локального ассистента?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Полный доступ'}))
    expect(summaryParagraphText(modal,'В это разрешение входят:')).toContain('run и drain глобальной автономности')
    expect(summaryParagraphText(modal,'В это разрешение входят:')).toContain('выбор проверенного бесплатного маршрута')
    expect(summaryParagraphText(modal,'В это разрешение входят:')).toContain('создание обычных проектов в выбранных владельцем папках')
    expect(summaryParagraphText(modal,'В это разрешение входят:')).toContain('управление ручными специалистами в точных зарегистрированных проектах')
    expect(within(modal).getAllByRole('checkbox')).toHaveLength(1)
    const verify=within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}) as HTMLInputElement
    const allow=within(modal).getByRole('button',{name:'Разрешить полный доступ'}) as HTMLButtonElement
    expect(allow.disabled).toBe(true)
    fireEvent.click(verify)
    fireEvent.click(allow)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_global_autonomy:true,allow_ordinary_tasks:true,allow_ordinary_task_selected:true,allow_ui_snapshot:true,
        allow_ui_window_snapshot:true,allow_chat_management:true,allow_chat_deletion:true,allow_project_create:true,allow_project_specialists:true})
    }))
  })

  it('explicitly grants ordinary chat readback in a new Full access choice and keeps it off in an old grant',()=>{
    const pairing={...grant,ordinary_chat_readback_supported:true}
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[pairing],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Подключить локального ассистента?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Полный доступ'}))
    expect(summaryParagraphText(modal,'В это разрешение входят:')).toContain('метаданные обычных чатов и целей только для чтения')
    fireEvent.click(within(modal).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(within(modal).getByRole('button',{name:'Разрешить полный доступ'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_ordinary_tasks:true,allow_ordinary_chat_readback:true})
    }))
    cleanup()
    const old={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_ordinary_tasks:true,allow_ordinary_chat_readback:false}
    const oldSurface=render(surface([]))
    oldSurface.rerender(surface([response({grants:[old],projects})]))
    oldSurface.rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Настроенный доступ · все проекты, выбранные возможности')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Изменить разрешения'}))
    const edit = screen.getByRole('dialog')
    expect((within(edit).getByRole('radio',{name:'Настраиваемый полный доступ'}) as HTMLInputElement).checked).toBe(true)
    expect((within(edit).getByRole('checkbox',{name:/метаданные обычных чатов/}) as HTMLInputElement).checked).toBe(false)
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(within(edit).getByRole('radio',{name:'Полный доступ'}))
    expect(within(edit).getAllByRole('checkbox')).toHaveLength(1)
    expect(summaryParagraphText(edit,'В это разрешение входят:')).toContain('метаданные обычных чатов и целей только для чтения')
    const save = within(edit).getByRole('button',{name:'Сохранить разрешения'}) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    fireEvent.click(within(edit).getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_ordinary_tasks:true,allow_ordinary_chat_readback:true})
    }))
  })


  it('does not broaden an existing full grant; project creation is independently editable with fresh verification',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,
      allow_app_updates:false,allow_ordinary_tasks:false,allow_ordinary_task_selected:false,allow_project_create:false,allow_project_specialists:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Ordinary project creation not granted')).toBeTruthy()
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    expect(summaryParagraphText(modal,'Supported but not granted:')).toContain('ordinary project creation')
    fireEvent.click(within(modal).getByRole('radio',{name:'Custom full access'}))
    const create=within(modal).getByRole('checkbox',{name:'Allow ordinary project creation in owner-selected folders'}) as HTMLInputElement
    const verified=within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(create.checked).toBe(false)
    fireEvent.click(verified)
    expect(save.disabled).toBe(true)
    fireEvent.click(create)
    expect(verified.checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:false,
        allow_ordinary_tasks:false,allow_ordinary_task_selected:false,allow_project_create:true,allow_project_specialists:false})
    }))
    rerender(surface([response({...active,version:3})]))
    expect(within(modal).getByText('Invalid local assistant response.')).toBeTruthy()
    expect(screen.queryByText('Ordinary project creation in owner-selected folders granted')).toBeNull()
  })

  it('independently revokes project creation while preserving existing full-scope rights',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,
      allow_app_updates:true,allow_ordinary_tasks:true,allow_project_create:true,allow_project_specialists:true}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Ordinary project creation in owner-selected folders granted')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Custom full access'}))
    const create=within(modal).getByRole('checkbox',{name:'Allow ordinary project creation in owner-selected folders'}) as HTMLInputElement
    const verified=within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(create.checked).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(create)
    expect(verified.checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(verified)
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,
        allow_ordinary_tasks:true,allow_project_create:false,allow_project_specialists:true})
    }))
    rerender(surface([response({...active,version:3,allow_project_create:false})]))
    expect(screen.getByText('Ordinary project creation not granted')).toBeTruthy()
  })

  it('keeps Full access concise and available in English on a narrow viewport',()=>{
    locale.value='en'
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[{...grant,allow_global_autonomy:false,allow_ordinary_task_selected:false}],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Connect a local assistant?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    const included=summaryParagraphText(modal,'Included in this approval:')
    expect(included).toContain('global autonomy run and drain')
    expect(included).toContain('verified-free route selection')
    expect(within(modal).getAllByRole('checkbox')).toHaveLength(1)
    const css=readFileSync(resolve(__dirname,'../src/renderer/src/local-assistant-pairing.css'),'utf8')
    expect(css).toMatch(/@media\s*\(max-width:\s*560px\)[\s\S]*\.local-assistant-pairing-dialog button\.local-assistant-pairing-approve\s*\{[^}]*flex-basis:\s*100%/)
    const sticky=modal.querySelector('[data-testid="local-assistant-pairing-sticky"]')
    expect(sticky?.contains(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))).toBe(true)
    expect(sticky?.contains(within(modal).getByRole('button',{name:'Allow full access'}))).toBe(true)
  })

  it('preserves a partial active full grant until the owner explicitly selects Full access again',()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',project_id:null,allow_proposals:true,allow_app_updates:true,allow_ordinary_tasks:true,
      allow_global_autonomy:false,allow_ordinary_task_selected:false,allow_ui_snapshot:false,allow_chat_management:false,allow_chat_deletion:false}
    const {rerender}=render(surface([]))
    rerender(surface([response({grants:[active],projects})]))
    rerender(surface([response({proposals:[]})]))
    expect(screen.getByText('Appearance snapshots not granted')).toBeTruthy()
    expect(screen.getByText('API chat archive not granted')).toBeTruthy()
    expect(screen.getByText('Chat deletion not granted')).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Change permissions'}))
    const modal=screen.getByRole('dialog',{name:'Change local assistant permissions'})
    expect((within(modal).getByRole('radio',{name:'Custom full access'}) as HTMLInputElement).checked).toBe(true)
    expect((within(modal).getByRole('radio',{name:'Full access'}) as HTMLInputElement).checked).toBe(false)
    const included=summaryParagraphText(modal,'Included in this approval:')
    const supportedButNotGranted=summaryParagraphText(modal,'Supported but not granted:')
    expect(included).toContain('update checks')
    expect(included).toContain('read-only project tasks')
    expect(included).not.toContain('appearance snapshots')
    expect(supportedButNotGranted).toContain('appearance snapshots')
    expect(within(modal).getAllByRole('checkbox').length).toBeGreaterThan(1)
    fireEvent.click(within(modal).getByText('All permissions and limits'))
    expect(within(modal).getByText('Appearance snapshots are supported but not granted.')).toBeTruthy()
    expect(within(modal).getByText('API test chat archive and restore are supported but not granted.')).toBeTruthy()
    expect(within(modal).getByText('API test chat removal is supported but not granted.')).toBeTruthy()
    const save=within(modal).getByRole('button',{name:'Save permissions'}) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    expect(save.disabled).toBe(true)
    expect(operations()).not.toContain('local_bridge.owner_update_scope')
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    expect(within(modal).getAllByRole('checkbox')).toHaveLength(1)
    expect((within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}) as HTMLInputElement).checked).toBe(false)
    expect(save.disabled).toBe(true)
    fireEvent.click(within(modal).getByRole('checkbox',{name:'I verified the fingerprint of my local adapter.'}))
    fireEvent.click(save)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.owner_update_scope',connectionId,expectedVersion:2,
      payload:JSON.stringify({fingerprint,scope_kind:'full_control',allow_proposals:true,allow_app_updates:true,allow_global_autonomy:true,
        allow_ordinary_tasks:true,allow_ordinary_task_selected:true,allow_ui_snapshot:true,allow_chat_management:true,allow_chat_deletion:true})
    }))
  })


  it('shows owner root controls only for negotiated capability and active full project-create grant, never passes a path',async()=>{
    locale.value='en'
    const active={...grant,state:'active',version:2,scope_kind:'full_control',allow_proposals:true,allow_project_create:true}
    const root={schema_version:1,root_id:'dddddddd-dddd-4ddd-8ddd-dddddddddddd',root_revision:1,connection_id:connectionId,
      grant_revision:2,fingerprint,canonical_root_path:'C:\\Owner\\Projects',directory_identity:'windows:1:2:3:4:5',enabled:true}
    const {rerender}=render(surface([],false,true,'connected',true,true))
    const ownerList=response({grants:[active],projects})
    const rootResponse=(value:unknown)=>({ok:true,value}) as unknown as {ok:boolean;value:{accepted:boolean}}
    invoke.mockImplementation(async(command:string)=>{
      if(command==='workspace.projectCreateRootStatus')return rootResponse({supported:true,rootRevision:0,root:null})
      if(command==='workspace.projectCreateRootPick')return rootResponse({supported:true,rootRevision:1,root,cancelled:false})
      if(command==='workspace.projectCreateRootRevoke')return rootResponse({supported:true,rootRevision:2,root:null})
      return {ok:true,value:{accepted:true}}
    })
    await act(async()=>{rerender(surface([ownerList],false,true,'connected',true,true))})
    expect(screen.getByRole('button',{name:'Choose project root'})).toHaveProperty('disabled',true)
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.owner_proposals'}))
    const proposals=response({proposals:[]})
    await act(async()=>{rerender(surface([ownerList,proposals],false,true,'connected',true,true))})
    const choose=screen.getByRole('button',{name:'Choose project root'})
    expect(choose).toHaveProperty('disabled',false)
    await act(async()=>{fireEvent.click(choose)})
    expect(invoke).toHaveBeenCalledWith('workspace.projectCreateRootPick',{connectionId,grantRevision:2,fingerprint,expectedRootRevision:0})
    expect(screen.getByText(root.canonical_root_path)).toBeTruthy()
    await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Revoke project root'}))})
    expect(invoke).toHaveBeenCalledWith('workspace.projectCreateRootRevoke',{connectionId,grantRevision:2,fingerprint,expectedRootRevision:1})
    expect(screen.queryByText(root.canonical_root_path)).toBeNull()
    rerender(surface([ownerList],false,true,'connected',true,false))
    expect(screen.queryByRole('button',{name:'Choose project root'})).toBeNull()
    invoke.mockImplementation(async()=>({ok:true,value:{accepted:true}}))
  })

  it('does not expose new archive consent to older Core and keeps existing ordinary permissions separate',()=>{
    locale.value='en'
    const {rerender}=render(surface([],false,true,'connected',false))
    rerender(surface([response({grants:[grant],projects})],false,true,'connected',false))
    const modal=screen.getByRole('dialog',{name:'Connect a local assistant?'})
    fireEvent.click(within(modal).getByRole('radio',{name:'Full access'}))
    expect(within(modal).queryByText(/Archive and restore only new completed API test chats/)).toBeNull()
    expect(within(modal).queryByText(/Removing a chat hides only an explicitly selected completed API test chat/)).toBeNull()
    expect(summaryParagraphText(modal,'Included in this approval:')).not.toContain('ordinary project creation')
    expect(within(modal).queryByText(/A requested path is only an intent/)).toBeNull()
    expect(within(modal).getAllByRole('checkbox')).toHaveLength(1)
  })

})
