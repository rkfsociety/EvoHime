// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest'
import { appShortcutAction, isOrdinaryComposerTarget } from '../src/renderer/src/app-shortcuts'

function action(code: string, extra: KeyboardEventInit = {}, target: EventTarget = document.body, helpOpen = false) {
  let result: ReturnType<typeof appShortcutAction> = null
  const handler = (event: Event) => { result = appShortcutAction(event as KeyboardEvent, helpOpen) }
  window.addEventListener('keydown', handler, { once:true })
  target.dispatchEvent(new KeyboardEvent('keydown', { code, ctrlKey:true, bubbles:true, cancelable:true, ...extra }))
  window.removeEventListener('keydown', handler)
  return result
}
afterEach(() => document.body.replaceChildren())

describe('Eva app-local keyboard shortcuts', () => {
  it('matches exact physical Ctrl+B and Ctrl+Shift+S (not T), including RU keyboard layout', () => {
    expect(action('KeyB', {key:'и'})).toBe('sidebar')
    expect(action('KeyS', {shiftKey:true,key:'Ы'})).toBe('sidebar')
    expect(action('KeyT', {shiftKey:true})).toBeNull()
    expect(action('KeyS')).toBeNull()
    expect(action('KeyS', {shiftKey:true,altKey:true})).toBeNull()
    expect(action('KeyB', {repeat:true})).toBeNull()
    expect(action('KeyB', {isComposing:true})).toBeNull()
    expect(action('KeyB', {ctrlKey:false,metaKey:true})).toBeNull()
  })
  it('maps only real local destinations and leaves unsupported actions alone', () => {
    expect(action('KeyN')).toBe('new_chat')
    expect(action('KeyO',{shiftKey:true})).toBe('new_chat')
    expect(action('KeyT')).toBe('browser')
    expect(action('KeyL')).toBe('browser_address')
    expect(action('KeyU',{altKey:true})).toBeNull()
    expect(action('Slash')).toBe('help')
    expect(action('KeyP',{shiftKey:true})).toBeNull()
    expect(action('KeyA',{shiftKey:true})).toBeNull()
    expect(action('KeyR',{altKey:true})).toBeNull()
  })
  it('allows only Ctrl+Shift+S from the real ordinary composer without changing its draft or focus', () => {
    document.body.innerHTML='<div id="root"><div class="shell"><main class="main"><div class="conversation-chat-column"><section class="chat"><div class="composer"><div class="composer__content"><div class="composer__inner"><div class="composer__box"><div class="composer__prompt-row"><textarea id="task-prompt"></textarea></div></div></div></div></div></section></div></main></div></div>'
    const prompt=document.querySelector<HTMLTextAreaElement>('#task-prompt')!
    prompt.value='synthetic unsent draft'
    prompt.focus()
    prompt.setSelectionRange(3,8)
    expect(isOrdinaryComposerTarget(prompt)).toBe(true)
    expect(action('KeyS',{shiftKey:true},prompt)).toBe('sidebar')
    expect(action('KeyB',{},prompt)).toBeNull()
    expect(action('KeyS',{shiftKey:true,isComposing:true},prompt)).toBeNull()
    expect(action('KeyN',{},prompt)).toBeNull()
    expect(prompt.value).toBe('synthetic unsent draft')
    expect(document.activeElement).toBe(prompt)
    expect([prompt.selectionStart,prompt.selectionEnd]).toEqual([3,8])
    prompt.disabled=true
    expect(action('KeyS',{shiftKey:true},prompt)).toBeNull()
    prompt.disabled=false
    prompt.closest('section')!.classList.add('markdown-message')
    expect(action('KeyS',{shiftKey:true},prompt)).toBeNull()
  })
  it('does not steal editing, browser or modal keys; only the real browser address accepts Ctrl+L', () => {
    document.body.innerHTML='<textarea></textarea><section class="browser-session-panel"><input type="url"><button>Go</button></section><div role="dialog"><button>Close</button></div>'
    const input=document.querySelector('textarea')!
    expect(action('KeyB',{},input)).toBeNull()
    expect(action('KeyS',{shiftKey:true},input)).toBeNull()
    expect(action('KeyT',{},document.querySelector('.browser-session-panel button')!)).toBeNull()
    const address=document.querySelector('input')!
    expect(action('KeyL',{},address)).toBe('browser_address')
    address.disabled=true
    expect(action('KeyL',{},address)).toBeNull()
    expect(action('KeyN',{},document.querySelector('[role=dialog] button')!)).toBeNull()
    expect(action('Slash',{},document.querySelector('[role=dialog] button')!,true)).toBe('help')
    expect(action('KeyB',{},document.querySelector('[role=dialog] button')!,true)).toBeNull()
    const stop=(event:Event)=>event.preventDefault()
    document.body.addEventListener('keydown',stop,{once:true})
    expect(action('KeyB')).toBeNull()
  })
})
