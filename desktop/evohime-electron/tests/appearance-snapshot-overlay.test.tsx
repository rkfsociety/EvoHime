// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { hasIntersectingAppearanceOverlay } from '../src/renderer/src/appearance-snapshot-attestor'

afterEach(() => {
  document.body.replaceChildren()
  document.body.removeAttribute('style')
  document.documentElement.removeAttribute('style')
  vi.restoreAllMocks()
})
const crop = {x: 10, y: 10, width: 100, height: 100}
function paint(node: HTMLElement, box: DOMRect): void {
  node.style.visibility = 'visible'
  node.style.opacity = '1'
  vi.spyOn(node, 'getClientRects').mockReturnValue([box] as unknown as DOMRectList)
  vi.spyOn(node, 'getBoundingClientRect').mockReturnValue(box)
}

describe('appearance snapshot external overlay guard', () => {
  it('rejects even pointer-events:none intersecting notices, but not inert background chat content', () => {
    document.documentElement.style.cssText = 'visibility:visible;opacity:1'
    document.body.style.cssText = 'visibility:visible;opacity:1'
    const dialog = document.createElement('section')
    dialog.setAttribute('role','dialog')
    dialog.style.cssText = 'visibility:visible;opacity:1'
    const marker = document.createElement('div')
    dialog.append(marker)
    document.body.append(dialog)
    const background = document.createElement('main')
    background.setAttribute('inert','')
    background.style.cssText = 'visibility:visible;opacity:1'
    const status = document.createElement('div')
    status.setAttribute('role','status')
    background.append(status)
    document.body.append(background)
    paint(status,new DOMRect(30,30,10,10))
    expect(hasIntersectingAppearanceOverlay(marker,dialog,crop)).toBe(false)
    const notice = document.createElement('div')
    notice.setAttribute('role','tooltip')
    notice.style.pointerEvents = 'none'
    document.body.append(notice)
    paint(notice,new DOMRect(40,40,1,1))
    expect(hasIntersectingAppearanceOverlay(marker,dialog,crop)).toBe(true)
    notice.style.opacity = '0'
    expect(hasIntersectingAppearanceOverlay(marker,dialog,crop)).toBe(false)
    const alert = document.createElement('div')
    alert.setAttribute('role','alert')
    dialog.append(alert)
    paint(alert,new DOMRect(15,15,2,2))
    expect(hasIntersectingAppearanceOverlay(marker,dialog,crop)).toBe(true)
  })
})
