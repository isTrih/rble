import { DatabaseSync } from 'node:sqlite'
import { argon2, createHash, randomBytes, randomInt, timingSafeEqual } from 'node:crypto'
import { promisify } from 'node:util'
import { existsSync, readFileSync, unlinkSync, writeFileSync, statSync } from 'node:fs'
import { join } from 'node:path'

const derive = promisify(argon2)
const key = () => randomBytes(24).toString('base64url')
const hash = text => createHash('sha256').update(text).digest('hex')
const now = () => Math.floor(Date.now() / 1000)
const dummySalt = randomBytes(16)
const dummyDigest = randomBytes(32)
export class Failure extends Error {
  constructor(status, code) { super(code); this.status = status }
}
function check(ok, status = 400, code = 'invalid_input') {
  if (!ok) throw new Failure(status, code)
}
const validName = name => typeof name === 'string' &&
  /^[a-zA-Z0-9_\u4e00-\u9fff][a-zA-Z0-9_.\-\u4e00-\u9fff]{2,31}$/u.test(name) &&
  !/^(superuser|system|root|administrator|rble)$/i.test(name)
function validPassword(password) {
  check(typeof password === 'string' && [...password].length >= 12 && password.length <= 128 &&
    password.trim().length > 0 && !/[\u0000-\u001f\u007f]/u.test(password), 400, 'invalid_password')
}
function validCode(code) {
  check(typeof code === 'string' && /^[A-Za-z0-9_-]{8,128}$/.test(code), 400, 'invalid_invite')
}
function publicUser(row) {
  return { id: row.id, username: row.username, role: row.role, disabled: Boolean(row.disabled),
    createdAt: row.created_at, lastLoginAt: row.last_login }
}

// Keep peak memory bounded on small servers. The same parameters are used by AccountRegistry.cpp.
let running = 0
async function digest(password, salt) {
  check(running < 2, 503, 'busy')
  running++
  try {
    return await derive('argon2id', { message: Buffer.from(password), nonce: salt, parallelism: 1,
      tagLength: 32, memory: 19456, passes: 2 })
  } finally { running-- }
}

