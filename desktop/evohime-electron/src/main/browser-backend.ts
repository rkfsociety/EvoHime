import { app, BrowserWindow, session } from 'electron'
import { createInterface } from 'node:readline'
import { randomUUID } from 'node:crypto'
import { publicBrowserUrl, startPublicBrowserProxy } from './browser-network-policy'

const MAX_TEXT = 16 * 1024
const MAX_ELEMENTS = 128
const MAX_REQUEST = 64 * 1024
const ISOLATED_WORLD = 741

type Request = { id: string; op: string; url?: string; ref?: string; page_ref?: string; text?: string; value?: string; delta?: number }
type Observation = { url: string; title: string; text: string; elements: { ref_id: string; role: string; name: string }[] }

function publicUrlProjection(raw: string): string {
  const url = publicBrowserUrl(raw)
  url.search = ''
  url.hash = ''
  return url.toString()
}

function boundedText(value: unknown, limit: number): value is string {
  return typeof value === 'string' && value.length <= limit
}

function parseRequest(raw: string): Request {
  if (raw.length > MAX_REQUEST) throw new Error('request_too_large')
  const input = JSON.parse(raw) as unknown
  if (!input || typeof input !== 'object' || Array.isArray(input)) throw new Error('invalid_request')
  const value = input as Record<string, unknown>
  const allowed = new Set(['id', 'op', 'url', 'ref', 'page_ref', 'text', 'value', 'delta'])
  if (Object.keys(value).some(key => !allowed.has(key)) || !boundedText(value.id, 128) || !value.id || !boundedText(value.op, 32)) throw new Error('invalid_request')
  return value as Request
}

async function evaluate(window: BrowserWindow, code: string): Promise<unknown> {
  // A separate isolated world owns the node references. Web content never sees
  // or writes an attribute used as a model-facing identifier.
  return window.webContents.executeJavaScriptInIsolatedWorld(ISOLATED_WORLD, [{ code }], false)
}

function snapshotScript(token: string): string {
  return `(() => {
    const name = el => (el.getAttribute('aria-label') || el.getAttribute('placeholder') || el.textContent || '').trim().slice(0, 256);
    const identity = el => JSON.stringify([el.tagName, el.getAttribute('role'), el.getAttribute('type'), el.getAttribute('href'), name(el)]);
    const nodes = Array.from(document.querySelectorAll('a[href],button,input:not([type=password]):not([type=hidden]):not([type=file]),textarea,select,[role=button]'))
      .filter(el => el.isConnected && el.getClientRects().length && !el.disabled && !el.closest('[inert]')).slice(0, ${MAX_ELEMENTS});
    globalThis.__evohimeBrowserSnapshot = { token: ${JSON.stringify(token)}, url: location.href,
      nodes: nodes.map(el => ({ el, identity: identity(el) })), identity };
    return { url: location.href.slice(0,8192), title: document.title.slice(0,512),
      text: (document.body?.innerText || '').slice(0,${MAX_TEXT}),
      elements: nodes.map((el,i) => ({ ref_id:'e'+i, role:el.getAttribute('role') || el.tagName.toLowerCase(), name:name(el) })) };
  })()`
}

