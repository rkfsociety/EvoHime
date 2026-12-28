/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { CoreEvent } from '../src/shared/api'
import { LocalAssistantAccessPanel } from '../src/renderer/src/LocalAssistantAccessPanel'
const { invoke } = vi.hoisted(() => ({invoke:vi.fn(async (_command:string,_payload:unknown) => ({ok:true,value:{accepted:true}}))}))
vi.mock('../src/renderer/src/shell-api',()=>({useShellApi:()=>({invoke})}))
vi.mock('../src/renderer/src/i18n',()=>({useAppLocale:()=> 'ru'}))
describe('local assistant owner consent',()=>{
  beforeEach(()=>invoke.mockClear())
  afterEach(cleanup)
  it('requires explicit fingerprint and project approval; only sends grant metadata',()=>{
    const fingerprint='a'.repeat(64)
    const connectionId='local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
    const {rerender}=render(<LocalAssistantAccessPanel connection="connected" events={[]}/>)
    fireEvent.click(screen.getByRole('button',{name:'Обновить запросы на привязку'}))
    const requestId=(invoke.mock.calls[0]?.[1] as {idempotencyKey:string}).idempotencyKey
    const event:CoreEvent={sequenceId:0,taskId:'',eventType:'local_assistant_bridge.result',
      executionEvent:null,payload:JSON.stringify({request_id:requestId,accepted:true,result:{
        grants:[{connection_id:connectionId,fingerprint,state:'pairing',version:1,expires_at_ms:12345,project_id:null}],
        projects:[{project_id:'project-a',label:'Project A'}]
      }})}
    rerender(<LocalAssistantAccessPanel connection="connected" events={[event]}/>)
    const button=screen.getByRole('button',{name:'Разрешить чтение статуса'}) as HTMLButtonElement
    expect(button.disabled).toBe(true)
    fireEvent.change(screen.getByRole('combobox'),{target:{value:'project-a'}})
    expect(button.disabled).toBe(true)
    fireEvent.click(screen.getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    expect(button.disabled).toBe(false)
    fireEvent.click(button)
    expect(invoke).toHaveBeenCalledWith('core.remoteConversationChannels',expect.objectContaining({
      operation:'local_bridge.approve',connectionId,expectedVersion:1,
      payload:JSON.stringify({fingerprint,project_id:'project-a',allow_proposals:false})
    }))
    expect(screen.queryByRole('button',{name:/запустить задачу/i})).toBeNull()
  })
  it('requires separate proposal opt-in and never launches a task',()=>{
    const fingerprint='b'.repeat(64)
    const connectionId='local-assistant-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'
    const proposalId='cccccccc-cccc-4ccc-8ccc-cccccccccccc'
    const {rerender}=render(<LocalAssistantAccessPanel connection="connected" events={[]}/>)
    const respond = (result: unknown) => {
      const requestId=(invoke.mock.calls.at(-1)?.[1] as {idempotencyKey:string}).idempotencyKey
      const item:CoreEvent={sequenceId:0,taskId:'',eventType:'local_assistant_bridge.result',executionEvent:null,
        payload:JSON.stringify({request_id:requestId,accepted:true,result})}
      rerender(<LocalAssistantAccessPanel connection="connected" events={[item]}/>)
    }
    fireEvent.click(screen.getByRole('button',{name:'Обновить запросы на привязку'}))
    const grant={connection_id:connectionId,fingerprint,state:'pairing',version:1,expires_at_ms:12345,project_id:null,allow_proposals:false}
    respond({grants:[grant],projects:[{project_id:'project-a',label:'Project A'}]})
    const proposalCheck=screen.getByRole('checkbox',{name:'Разрешить предложения задач для этого проекта'}) as HTMLInputElement
    expect(proposalCheck.disabled).toBe(true)
    fireEvent.change(screen.getByRole('combobox'),{target:{value:'project-a'}})
    fireEvent.click(screen.getByRole('checkbox',{name:'Я сравнил отпечаток моего локального адаптера.'}))
    expect(proposalCheck.checked).toBe(false)
    fireEvent.click(proposalCheck)
    fireEvent.click(screen.getByRole('button',{name:'Разрешить статус и предложения'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.approve',connectionId,
      payload:JSON.stringify({fingerprint,project_id:'project-a',allow_proposals:true})}))
    respond({...grant,state:'active',version:2,project_id:'project-a',allow_proposals:true})
    fireEvent.click(screen.getByRole('button',{name:'Обновить предложения'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.owner_proposals',connectionId:'local-assistant-list',expectedVersion:0,payload:''}))
    const proposal={connection_id:connectionId,grant_version:2,proposal_id:proposalId,project_id:'project-a',state:'pending',goal:'Проверить проект',created_at_ms:1000,updated_at_ms:1001}
    respond({proposals:[proposal,{...proposal,project_id:'wrong-project',goal:'Чужое предложение'}],bounded:true})
    expect(screen.getByText('Проверить проект')).toBeTruthy()
    expect(screen.queryByText('Чужое предложение')).toBeNull()
    fireEvent.click(screen.getByRole('button',{name:'Отметить просмотренным'}))
    expect(invoke).toHaveBeenLastCalledWith('core.remoteConversationChannels',expect.objectContaining({operation:'local_bridge.owner_review_proposal',connectionId,expectedVersion:2,payload:JSON.stringify({proposal_id:proposalId})}))
    respond({proposal_id:proposalId,project_id:'project-a',state:'reviewed',created_at_ms:1000,updated_at_ms:1002})
    expect(screen.queryByRole('button',{name:'Отметить просмотренным'})).toBeNull()
    expect(screen.queryByRole('button',{name:/запустить задачу/i})).toBeNull()
    fireEvent.click(screen.getByRole('button',{name:'Отозвать локальный доступ'}))
    respond({...grant,state:'revoked',version:3,project_id:'project-a',allow_proposals:true})
    expect(screen.queryByText('Проверить проект')).toBeNull()
  })

})
