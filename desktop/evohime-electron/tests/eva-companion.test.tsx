// @vitest-environment jsdom
import { render, cleanup, screen, fireEvent, act } from '@testing-library/react'
import { afterEach, describe, it, expect, vi } from 'vitest'
import type { CoreEvent } from '../src/shared/api'
import { EvaCompanion, evaMood } from '../src/renderer/src/EvaCompanion'
import { DEFAULT_APPEARANCE, themeStyle } from '../src/renderer/src/appearance'

afterEach(()=>{cleanup();vi.useRealTimers()})
function event(taskId:string,eventType:string):CoreEvent {
  return { taskId,eventType,sequenceId:1,payload:'{}',executionEvent:null }
}
describe('Eva companion',()=>{
  it('uses only scoped task events and reports real blocking and offline states',()=>{
    const events=[event('foreign','task.failed'),event('mine','tool.started')]
    expect(evaMood(true,true,'mine',events,false)).toBe('working')
    expect(evaMood(true,true,'mine',events,true)).toBe('waiting')
    expect(evaMood(true,true,'mine',[event('mine','task.queued')],false)).toBe('queued')
    expect(evaMood(true,true,'mine',[event('mine','task.running'),event('mine','task.queued')],false)).toBe('thinking')
    expect(evaMood(true,false,null,events,false)).toBe('idle')
    expect(evaMood(false,true,'mine',events,false)).toBe('offline')
    expect(evaMood(true,true,'mine',[event('mine','child.workflow')],false)).toBe('hive')
    expect(evaMood(true,false,'mine',[event('mine','task.completed')],false)).toBe('success')
  })
  it('uses the packaged canonical portrait and retains the vector fallback on image failure',()=>{
    const view=render(<EvaCompanion mood="idle"/>)
    const portrait=view.container.querySelector('img')
    expect(portrait).toBeTruthy()
    expect(portrait?.getAttribute('src')).toContain('updater-eva-hero')
    fireEvent.error(portrait!)
    expect(view.container.querySelector('img')).toBeNull()
    expect(view.container.querySelector('svg.eva-companion__art')).toBeTruthy()
    expect(screen.getByRole('button')).toBeTruthy()
  })
  it('reserves the prominent appearance only for the empty conversation',()=>{
    const view=render(<EvaCompanion mood="idle" prominent/>)
    expect(screen.getByRole('button').classList.contains('eva-companion--prominent')).toBe(true)
    view.rerender(<EvaCompanion mood="working"/>)
    expect(screen.getByRole('button').classList.contains('eva-companion--prominent')).toBe(false)
  })
  it('announces stable current work only, suppresses chatter and announces important outcomes',()=>{
    vi.useFakeTimers()
    const view=render(<EvaCompanion mood="idle"/>)
    const bubble=()=>view.container.querySelector('.eva-companion__bubble')
    expect(bubble()).toBeNull()
    view.rerender(<EvaCompanion mood="thinking"/>)
    act(()=>vi.advanceTimersByTime(200))
    view.rerender(<EvaCompanion mood="working"/>)
    act(()=>vi.advanceTimersByTime(450))
    expect(bubble()?.textContent).toBeTruthy()
    act(()=>vi.advanceTimersByTime(3200))
    expect(bubble()).toBeNull()
    view.rerender(<EvaCompanion mood="speaking"/>)
    act(()=>vi.advanceTimersByTime(450))
    expect(bubble()).toBeNull()
    view.rerender(<EvaCompanion mood="success"/>)
    act(()=>vi.advanceTimersByTime(150))
    expect(bubble()?.textContent).toBeTruthy()
    view.rerender(<EvaCompanion mood="idle"/>)
    expect(bubble()).toBeNull()
  })
  it('cancels pending automatic speech when the companion is disabled',()=>{
    vi.useFakeTimers()
    const view=render(<EvaCompanion mood="working"/>)
    view.rerender(<EvaCompanion mood="working" appearance={{...DEFAULT_APPEARANCE,companionEnabled:false}}/>)
    act(()=>vi.advanceTimersByTime(5000))
    expect(view.container.querySelector('.eva-companion__bubble')).toBeNull()
  })
  it('honors off, reduced motion and bounded appearance preferences',()=>{
    const view=render(<EvaCompanion mood="idle" appearance={{...DEFAULT_APPEARANCE,companionEnabled:false}}/>)
    expect(screen.queryByRole('button')).toBeNull()
    view.rerender(<EvaCompanion mood="thinking" appearance={{...DEFAULT_APPEARANCE,reduceMotion:true}}/>)
    expect(screen.getByRole('button').classList.contains('eva-companion--still')).toBe(true)
    const style=themeStyle({...DEFAULT_APPEARANCE,companionSize:999,companionIntensity:-100})
    expect(style.companionSize).toBe(104)
    expect(style.companionIntensity).toBe(0)
  })
})