function actionScript(request: Request): string {
  if (!request.ref || !/^e\d{1,3}$/.test(request.ref) || !boundedText(request.page_ref, 128)) throw new Error('invalid_element_ref')
  const index = Number(request.ref.slice(1))
  const action = request.op === 'click' ? 'el.click(); return true;' :
    request.op === 'fill' && boundedText(request.text, MAX_TEXT) ? `
      if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) || el.readOnly ||
          ['password','hidden','file','checkbox','radio','submit','button','reset','image'].includes(el.type) ||
          /password|passcode|secret|token|credential|one-time-code|credit.card|cc-number|api.key/i.test([el.name,el.id,el.autocomplete,el.getAttribute('aria-label')].join(' '))) return false;
      const setter = Object.getOwnPropertyDescriptor(el instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype, 'value')?.set;
      if (!setter) return false;
      el.focus(); setter.call(el, ${JSON.stringify(request.text)});
      el.dispatchEvent(new Event('input',{bubbles:true})); el.dispatchEvent(new Event('change',{bubbles:true})); return true;` :
    request.op === 'select' && boundedText(request.value, 1024) ? `
      if (!(el instanceof HTMLSelectElement) || !Array.from(el.options).some(option => option.value === ${JSON.stringify(request.value)} && !option.disabled)) return false;
      el.value = ${JSON.stringify(request.value)};
      el.dispatchEvent(new Event('change',{bubbles:true})); return true;` : ''
  if (!action) throw new Error('invalid_action')
  return `(() => {
    const snapshot = globalThis.__evohimeBrowserSnapshot, entry = snapshot?.nodes[${index}];
    globalThis.__evohimeBrowserSnapshot = null;
    if (!snapshot || snapshot.token !== ${JSON.stringify(request.page_ref)} || snapshot.url !== location.href || !entry) return false;
    const el = entry.el;
    if (!el.isConnected || !el.getClientRects().length || el.disabled || el.closest('[inert]') || snapshot.identity(el) !== entry.identity) return false;
    ${action}
  })()`
}

async function preview(window: BrowserWindow): Promise<string | undefined> {
  try {
    const image = (await window.webContents.capturePage(undefined, { stayHidden: true, stayAwake: true })).resize({ width: 800 })
    const jpeg = image.toJPEG(55)
    return jpeg.length > 0 && jpeg.length <= 192 * 1024 ? jpeg.toString('base64') : undefined
  } catch { return undefined }
}

