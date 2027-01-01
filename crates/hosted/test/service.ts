/** Starts the real Worker in Miniflare, with a fake GitHub behind it. */
import { createHmac, generateKeyPairSync } from 'node:crypto'
import { globSync } from 'node:fs'
import { join } from 'node:path'
import { convertV4MiniflareOptions, Miniflare, Response as MfResponse, type Request as MfRequest } from 'miniflare'

const crate = join(import.meta.dirname, '..')
/** `worker-build --release` makes this folder. */
const build = join(crate, 'build')
const WEBHOOK_SECRET = 'webhook-secret'
const SCRIPT = 'mergefloor'
export const ORIGIN = 'https://app.test'

interface FakeRepo { prs: number; /** This many PRs changed just now. */ updatedNow?: number; /** GitHub answers each read of this repo with an error. */ isBroken?: boolean; issueRepo?: string; /** Adds a PR that merged just now. */ isFresh?: boolean }
/** What the fake GitHub knows: installations with repos, and people with the repos that they can see. */
export const world = {
  installations: { 1: { account: 'acme', repos: { 'acme/web': { prs: 3 }, 'acme/secret-plan': { prs: 2, issueRepo: 'acme/secret-plan' } } },
    2: { account: 'globex', repos: { 'globex/rocket': { prs: 4 } } }, 3: { account: 'stranger', repos: { 'stranger/x': { prs: 1 } } },
    4: { account: 'hooli', repos: { 'hooli/good': { prs: 1 }, 'hooli/broken': { prs: 1, isBroken: true } } }, 5: { account: 'gone', repos: {} }, 6: { account: 'initech', repos: { 'initech/app': { prs: 3 } } } } as Record<number, { account: string; repos: Record<string, FakeRepo> }>,
  people: {
    ada: { id: 11, sees: { 1: ['acme/web', 'acme/secret-plan'] } }, bob: { id: 12, sees: { 1: ['acme/web'] } },
    gil: { id: 13, sees: { 2: ['globex/rocket'] } }, sam: { id: 14, sees: { 3: ['stranger/x'] } }, hal: { id: 15, sees: { 4: ['hooli/good', 'hooli/broken'] } }, ivy: { id: 16, sees: { 6: ['initech/app'] } }, dee: { id: 17, sees: { 1: ['acme/web'] } },
  } as Record<string, { id: number; sees: Record<number, string[]> }>,
  requests: [] as string[],
  endedTokens: [] as string[],
  /** GitHub answers people with a rate limit. */
  isLimited: false,
  /** Makes the answers of the GraphQL API slow, so a test can act while a step waits for GitHub. */
  slowGraphql: 0,
}

const json = (body: unknown, status = 200) => new MfResponse(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } })
const iso = (hoursAgo: number) => new Date(Date.now() - hoursAgo * 3_600_000).toISOString()
/** Small pages, so the tests cover the cursors. */
const PAGE = 2
const LARGE_PAGE = 100

function pullRequests(repo: string, fake: FakeRepo, cursor: string | null, openOnly: boolean) {
  const all = Array.from({ length: fake.prs }, (_, i) => ({
    number: i + 1, title: `Work on ${repo}`, url: `https://github.com/${repo}/pull/${i + 1}`, isDraft: false, reviewDecision: null, author: { login: 'dev' },
    createdAt: iso(i * 0.5 + 30), updatedAt: iso(i < (fake.updatedNow ?? 0) ? 0 : i * 0.5 + 1), mergedAt: i === 0 ? null : iso(i * 0.5 + 1), closedAt: i === 0 ? null : iso(i * 0.5 + 1),
  }))
  if (fake.isFresh) all.unshift({ ...all[0], number: 100, updatedAt: iso(0), mergedAt: iso(0), closedAt: iso(0) })
  const wanted = all.filter((p) => !openOnly || p.closedAt === null)
  const from = Number(cursor ?? 0)
  const size = fake.prs > 100 ? LARGE_PAGE : PAGE
  return { nodes: wanted.slice(from, from + size), pageInfo: { hasNextPage: from + size < wanted.length, endCursor: String(from + size) } }
}

