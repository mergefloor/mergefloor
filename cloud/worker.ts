/** The hosted version. It signs people in with GitHub, and sends each request to the object of one installation. */
import { Hono, type Context } from 'hono'
import { deleteCookie, getCookie, setCookie } from 'hono/cookie'
import { csrf } from 'hono/csrf'
import { HTTPException } from 'hono/http-exception'
import { secureHeaders } from 'hono/secure-headers'
import { isAllowed, type Env } from './env.ts'
import { endToken, github, GITHUB_ERROR, installationsOf, userToken, type Installation } from './github-app.ts'
import { LOGIN_COOKIE, LOGIN_SECONDS, open, seal, SESSION_COOKIE, SESSION_SECONDS, type Session } from './session.ts'
import { handleWebhook } from './webhook.ts'

export { Account } from './account.ts'

type App = { Bindings: Env; Variables: { session: Session } }
type Ctx = Context<App>
const ACCOUNT_COOKIE = '__Host-account'
const COOKIE = { path: '/', secure: true, httpOnly: true, sameSite: 'Lax' } as const

const app = new Hono<App>()

// GitHub sends webhooks from another origin, so this route comes before the origin check.
app.post('/webhooks/github', (c) => handleWebhook(c.env, c.req.raw))

app.use(csrf())
app.use(secureHeaders({
  contentSecurityPolicy: {
    defaultSrc: ["'self'"], styleSrc: ["'self'", "'unsafe-inline'"], imgSrc: ["'self'", 'data:'],
    frameAncestors: ["'none'"], baseUri: ["'none'"], formAction: ["'self'"],
  },
  strictTransportSecurity: 'max-age=31536000',
  xFrameOptions: 'DENY',
}))
app.use(async (c, next) => {
  await next()
  c.res.headers.set('cache-control', 'no-store')
})

async function page(c: Ctx, name: string): Promise<Response> {
  // The headers of an asset cannot change, so this is a copy.
  const file = await c.env.ASSETS.fetch(new URL(`/${name}.html`, c.req.url))
  return new Response(file.body, file)
}
const callbackUrl = (c: Ctx) => new URL('/auth/callback', c.req.url).href
const random = () => crypto.randomUUID() + crypto.randomUUID()

async function saveSession(c: Ctx, session: Session) {
  setCookie(c, SESSION_COOKIE, await seal(c.env, 'session', session, SESSION_SECONDS), { ...COOKIE, maxAge: SESSION_SECONDS })
}

/** The accounts of this person that can use the service. */
async function readInstallations(c: Ctx, token: string): Promise<Installation[]> {
  const found = (await installationsOf(token)).filter((i) => isAllowed(c.env, i.account))
  await Promise.all(found.map((i) => c.env.ACCOUNTS.get(c.env.ACCOUNTS.idFromName(String(i.id))).begin(i.id, i.account)))
  return found
}

app.get('/login', async (c) => {
  const login = { state: random(), verifier: random() }
  setCookie(c, LOGIN_COOKIE, await seal(c.env, 'login', login, LOGIN_SECONDS), { ...COOKIE, maxAge: LOGIN_SECONDS })
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(login.verifier))
  const challenge = btoa(String.fromCharCode(...new Uint8Array(digest))).replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '')
  return c.redirect(`https://github.com/login/oauth/authorize?${new URLSearchParams({
    client_id: c.env.APP_CLIENT_ID, redirect_uri: callbackUrl(c), state: login.state, code_challenge: challenge, code_challenge_method: 'S256',
  })}`)
})

app.get('/auth/callback', async (c) => {
  const login = await open<{ state: string; verifier: string }>(c.env, 'login', getCookie(c, LOGIN_COOKIE))
  deleteCookie(c, LOGIN_COOKIE, COOKIE)
  const code = c.req.query('code')
  if (!login || !code || c.req.query('state') !== login.state) return c.redirect('/?problem=signin')
  const token = await userToken(c.env, code, callbackUrl(c), login.verifier)
  // GitHub refuses a code that is old or used. A new sign-in solves this.
  if (token === null) return c.redirect('/?problem=signin')
  const user = await github<{ id: number; login: string }>('/user', token)
  await saveSession(c, { userId: user.id, login: user.login, token, installations: await readInstallations(c, token) })
  return c.redirect('/')
})

