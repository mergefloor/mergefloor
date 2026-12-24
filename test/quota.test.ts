import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createGitHub } from '../src/github.ts'
import { chooseWay, createCounters, quotaGraph, runsOutAt, type QuotaSample } from '../src/quota.ts'
import { HOUR, presetSpan } from '../src/span.ts'

const now = 1000 * HOUR
const sample = (minutesAgo: number, graphql: number, rest: number): QuotaSample => ({
  at: now - minutesAgo * 60_000,
  graphql: { limit: 5000, remaining: graphql, resetAt: now + HOUR / 2 }, rest: { limit: 5000, remaining: rest, resetAt: now + HOUR / 4 },
})

test('the app uses GraphQL, then REST, then waits, and returns after a reset', () => {
  assert.equal(chooseWay(null, now), 'graphql')
  assert.equal(chooseWay(sample(0, 1000, 0), now), 'graphql')
  assert.equal(chooseWay(sample(0, 999, 4000), now), 'rest')
  assert.equal(chooseWay(sample(0, 999, 999), now), null)
  assert.equal(chooseWay(sample(0, 0, 0), now + HOUR / 4), 'rest')
  assert.equal(chooseWay(sample(0, 0, 0), now + HOUR / 2), 'graphql')
})

test('two counters: the lowest one counts until it resets', () => {
  const c = createCounters()
  const see = (remaining: number, minutes: number) => c.see({ limit: 5000, remaining, resetAt: now + minutes * 60_000 })
  see(3557, 25)
  see(855, 7)
  see(3556, 25)
  assert.equal(c.lowest(now)!.remaining, 855)
  c.see({ limit: 5000, remaining: 851, resetAt: now + 7 * 60_000 + 1000 })
  assert.equal(c.lowest(now)!.remaining, 851)
  assert.equal(c.lowest(now + 8 * 60_000)!.remaining, 3556)
  assert.equal(c.lowest(now + 30 * 60_000)!.resetAt, now + 25 * 60_000)
})

test('the forecast warns only when a quota ends before its reset', () => {
  const samples = [sample(10, 4000, 2000), sample(0, 3900, 1000)]
  assert.equal(runsOutAt(samples, 'rest', now), now + 10 * 60_000)
  assert.equal(runsOutAt(samples, 'graphql', now), null)
  assert.equal(runsOutAt(samples.slice(1), 'rest', now), null)
})

test('the graph shows the highest use in each step, and no value without a sample', () => {
  const points = quotaGraph([sample(1, 5000, 0), sample(0.5, 2500, 5000)], presetSpan('1h', now))
  assert.equal(points.length, 30)
  assert.deepEqual([points.at(-1)!.graphql, points.at(-1)!.rest], [50, 100])
  assert.equal(points[0].rest, null)
})

test('a low GraphQL quota switches the client to REST, and unchanged answers are free', async (t) => {
  process.env.GITHUB_TOKEN = 'test'
  const reset = Math.floor(Date.now() / 1000) + 3600
  const asked: string[] = []
  t.mock.method(globalThis, 'fetch', async (url: string | URL, init?: RequestInit) => {
    const path = String(url).replace('https://api.github.com', '')
    asked.push(path)
    if (path === '/rate_limit') {
      return Response.json({ resources: { graphql: { limit: 5000, remaining: 10, reset }, core: { limit: 5000, remaining: 4000, reset } } })
    }
    const headers = { etag: '"1"', 'x-ratelimit-resource': 'core', 'x-ratelimit-remaining': '3999', 'x-ratelimit-reset': String(reset) }
    if (path.startsWith('/repos/a/gone/')) return Response.json({ message: 'Not Found' }, { status: 404, headers })
    if (new Headers(init?.headers).get('if-none-match')) return new Response(null, { status: 304, headers })
    return Response.json([{
      number: 7, title: 't', html_url: 'u', draft: false, user: null, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-02T00:00:00Z', merged_at: null, closed_at: null,
    }], { headers })
  })
  const github = createGitHub()
  await github.quotas()
  assert.equal(github.way(), 'rest')
  const first = await github.lastUpdates(['a/b', 'a/gone'])
  assert.deepEqual([...first], [['a/b', Date.parse('2026-01-02T00:00:00Z')]])
  assert.equal(github.spentLastHour().rest, 2)
  assert.deepEqual([...await github.lastUpdates(['a/b'])], [...first])
  assert.equal(github.spentLastHour().rest, 2)
  const page = await github.prPage('a/b', false, null)
  assert.equal(page.prs[0].author, 'ghost')
  assert.equal('reviewDecision' in page.prs[0], false)
  assert.equal(page.next, null)
  assert.ok(!asked.includes('/graphql'))
})
