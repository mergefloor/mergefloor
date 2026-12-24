import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createApp } from '../src/app.ts'
import { type GitHub, RateLimited, retryTime } from '../src/github.ts'
import type { PullRequest } from '../src/metrics.ts'
import { DAY } from '../src/span.ts'
import { openStore } from '../src/node-db.ts'
import { createSyncer, DEFAULT_PACE, waitAfter } from '../src/sync.ts'

const T = Date.now()
const pr = (number: number, updatedAt: number, closedAt: number | null = null): PullRequest => ({
  repo: 'a/b', number, title: `PR ${number}`, url: 'u', author: 'x', isDraft: false, reviewDecision: null,
  createdAt: updatedAt - DAY, updatedAt, mergedAt: closedAt, closedAt,
})

/** Serves `prs` with two PRs per page, newest update first, as GitHub does. */
function fake(prs: PullRequest[]) {
  const state = { prs, calls: 0, failAtCall: 0, names: [] as string[], ci: 'SUCCESS', way: 'graphql' as ReturnType<GitHub['way']>, resumesAt: 0, inspections: 0, issueReads: 0 }
  const github: GitHub = {
    way: () => state.way,
    resumesAt: () => state.resumesAt,
    spent: () => state.calls,
    spentLastHour: () => ({ graphql: state.calls, rest: 0 }),
    canonicalName: async (n) => n,
    issues: async (prs) => (state.issueReads += prs.length, prs).map(({ repo, number }) => ({ repo, number, issues: [{ url: 'i/1', number: 1, title: 'Bug', createdAt: T - 9 * DAY }] })),
    timelines: async (prs) => prs.map((p) => ({ ...p, times: [T - 5 * DAY] })),
    quotas: async () => { throw new Error('offline') },
    inspect: async (prs) => (state.inspections++, prs).map((p) => ({ ...p, isDraft: false, reviewDecision: null, ci: state.ci, mergeable: 'MERGEABLE', inspectedAt: Date.now() })),
    availableRepos: async () => state.names.map((name) => ({ name, isPrivate: true, isFork: false, pushedAt: null, open: 0, topics: ['focus-x'] })),
    lastUpdates: async (repos) => new Map(repos.map((r) => [r, Math.max(...state.prs.map((p) => p.updatedAt))])),
    async prPage(_repo, openOnly, cursor) {
      if (++state.calls === state.failAtCall) throw new Error('network')
      const list = state.prs.filter((p) => !openOnly || p.closedAt === null).toSorted((a, b) => b.updatedAt - a.updatedAt)
      const from = Number(cursor ?? 0)
      return { prs: list.slice(from, from + 2), next: from + 2 < list.length ? String(from + 2) : null }
    },
  }
  return { state, github }
}

test('first sync gets old open PRs, and the next sync reads only what changed', async () => {
  const { state, github } = fake([pr(1, T - 200 * DAY), pr(2, T - 5000, T - 5000), pr(3, T - 6000), pr(4, T - 7000), pr(5, T - 190 * DAY, T - 190 * DAY)])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  const syncer = createSyncer(github, store)
  await syncer.sync()
  assert.deepEqual(store.prs(0).filter((p) => !p.closedAt).map((p) => p.number).sort(), [1, 3, 4])

  state.calls = 0
  state.prs = state.prs.map((p) => (p.number === 3 ? pr(3, T, T) : p))
  await syncer.sync()
  assert.equal(state.calls, 1 + 1) // PR 3 and the old watermark share page 1; page 2 proves the end.
  assert.equal(store.prs(0).find((p) => p.number === 3)!.mergedAt, T)
})

test('a sync with no change reads no PR pages', async () => {
  const { state, github } = fake([pr(1, T - DAY)])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  const syncer = createSyncer(github, store)
  await syncer.sync()
  state.calls = 0
  await syncer.sync()
  assert.equal(state.calls, 0)
})

