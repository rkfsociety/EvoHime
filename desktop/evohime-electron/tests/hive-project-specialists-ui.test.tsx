// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { HiveProjectSpecialists, sameSpecialistRetry, specialistDraftPolicyAllowed, specialistPolicySelectable } from '../src/renderer/src/HiveProjectSpecialists'
import type { SpecialistDraft,SpecialistMetadata,SpecialistPage,SpecialistRequest,SpecialistSaveRequest } from '../src/shared/hive-project-specialists'

const mocks=vi.hoisted(()=>({invoke:vi.fn()}))
vi.mock('../src/renderer/src/shell-api',()=>({useShellApi:()=>({invoke:mocks.invoke})}))
vi.mock('../src/renderer/src/i18n',()=>({useT:()=>((s:string)=>s)}))
const binding='a'.repeat(64),hash='b'.repeat(64)
const draft:SpecialistDraft={display_name:'Researcher',role_slug:'researcher',priority:10,state:'active',instruction:'synthetic instruction',model_policy:{kind:'inherit'}}
const row=(project='project-a',state:SpecialistDraft['state']='active'):SpecialistMetadata=>({display_name:draft.display_name,requested_tools:[],assignment_state:null,assignment_block_reason:null,membership:{
  schema_version:1,project_id:project,project_binding_digest:binding,specialist_id:'specialist-a',binding_revision:1,agent_revision:1,agent_hash:hash,profile_id:'profile-a',profile_revision:1,profile_hash:hash,role_slug:draft.role_slug,priority:10,state,model_policy:{kind:'inherit'}}})
