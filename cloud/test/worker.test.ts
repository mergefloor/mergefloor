import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import type { Miniflare } from 'miniflare'
import { createBrowser, startService, until, webhook, world } from './service.ts'

let service: Miniflare
before(async () => { service = await startService() })
after(() => service.dispose())

const loaded = (repos: number) => (d: { text: string }) => {
  const answer = JSON.parse(d.text)
  return answer.repos?.length === repos && answer.historyLoads === 0 && answer.repos.every((r: { syncedAt: number | null }) => r.syncedAt) && answer.factory.stations.unknown.count === 0
}
const signedIn = async (person: string) => {
  const browser = createBrowser(service)
  await browser.signIn(person)
  return browser
}

test('without a sign-in, there is a sign-in page and no data', async () => {
  const browser = createBrowser(service)
  assert.match(await (await browser.go('/')).text(), /Sign in with GitHub/)
  assert.equal((await browser.dashboard()).status, 401)
  assert.equal((await browser.go('/api/me')).status, 401)
})

test('the sign-in refuses a wrong state, a wrong code, and a cookie that someone changed', async () => {
  const browser = createBrowser(service)
  await browser.go('/login')
  assert.equal((await browser.go('/auth/callback?code=ada&state=wrong')).headers.get('location'), '/?problem=signin')
  assert.equal(browser.cookies.has('__Host-session'), false)
  assert.equal((await browser.signIn('nobody')).headers.get('location'), '/?problem=github')
  const login = createBrowser(service)
  await login.go('/login')
  login.cookies.set('__Host-session', login.cookies.get('__Host-login')!)
  assert.equal((await login.dashboard()).status, 401)
  const ada = await signedIn('ada')
  ada.cookies.set('__Host-session', ada.cookies.get('__Host-session')!.replace(/.{4}$/, 'AAAA'))
  assert.equal((await ada.dashboard()).status, 401)
})

test('a person signs in, and the first read finds all PRs', async () => {
  const ada = await signedIn('ada')
  const res = await ada.go('/')
  assert.match(await res.text(), /data-mode="cloud"/)
  assert.match(res.headers.get('content-security-policy')!, /default-src 'self'/)
  assert.match(res.headers.get('cache-control')!, /no-store/)
  // The issues are the last part of the first read.
  const { text } = await until(() => ada.dashboard(), (d) => loaded(2)(d) && JSON.parse(d.text).lead.issues > 0)
  const answer = JSON.parse(text)
  assert.deepEqual([answer.total.open, answer.total.current.merged, answer.factory.stations.ready.count], [2, 3, 2])
  assert.deepEqual(answer.topicAreas, ['Product'])
  assert.equal(answer.lead.issues, 1)
  assert.deepEqual(JSON.parse((await ada.dashboard('window=30d&path=total.open')).text), { path: 'total.open', value: 2 })
})

test('a person never sees a repo that GitHub does not show to them', async () => {
  const ada = await signedIn('ada')
  await until(() => ada.dashboard(), loaded(2))
  const bob = await signedIn('bob')
  const { status, text } = await bob.dashboard()
  assert.equal(status, 200)
  assert.deepEqual(JSON.parse(text).tracked, ['acme/web'])
  assert.doesNotMatch(text, /secret/i)
})

test('areas belong to one person', async () => {
  const [ada, bob] = [await signedIn('ada'), await signedIn('bob')]
  const put = await ada.go('/api/areas', { method: 'PUT', body: JSON.stringify([{ name: 'Plans', patterns: 'acme/secret-plan' }]), headers: { 'content-type': 'application/json' } })
  assert.equal(put.status, 200)
  assert.match((await ada.dashboard()).text, /Plans/)
  assert.doesNotMatch((await bob.dashboard()).text, /Plans/)
})

test('one customer never gets the data of another, also with the id of the other account', async () => {
  const gil = await signedIn('gil')
  const { text } = await until(() => gil.dashboard(), loaded(1))
  assert.doesNotMatch(text, /acme/)
  await gil.go('/accounts/select', { method: 'POST', body: 'id=1', headers: { 'content-type': 'application/x-www-form-urlencoded' } })
  assert.equal(gil.cookies.has('__Host-account'), false)
  gil.cookies.set('__Host-account', '1')
  assert.doesNotMatch((await gil.dashboard()).text, /acme/)
})

test('the object itself refuses a person without access', async () => {
  const tenants = await service.getDurableObjectNamespace('TENANTS')
  const acme = tenants.get(tenants.idFromName('1')) as unknown as { dashboard(p: object, q: object): Promise<{ status: number; body: string }> }
  const answer = await acme.dashboard({ userId: 13, token: 'user-gil' }, {})
  assert.equal(answer.status, 403)
  assert.doesNotMatch(answer.body, /web/)
})

test('an account that is not allowed gets no data and makes no reads', async () => {
  const sam = await signedIn('sam')
  assert.match(await (await sam.go('/')).text(), /private test/)
  assert.equal((await sam.dashboard()).status, 403)
  await webhook(service, 'installation', { action: 'created', installation: { id: 3, account: { login: 'stranger' } } })
  await new Promise((r) => setTimeout(r, 500))
  assert.ok(!world.requests.includes('POST /app/installations/3/access_tokens'))
})

test('other sites cannot send forms', async () => {
  const ada = await signedIn('ada')
  const res = await ada.go('/logout', { method: 'POST', headers: { origin: 'https://evil.test', 'content-type': 'application/x-www-form-urlencoded' } })
  assert.equal(res.status, 403)
  assert.ok(ada.cookies.has('__Host-session'))
})

test('webhooks: refuse a bad signature, read a new PR, and delete all data on removal', async () => {
  const change = { installation: { id: 1 }, repository: { full_name: 'acme/web', owner: { login: 'acme' } } }
  assert.equal((await webhook(service, 'pull_request', change, `sha256=${'0'.repeat(64)}`)).status, 401)
  const ada = await signedIn('ada')
  await until(() => ada.dashboard(), loaded(2))
  world.installations[1].repos['acme/web'].isFresh = true
  assert.equal((await webhook(service, 'pull_request', change)).status, 204)
  const { text } = await until(() => ada.dashboard(), (d) => JSON.parse(d.text).total.current.merged === 4)
  assert.equal(JSON.parse(text).total.current.merged, 4)
  assert.equal((await webhook(service, 'installation', { action: 'deleted', installation: { id: 1, account: { login: 'acme' } } })).status, 204)
  assert.equal((await ada.dashboard()).status, 403)
})