app.post('/logout', async (c) => {
  const session = await open<Session>(c.env, 'session', getCookie(c, SESSION_COOKIE))
  if (session) {
    await Promise.all(session.installations.map((i) => c.env.ACCOUNTS.get(c.env.ACCOUNTS.idFromName(String(i.id))).forget(session.userId)))
    await endToken(c.env, session.token)
  }
  for (const name of [SESSION_COOKIE, ACCOUNT_COOKIE]) deleteCookie(c, name, COOKIE)
  return c.redirect('/', 303)
})

app.get('/', async (c) => {
  const session = await open<Session>(c.env, 'session', getCookie(c, SESSION_COOKIE))
  if (!session) return page(c, 'signin')
  if (session.installations.length === 0) return page(c, 'install')
  return page(c, 'app')
})

app.use(async (c, next) => {
  const session = await open<Session>(c.env, 'session', getCookie(c, SESSION_COOKIE))
  if (!session) return c.req.path.startsWith('/api/') ? c.json({ error: 'Sign in again' }, 401) : c.redirect('/')
  c.set('session', session)
  await next()
})

/** Reads the accounts again, after a person installed the app on one more account. */
app.post('/accounts/refresh', async (c) => {
  const session = c.get('session')
  await saveSession(c, { ...session, installations: await readInstallations(c, session.token) })
  return c.redirect('/', 303)
})

app.post('/accounts/select', async (c) => {
  const id = Number((await c.req.parseBody()).id)
  if (c.get('session').installations.some((i) => i.id === id)) setCookie(c, ACCOUNT_COOKIE, String(id), { ...COOKIE, maxAge: 365 * 86400 })
  return c.redirect('/', 303)
})

function current(c: Ctx): Installation {
  const { installations } = c.get('session')
  const found = installations.find((i) => String(i.id) === getCookie(c, ACCOUNT_COOKIE)) ?? installations[0]
  if (!found || !isAllowed(c.env, found.account)) throw new HTTPException(403, { message: 'No account' })
  return found
}
const account = (c: Ctx) => c.env.ACCOUNTS.get(c.env.ACCOUNTS.idFromName(String(current(c).id)))
const person = (c: Ctx) => ({ userId: c.get('session').userId, token: c.get('session').token })
const send = (answer: { status: number; body: string }) =>
  new Response(answer.body, { status: answer.status, headers: { 'content-type': 'application/json' } })

app.get('/api/me', (c) => {
  const { login, installations } = c.get('session')
  return c.json({ login, installations, current: current(c).id, installUrl: `https://github.com/apps/${c.env.APP_SLUG}/installations/new` })
})
app.get('/api/dashboard', async (c) => send(await account(c).dashboard(person(c), { ...c.req.query() })))
app.put('/api/areas', async (c) => send(await account(c).setAreas(person(c), await c.req.json().catch(() => null))))
app.post('/api/sync', async (c) => send(await account(c).refresh(person(c))))

app.onError((e, c) => {
  if (e instanceof HTTPException) return c.json({ error: e.message }, e.status)
  // The person sees a code. The log has the same code with the reason, so both can be matched.
  const code = crypto.randomUUID().slice(0, 8)
  const { name, message, stack } = e instanceof Error ? e : new Error(String(e))
  console.error(JSON.stringify({ event: 'request_failed', code, method: c.req.method, path: c.req.path, name, message, stack }))
  // Cloudflare stops all Durable Objects of the account when the free rows of the day are used up.
  if (/free tier/i.test(message)) return problem(c, 503, 'limit', `MergeFloor used its free limit for today. It works again at 00:00 UTC. Code: ${code}`)
  // An error from a Durable Object arrives without its class, so its text decides.
  if (GITHUB_ERROR.test(message)) return problem(c, 502, 'github', `GitHub does not answer now. Try again in a minute. Code: ${code}`)
  return problem(c, 500, 'error', `Something failed here. Try again in a minute. If it stays, send us this code: ${code}`)
})

/** The page and the API get JSON. A person who opened an address gets a page, and never a redirect to the same address. */
async function problem(c: Ctx, status: 500 | 502 | 503, kind: string, text: string): Promise<Response> {
  if (c.req.path.startsWith('/api/') || c.req.path.startsWith('/webhooks/')) return c.json({ error: text }, status)
  const file = await page(c, 'problem')
  return new Response((await file.text()).replace('{{text}}', text).replace('{{kind}}', kind), { status, headers: file.headers })
}

export default app
