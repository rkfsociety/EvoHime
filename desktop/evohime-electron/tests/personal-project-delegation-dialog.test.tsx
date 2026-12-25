/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { PersonalProjectDelegationDialog } from '../src/renderer/src/PersonalProjectDelegationDialog'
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

it('only reads projects on open/selection and cancellation never dispatches',async()=>{
  mock.invoke.mockResolvedValue({ok:true,value:{selected:null,options:[{name:'Registered',path:'C:\\repo',available:true,lastUsedMs:1,delegationProjectId:projectId},{name:'Unregistered',path:'C:\\other',available:true,lastUsedMs:1}]}})
  const onClose=vi.fn()
  render(<PersonalProjectDelegationDialog sourceTaskId="accepted-source" onClose={onClose} onChatCreated={()=>{}} />)
  await screen.findByRole('option',{name:'Registered'})
  expect(screen.queryByRole('option',{name:'Unregistered'})).toBeNull()
  fireEvent.change(screen.getByLabelText('Проект'),{target:{value:projectId}})
  fireEvent.change(screen.getByLabelText('Краткая задача'),{target:{value:'Read package.json'}})
  expect(mock.invoke.mock.calls).toEqual([['workspace.list',{}]])
  fireEvent.click(screen.getByRole('button',{name:'Закрыть'}))
  expect(onClose).toHaveBeenCalledTimes(1)
  expect(mock.invoke).toHaveBeenCalledTimes(1)
})

it('separately confirms exact proposal and launch; unknown outcome only checks status',async()=>{
  const created=vi.fn()
  mock.invoke.mockImplementation(async (command:string,payload:Record<string,unknown>)=>{
    if(command==='workspace.list')return {ok:true,value:{options:[{name:'Registered',path:'C:\\repo',available:true,lastUsedMs:1,delegationProjectId:projectId}]}}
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
