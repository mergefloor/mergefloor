import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import type { Miniflare } from 'miniflare'
import { command, createBrowser, forgetObject, rows, startService, until, webhook, world } from './service.ts'

let service: Miniflare
before(async () => { service = await startService() })
after(() => service.dispose())

const synced = (repos: number) => (d: { text: string }) => {
  const answer = JSON.parse(d.text)
  return answer.repos?.length === repos && answer.historyLoads === 0 && answer.repos.every((r: { syncedAt: number | null }) => r.syncedAt)
}
/** Synced, and each open PR is at a station. New PRs wait up to 2 minutes for that. */
const loaded = (repos: number) => (d: { text: string }) => synced(repos)(d) && JSON.parse(d.text).factory.stations.unknown.count === 0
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
  assert.equal((await browser.signIn('nobody')).headers.get('location'), '/?problem=signin')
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
  assert.match(await res.text(), /data-mode="hosted"/)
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

test('limits belong to one person', async () => {
  const [ada, bob] = [await signedIn('ada'), await signedIn('bob')]
  const put = await ada.go('/api/limits', { method: 'PUT', body: JSON.stringify({ 'total.open': 1 }), headers: { 'content-type': 'application/json' } })
  assert.equal(put.status, 200)
  assert.deepEqual(JSON.parse((await ada.dashboard()).text).limits, { 'total.open': 1 })
  const { limits, notices } = JSON.parse((await bob.dashboard()).text)
  assert.deepEqual({ limits, notices }, { limits: {}, notices: [] })
  const refused = await ada.go('/api/limits', { method: 'PUT', body: '{', headers: { 'content-type': 'application/json' } })
  assert.equal(refused.status, 400)
  assert.match((await refused.json()).error, /not valid JSON/)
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
  const answer = await command(service, 1, { do: 'dashboard', asker: { user: 13, token: 'user-gil' }, query: {} })
  assert.equal(answer.status, 403)
  assert.doesNotMatch(answer.text, /web/)
})

test('an account that is not allowed gets no data and makes no reads', async () => {
  const sam = await signedIn('sam')
  assert.match(await (await sam.go('/')).text(), /private test/)
  assert.equal((await sam.dashboard()).status, 403)
  await webhook(service, 'installation', { action: 'created', installation: { id: 3, account: { login: 'stranger' } } })
  await new Promise((r) => setTimeout(r, 500))
  assert.ok(!world.requests.includes('POST /app/installations/3/access_tokens'))
})

test('a large account needs few rows, for the first read and for each webhook', async () => {
  world.installations[2].repos['globex/rocket'].prs = 900
  await webhook(service, 'installation_repositories', { action: 'added', installation: { id: 2, account: { login: 'globex' } } })
  world.installations[2].repos['globex/large'] = { prs: 900 }
  world.people.gil.sees[2].push('globex/large')
  const gil = await signedIn('gil')
  await gil.go('/api/sync', { method: 'POST' })
  await until(() => gil.dashboard(), (d) => synced(2)(d) && JSON.parse(d.text).total.current.merged > 890, 100)
  const first = await rows(service, 2)
  assert.ok(first.written < 700, `the first read wrote ${first.written} rows`)
  const change = { installation: { id: 2 }, repository: { full_name: 'globex/large', owner: { login: 'globex' } } }
  for (let i = 0; i < 50; i++) await webhook(service, 'check_suite', change)
  const later = await rows(service, 2)
  // A few steps can run during the webhooks, and each one writes some rows. One row for each webhook would be 50.
  assert.ok(later.written - first.written < 50, `50 webhooks wrote ${later.written - first.written} rows`)
  assert.ok(later.read - first.read < 50, `50 webhooks read ${later.read - first.read} rows`)
})

test('a normal webhook writes no row, and a change of the installed repos is saved at once, because it can remove access', async () => {
  const installation = { id: 2, account: { login: 'globex' } }
  // Each step writes rows, so wait until no step runs.
  const quiet = () => new Promise((r) => setTimeout(r, 2000))
  await quiet()
  const before = await rows(service, 2)
  await webhook(service, 'pull_request', { installation, repository: { full_name: 'globex/large', owner: { login: 'globex' } } })
  assert.equal((await rows(service, 2)).written, before.written)
  await quiet()
  const later = await rows(service, 2)
  await webhook(service, 'installation_repositories', { action: 'removed', installation })
  assert.ok((await rows(service, 2)).written > later.written)
})

test('a repo that GitHub cannot read does not stop the others, and does not repeat for ever', async () => {
  const hal = await signedIn('hal')
  await webhook(service, 'pull_request', { installation: { id: 4 }, repository: { full_name: 'hooli/broken', owner: { login: 'hooli' } } })
  const { text } = await until(() => hal.dashboard(), (d) => JSON.parse(d.text).repos?.some((r: { error: string | null }) => r.error))
  assert.deepEqual(JSON.parse(text).repos.map((r: { name: string; error: string | null }) => [r.name, r.error !== null]), [['hooli/broken', true], ['hooli/good', false]])
  await new Promise((r) => setTimeout(r, 1500))
  const before = world.requests.length
  await new Promise((r) => setTimeout(r, 3000))
  assert.deepEqual(world.requests.slice(before).filter((r) => r.endsWith(' 4')), [])
})

test('Sync now works once a minute, so nobody can use up the limits of the account', async () => {
  const hal = await signedIn('hal')
  await hal.go('/api/sync', { method: 'POST' })
  const before = (await rows(service, 4)).written
  for (let i = 0; i < 20; i++) assert.equal((await hal.go('/api/sync', { method: 'POST' })).status, 202)
  assert.ok((await rows(service, 4)).written - before < 5)
})