test('stations: the wait starts at the move, and a sync keeps the inspection', async () => {
  const { state, github } = fake([pr(1, T - DAY)])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  const read = () => store.prs(0)[0]
  await createSyncer(github, store).sync()
  assert.equal(read().station, 'ready')
  assert.equal(read().stationSince, T - DAY)
  state.prs = [pr(1, T - 1000)]
  await createSyncer(github, store).sync()
  assert.equal(read().station, 'ready')
  assert.equal(read().stationSince, T - DAY)
  state.ci = 'FAILURE'
  await createSyncer(github, store).sync()
  assert.equal(read().station, 'ciFailed')
  assert.ok(read().stationSince >= T)
})

test('quota: the wait grows with the cost, so live checks stay in the budget', () => {
  const perHour = (cost: number) => (cost * 3_600_000) / waitAfter(cost, true, DEFAULT_PACE)
  assert.equal(waitAfter(3, true, DEFAULT_PACE), 30_000)
  for (const cost of [1, 5, 6, 50, 400]) assert.ok(perHour(cost) <= DEFAULT_PACE.hourlyBudget)
  assert.equal(waitAfter(3, false, DEFAULT_PACE), 300_000)
})

test('quota: two low quotas or a rate limit answer stops all calls until the given time', async () => {
  const { state, github } = fake([pr(1, T - DAY)])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  state.way = null
  state.resumesAt = Date.now() + 60_000
  const low = createSyncer(github, store)
  await low.sync()
  assert.equal(state.calls, 0)
  assert.equal(low.status().pausedUntil, state.resumesAt)

  state.way = 'graphql'
  const until = Date.now() + 60_000
  let probes = 0
  await createSyncer(github, store).sync()
  const limited = createSyncer({ ...github, lastUpdates: async () => { probes++; throw new RateLimited(until) } }, store)
  await limited.sync()
  await limited.sync()
  assert.equal(probes, 1)
  assert.equal(limited.status().pausedUntil, until)
})

test('quota: reads the retry time of GitHub', () => {
  const now = 1_000_000
  assert.equal(retryTime(new Error('x'), now, undefined), null)
  assert.equal(retryTime({ status: 403, message: 'Resource not accessible' }, now, undefined), null)
  assert.equal(retryTime({ status: 403, message: 'You have exceeded a secondary rate limit', headers: { 'retry-after': '30' } }, now, undefined), now + 30_000)
  assert.equal(retryTime({ status: 429, message: '' }, now, undefined), now + 60_000)
  assert.equal(retryTime({ errors: [{ type: 'RATE_LIMITED' }] }, now, new Date(now + 5000).toISOString()), now + 5000)
})

test('patterns: add matching repos, keep chosen repos, and drop the rest on removal', async () => {
  const { state, github } = fake([pr(1, T - DAY)])
  state.names = ['a/tool-x', 'a/tool-y', 'a/other']
  const store = openStore(':memory:')
  const syncer = createSyncer(github, store)
  const app = createApp({ store, github, syncer, hosts: ['localhost'], root: '.' })
  const send = (method: string, path: string, body?: object) => app.request(`http://localhost${path}`, {
    method, headers: { origin: 'http://localhost', 'content-type': 'application/json' }, body: body && JSON.stringify(body),
  })
  const names = () => store.repos().map((r) => r.name)
  await send('POST', '/api/repos', { name: 'a/tool-x' })
  assert.equal((await send('POST', '/api/repos', { name: 'a/tool-*' })).status, 201)
  assert.equal((await send('POST', '/api/repos', { name: '*/*' })).status, 400)
  assert.deepEqual(names(), ['a/tool-x', 'a/tool-y'])
  await syncer.sync()
  const d = await (await app.request('http://localhost/api/dashboard?filter=a/*-y,zzz')).json()
  assert.deepEqual(d.repos.map((r: { name: string }) => r.name), ['a/tool-y'])
  assert.equal(d.total.open, 1)
  assert.equal(d.tracked.length, 2)
  assert.deepEqual(d.topicAreas, ['X'])
  assert.equal((await send('DELETE', '/api/repos/a/tool-y')).status, 409)
  assert.equal((await send('DELETE', '/api/repos/a/tool-*')).status, 204)
  assert.deepEqual(names(), ['a/tool-x'])
})