export async function runBrowserBackend(): Promise<void> {
  app.commandLine.appendSwitch('disable-quic')
  app.commandLine.appendSwitch('force-webrtc-ip-handling-policy', 'disable_non_proxied_udp')
  await app.whenReady()
  const proxy = await startPublicBrowserProxy()
  app.once('will-quit', proxy.close)
  app.on('login', (event, _contents, _details, authInfo, callback) => {
    event.preventDefault()
    if (authInfo.isProxy && authInfo.host === '127.0.0.1' && authInfo.port === proxy.port &&
        authInfo.realm === proxy.realm && authInfo.scheme.toLowerCase() === 'basic') {
      callback(proxy.username, proxy.password)
    } else callback()
  })
  const partition = `evohime-browser-ephemeral-${process.pid}`
  const browserSession = session.fromPartition(partition, { cache: false })
  await browserSession.setProxy({ mode: 'fixed_servers', proxyRules: `http://127.0.0.1:${proxy.port}`, proxyBypassRules: '<-loopback>' })
  // Assert the configured routing is really the authenticated proxy, not DIRECT.
  for (const testUrl of ['https://example.com/', 'http://example.com/', 'http://127.0.0.1/']) {
    const routes = await browserSession.resolveProxy(testUrl)
    if (routes.trim() !== `PROXY 127.0.0.1:${proxy.port}`) throw new Error('proxy_unavailable')
  }
  browserSession.setPermissionRequestHandler((_contents, _permission, callback) => callback(false))
  browserSession.setPermissionCheckHandler(() => false)
  browserSession.on('will-download', event => event.preventDefault())
  browserSession.webRequest.onBeforeRequest({ urls: ['<all_urls>'] }, (details, callback) => {
    // Data/blob subresources are local to the sandboxed document, not a network route.
    if (details.resourceType !== 'mainFrame' && details.resourceType !== 'subFrame' &&
        (details.url.startsWith('data:') || details.url.startsWith('blob:'))) { callback({}); return }
    try { publicBrowserUrl(details.url); callback({}) } catch { callback({ cancel: true }) }
  })
  const window = new BrowserWindow({ show: false, width: 1024, height: 768, focusable: false, webPreferences: {
    partition, sandbox: true, contextIsolation: true, nodeIntegration: false, webSecurity: true, backgroundThrottling: false, devTools: false, disableDialogs: true
  } })
  window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }))
  const checkNavigation = (details: Electron.Event<{ url: string }>) => {
    try { publicBrowserUrl(details.url) } catch { details.preventDefault() }
  }
  window.webContents.on('will-frame-navigate', checkNavigation)
  window.webContents.on('will-redirect', checkNavigation)
  // Electron's authentication and JavaScript dialogs must never open a desktop
  // UI or prompt for credentials. The ephemeral browser cannot use them.
  let lastPage: string | null = null
  let revision = 0
  window.webContents.on('did-start-navigation', details => {
    if (details.isMainFrame && !details.isSameDocument) lastPage = null
  })
  const invalidate = async () => {
    lastPage = null
    try { await evaluate(window, 'globalThis.__evohimeBrowserSnapshot = null') } catch { /* navigating */ }
  }
  const reply = (id: string, value: Record<string, unknown>) => process.stdout.write(`${JSON.stringify({ ...value, id })}\n`)
  const line = createInterface({ input: process.stdin, crlfDelay: Infinity })
  let lastRequest = Date.now()
  const idleTimer = setInterval(() => {
    // Hidden pages cannot run forever after their chat stops using them.
    if (Date.now() - lastRequest > 10 * 60_000) line.close()
  }, 30_000)
  idleTimer.unref()
  line.once('close', () => { clearInterval(idleTimer); if (!window.isDestroyed()) window.destroy(); proxy.close(); app.quit() })
  // A single serial line loop prevents overlapping DOM operations in one tab.
  for await (const raw of line) {
    lastRequest = Date.now()
    let request: Request
    try { request = parseRequest(raw) } catch { reply('', { status: 'rejected', error_code: 'invalid_request' }); continue }
    const { id } = request
    try {
      let result: Record<string, unknown> = {}
      switch (request.op) {
        case 'ready': break
        case 'close': reply(id, { status: 'ok', revision }); line.close(); return
        case 'navigate': {
          const url = publicBrowserUrl(request.url ?? '')
          await invalidate()
          await window.loadURL(url.toString())
          result = { url: publicUrlProjection(window.webContents.getURL()) }
          revision += 1
          break
        }
        case 'snapshot': {
          const url = window.webContents.getURL()
          if (!url || url === 'about:blank') throw new Error('no_page')
          const token = randomUUID()
          const observation = await evaluate(window, snapshotScript(token)) as Observation
          publicBrowserUrl(observation.url)
          if (observation.url !== window.webContents.getURL()) throw new Error('page_changed')
          lastPage = token
          result = { snapshot: { ...observation, url: publicUrlProjection(observation.url) }, page_ref: token }
          break
        }
        case 'click': case 'fill': case 'select': {
          if (!lastPage || request.page_ref !== lastPage) throw new Error('stale_element_ref')
          lastPage = null
          if (await evaluate(window, actionScript(request)) !== true) throw new Error('stale_or_unsupported_element')
          revision += 1
          result = { dispatched: true }
          break
        }
        case 'back': case 'forward': case 'reload': {
          await invalidate()
          const history = window.webContents.navigationHistory
          if (request.op === 'back') {
            if (!history.canGoBack()) throw new Error('no_history')
            history.goBack()
          } else if (request.op === 'forward') {
            if (!history.canGoForward()) throw new Error('no_history')
            history.goForward()
          } else window.webContents.reload()
          revision += 1
          result = { dispatched: true }
          break
        }
        case 'scroll': {
          if (!Number.isInteger(request.delta) || Math.abs(request.delta ?? Infinity) > 10_000) throw new Error('invalid_scroll')
          await invalidate()
          await evaluate(window, `window.scrollBy(0, ${request.delta})`)
          revision += 1
          result = { dispatched: true }
          break
        }
        case 'invalidate': await invalidate(); break
        case 'preview': {
          const image = await preview(window)
          if (image) result = { preview_jpeg: image, url: publicUrlProjection(window.webContents.getURL()) }
          break
        }
        default: throw new Error('unsupported_operation')
      }
      reply(id, { status: 'ok', revision, ...result })
    } catch (error) {
      // Only fixed codes leave this process, never native errors containing
      // host details, credentials or arbitrary website strings.
      const code = error instanceof Error && /^[a-z_]{1,64}$/.test(error.message) ? error.message : 'backend_error'
      reply(id, { status: 'rejected', revision, error_code: code })
    }
  }
}
