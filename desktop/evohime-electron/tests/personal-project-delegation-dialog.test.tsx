/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { delegationDraft, PersonalProjectDelegationDialog } from '../src/renderer/src/PersonalProjectDelegationDialog'
import type { PersonalDelegationProposal } from '../src/shared/api'

const mock = vi.hoisted(() => ({invoke: vi.fn()}))
vi.mock('../src/renderer/src/shell-api',()=>({useShellApi:()=>mock}))
const projectId='shell-project-'+'a'.repeat(64)
const proposal: PersonalDelegationProposal = {handoffId:'personal-project-12345678-1234-4123-a123-123456789abc',version:2,projectId,
  projectTitle:'Registered',canonicalWorkspace:'C:\\repo',identityDigest:'b'.repeat(64),sourceTaskId:'accepted-source',objective:'Read package.json',
  proposalDigest:'c'.repeat(64),phase:'proposed'}
Object.defineProperty(HTMLDialogElement.prototype,'showModal',{configurable:true,value:function(this:HTMLDialogElement){this.setAttribute('open','')}})
Object.defineProperty(HTMLDialogElement.prototype,'close',{configurable:true,value:function(this:HTMLDialogElement){this.removeAttribute('open')}})
afterEach(()=>{cleanup();mock.invoke.mockReset()})

it('only reads projects and source history on open/selection; cancellation never dispatches',async()=>{
  mock.invoke.mockImplementation(async (command:string)=>command==='workspace.personalDelegation'?{ok:true,value:{kind:'history',sourceTaskId:'accepted-source',rows:[],hasMore:false}}:{ok:true,value:{selected:null,options:[{name:'Registered',path:'C:\\repo',available:true,lastUsedMs:1,delegationProjectId:projectId},{name:'Unregistered',path:'C:\\other',available:true,lastUsedMs:1}]}})
  const onClose=vi.fn()
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" onClose={onClose} onChatCreated={()=>{}} />)
  await screen.findByRole('option',{name:'Registered'})
  expect(screen.queryByRole('option',{name:'Unregistered'})).toBeNull()
  fireEvent.change(screen.getByLabelText('Проект'),{target:{value:projectId}})
  fireEvent.change(screen.getByLabelText('Краткая задача'),{target:{value:'Read package.json'}})
  expect(mock.invoke.mock.calls).toEqual([['workspace.list',{}],['workspace.personalDelegation',{operation:'history',sourceTaskId:'accepted-source'}]])
  fireEvent.click(screen.getByRole('button',{name:'Закрыть'}))
  expect(onClose).toHaveBeenCalledTimes(1)
  expect(mock.invoke).toHaveBeenCalledTimes(2)
})

it('separately confirms exact proposal and launch; unknown outcome only checks status',async()=>{
  const created=vi.fn()
  mock.invoke.mockImplementation(async (command:string,payload:Record<string,unknown>)=>{
    if(command==='workspace.list')return {ok:true,value:{options:[{name:'Registered',path:'C:\\repo',available:true,lastUsedMs:1,delegationProjectId:projectId}]}}
    if(payload.operation==='history')return {ok:true,value:{kind:'history',sourceTaskId:'accepted-source',rows:[],hasMore:false}}
    if(payload.operation==='prepare')return {ok:true,value:{kind:'proposal',proposal}}
    if(payload.operation==='confirm')return {ok:true,value:{kind:'proposal',proposal:{...proposal,phase:'accepted',version:3}}}
    if(payload.operation==='launch')return {ok:true,value:{kind:'outcome',handoffId:proposal.handoffId,state:'unknown'}}
    return {ok:true,value:{kind:'outcome',handoffId:proposal.handoffId,state:'dispatched',localChatId:'delegated-chat-id'}}
  })
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" onClose={()=>{}} onChatCreated={created}/>)
  await screen.findByRole('option',{name:'Registered'})
  fireEvent.change(screen.getByLabelText('Проект'),{target:{value:projectId}})
  fireEvent.change(screen.getByLabelText('Краткая задача'),{target:{value:'Read package.json'}})
  fireEvent.click(screen.getByRole('button',{name:'Подготовить предложение'}))
  await screen.findByRole('button',{name:'Подтвердить эту цель'})
  expect(mock.invoke).toHaveBeenCalledWith('workspace.personalDelegation',{operation:'prepare',projectId,sourceTaskId:'accepted-source',objective:'Read package.json'})
  expect(screen.queryByRole('button',{name:'Разрешить запуск только на чтение'})).toBeNull()
  fireEvent.click(screen.getByRole('button',{name:'Подтвердить эту цель'}))
  await screen.findByRole('button',{name:'Разрешить запуск только на чтение'})
  expect(mock.invoke).toHaveBeenCalledWith('workspace.personalDelegation',{operation:'confirm',receipt:proposal})
  fireEvent.click(screen.getByRole('button',{name:'Разрешить запуск только на чтение'}))
  await screen.findByRole('button',{name:'Проверить состояние'})
  expect(screen.queryByRole('button',{name:'Разрешить запуск только на чтение'})).toBeNull()
  expect(created).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button',{name:'Проверить состояние'}))
  await waitFor(()=>expect(created).toHaveBeenCalledTimes(1))
  expect(mock.invoke.mock.calls.filter(call=>call[1]?.operation==='launch')).toHaveLength(1)
})

