import { lookup } from 'node:dns/promises'
import { randomBytes, timingSafeEqual } from 'node:crypto'
import { createServer, request as httpRequest, type IncomingHttpHeaders } from 'node:http'
import { connect, isIP, type Socket } from 'node:net'

const MAX_URL = 8 * 1024
const BLOCKED_HOSTS = new Set(['localhost', 'localhost.localdomain', 'metadata', 'metadata.google.internal', 'metadata.goog'])
const HTTP_METHODS = new Set(['GET', 'HEAD', 'POST', 'OPTIONS'])
const HOP_HEADERS = new Set(['connection', 'proxy-connection', 'proxy-authorization', 'proxy-authenticate', 'transfer-encoding', 'upgrade', 'keep-alive', 'te', 'trailer'])

/** Restrict this browser to public IPv4. IPv6 (including mapped IPv4) fails closed. */
export function isPublicBrowserIp(address: string): boolean {
  if (isIP(address) !== 4) return false
  const [a = 0, b = 0, c = 0] = address.split('.').map(Number)
  return !(a === 0 || a === 10 || a === 127 || a >= 224 ||
    (a === 100 && b >= 64 && b <= 127) ||
    (a === 169 && b === 254) || (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && (b === 168 || (b === 0 && (c === 0 || c === 2)) || (b === 88 && c === 99))) ||
    (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) ||
    (a === 203 && b === 0 && c === 113))
}

export function publicBrowserUrl(raw: string): URL {
  if (!raw || raw.length > MAX_URL) throw new Error('invalid_url')
  const url = new URL(raw)
  if (url.protocol !== 'http:' && url.protocol !== 'https:') throw new Error('scheme_denied')
  if (url.username || url.password) throw new Error('credentials_in_url_denied')
  if (url.port) throw new Error('nonstandard_port_denied')
  const host = url.hostname.toLowerCase().replace(/\.$/, '')
  if (BLOCKED_HOSTS.has(host) || !host.includes('.') || host.endsWith('.localhost') ||
      host.endsWith('.local') || host.endsWith('.internal') || host.endsWith('.home.arpa') ||
      host.startsWith('[') || (isIP(host) !== 0 && !isPublicBrowserIp(host))) {
    throw new Error('private_host_denied')
  }
  return url
}

export async function resolvePublicBrowserIp(url: URL): Promise<string> {
  const hostname = url.hostname.toLowerCase().replace(/\.$/, '')
  if (isIP(hostname)) {
    if (!isPublicBrowserIp(hostname)) throw new Error('private_ip_denied')
    return hostname
  }
  const addresses = await lookup(hostname, { all: true, family: 4, verbatim: true })
  if (!addresses.length || addresses.some(({ address }) => !isPublicBrowserIp(address))) throw new Error('resolved_private_ip_denied')
  const ip = addresses[0]?.address
  if (!ip) throw new Error('resolved_private_ip_denied')
  return ip
}

function headersForForwarding(headers: IncomingHttpHeaders): IncomingHttpHeaders {
  const connection = typeof headers.connection === 'string' ? headers.connection.split(',').map(x => x.trim().toLowerCase()) : []
  return Object.fromEntries(Object.entries(headers).filter(([name]) => !HOP_HEADERS.has(name) && !connection.includes(name)))
}

/**
 * Private worker-owned HTTP(S) proxy. Every connection resolves and pins a
 * verified numeric address; Chromium cannot perform a second DNS lookup for
 * the destination. TLS remains end-to-end between Chromium and the website.
 */
