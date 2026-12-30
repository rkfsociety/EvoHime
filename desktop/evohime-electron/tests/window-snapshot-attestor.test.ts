// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createWindowSnapshotAttestor } from '../src/renderer/src/window-snapshot-attestor'

beforeEach(() => {
  document.body.innerHTML='<div id="root"><input type="password"><p id="private">synthetic private data</p><img alt="synthetic file"><canvas></canvas></div>'
  vi.spyOn(document,'visibilityState','get').mockReturnValue('visible')
  // JSDOM cannot paint or resolve Chromium WebKit text-fill. The synthetic
  // style contract deliberately fails when the mask is not mounted.
  vi.spyOn(globalThis,'getComputedStyle').mockImplementation((element,pseudo) => ({
    visibility:pseudo ? 'hidden' : 'visible',
    backgroundImage:'none', borderImageSource:'none',listStyleImage:'none',
    opacity:element.matches('.markdown-message,input,textarea,select,option,img,picture,video,audio,canvas,progress,meter,svg') ? '0' : '1',
    getPropertyValue:() => document.documentElement.hasAttribute('data-eva-window-snapshot-fence') ? 'transparent' : 'rgb(0,0,0)'
  }) as unknown as CSSStyleDeclaration)
  vi.spyOn(globalThis,'requestAnimationFrame').mockImplementation(callback => {
    queueMicrotask(() => callback(0)); return 1
  })
})
afterEach(() => {vi.restoreAllMocks();document.body.replaceChildren()})
describe('deny-by-default window privacy fence',()=>{
  it('does not inspect credentials or free-text values and removes its one-shot mask',async()=>{
    const input=document.querySelector('input')!
    Object.defineProperty(input,'value',{get:()=>{throw new Error('value read forbidden')}})
    const privateText=document.getElementById('private')!
    Object.defineProperty(privateText,'textContent',{get:()=>{throw new Error('text read forbidden')}})
    const fence=createWindowSnapshotAttestor(()=>true)
    const first=await fence.attest()
    expect(first?.kind).toBe('app_window')
    expect(await fence.attest()).toEqual(first)
    expect(document.documentElement.hasAttribute('data-eva-window-snapshot-fence')).toBe(true)
    fence.dispose()
    expect(document.documentElement.hasAttribute('data-eva-window-snapshot-fence')).toBe(false)
    expect(await fence.attest()).toBeNull()
  })
  it('does not trust source-shaped headings inside sanitized raw Markdown HTML',async()=>{
    const host=document.createElement('div')
    host.className='markdown-message'
    host.innerHTML='<div class="settings-modal__window"><div class="provider-hub"><h3 class="settings-page__title">synthetic private heading</h3></div></div>'
    document.body.append(host)
    const spoof=host.querySelector('h3')!
    const getStyle=vi.mocked(getComputedStyle)
    const original=getStyle.getMockImplementation()!
    const fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).not.toBeNull()
    // Simulate inline !important text paint defeating the shield. The fake
    // chrome selector must not bypass the renderer's computed-style guard.
    getStyle.mockImplementation((element,pseudo) => {
      const result=original(element,pseudo)
      if(element!==spoof || pseudo) return result
      return {...result,getPropertyValue:()=> 'rgb(10,20,30)'} as CSSStyleDeclaration
    })
    expect(await fence.attest()).toBeNull()
    fence.dispose()
    getStyle.mockImplementation((element,pseudo) => {
      const result=original(element,pseudo)
      if(element!==host || pseudo) return result
      return {...result,opacity:'1'} as CSSStyleDeclaration
    })
    const opaqueFence=createWindowSnapshotAttestor(()=>true)
    expect(await opaqueFence.attest()).toBeNull()
    opaqueFence.dispose()
  })
  it('invalidates a mutation even when the previous DOM is restored; never remasks',async()=>{
    const fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).not.toBeNull()
    const el=document.getElementById('private')!
    el.setAttribute('class','changed');el.removeAttribute('class')
    expect(await fence.attest()).toBeNull()
    fence.dispose()
  })
  it('accepts an idle moving scene after the owned shield pauses CSS motion',async()=>{
    document.body.innerHTML='<div id="root"><svg id="idle-scene"><circle cx="20" cy="20" r="8"/></svg></div>'
    const fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).not.toBeNull()
    expect(document.querySelector('style')?.textContent).toContain('animation-play-state: paused !important')
    expect(await fence.attest()).not.toBeNull()
    fence.dispose()
  })
  it('rejects hidden and protected states without weakening the redaction fence',async()=>{
    const visibility=vi.spyOn(document,'visibilityState','get').mockReturnValue('hidden')
    expect(await createWindowSnapshotAttestor(()=>true).attest()).toBeNull()
    visibility.mockReturnValue('visible')
    const protectedFence=createWindowSnapshotAttestor(()=>false)
    expect(await protectedFence.attest()).toBeNull()
    protectedFence.dispose()
  })
  it('blocks unknown iframe, shadow root, input interaction and changed geometry',async()=>{
    const frame=document.createElement('iframe')
    document.body.append(frame)
    let fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).toBeNull()
    fence.dispose();frame.remove()
    const host=document.createElement('div')
    host.attachShadow({mode:'open'});document.body.append(host)
    fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).toBeNull()
    fence.dispose();host.remove()
    fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).not.toBeNull()
    window.dispatchEvent(new Event('input'))
    expect(await fence.attest()).toBeNull()
    fence.dispose()
    fence=createWindowSnapshotAttestor(()=>true)
    expect(await fence.attest()).not.toBeNull()
    vi.spyOn(document.getElementById('private')!,'getBoundingClientRect').mockReturnValue({x:4,y:0,width:0,height:0} as DOMRect)
    expect(await fence.attest()).toBeNull()
    fence.dispose()
  })
})