it('restores a completed exact delegation after reopening without dispatching',async()=>{
  const history={kind:'history',sourceTaskId:'accepted-source',hasMore:false,rows:[{handoffId:proposal.handoffId,projectTitle:'Registered',objective:'Read package.json',recordState:'active',dispatchState:'dispatched',executionState:'completed',updatedAtMs:1000,excerpt:'Actual child answer',excerptTruncated:false}]}
  mock.invoke.mockImplementation(async (command:string)=>command==='workspace.list'?{ok:true,value:{options:[]}}:{ok:true,value:history})
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" onClose={()=>{}} onChatCreated={()=>{}} />)
  await screen.findByText('Actual child answer')
  expect(screen.getByText('Задача завершена')).toBeTruthy()
  fireEvent.click(screen.getByRole('button',{name:'Обновить историю'}))
  await waitFor(()=>expect(mock.invoke.mock.calls.filter(call=>call[1]?.operation==='history')).toHaveLength(2))
  expect(mock.invoke.mock.calls.some(call=>['prepare','confirm','launch'].includes(call[1]?.operation))).toBe(false)
})

it.each([['partial','Частичный результат'],['budget_exhausted','Бюджет исчерпан']] as const)('shows %s instead of successful completion',async(state,label)=>{
  const history={kind:'history',sourceTaskId:'accepted-source',hasMore:false,rows:[{handoffId:proposal.handoffId,projectTitle:'Registered',objective:'Read package.json',recordState:'active',dispatchState:'dispatched',executionState:state,updatedAtMs:1000,excerpt:'Remaining work',excerptTruncated:false}]}
  mock.invoke.mockImplementation(async (command:string)=>command==='workspace.list'?{ok:true,value:{options:[]}}:{ok:true,value:history})
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" onClose={()=>{}} onChatCreated={()=>{}} />)
  await screen.findByText('Remaining work')
  expect(screen.getByText(label)).toBeTruthy()
  expect(screen.queryByText('Задача завершена')).toBeNull()
  expect(mock.invoke.mock.calls.some(call=>['prepare','confirm','launch'].includes(call[1]?.operation))).toBe(false)
})

it('prefills only a bounded editable visible objective without any launch',async()=>{
  mock.invoke.mockImplementation(async (command:string)=>command==='workspace.list'?{ok:true,value:{options:[{name:'Registered',path:'C:\\repo',available:true,lastUsedMs:1,delegationProjectId:projectId}]}}:{ok:true,value:{kind:'history',sourceTaskId:'accepted-source',rows:[],hasMore:false}})
  expect(delegationDraft('a'.repeat(513))).toBe('')
  expect(delegationDraft('Read\npackage.json')).toBe('Read package.json')
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" initialObjective="Read package.json" onClose={()=>{}} onChatCreated={()=>{}} />)
  // Choosing a target and explicit confirmations are still required.
  await screen.findByRole('option',{name:'Registered'})
  expect((screen.getByLabelText('Краткая задача') as HTMLInputElement).value).toBe('Read package.json')
  expect(mock.invoke.mock.calls.some(call=>['prepare','confirm','launch'].includes(call[1]?.operation))).toBe(false)
})

it('opens a recovered child only after exact chat identity and workspace selection',async()=>{
  const localChatId='delegated-chat-12345678-1234-4123-a123-123456789abc',path='C:\\repo',onOpenChat=vi.fn()
  const history={kind:'history',sourceTaskId:'accepted-source',hasMore:false,rows:[{handoffId:proposal.handoffId,projectTitle:'Registered',objective:'Read package.json',recordState:'active',dispatchState:'dispatched',executionState:'completed',updatedAtMs:1000,excerpt:'Actual child answer'}]}
  mock.invoke.mockImplementation(async (command:string,payload:Record<string,unknown>)=>{
    if(command==='workspace.list')return {ok:true,value:{options:[]}}
    if(command==='chat.open')return {ok:true,value:{id:localChatId,workspacePath:path}}
    if(command==='workspace.select')return {ok:true,value:{selected:path,options:[]}}
    if(payload.operation==='history')return {ok:true,value:history}
    return {ok:true,value:{kind:'outcome',handoffId:proposal.handoffId,state:'dispatched',localChatId}}
  })
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" onClose={()=>{}} onChatCreated={()=>{}} onOpenChat={onOpenChat} />)
  await screen.findByText('Actual child answer')
  fireEvent.click(screen.getByRole('button',{name:'Открыть рабочий чат'}))
  await waitFor(()=>expect(onOpenChat).toHaveBeenCalledWith(localChatId,path))
  expect(mock.invoke).toHaveBeenCalledWith('chat.open',{chatId:localChatId})
  expect(mock.invoke).toHaveBeenCalledWith('workspace.select',{path})
  expect(mock.invoke.mock.calls.some(call=>call[1]?.operation==='launch')).toBe(false)
})