export async function startPublicBrowserProxy(): Promise<{ port: number; username: string; password: string; realm: string; close: () => void }> {
  const username = 'eva'
  const password = randomBytes(32).toString('hex')
  const realm = 'eva-' + randomBytes(12).toString('hex')
  const authorization = Buffer.from('Basic ' + Buffer.from(username + ':' + password).toString('base64'))
  const challenge = 'Basic realm="' + realm + '"'
  const authenticated = (headers: IncomingHttpHeaders): boolean => {
    const header = headers['proxy-authorization']
    if (typeof header !== 'string') return false
    const observed = Buffer.from(header)
    return observed.length === authorization.length && timingSafeEqual(observed, authorization)
  }
  const sockets = new Set<Socket>()
  const track = (socket: Socket) => {
    sockets.add(socket)
    socket.setTimeout(30_000, () => socket.destroy())
    socket.once('close', () => sockets.delete(socket))
    socket.on('error', () => socket.destroy())
  }
  const server = createServer({ headersTimeout: 10_000, requestTimeout: 30_000, maxHeaderSize: 16 * 1024 }, (incoming, outgoing) => {
    if (!authenticated(incoming.headers)) {
      outgoing.writeHead(407, { 'Proxy-Authenticate': challenge, 'Connection': 'close' })
      outgoing.end()
      return
    }
    if (!HTTP_METHODS.has(incoming.method ?? '')) {
      outgoing.writeHead(405, { 'Connection': 'close' }); outgoing.end(); return
    }
    void (async () => {
      try {
        const url = publicBrowserUrl(incoming.url ?? '')
        if (url.protocol !== 'http:') throw new Error('http_proxy_scheme_denied')
        const ip = await resolvePublicBrowserIp(url)
        if (incoming.destroyed || outgoing.destroyed) return
        const remote = httpRequest({ hostname: ip, port: 80, method: incoming.method ?? 'GET',
          path: url.pathname + url.search, headers: { ...headersForForwarding(incoming.headers), host: url.host }, agent: false, timeout: 30_000 }, response => {
          outgoing.writeHead(response.statusCode ?? 502, headersForForwarding(response.headers))
          response.pipe(outgoing)
        })
        remote.on('socket', track)
        remote.on('timeout', () => remote.destroy())
        remote.on('error', () => { if (!outgoing.headersSent) outgoing.writeHead(502); outgoing.end() })
        outgoing.on('close', () => remote.destroy())
        incoming.pipe(remote)
      } catch {
        if (!outgoing.headersSent) outgoing.writeHead(403)
        outgoing.end()
      }
    })()
  })
  server.on('connection', track)
  server.maxConnections = 32
  server.on('upgrade', (_req, socket) => socket.destroy())
  server.on('connect', (incoming, client, head) => {
    if (!authenticated(incoming.headers)) {
      client.end('HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: ' + challenge + '\r\nConnection: close\r\nContent-Length: 0\r\n\r\n')
      return
    }
    void (async () => {
      try {
        // CONNECT is allowed only for a normal HTTPS destination.
        const authority = incoming.url ?? ''
        if (!/^[a-zA-Z0-9.\-]+:443$/.test(authority)) throw new Error('invalid_connect')
        const url = publicBrowserUrl('https://' + authority)
        const ip = await resolvePublicBrowserIp(url)
        if (client.destroyed) return
        const remote = connect({ host: ip, port: 443, family: 4 })
        track(remote)
        client.on('close', () => remote.destroy())
        remote.on('close', () => client.destroy())
        remote.once('connect', () => {
          if (client.destroyed) { remote.destroy(); return }
          client.write('HTTP/1.1 200 Connection Established\r\n\r\n')
          if (head.length) remote.write(head)
          remote.pipe(client)
          client.pipe(remote)
        })
      } catch {
        if (!client.destroyed) client.end('HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n')
      }
    })()
  })
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => { server.removeListener('error', reject); resolve() })
  })
  const address = server.address()
  if (!address || typeof address === 'string') { server.close(); throw new Error('proxy_unavailable') }
  let closed = false
  return { port: address.port, username, password, realm, close: () => {
    if (closed) return
    closed = true
    for (const socket of sockets) socket.destroy()
    server.close()
  } }
}
