import { createServer } from 'node:https'
import { readFileSync, mkdirSync, chmodSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { Store, Failure } from './store.mjs'

const allowedFiles = {
  '/': ['index.html', 'text/html'],
  '/admin/': ['index.html', 'text/html'],
  '/admin': ['index.html', 'text/html'],
  '/register': ['index.html', 'text/html'],
  '/app.js': ['app.js', 'text/javascript'],
  '/app.css': ['app.css', 'text/css'],
  '/rble.svg': ['rble.svg', 'image/svg+xml']
}
const headers = {
  'Cache-Control':'no-store',
  'X-Content-Type-Options':'nosniff',
  'Referrer-Policy':'no-referrer',
  'X-Frame-Options':'DENY',
  'Permissions-Policy':'camera=(), microphone=(), geolocation=()',
  'Content-Security-Policy':"default-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'self'"
}
const limit = 8192
async function body(req) {
  if (req.headers['content-type']?.split(';')[0].trim() !== 'application/json') throw new Failure(415, 'json_required')
  if (Number(req.headers['content-length']) > limit) throw new Failure(413, 'too_large')
  const parts = []
  let bytes = 0
  for await (const chunk of req) {
    bytes += chunk.length
    if (bytes > limit) throw new Failure(413, 'too_large')
    parts.push(chunk)
  }
  let obj
  try { obj = JSON.parse(Buffer.concat(parts).toString('utf8')) } catch { throw new Failure(400,'invalid_input') }
  if (!obj || Array.isArray(obj) || typeof obj !== 'object') throw new Failure(400,'invalid_input')
  return obj
}

function limiter() {
  const buckets = new Map()
  const timer = setInterval(() => {
    for (const [key,bucket] of buckets) if (bucket.until <= Date.now()) buckets.delete(key)
  }, 60000)
  timer.unref()
  return function take(key, limit) {
    let bucket = buckets.get(key)
    if (!bucket || bucket.until <= Date.now()) {
      if (buckets.size >= 10000) throw new Failure(429, 'slow_down')
      bucket = { count:0, until:Date.now()+60000 }
      buckets.set(key, bucket)
    }
    if (++bucket.count > limit) throw new Failure(429,'slow_down')
  }
}

export function createHandler(store, files = fileURLToPath(new URL('./public/', import.meta.url))) {
  const take = limiter()
  return async function handle(req, res) {
    function json(status, data) {
      res.writeHead(status, { ...headers, 'Content-Type':'application/json; charset=utf-8',
        ...(status===429 ? {'Retry-After':'60'} : {}) })
      res.end(JSON.stringify(data))
    }
    const path = req.url.split('?')[0]
    try {
      if (req.method === 'GET' && path === '/healthz') return json(200, {ok:true})
      if (req.method === 'GET' && Object.hasOwn(allowedFiles,path)) {
        const [name, mime] = allowedFiles[path]
        const file = readFileSync(join(files, name))
        res.writeHead(200, { ...headers, 'Content-Type':mime+'; charset=utf-8' })
        return res.end(file)
      }
      if (!path.startsWith('/api/v1/')) throw new Failure(404, 'not_found')
      const ip = req.socket.remoteAddress
      take(ip,180)
      const token = req.headers.authorization?.match(/^Bearer ([\w-]{32})$/)?.[1]
      if (req.method === 'GET') {
        if (path === '/api/v1/me') return json(200, { user:store.auth(token) })
        if (path === '/api/v1/admin') return json(200, store.dashboard(token))
        throw new Failure(404,'not_found')
      }
      if (req.method !== 'POST') throw new Failure(405,'method')
      if (path.startsWith('/api/v1/admin/')) store.auth(token,true)
      if (['/api/v1/login','/api/v1/register','/api/v1/reset'].includes(path)) {
        take(ip+' '+path, path.endsWith('login') ? 15 : 10)
      }
      const input = await body(req)
      if (path === '/api/v1/register') return json(201, await store.register(input))
      if (path === '/api/v1/login') return json(200, await store.login(input))
      if (path === '/api/v1/logout') return json(200, store.logout(token))
      if (path === '/api/v1/password') return json(200, await store.change(token,input))
      if (path === '/api/v1/reset') return json(200, await store.reset(input))
      if (path === '/api/v1/admin/invites') return json(201, store.createInvite(token,input))
      let match = path.match(/^\/api\/v1\/admin\/invites\/([0-9]{1,12})\/revoke$/)
      if (match) return json(200,store.revoke(token, Number(match[1])))
      match = path.match(/^\/api\/v1\/admin\/users\/([0-9]{10})\/(enable|disable|signout|reset|promote|demote)$/)
      if (match) return json(200,store.manage(token, Number(match[1]), match[2]))
      throw new Failure(404,'not_found')
    } catch (e) {
      if (e instanceof Failure) return json(e.status, { error:e.message })
      // Do not print request URLs, bodies, headers, tokens or database records.
      console.error('Account service operation failed')
      return json(500,{error:'server_error'})
    }
  }
}

export function serve(env = process.env) {
  process.umask(0o077)
  const data = env.RBLE_ACCOUNT_DIR || '/accounts'
  const privateDir = env.RBLE_PRIVATE_DIR || '/private'
  for (const dir of [data, privateDir]) mkdirSync(dir,{ recursive:true, mode:0o700 })
  const path = join(data, 'registry.sqlite')
  const store = new Store({ path, privateDir, presence: env.RBLE_PRESENCE_FILE, env })
  chmodSync(path,0o600)
  function tls() {
    return { key:readFileSync(join(privateDir,'key.pem')), cert:readFileSync(join(privateDir,'cert.pem')),
      minVersion:'TLSv1.2' }
  }
  const server = createServer({ ...tls(), maxHeaderSize:8192, requestTimeout:15000, headersTimeout:10000,
    keepAliveTimeout:5000 }, createHandler(store))
  server.maxConnections = 128
  server.setTimeout(20000, socket => socket.destroy())
  process.on('SIGHUP', () => {
    try { server.setSecureContext(tls()); console.log('Account TLS context reloaded') }
    catch { console.error('Certificate reload rejected') }
  })
  for (const signal of ['SIGTERM','SIGINT']) process.once(signal, () => {
    server.close(() => { store.close(); process.exit(0) })
    setTimeout(()=>process.exit(1),15000).unref()
  })
  return server.listen(Number(env.RBLE_ACCOUNT_PORT || 64739),env.RBLE_ACCOUNT_HOST || '127.0.0.1',
    () => console.log('Rble HTTPS accounts ready'))
}
if (process.argv[1] === fileURLToPath(import.meta.url)) serve()
