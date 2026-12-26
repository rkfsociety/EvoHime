/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { HiveProjectInstructionEditor } from '../src/renderer/src/HiveProjectInstructionEditor'

const mock=vi.hoisted(()=>({invoke:vi.fn()}))
vi.mock('../src/renderer/src/shell-api',()=>({useShellApi:()=>mock}))
afterEach(()=>{cleanup();mock.invoke.mockReset()})

it('opens one project, reads its revision, and saves only the explicit bounded draft',async()=>{
  mock.invoke.mockImplementation(async (_command:string,payload:Record<string,unknown>)=>({ok:true,value:{
    projectId:payload.projectId,text:payload.operation==='get'?'Old rule':payload.text,revision:payload.operation==='get'?5:6,bindingDigest:'a'.repeat(64)
  }}))
  render(<><HiveProjectInstructionEditor projectId="alpha" projectName="Alpha" enabled/><HiveProjectInstructionEditor projectId="beta" projectName="Beta" enabled/></>)
  expect(mock.invoke).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button',{name:'Инструкция Королевы — Alpha'}))
  const textarea=await screen.findByRole('textbox')
  expect(mock.invoke).toHaveBeenCalledWith('core.hiveProjectInstruction',{operation:'get',projectId:'alpha'})
  fireEvent.change(textarea,{target:{value:'я'.repeat(4097)}})
  expect((screen.getByRole('button',{name:'Сохранить инструкцию'}) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.change(textarea,{target:{value:'New rule'}})
  fireEvent.click(screen.getByRole('button',{name:'Сохранить инструкцию'}))
  await screen.findByText('Инструкция сохранена')
  expect(mock.invoke).toHaveBeenCalledWith('core.hiveProjectInstruction',{operation:'save',projectId:'alpha',text:'New rule',expectedRevision:5,expectedBindingDigest:'a'.repeat(64)})
  expect(mock.invoke.mock.calls.some(call=>call[1]?.projectId==='beta')).toBe(false)
})

it('preserves the draft when the Core does not confirm saving',async()=>{
  mock.invoke.mockResolvedValueOnce({ok:true,value:{projectId:'alpha',text:'Saved',revision:3,bindingDigest:'a'.repeat(64)}})
  mock.invoke.mockResolvedValueOnce({ok:false,code:'protocol-error',message:'Инструкция изменилась. Обновите её перед сохранением.'})
  render(<HiveProjectInstructionEditor projectId="alpha" projectName="Alpha" enabled/>)
  fireEvent.click(screen.getByRole('button',{name:'Инструкция Королевы — Alpha'}))
  const textbox=await screen.findByRole('textbox')
  fireEvent.change(textbox,{target:{value:'Draft'}})
  fireEvent.click(screen.getByRole('button',{name:'Сохранить инструкцию'}))
  await screen.findByRole('alert')
  expect((textbox as HTMLTextAreaElement).value).toBe('Draft')
  expect(screen.queryByText('Инструкция сохранена')).toBeNull()
  expect(mock.invoke).toHaveBeenCalledTimes(2)
})