test('a late webhook for a removed installation leaves no data and no reads', async () => {
  await webhook(service, 'installation_repositories', { action: 'added', installation: { id: 5, account: { login: 'gone' } } })
  const asked = () => world.requests.filter((r) => r.includes('/installations/5/')).length
  await until(async () => asked(), (n) => n > 0)
  await new Promise((r) => setTimeout(r, 1500))
  assert.equal(asked(), 1)
})

test('the sign-out ends the token at GitHub', async () => {
  const bob = await signedIn('bob')
  const form = { method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded' } }
  await bob.go('/accounts/select', { ...form, body: 'id=1' })
  const left = await bob.go('/logout', form)
  assert.match(left.headers.get('set-cookie') ?? '', /__Host-account=;/)
  assert.ok(world.endedTokens.includes('user-bob'))
  assert.equal((await bob.dashboard()).status, 401)
})

test('a refresh of the accounts does not give the session more time', async () => {
  const dee = await signedIn('dee')
  await new Promise((done) => setTimeout(done, 2200))
  const refreshed = await dee.go('/accounts/refresh', { method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded' } })
  const age = Number(/__Host-session=[^;]*;[^,]*?Max-Age=(\d+)/i.exec(refreshed.headers.get('set-cookie') ?? '')?.[1])
  // The token of GitHub ends 8 hours after the sign-in, and the session ends with it.
  assert.ok(age > 0 && age < 8 * 3600 - 1, `Max-Age ${age}`)
  assert.equal((await dee.dashboard()).status, 200)
})

test('a rate limit of GitHub is not the same as no access', async () => {
  const gil = await signedIn('gil')
  await gil.go('/api/sync', { method: 'POST' })
  world.isLimited = true
  const limited = await gil.dashboard()
  // A person who opens an address gets a page with a code, and no redirect.
  const failed = await gil.go('/accounts/refresh', { method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded' } })
  world.isLimited = false
  assert.equal(failed.status, 502)
  assert.match(await failed.text(), /The line stopped[\s\S]*GitHub does not answer now[\s\S]*Code: [0-9a-f]{8}/)
  assert.ok([200, 502].includes(limited.status), `answered ${limited.status}`)
  assert.equal((await gil.dashboard()).status, 200)
})

test('a changed repo with very many pages goes on in steps', async () => {
  const gil = await signedIn('gil')
  await until(() => gil.dashboard(), synced(2))
  world.installations[2].repos['globex/rocket'].updatedNow = 450
  world.requests.length = 0
  await webhook(service, 'pull_request', { installation: { id: 2 }, repository: { full_name: 'globex/rocket', owner: { login: 'globex' } } })
  await until(async () => world.requests.filter((r) => r === 'graphql 2').length, (n) => n > 8)
  const { text } = await until(() => gil.dashboard(), synced(2))
  assert.equal(JSON.parse(text).repos.find((r: { name: string }) => r.name === 'globex/rocket').error, null)
})

test('other sites cannot send forms', async () => {
  const ada = await signedIn('ada')
  const res = await ada.go('/logout', { method: 'POST', headers: { origin: 'https://evil.test', 'content-type': 'application/x-www-form-urlencoded' } })
  assert.equal(res.status, 403)
  assert.ok(ada.cookies.has('__Host-session'))
})

test('an object that leaves memory after a webhook still reads the change soon', async () => {
  const hal = await signedIn('hal')
  const merged = async () => JSON.parse((await hal.dashboard()).text).total.current.merged
  // No step is planned for the next 30 minutes now, so only the webhook can bring the new PR.
  await new Promise((r) => setTimeout(r, 2000))
  const before = await merged()
  world.installations[4].repos['hooli/good'].isFresh = true
  await webhook(service, 'pull_request', { installation: { id: 4 }, repository: { full_name: 'hooli/good', owner: { login: 'hooli' } } })
  await forgetObject(service, 4)
  assert.equal(await until(merged, (n) => n > before), before + 1)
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

test('a removal during a read leaves no data behind', async () => {
  world.slowGraphql = 1500
  try {
    const ivy = await signedIn('ivy')
    assert.equal((await ivy.go('/api/me')).status, 200)
    // The step waits for the slow GraphQL API now.
    await until(async () => world.requests.filter((r) => r === 'POST /graphql 6').length, (n) => n > 0)
    assert.equal((await webhook(service, 'installation', { action: 'deleted', installation: { id: 6, account: { login: 'initech' } } })).status, 204)
    await new Promise((r) => setTimeout(r, 4000))
    assert.equal((await rows(service, 6)).stored, 0)
    assert.equal((await ivy.dashboard()).status, 403)
  } finally {
    world.slowGraphql = 0
  }
})

test('a copy of the cookie of a person who signed out gets no data, also while the answer of GitHub is still fresh', async () => {
  const carl = createBrowser(service)
  await carl.signIn('dee')
  assert.equal((await carl.dashboard()).status, 200)
  const copy = createBrowser(service)
  copy.cookies.set('__Host-session', carl.cookies.get('__Host-session')!)
  assert.equal((await copy.dashboard()).status, 200)
  await carl.go('/logout', { method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded' } })
  assert.equal((await copy.dashboard()).status, 403)
})

test('an area cannot be so large that the database refuses its row', async () => {
  // The database refuses a row of 2 MB. The server refuses such a body too, but then the connection can close before
  // all of it is sent. So this body is a little smaller, and the check of the areas must refuse it.
  const ada = await signedIn('ada')
  const patterns = Array.from({ length: 100_000 }, (_, i) => `acme/repo-${i}`).join(',')
  const put = await ada.go('/api/areas', { method: 'PUT', body: JSON.stringify([{ name: 'Huge', patterns }]), headers: { 'content-type': 'application/json' } })
  assert.equal(put.status, 400)
  assert.equal((await ada.dashboard()).status, 200)
})