const page=(rows:readonly SpecialistMetadata[]):SpecialistPage=>({project_binding_digest:binding,rows,next_after:null,configured_routes:[],inherited_runtime_unavailable_reason:null})
const ok=(result:unknown)=>({ok:true,value:{accepted:true,result}})
const open=()=>fireEvent.click(screen.getByRole('button',{name:/Специалисты проекта/}))
beforeEach(()=>{mocks.invoke.mockReset();vi.stubGlobal('crypto',{randomUUID:()=> '12345678-1234-4234-8234-123456789abc'})})
afterEach(()=>{cleanup();vi.unstubAllGlobals()})
describe('project specialists owner panel',()=>{
  it('separates the specialist name from localized role and state',async()=>{
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([row()])}))
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    const name=await screen.findByText('Researcher')
    const metadata=screen.getByText('Исследователь · Приоритет 10 · Активен')
    expect(name.tagName).toBe('STRONG')
    expect(metadata.tagName).toBe('SMALL')
    expect(name.parentElement).toBe(metadata.parentElement)
    expect(name.parentElement?.classList.contains('hive-specialist-card__identity')).toBe(true)
  })
  it('reads only metadata on explicit open and blocks stale wrong project result',async()=>{
    let complete:(value:unknown)=>void=()=>{}
    mocks.invoke.mockImplementationOnce(()=>new Promise(resolve=>{complete=resolve}))
    const tree=render(<HiveProjectSpecialists key="a" projectId="project-a" projectName="A" enabled/>)
    expect(mocks.invoke).not.toHaveBeenCalled();open()
    expect(mocks.invoke).toHaveBeenLastCalledWith('core.hiveProjectSpecialists',{operation:'list',project_id:'project-a',after:null,limit:16})
    tree.rerender(<HiveProjectSpecialists key="b" projectId="project-b" projectName="B" enabled/>)
    await act(async()=>complete(ok({kind:'list',page:page([row()])})))
    expect(screen.queryByText('Researcher')).toBeNull()
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([])}));open()
    expect(await screen.findByText('В проекте пока нет специалистов.')).toBeTruthy()
    expect(screen.queryByDisplayValue('synthetic instruction')).toBeNull()
  })
  it('archive and restore are explicit reversible edits; unknown result retries identical bytes',async()=>{
    const savedRequests:SpecialistSaveRequest[]=[]
    mocks.invoke.mockImplementation(async(_cmd:string,request:SpecialistRequest)=>{
      if(request.operation==='list')return ok({kind:'list',page:page([row('project-a',savedRequests.length?'archived':'active')])})
      if(request.operation==='get')return ok({kind:'get',specialist:{metadata:row('project-a',savedRequests.length?'archived':'active'),instruction:draft.instruction}})
      if(savedRequests.length===0){savedRequests.push(request);return {ok:true,value:{accepted:false,error_code:'specialist_transport_unknown'}}}
      expect(request).toEqual(savedRequests[0])
      return ok({kind:'save',receipt:{operation_id:request.operation_id,project_id:request.project_id,project_binding_digest:binding,specialist_id:'specialist-a',binding_revision:2,agent:{revision:2,hash},profile_id:'profile-a',profile:{revision:1,hash},state:'archived',committed_at_ms:request.requested_at_ms}})
    })
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    fireEvent.click(await screen.findByRole('button',{name:'Архивировать'}))
    expect(await screen.findByDisplayValue(draft.instruction)).toBeTruthy()
    expect(mocks.invoke.mock.calls.filter(call=>(call[1] as SpecialistRequest).operation==='save')).toHaveLength(0)
    fireEvent.click(screen.getByRole('button',{name:'Сохранить специалиста'}))
    fireEvent.click(await screen.findByRole('button',{name:'Повторить ту же операцию'}))
    expect(await screen.findByRole('button',{name:'Восстановить на паузе'})).toBeTruthy()
    expect(savedRequests[0]?.draft.state).toBe('archived')
    fireEvent.click(screen.getByRole('button',{name:'Восстановить на паузе'}))
    await waitFor(()=>expect(screen.getByLabelText('Состояние')).toHaveProperty('value','paused'))
    expect(mocks.invoke.mock.calls.filter(call=>(call[1] as SpecialistRequest).operation==='save')).toHaveLength(2)
  })
  it('explains unavailable inherited runtime without blocking saving an inherit policy',async()=>{
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:{...page([]),inherited_runtime_unavailable_reason:'specialist_backend_or_route_unavailable'}}))
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    expect(await screen.findByText(/Запуск с наследуемыми настройками недоступен/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button',{name:'Добавить специалиста'}))
    fireEvent.change(screen.getByLabelText('Название'),{target:{value:'Synthetic'}})
    expect(screen.getByText(/Запуск с наследуемыми настройками недоступен/)).toBeTruthy()
    const save=screen.getByRole('button',{name:'Сохранить специалиста'}) as HTMLButtonElement
    expect(save.disabled).toBe(true) // Непустая инструкция обязательна.
    fireEvent.change(screen.getByRole('textbox',{name:/^Инструкция специалиста/}),{target:{value:'Synthetic objective'}})
    expect(save.disabled).toBe(false)
  })
  it('permits only unchanged inactive transitions for a removed pinned route',async()=>{
    const policy={kind:'pinned' as const,route:{backend:'codex_cli' as const,route_ref:'removed',provider:null,provider_profile:null},model:{kind:'inherit' as const},reasoning_effort:{kind:'inherit' as const}}
    const stale={...row(),membership:{...row().membership,model_policy:policy}}
    const edit={metadata:stale,instruction:draft.instruction}
    const pinned={...draft,model_policy:policy}
    expect(specialistDraftPolicyAllowed({...pinned,state:'paused'},edit,[])).toBe(true)
    expect(specialistDraftPolicyAllowed({...pinned,state:'archived'},edit,[])).toBe(true)
    expect(specialistDraftPolicyAllowed(pinned,edit,[])).toBe(false)
    expect(specialistDraftPolicyAllowed({...pinned,state:'paused',instruction:'changed'},edit,[])).toBe(false)
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([stale])}))
    mocks.invoke.mockResolvedValueOnce(ok({kind:'get',specialist:edit}))
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    fireEvent.click(await screen.findByRole('button',{name:'Пауза'}))
    const button=await screen.findByRole('button',{name:'Сохранить специалиста'}) as HTMLButtonElement
    expect(button.disabled).toBe(false)
    expect(button.closest('[data-specialist-navigation-blocked="true"]')).not.toBeNull()
    fireEvent.change(screen.getByLabelText('Состояние'),{target:{value:'active'}})
    expect(button.disabled).toBe(true)
    fireEvent.change(screen.getByLabelText('Состояние'),{target:{value:'archived'}})
    expect(button.disabled).toBe(false)
    fireEvent.click(screen.getByRole('button',{name:'Отмена'}))
    expect(screen.getByRole('button',{name:'Пауза'}).closest('[data-specialist-navigation-blocked="true"]')).toBeNull()
  })
  it('renders reserved/running/unknown assignment conservatively and disables all edits without reading instructions',async()=>{
    const running={...row(),assignment_state:'running' as const,assignment_block_reason:'assignment_execution_not_confirmed_stopped' as const}
    const unknown={...row(),display_name:'Unknown',membership:{...row().membership,specialist_id:'specialist-b'},assignment_state:'unknown' as const,assignment_block_reason:'assignment_unknown_recovery_required' as const}
    const reserved={...row(),display_name:'Reserved',membership:{...row().membership,specialist_id:'specialist-c'},assignment_state:'reserved' as const,assignment_block_reason:'assignment_reserved' as const}
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([running,unknown,reserved])}))
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    expect(await screen.findByText(/Это не подтверждает, что агент сейчас работает/)).toBeTruthy()
    expect(screen.getByText(/Требуется подтверждённое восстановление/)).toBeTruthy()
    expect(screen.getByText(/Назначение зарезервировано/)).toBeTruthy()
    for(const label of ['Редактировать','Пауза','Архивировать'])for(const button of screen.getAllByRole('button',{name:label})){
      expect((button as HTMLButtonElement).disabled).toBe(true)
      fireEvent.click(button)
    }
    expect(mocks.invoke).toHaveBeenCalledTimes(1)
    expect(screen.queryByDisplayValue(draft.instruction)).toBeNull()
  })
  it('refuses a newly blocked get and a save race without inventing recovery',async()=>{
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([row()])}))
    mocks.invoke.mockResolvedValueOnce(ok({kind:'get',specialist:{metadata:{...row(),assignment_state:'unknown',assignment_block_reason:'assignment_unknown_recovery_required'},instruction:draft.instruction}}))
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    fireEvent.click(await screen.findByRole('button',{name:'Редактировать'}))
    expect((await screen.findByRole('alert')).textContent).toContain('Требуется подтверждённое восстановление')
    expect(screen.queryByDisplayValue(draft.instruction)).toBeNull()
    expect((screen.getByRole('button',{name:'Редактировать'}) as HTMLButtonElement).disabled).toBe(true)
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([row()])}))
    fireEvent.click(screen.getByRole('button',{name:'Обновить'}))
    await waitFor(()=>expect((screen.getByRole('button',{name:'Пауза'}) as HTMLButtonElement).disabled).toBe(false))
    mocks.invoke.mockResolvedValueOnce(ok({kind:'get',specialist:{metadata:row(),instruction:draft.instruction}}))
    mocks.invoke.mockResolvedValueOnce({ok:true,value:{accepted:false,error_code:'specialist_assignment_busy_or_unknown'}})
    fireEvent.click(screen.getByRole('button',{name:'Пауза'}))
    fireEvent.click(await screen.findByRole('button',{name:'Сохранить специалиста'}))
    expect((await screen.findByRole('alert')).textContent).toContain('Завершение назначения не подтверждено')
    expect((screen.getByRole('button',{name:'Сохранить специалиста'}) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.queryByRole('button',{name:'Повторить ту же операцию'})).toBeNull()
  })
  it('rejects a stale list lifecycle action when exact get has a different revision or state',async()=>{
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([row()])}))
    const changed=row('project-a','archived')
    mocks.invoke.mockResolvedValueOnce(ok({kind:'get',specialist:{metadata:{...changed,membership:{...changed.membership,binding_revision:2}},instruction:draft.instruction}}))
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    fireEvent.click(await screen.findByRole('button',{name:'Пауза'}))
    expect((await screen.findByRole('alert')).textContent).toContain('Специалист изменён')
    expect(screen.queryByDisplayValue(draft.instruction)).toBeNull()
    expect(mocks.invoke.mock.calls.filter(call=>(call[1] as SpecialistRequest).operation==='save')).toHaveLength(0)
  })
  it('does not silently overwrite CAS failure or use unsupported routes',async()=>{
    mocks.invoke.mockResolvedValueOnce(ok({kind:'list',page:page([row()])}))
    mocks.invoke.mockResolvedValueOnce(ok({kind:'get',specialist:{metadata:row(),instruction:draft.instruction}}))
    mocks.invoke.mockResolvedValueOnce({ok:true,value:{accepted:false,error_code:'specialist_revision_conflict'}})
    render(<HiveProjectSpecialists projectId="project-a" projectName="A" enabled/>);open()
    fireEvent.click(await screen.findByRole('button',{name:'Пауза'}))
    fireEvent.click(await screen.findByRole('button',{name:'Сохранить специалиста'}))
    expect((await screen.findByRole('alert')).textContent).toContain('Специалист изменён')
    expect((screen.getByRole('button',{name:'Сохранить специалиста'}) as HTMLButtonElement).disabled).toBe(true)
    expect(specialistPolicySelectable({kind:'pinned',route:{backend:'codex_cli',route_ref:'codex',provider:null,provider_profile:null},model:{kind:'inherit'},reasoning_effort:{kind:'inherit'}},[])).toBe(false)
    const req:SpecialistSaveRequest={operation:'save',project_id:'project-a',expected_binding_digest:binding,operation_id:'12345678-1234-4234-8234-123456789abc',requested_at_ms:1,specialist_id:null,expected:null,draft}
    expect(sameSpecialistRetry(req,'project-a',binding,draft,null)).toBe(true)
    expect(sameSpecialistRetry(req,'project-a',binding,{...draft,instruction:'changed'},null)).toBe(false)
  })
})
