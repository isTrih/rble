// Bun example. One process per bot. No dependency or privileged member token.
import { Database } from "bun:sqlite"
import { createHash } from "node:crypto"

type Event = {
  type: string
  cursor: number
  event_id: string
  schema_version: number
  payload: { instance: string, channel: number, text?: string }
}
type Page = { items: Event[], cursor: number, more: boolean }
type Profile = { id: number, revision: number, scope: { events: string[], capabilities: string[] } }

class Permanent extends Error {}
const hash = (value: string) => createHash("sha256").update(value).digest("hex")

async function run() {
  process.umask(0o077)
  const server = new URL(process.env.RBLE_ORIGIN ?? "https://chat.trih.top:64739")
  const token = process.env.RBLE_BOT_TOKEN
  if (server.protocol !== "https:" || server.pathname !== "/" || server.search || server.hash ||
      server.username || server.password || !token || !/^rble_bot_[a-zA-Z0-9_-]{43}$/.test(token)) {
    throw new Permanent()
  }
  const api = new URL("/api/v1/bot/", server)
  const headers = { Authorization: "Bearer " + token }
  const call = async <T>(path: string, body?: object): Promise<T> => {
    const response = await fetch(new URL(path, api), {
      method: body ? "POST" : "GET",
      headers: body ? { ...headers, "Content-Type": "application/json" } : headers,
      body: body && JSON.stringify(body), redirect: "error", signal: AbortSignal.timeout(10000),
    })
    if (!response.ok) {
      await response.body?.cancel()
      if (response.status === 429 || response.status >= 500) throw Error()
      // A revoked grant or rejected reply must not become a retry storm.
      throw new Permanent()
    }
    return response.json() as Promise<T>
  }

  const db = new Database(process.env.RBLE_BOT_STATE ?? "ping.sqlite", { create: true })
  db.run("CREATE TABLE IF NOT EXISTS progress (bot TEXT PRIMARY KEY, cursor INTEGER NOT NULL) STRICT")
  const save = db.prepare("INSERT INTO progress VALUES (?,?) ON CONFLICT(bot) DO UPDATE SET cursor=max(cursor,excluded.cursor)")
  let backoff = 1000
  while (true) {
    try {
      const me = await call<Profile>("me")
      const can = (name: string) => me.scope.capabilities.includes(name)
      if (!me.scope.events.includes("message.sent") || !can("read_text") || !can("send_messages")) throw new Permanent()
      const key = hash([api.origin,me.id,me.revision].join("/"))
      const previous = db.query("SELECT cursor FROM progress WHERE bot=?").get(key) as { cursor: number } | null
      let cursor = previous?.cursor ?? 0
      function advance(next: number) {
        if (!Number.isSafeInteger(next) || next < cursor) throw new Permanent()
        if (next > cursor) save.run(key, next)
        cursor = next
      }
      const handle = async (event: Event) => {
        if (event.cursor <= cursor) return
        if (event.schema_version !== 1) throw new Permanent()
        if (event.type === "message.sent" && event.payload.text?.trim() === "!ping") {
          const { instance, channel } = event.payload
          const body = can("send_cards") ? { text: "Pong", card: { title: "Pong", icon: "🏓" } } : { text: "Pong" }
          // A crash between the POST and checkpoint can safely repeat the same nonce.
          await call("messages", { instance, channel, message: { nonce: hash(event.event_id), body } })
        }
        advance(event.cursor)
      }
      for (;;) {
        const page = await call<Page>("events?cursor=" + cursor)
        for (const event of page.items) await handle(event)
        advance(page.cursor) // include filtered rows, even on an empty page
        if (!page.more) break
      }

      // Start precisely at the REST watermark, including events committed
      // while the WebSocket handshake is in flight. Bound the in-memory queue.
      const url = new URL("ws?cursor=" + cursor, api)
      url.protocol = "wss:"
      const ws = new WebSocket(url, { headers })
      let work = Promise.resolve()
      let queued = 0, failed = false
      let failure: unknown
      await new Promise<void>(resolve => {
        const handshake = setTimeout(() => ws.close(), 10000)
        ws.onclose = () => { clearTimeout(handshake); resolve() }
        ws.onerror = () => ws.close()
        ws.onmessage = ({ data }) => {
          if (failed) return
          if (queued >= 32) { failed = true; ws.close(); return }
          queued++
          work = work.then(async () => {
            if (failure) return
            const event = JSON.parse(String(data))
            if (event.type === "ready") {
              clearTimeout(handshake)
              advance(event.cursor)
              backoff = 1000
              console.log("Ready")
            } else {
              await handle(event)
            }
          }).catch(err => { failed = true; failure = err; ws.close() }).finally(() => queued--)
        }
      })
      await work
      if (failure) throw failure
    } catch (err) {
      if (err instanceof Permanent) throw err
    }
    await Bun.sleep(backoff + Math.random() * 500)
    backoff = Math.min(60000, backoff * 2)
  }
}

run().catch(() => {
  console.error("Bot stopped. Check the HTTPS origin, bot grant and local state.")
  process.exitCode = 1
})