export class Store {
  constructor({ path, privateDir, presence, env = {}, clock = now }) {
    this.clock = clock
    this.presence = presence
    this.db = new DatabaseSync(path, { timeout: 1200 })
    this.db.exec('PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;')
    this.db.exec(`
      CREATE TABLE IF NOT EXISTS accounts(
        id INTEGER PRIMARY KEY CHECK (id >= 1000000000 AND id < 2000000000),
        username TEXT NOT NULL, login TEXT NOT NULL UNIQUE,
        role TEXT NOT NULL CHECK(role IN ('admin','user')),
        salt BLOB NOT NULL CHECK(length(salt)=16), digest BLOB NOT NULL CHECK(length(digest)=32),
        disabled INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL, last_login INTEGER
      ) STRICT;
      CREATE TABLE IF NOT EXISTS invites(
        id INTEGER PRIMARY KEY, hash TEXT NOT NULL UNIQUE, label TEXT NOT NULL, source TEXT NOT NULL,
        max_uses INTEGER NOT NULL CHECK(max_uses>0), used INTEGER NOT NULL DEFAULT 0,
        expires_at INTEGER, revoked INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL
      ) STRICT;
      CREATE TABLE IF NOT EXISTS sessions(
        hash TEXT PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts(id),
        expires_at INTEGER NOT NULL
      ) STRICT;
      CREATE INDEX IF NOT EXISTS sessions_user ON sessions(account);
      CREATE TABLE IF NOT EXISTS resets(
        account INTEGER PRIMARY KEY REFERENCES accounts(id), hash TEXT NOT NULL UNIQUE, expires_at INTEGER NOT NULL
      ) STRICT;
      CREATE TABLE IF NOT EXISTS audit(
        id INTEGER PRIMARY KEY, at INTEGER NOT NULL, actor INTEGER, action TEXT NOT NULL, target INTEGER
      ) STRICT;
    `)
    this.bootstrapFile = privateDir && join(privateDir, 'first-admin.invite')
    const hasAdmin = this.get("SELECT id FROM accounts WHERE role='admin'")
    if (!hasAdmin && this.bootstrapFile) {
      if (!existsSync(this.bootstrapFile)) writeFileSync(this.bootstrapFile, key(), { flag:'wx', mode:0o600 })
      const code = readFileSync(this.bootstrapFile, 'utf8').trim()
      this.seed(code, 'bootstrap', 1, null)
      this.run("UPDATE invites SET revoked=1 WHERE source='bootstrap' AND hash<>?", hash(code))
    } else if (hasAdmin && this.bootstrapFile && existsSync(this.bootstrapFile)) {
      unlinkSync(this.bootstrapFile)
    }
    const seed = env.RBLE_INVITE_CODE_FILE ? readFileSync(env.RBLE_INVITE_CODE_FILE, 'utf8').trim() : env.RBLE_INVITE_CODE
    if (seed) this.seed(seed, 'environment', Number(env.RBLE_INVITE_USES || 1), Number(env.RBLE_INVITE_HOURS || 168))
  }
  get(sql, ...params) { return this.db.prepare(sql).get(...params) }
  all(sql, ...params) { return this.db.prepare(sql).all(...params) }
  run(sql, ...params) { return this.db.prepare(sql).run(...params) }
  close() { this.db.close() }
  atomic(fn) {
    this.db.exec('BEGIN IMMEDIATE')
    try {
      const result = fn()
      this.db.exec('COMMIT')
      return result
    } catch (err) { this.db.exec('ROLLBACK'); throw err }
  }
  audit(actor, action, target) {
    this.run('INSERT INTO audit(at,actor,action,target) VALUES(?,?,?,?)', this.clock(), actor, action, target)
  }
  seed(code, source, count, hours) {
    validCode(code)
    check(Number.isInteger(count) && count >= 1 && count <= 1000)
    check(hours === null || (Number.isInteger(hours) && hours >= 1 && hours <= 8760))
    this.run(`INSERT OR IGNORE INTO invites(hash,label,source,max_uses,expires_at,created_at)
              VALUES(?,?,?,?,?,?)`, hash(code), source, source, count, hours ? this.clock()+3600*hours : null, this.clock())
  }
  activeInvite(code) {
    validCode(code)
    const row = this.get(`SELECT * FROM invites WHERE hash=? AND revoked=0 AND used<max_uses
                          AND (expires_at IS NULL OR expires_at>?)`, hash(code), this.clock())
    check(row, 400, 'invalid_invite')
    return row
  }
  async register({ username, password, inviteCode }) {
    check(validName(username), 400, 'invalid_username')
    validPassword(password)
    this.activeInvite(inviteCode)
    const salt = randomBytes(16)
    const proof = await digest(password, salt)
    const result = this.atomic(() => {
      // Recheck after hashing. Assignment and use-count deduction succeed together.
      const invite = this.activeInvite(inviteCode)
      const login = username.toLowerCase()
      check(!this.get('SELECT id FROM accounts WHERE login=?', login), 409, 'name_taken')
      const admin = invite.source === 'bootstrap'
      if (admin) check(!this.get("SELECT id FROM accounts WHERE role='admin'"), 400, 'invalid_invite')
      let id
      do { id = randomInt(1000000000, 2000000000) } while (this.get('SELECT id FROM accounts WHERE id=?', id))
      this.run(`INSERT INTO accounts(id,username,login,role,salt,digest,created_at) VALUES(?,?,?,?,?,?,?)`,
        id, username, login, admin ? 'admin' : 'user', salt, proof, this.clock())
      this.run('UPDATE invites SET used=used+1 WHERE id=?', invite.id)
      if (admin) this.run("UPDATE invites SET revoked=1 WHERE source='bootstrap'")
      this.audit(id, admin ? 'bootstrap' : 'register', invite.id)
      return this.issue(id)
    })
    if (result.user.role === 'admin' && this.bootstrapFile && existsSync(this.bootstrapFile)) {
      unlinkSync(this.bootstrapFile)
    }
    return result
  }
  issue(id) {
    const row = this.get('SELECT * FROM accounts WHERE id=? AND disabled=0', id)
    check(row, 401, 'unauthorized')
    const token = key()
    const expiresAt = this.clock() + (row.role === 'admin' ? 3600 : 86400)
    this.run('DELETE FROM sessions WHERE expires_at<=?', this.clock())
    this.run(`DELETE FROM sessions WHERE account=? AND rowid NOT IN
      (SELECT rowid FROM sessions WHERE account=? ORDER BY rowid DESC LIMIT 7)`, id, id)
    this.run('INSERT INTO sessions VALUES(?,?,?)', hash(token), id, expiresAt)
    this.run('UPDATE accounts SET last_login=? WHERE id=?', this.clock(), id)
    return { token, expiresAt, user: publicUser({ ...row, last_login:this.clock() }) }
  }
  async login({ username, password }) {
    check(typeof username === 'string' && username.length <= 32 &&
      typeof password === 'string' && password.length <= 128, 401, 'bad_login')
    const row = this.get('SELECT * FROM accounts WHERE login=?', username.toLowerCase())
    const proof = await digest(password, row?.salt || dummySalt)
    check(timingSafeEqual(proof, row?.digest || dummyDigest) && row && !row.disabled, 401, 'bad_login')
    return this.atomic(() => {
      check(this.get('SELECT id FROM accounts WHERE id=? AND revision=? AND disabled=0', row.id, row.revision), 401, 'bad_login')
      this.audit(row.id, 'login', row.id)
      return this.issue(row.id)
    })
  }
  auth(token, admin = false) {
    check(typeof token === 'string' && token.length === 32, 401, 'unauthorized')
    const row = this.get(`SELECT a.* FROM accounts a JOIN sessions s ON a.id=s.account
      WHERE s.hash=? AND s.expires_at>? AND a.disabled=0`, hash(token), this.clock())
    check(row, 401, 'unauthorized')
    check(!admin || row.role === 'admin', 403, 'forbidden')
    return publicUser(row)
  }
  logout(token) {
    this.run('DELETE FROM sessions WHERE hash=?', hash(token))
    return { ok:true }
  }
  invalidate(id) {
    this.run('UPDATE accounts SET revision=revision+1 WHERE id=?', id)
    this.run('DELETE FROM sessions WHERE account=?', id)
    this.run('DELETE FROM resets WHERE account=?', id)
  }
  async change(token, { currentPassword, newPassword }) {
    const user = this.auth(token)
    validPassword(newPassword)
    check(typeof currentPassword === 'string' && currentPassword.length <= 128, 401, 'bad_login')
    const row = this.get('SELECT salt,digest FROM accounts WHERE id=?', user.id)
    check(timingSafeEqual(await digest(currentPassword,row.salt), row.digest), 401, 'bad_login')
    const salt = randomBytes(16)
    const proof = await digest(newPassword, salt)
    return this.atomic(() => {
      this.auth(token)
      this.run('UPDATE accounts SET salt=?,digest=? WHERE id=?', salt, proof, user.id)
      this.invalidate(user.id)
      this.audit(user.id, 'password', user.id)
      return this.issue(user.id)
    })
  }
  async reset({ resetCode, newPassword }) {
    validPassword(newPassword)
    check(typeof resetCode === 'string' && resetCode.length === 32, 400, 'bad_reset')
    const find = () => this.get(`SELECT r.account FROM resets r JOIN accounts a ON a.id=r.account
       WHERE r.hash=? AND r.expires_at>? AND a.disabled=0`, hash(resetCode), this.clock())
    check(find(), 400, 'bad_reset')
    const salt = randomBytes(16)
    const proof = await digest(newPassword, salt)
    return this.atomic(() => {
      const row = find()
      check(row, 400, 'bad_reset')
      this.run('UPDATE accounts SET salt=?,digest=? WHERE id=?', salt, proof, row.account)
      this.invalidate(row.account)
      this.audit(row.account, 'password_reset', row.account)
      return { ok:true }
    })
  }
  createInvite(token, { label = '', code = key(), maxUses = 1, hours = 24 }) {
    const actor = this.auth(token, true)
    validCode(code)
    check(typeof label === 'string' && label.trim().length <= 50 && !/[\x00-\x1f]/.test(label))
    check(Number.isInteger(maxUses) && maxUses >= 1 && maxUses <= 1000)
    check(Number.isInteger(hours) && hours >= 1 && hours <= 8760)
    return this.atomic(() => {
      check(!this.get('SELECT id FROM invites WHERE hash=?', hash(code)), 409, 'code_taken')
      const expiresAt = this.clock()+hours*3600
      const { lastInsertRowid:id } = this.run(`INSERT INTO invites(hash,label,source,max_uses,expires_at,created_at)
          VALUES(?,?,'admin',?,?,?)`, hash(code), label.trim(), maxUses, expiresAt, this.clock())
      this.audit(actor.id, 'invite', id)
      return { id, code, maxUses, expiresAt }
    })
  }
  revoke(token, id) {
    const actor = this.auth(token, true)
    return this.atomic(() => {
      const result = this.run("UPDATE invites SET revoked=1 WHERE id=? AND revoked=0 AND source<>'bootstrap'", id)
      check(result.changes, 404, 'not_found')
      this.audit(actor.id, 'revoke_invite', id)
      return { ok:true }
    })
  }
  manage(token, id, action) {
    const actor = this.auth(token, true)
    check(actor.id !== id, 409, 'self_lockout')
    check(['disable','enable','signout','reset','promote','demote'].includes(action))
    return this.atomic(() => {
      const target = this.get('SELECT * FROM accounts WHERE id=?', id)
      check(target, 404, 'not_found')
      check(!target.disabled || action === 'enable', 409, 'disabled')
      if (action === 'disable' || action === 'enable')
        this.run('UPDATE accounts SET disabled=? WHERE id=?', Number(action==='disable'), id)
      if (action === 'promote' || action === 'demote')
        this.run('UPDATE accounts SET role=? WHERE id=?', action==='promote'?'admin':'user', id)
      this.invalidate(id)
      this.audit(actor.id, action, id)
      if (action === 'reset') {
        // Invalidate the previous password immediately, including for native voice logins.
        this.run('UPDATE accounts SET salt=?,digest=? WHERE id=?', randomBytes(16), randomBytes(32), id)
        const code = key()
        const expiresAt = this.clock()+900
        this.run('INSERT INTO resets VALUES(?,?,?)', id, hash(code), expiresAt)
        return { resetCode:code, expiresAt }
      }
      return { ok:true }
    })
  }
  dashboard(token) {
    this.auth(token, true)
    let online = null
    try {
      if (this.presence && Date.now()-statSync(this.presence).mtimeMs < 12000)
        online = new Set(JSON.parse(readFileSync(this.presence,'utf8')).map(r=>r.id))
    } catch { /* Voice service starting or unavailable */ }
    const users = this.all('SELECT id,username,role,disabled,created_at,last_login FROM accounts ORDER BY created_at DESC')
      .map(r=>({ ...publicUser(r), online:online?.has(r.id) ?? null }))
    const invites = this.all(`SELECT id,label,source,max_uses AS maxUses,used,expires_at AS expiresAt,
      revoked,created_at AS createdAt FROM invites WHERE source<>'bootstrap' ORDER BY id DESC`)
    const audit = this.all('SELECT id,at,actor,action,target FROM audit ORDER BY id DESC LIMIT 100')
    return { users, invites, audit, serverTime:this.clock(), presence:online !== null }
  }
}