function graphql(installation: number, body: { query: string; variables?: Record<string, unknown> }) {
  const repos = world.installations[installation].repos
  const rateLimit = { cost: 1, remaining: 4900, resetAt: iso(-1) }
  const v = body.variables ?? {}
  if (v.owner) {
    const name = `${v.owner}/${v.name}`
    if (repos[name].isBroken) return null
    return { rateLimit, repository: { pullRequests: pullRequests(name, repos[name], v.cursor as string | null, v.states !== null && v.states !== undefined) } }
  }
  const data: Record<string, unknown> = { rateLimit }
  for (const [, alias, owner, repo, inner] of body.query.matchAll(/(r\d+): repository\(owner:"([^"]+)",name:"([^"]+)"\) \{ (.*)/g)) {
    const name = `${owner}/${repo}`
    if (inner.startsWith('pullRequests(')) data[alias] = { pullRequests: { nodes: pullRequests(name, repos[name], null, false).nodes.slice(0, 1) } }
    else data[alias] = Object.fromEntries([...inner.matchAll(/(p(\d+)): pullRequest/g)].map(([, p]) => [p, {
      isDraft: false, reviewDecision: null, mergeable: 'MERGEABLE', commits: { nodes: [{ commit: { statusCheckRollup: { state: 'SUCCESS' } } }] },
      timelineItems: { nodes: [null] },
      closingIssuesReferences: { nodes: [null, { url: `https://github.com/${repos[name].issueRepo ?? 'acme/secret-plan'}/issues/9`, number: 9, title: 'Secret title', createdAt: iso(90) }] },
    }]))
  }
  return data
}

async function outbound(request: MfRequest): Promise<MfResponse> {
  const url = new URL(request.url)
  if (url.pathname === '/graphql' && world.slowGraphql) await new Promise((r) => setTimeout(r, world.slowGraphql))
  const bearer = request.headers.get('authorization')?.replace(/^bearer /i, '') ?? ''
  // A request of an installation ends with its id, so a test can count one account only.
  world.requests.push(`${request.method} ${url.pathname}${bearer.startsWith('inst-') ? ` ${bearer.slice(5)}` : ''}`)
  if (!request.headers.get('user-agent')) return json({ message: 'User agent required' }, 403)
  if (url.pathname === '/login/oauth/access_token') {
    const { code, code_verifier } = await request.json() as { code: string; code_verifier: string }
    return world.people[code] && code_verifier ? json({ access_token: `user-${code}` }) : json({ error: 'bad_verification_code' })
  }
  if (url.pathname === '/rate_limit') {
    const quota = { limit: 5000, remaining: 4900, reset: Math.floor(Date.now() / 1000) + 3600 }
    return json({ resources: { graphql: quota, core: quota } })
  }
  const token = /^\/app\/installations\/(\d+)\/access_tokens$/.exec(url.pathname)
  if (token?.[1] === '5') return json({ message: 'Not Found' }, 404)
  if (token) return bearer.split('.').length === 3 ? json({ token: `inst-${token[1]}`, expires_at: iso(-1) }, 201) : json({}, 401)
  if (bearer.startsWith('inst-')) {
    const id = Number(bearer.slice(5))
    if (url.pathname === '/installation/repositories') {
      return json({ repositories: Object.keys(world.installations[id].repos).map((full_name) => ({ full_name, topics: ['focus-product'], private: true, fork: false, archived: false, pushed_at: null })) })
    }
    if (url.pathname === '/graphql') {
      world.requests.push(`graphql ${id}`)
      const data = graphql(id, await request.json() as { query: string })
      return json(data ? { data } : { errors: [{ message: 'Something went wrong' }] })
    }
  }
  if (url.pathname === '/applications/client/token') {
    world.endedTokens.push((await request.json() as { access_token: string }).access_token)
    return new MfResponse(null, { status: 204 })
  }
  if (world.endedTokens.includes(bearer)) return json({ message: 'Bad credentials' }, 401)
  const person = world.people[bearer.replace(/^user-/, '')]
  if (!person) return json({ message: 'Bad credentials' }, 401)
  if (url.pathname === '/user') return json({ id: person.id, login: bearer.slice(5) })
  if (world.isLimited) return new MfResponse('{}', { status: 403, headers: { 'x-ratelimit-remaining': '0' } })
  if (url.pathname === '/user/installations') {
    return json({ installations: Object.keys(person.sees).map((id) => ({ id: Number(id), account: { login: world.installations[Number(id)].account } })) })
  }
  const repos = /^\/user\/installations\/(\d+)\/repositories$/.exec(url.pathname)
  if (repos) return person.sees[Number(repos[1])] ? json({ repositories: person.sees[Number(repos[1])].map((full_name) => ({ full_name })) }) : json({ message: 'Not Found' }, 404)
  return json({ message: 'Not Found' }, 404)
}

export async function startService() {
  const { privateKey } = generateKeyPairSync('rsa', { modulusLength: 2048, privateKeyEncoding: { type: 'pkcs8', format: 'pem' }, publicKeyEncoding: { type: 'spki', format: 'pem' } })
  const service = new Miniflare(convertV4MiniflareOptions({
    name: SCRIPT, compatibilityDate: '2026-12-01', modulesRoot: build,
    // The first module is the entry. The names of the folders in `snippets` change with each version of `worker`.
    modules: [...['index.js', 'index_bg.js', ...globSync('snippets/**/*.js', { cwd: build })].map((file) => ({ type: 'ESModule' as const, path: join(build, file) })),
      { type: 'CompiledWasm', path: join(build, 'index_bg.wasm') }],
    durableObjects: { ACCOUNTS: { className: 'AccountData', useSQLite: true } },
    assets: { directory: join(crate, '../../public'), binding: 'ASSETS', routerConfig: { has_user_worker: true }, assetConfig: { html_handling: 'none' } },
    bindings: {
      APP_ID: '1', APP_SLUG: 'test', APP_CLIENT_ID: 'client', APP_CLIENT_SECRET: 'secret', APP_PRIVATE_KEY: privateKey, APP_WEBHOOK_SECRET: WEBHOOK_SECRET,
      SESSION_SECRET: Buffer.alloc(32, 7).toString('base64url'), ALLOWED_ACCOUNTS: 'acme, Globex, hooli, gone, initech', WEBHOOK_WAIT_MS: '400',
    },
    outboundService: outbound,
  }))
  await service.ready
  return service
}

/** A small browser: it keeps the cookies of one person. */
export function createBrowser(service: Miniflare) {
  const cookies = new Map<string, string>()
  return {
    cookies,
    async go(path: string, init: { method?: string; body?: string; headers?: Record<string, string> } = {}) {
      const res = await service.dispatchFetch(ORIGIN + path, {
        ...init, redirect: 'manual', headers: { origin: ORIGIN, cookie: [...cookies].map(([k, v]) => `${k}=${v}`).join('; '), ...init.headers },
      })
      for (const line of res.headers.getSetCookie()) {
        const [, name, value] = /^([^=]+)=([^;]*)/.exec(line)!
        if (value === '' || /max-age=0/i.test(line)) cookies.delete(name)
        else cookies.set(name, value)
      }
      return res
    },
    async signIn(person: string) {
      const login = await this.go('/login')
      const { searchParams } = new URL(login.headers.get('location')!)
      return this.go(`/auth/callback?code=${person}&state=${searchParams.get('state')}`)
    },
    async dashboard(query = 'window=30d') {
      const res = await this.go(`/api/dashboard?${query}`)
      return { status: res.status, text: await res.text() }
    },
  }
}

export const sign = (body: string, secret = WEBHOOK_SECRET) => `sha256=${createHmac('sha256', secret).update(body).digest('hex')}`
export const webhook = (service: Miniflare, event: string, payload: object, signature?: string) => {
  const body = JSON.stringify(payload)
  return service.dispatchFetch(`${ORIGIN}/webhooks/github`, { method: 'POST', body, headers: { 'x-github-event': event, 'x-hub-signature-256': signature ?? sign(body) } })
}

/** Reads again until `isDone`. It fails when that never occurs, so a test cannot pass by waiting. */
export async function until<T>(read: () => Promise<T>, isDone: (value: T) => boolean, tries = 200): Promise<T> {
  for (let i = 0; i < tries; i++) {
    const value = await read()
    if (isDone(value)) return value
    await new Promise((r) => setTimeout(r, 200))
  }
  throw new Error(`Not done after ${tries * 0.2} seconds: ${isDone}`)
}

/** Sends a command to the object of an installation, as the Worker does. */
export async function command(service: Miniflare, installation: number, body: object): Promise<{ status: number; text: string }> {
  const accounts = await service.getDurableObjectNamespace('ACCOUNTS')
  const res = await accounts.get(accounts.idFromName(String(installation))).fetch('https://account/', { method: 'POST', body: JSON.stringify(body) })
  return { status: res.status, text: await res.text() }
}
/** The rows that an account stores, and the ones that it used today. */
export const rows = async (service: Miniflare, installation: number) =>
  JSON.parse((await command(service, installation, { do: 'rows' })).text) as { stored: number; read: number; written: number }
/** Removes the object of an installation from memory, as Cloudflare does some seconds after a request. */
export const forgetObject = (service: Miniflare, installation: number) =>
  service.unsafeEvictDurableObject(SCRIPT, 'AccountData', { name: String(installation) })
