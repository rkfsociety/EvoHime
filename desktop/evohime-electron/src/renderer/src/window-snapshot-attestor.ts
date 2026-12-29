/**
 * Fail-closed renderer fence for a single own-window screenshot.
 * Never reads input, text, file, URL, accessibility-name or secret values.
 * This is a fixed presentation mask, not a secret-pattern detector.
 */
export type WindowSnapshotRegion = {
  readonly kind: 'app_window'
  readonly navigationOperationId: null
  readonly viewGeneration: null
  readonly presentationEpoch: string
  readonly rect: null
}

const ROOT = 'data-eva-window-snapshot-fence'
const ROOT_SELECTOR = 'html[' + ROOT + '="true"]'
// Audited source-owned static text only. Never whitelist an entire panel,
// a user-provided attribute, markdown, chat content, or arbitrary DOM label.
const PUBLIC_TEXT = [
  '#root .shell > nav.sidebar > .sidebar__brand > h1.sidebar__title',
  '#root .shell > nav.sidebar > nav.sidebar__nav > button.nav-item > span.nav-item__label',
  '#root .shell > main.main > header.topbar > .topbar__identity > h2.topbar__title',
  '#root .shell > main.main > header.topbar .status-pill',
  '#root .shell > main.main > header.topbar summary.topbar__panel-toggle',
  '.settings-modal__window > .settings-modal__header > div > #settings-title',
  '.settings-modal__window > .settings-modal__header > div > .settings-modal__eyebrow',
  '.settings-modal__window .settings-directory button.settings-tabs__item',
  '.settings-modal__window .provider-hub > h3.settings-page__title',
  '.settings-modal__window .provider-hub > .provider-hub__tabs > button',
  '.settings-modal__window .provider-form > .settings-panel__heading > div > h2',
  '.settings-modal__window .provider-form__grid--credentials > label[for="provider-kind"]',
  '.settings-modal__window .provider-form__grid--credentials > label[for="provider-key"]',
  '.settings-modal__window .provider-form__grid--credentials > label[for="provider-url"]',
  '.settings-modal__window .provider-form__grid--credentials > details > label[for="provider-url"]',
  '.settings-modal__window .provider-form__grid--credentials > details > summary',
  '.settings-modal__window .provider-form > .provider-form__actions > button',
  '.settings-modal__window .provider-form > details.provider-form__disclosure > summary',
  '#root .shell .hive-console .hive-map-heading > h3',
  '#root .shell .hive-console .hive-map-heading > ul.hive-map-legend > li',
  '#root .shell .hive-console .hive-work-panel > .hive-work-panel__tabs > button',
  '#root .shell .hive-console label.hive-toolbar__autonomy > span',
  '#root .shell .conversation-chat-column .chat__empty-personal > h2',
  '#root .shell .conversation-chat-column .chat__empty-personal > p'
].join(',')
const PUBLIC_ICON = [
  '#root .shell > nav.sidebar > nav.sidebar__nav > button.nav-item > svg.ui-icon',
  '#root .shell > nav.sidebar > nav.sidebar__nav > button.nav-item > .nav-item__icon > svg.ui-icon',
  '#root .shell > nav.sidebar > .sidebar__brand > button.sidebar__brand-toggle > .sidebar__logo > svg',
  '.settings-modal__window > .settings-modal__header > button.settings-modal__close > svg.ui-icon',
  '.settings-modal__window .settings-directory button.settings-tabs__item > svg.ui-icon',
  '#root .shell .hive-console .hive-map-heading > h3 > svg.ui-icon'
].join(',')
// MarkdownMessage accepts sanitized raw HTML, including class/style attributes.
// Never mistake a source-shaped heading inside such HTML for trusted chrome.
// Hide the entire React-owned ancestor as one composited layer, so descendant
// text, inline styles, graphics and spoofed controls cannot paint through it.
const UNTRUSTED_HTML = '.markdown-message'
const PUBLIC_TEXT_SELECTOR = ':is(' + PUBLIC_TEXT + '):not(' + UNTRUSTED_HTML + ',' + UNTRUSTED_HTML + ' *)'
const MASKED_MEDIA = UNTRUSTED_HTML + ',' + UNTRUSTED_HTML + ' svg,input,textarea,select,option,img,picture,video,audio,canvas,progress,meter,svg:not(:is(' + PUBLIC_ICON + '))'
const UNSUPPORTED = 'iframe,frame,webview,object,embed,portal,dialog[open],foreignObject,[is]'
const HTML_TAGS = new Set(('HTML HEAD BODY TITLE META LINK SCRIPT STYLE DIV SPAN P H1 H2 H3 H4 H5 H6 MAIN ASIDE NAV HEADER FOOTER SECTION ARTICLE BUTTON LABEL INPUT TEXTAREA SELECT OPTION OPTGROUP FORM FIELDSET LEGEND UL OL LI DL DT DD TABLE THEAD TBODY TFOOT TR TH TD CAPTION COL COLGROUP A B STRONG EM I U S SMALL SUB SUP MARK CODE PRE KBD SAMP BR HR DETAILS SUMMARY TIME OUTPUT IMG PICTURE SOURCE VIDEO AUDIO TRACK CANVAS PROGRESS METER BLOCKQUOTE INS DEL ABBR BDI BDO WBR DIALOG TEMPLATE NOSCRIPT').split(' '))
const SAFE_ICON_TAGS = new Set(['svg','path','circle','line','polyline','polygon','rect','g','defs','linearGradient','radialGradient','stop','ellipse','clipPath'])
const MAX_ELEMENTS = 12_000
const CSS = `
${ROOT_SELECTOR}, ${ROOT_SELECTOR} * {
  -webkit-text-fill-color: transparent !important;
  -webkit-text-stroke-color: transparent !important;
  text-shadow: none !important;
  text-decoration-color: transparent !important;
  text-emphasis-color: transparent !important;
  caret-color: transparent !important;
  background-image: none !important;
  border-image-source: none !important;
  list-style-image: none !important;
  list-style-type: none !important;
  -webkit-mask-image: none !important;
  animation-play-state: paused !important;
  transition: none !important;
}
${ROOT_SELECTOR} *::before, ${ROOT_SELECTOR} *::after, ${ROOT_SELECTOR} *::marker,
${ROOT_SELECTOR} *::placeholder, ${ROOT_SELECTOR} *::selection {
  color: transparent !important;
  -webkit-text-fill-color: transparent !important;
  -webkit-text-stroke-color: transparent !important;
  text-shadow: none !important;
  background-image: none !important;
}
${ROOT_SELECTOR} ${PUBLIC_TEXT_SELECTOR} { -webkit-text-fill-color: currentColor !important; }
${ROOT_SELECTOR} :is(${MASKED_MEDIA}) { opacity: 0 !important; }
${ROOT_SELECTOR} *::before, ${ROOT_SELECTOR} *::after, ${ROOT_SELECTOR} *::marker { visibility: hidden !important; content: none !important; }
`
function transparent(value: string): boolean {
  return value === 'transparent' || value === 'rgba(0, 0, 0, 0)'
}
function safeSurface(element: Element): boolean {
  if (element.shadowRoot || element.matches(UNSUPPORTED)) return false
  if (element.namespaceURI === 'http://www.w3.org/1999/xhtml') return HTML_TAGS.has(element.tagName)
  if (element.namespaceURI !== 'http://www.w3.org/2000/svg') return false
  const svg = element.closest('svg')
  if (!svg || svg.closest(UNTRUSTED_HTML) || !svg.matches(PUBLIC_ICON)) return true // entire SVG is hidden by the ancestor opacity
  return SAFE_ICON_TAGS.has(element.localName)
}
function geometry(element: Element): string | null {
  const box = element.getBoundingClientRect()
  const values = [box.x,box.y,box.width,box.height,element.scrollLeft,element.scrollTop]
  return values.every(Number.isFinite) ? values.join(':') : null
}
/** Mask once, then compare the same immutable epoch across all attestations. */
export function createWindowSnapshotAttestor(getReady: () => boolean): {
  readonly attest: () => Promise<WindowSnapshotRegion | null>
  readonly dispose: () => void
} {
  const token = globalThis.crypto.randomUUID()
  let disposed = false
  let invalid = false
  let style: HTMLStyleElement | null = null
  let ownsRoot = false
  let observer: MutationObserver | null = null
  let reference: string | null = null
  const changed = () => { invalid = true }
  const events = ['scroll','resize','blur','focus','focusin','focusout','pointerdown','pointerup','keydown','beforeinput','input','change','compositionstart','compositionend'] as const
  const ready = (): boolean => !disposed && !invalid && getReady() && document.visibilityState === 'visible'
    && !document.querySelector(UNSUPPORTED) && !document.querySelector('[popover]')
    && !document.activeElement?.matches('select,input[type="file"],input[type="color"],input[type="date"],input[type="time"]')
  const measure = (): string | null => {
    if (observer?.takeRecords().length) changed()
    if (!ready() || !style?.isConnected || !style.sheet || document.documentElement.getAttribute(ROOT) !== 'true') return null
    const elements = Array.from(document.querySelectorAll('*'))
    if (elements.length > MAX_ELEMENTS || window.innerWidth < 32 || window.innerHeight < 32) return null
    const parts = [window.innerWidth,window.innerHeight,window.devicePixelRatio,window.scrollX,window.scrollY].join(':')
    const boxes: string[] = [parts]
    for (const element of elements) {
      if (!safeSurface(element)) return null
      const computed = getComputedStyle(element)
      if (computed.backgroundImage !== 'none' || computed.borderImageSource !== 'none'
        || computed.listStyleImage !== 'none') return null
      if ((!element.matches(PUBLIC_TEXT) || element.closest(UNTRUSTED_HTML))
        && !transparent(computed.getPropertyValue('-webkit-text-fill-color'))) return null
      if (element.matches(MASKED_MEDIA) && Number(computed.opacity) !== 0) return null
      for (const pseudo of ['::before','::after']) {
        const paint = getComputedStyle(element,pseudo)
        if (paint.visibility !== 'hidden' || paint.backgroundImage !== 'none') return null
      }
      const box = geometry(element)
      if (box === null) return null
      boxes.push(box)
    }
    return boxes.join('|')
  }
  const dispose = () => {
    if (disposed) return
    disposed = true
    observer?.disconnect()
    for (const event of events) window.removeEventListener(event, changed, true)
    document.removeEventListener('visibilitychange', changed)
    if (ownsRoot) document.documentElement.removeAttribute(ROOT)
    ownsRoot = false
    style?.remove()
  }
  const initialize = (): boolean => {
    if (!ready() || document.documentElement.hasAttribute(ROOT)) return false
    style = document.createElement('style')
    style.textContent = CSS
    document.head.append(style)
    document.documentElement.setAttribute(ROOT, 'true')
    ownsRoot = true
    observer = new MutationObserver(changed)
    observer.observe(document.documentElement, {subtree:true, childList:true, attributes:true, characterData:true})
    for (const event of events) window.addEventListener(event, changed, true)
    document.addEventListener('visibilitychange', changed)
    return true
  }
  return {
    attest: async () => {
      try {
        if (!style && !initialize()) return null
        const before = measure()
        if (before === null || (reference !== null && reference !== before)) return null
        await new Promise<void>(resolve => requestAnimationFrame(() => resolve()))
        await new Promise<void>(resolve => requestAnimationFrame(() => resolve()))
        const after = measure()
        if (after === null || before !== after) return null
        reference ??= after
        return {kind:'app_window',navigationOperationId:null,viewGeneration:null,presentationEpoch:token,rect:null}
      } catch { dispose(); return null }
    },
    dispose
  }
}