test('a failed sync keeps the watermark, so no PR is lost', async () => {
  const { state, github } = fake([pr(1, T - 9000)])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  const syncer = createSyncer(github, store)
  await syncer.sync()
  const before = store.repos()[0].watermark
  state.prs.push(pr(2, T - 3000), pr(3, T - 2000), pr(4, T - 1000))
  state.calls = 0
  state.failAtCall = 2
  await syncer.sync()
  assert.equal(store.repos()[0].watermark, before)
  assert.equal(store.repos()[0].error, 'network')
  await syncer.sync()
  assert.equal(store.prs(0).length, 4)
  assert.equal(store.repos()[0].error, null)
})

test('app: rejects unknown hosts, bad names and cross-site writes; removes a repo with its PRs', async () => {
  const { github } = fake([pr(1, T - 9000)])
  const store = openStore(':memory:')
  const syncer = createSyncer(github, store)
  const app = createApp({ store, github, syncer, hosts: ['localhost'], root: '.' })
  assert.equal((await app.request('http://evil.test/api/dashboard')).status, 403)
  assert.equal((await app.request('http://localhost/api/sync', { method: 'POST', headers: { origin: 'http://evil.test', 'content-type': 'text/plain' } })).status, 403)
  const add = (name: string) => app.request('http://localhost/api/repos', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name }) })
  assert.equal((await add('nope')).status, 400)
  assert.equal((await add('a/b')).status, 201)
  await syncer.sync()
  const d = await (await app.request('http://localhost/api/dashboard?window=24h&stale=1')).json()
  const one = await app.request('http://localhost/api/dashboard?window=24h&stale=1&path=total.open')
  assert.deepEqual(await one.json(), { path: 'total.open', value: 1 })
  assert.equal((await app.request('http://localhost/api/dashboard?path=total.nope')).status, 404)
  assert.equal(d.total.open, 1)
  assert.equal((await app.request('http://localhost/api/dashboard?window=toString')).status, 400)
  assert.equal((await app.request('http://localhost/api/repos/a/b', { method: 'DELETE', headers: { origin: 'http://localhost' } })).status, 204)
  assert.equal(store.prs(0).length, 0)
})

test('REST: a check works, keeps the review state, and leaves the inspection to GraphQL', async () => {
  const { state, github } = fake([{ ...pr(1, T - DAY), reviewDecision: 'CHANGES_REQUESTED' }])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  const [{ inspect }] = [github]
  github.inspect = async (prs) => (await inspect(prs)).map((p) => ({ ...p, reviewDecision: 'CHANGES_REQUESTED' }))
  await createSyncer(github, store).sync()
  assert.equal(state.inspections, 1)
  state.way = 'rest'
  const { reviewDecision, ...withoutReview } = pr(1, T - 1000)
  state.prs = [{ ...withoutReview, title: 'New title' }]
  await createSyncer(github, store).sync()
  assert.equal(state.inspections, 1)
  assert.equal(store.prs(0)[0].title, 'New title')
  assert.equal(store.prs(0)[0].station, 'changes')
})

test('issues: the app reads each merged PR once', async () => {
  const { state, github } = fake([pr(1, T - DAY, T - DAY), pr(2, T - DAY)])
  const store = openStore(':memory:')
  store.addRepo('a/b')
  await createSyncer(github, store).sync()
  await createSyncer(github, store).sync()
  assert.equal(state.issueReads, 1)
  assert.deepEqual(store.issueLinks().map((l) => [l.repo, l.pr, l.number, l.mergedAt]), [['a/b', 1, 1, T - DAY]])
})

test('a page of a long first sync saves its PRs, and leaves the repo without a watermark', () => {
  const store = openStore(':memory:')
  store.addRepo('a/b')
  store.savePage('a/b', [pr(1, T)], T)
  store.savePage('a/gone', [pr(2, T)], T)
  assert.deepEqual(store.prs(0).map((p) => p.number), [1])
  assert.deepEqual([store.repos()[0].watermark, store.repos()[0].syncedAt], [null, T])
})
