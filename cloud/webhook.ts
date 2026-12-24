import type { Env } from './env.ts'
import { isAllowed } from './env.ts'

interface Payload {
  action?: string
  installation?: { id: number; account?: { login: string } }
  repository?: { full_name: string; owner: { login: string } }
}

/** Checks that GitHub signed the exact body. `verify` compares in constant time. */
export async function isSigned(body: ArrayBuffer, header: string | null, secret: string): Promise<boolean> {
  const hex = /^sha256=([0-9a-f]{64})$/.exec(header ?? '')?.[1]
  if (!hex) return false
  const key = await crypto.subtle.importKey('raw', new TextEncoder().encode(secret), { name: 'HMAC', hash: 'SHA-256' }, false, ['verify'])
  return crypto.subtle.verify('HMAC', key, Uint8Array.from(hex.match(/../g)!, (b) => parseInt(b, 16)), body)
}

const INSPECT_EVENTS = new Set(['pull_request', 'pull_request_review', 'check_suite', 'status'])
const CHANGE_EVENTS = new Set(['pull_request', 'pull_request_review'])

export async function handleWebhook(env: Env, request: Request): Promise<Response> {
  const body = await request.arrayBuffer()
  if (!await isSigned(body, request.headers.get('x-hub-signature-256'), env.APP_WEBHOOK_SECRET)) return new Response('Bad signature', { status: 401 })
  const event = request.headers.get('x-github-event') ?? ''
  const payload = JSON.parse(new TextDecoder().decode(body)) as Payload
  const id = payload.installation?.id
  if (!id) return new Response(null, { status: 204 })
  const account = env.ACCOUNTS.get(env.ACCOUNTS.idFromName(String(id)))
  // A removal always works, also for an account that is not allowed any more.
  if (event === 'installation' && payload.action === 'deleted') {
    await account.wipe()
    return new Response(null, { status: 204 })
  }
  const login = payload.installation?.account?.login ?? payload.repository?.owner.login
  if (!login || !isAllowed(env, login)) return new Response(null, { status: 204 })
  if (event === 'installation' || event === 'installation_repositories') {
    await account.begin(id, login)
    await account.changed({ repos: true, access: true })
  } else if (INSPECT_EVENTS.has(event)) {
    await account.changed({ inspect: true, ...(CHANGE_EVENTS.has(event) && { repo: payload.repository?.full_name }) })
  }
  return new Response(null, { status: 204 })
}
