import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { buildDashboard, prsSince, readRequest, samplesSince, type DashboardData, type Request } from '../src/dashboard.ts'
import type { StoredPr } from '../src/metrics.ts'
import { DAY, HOUR } from '../src/span.ts'

const now = 1000 * DAY
const pr = (repo: string, number: number, o: Partial<StoredPr> = {}): StoredPr => ({
  repo, number, title: 't', url: 'u', author: 'x', isDraft: false, reviewDecision: null, ci: 'SUCCESS', mergeable: 'MERGEABLE', inspectedAt: now,
  station: 'ready', stationSince: now - HOUR, createdAt: now - 5 * HOUR, updatedAt: now - HOUR, mergedAt: null, closedAt: null, ...o,
})
const repo = (name: string, topics: string[] = []) => ({ name, topics, watermark: now, syncedAt: now, error: null })
const data: DashboardData = {
  repos: [repo('a/web', ['focus-product']), repo('a/docs')], patterns: ['a/*'], areas: [], activity: new Map(), issueLinks: [], quotaSamples: [],
  prs: [pr('a/web', 1), pr('a/web', 2, { mergedAt: now - 2 * HOUR, closedAt: now - 2 * HOUR }), pr('a/docs', 3)],
}
const request = (query: Record<string, string>) => readRequest(query, now) as Request

test('one filter changes all numbers of the answer', () => {
  const all = buildDashboard(data, request({ window: '24h' }), now)
  assert.deepEqual([all.total.open, all.total.current.merged, all.tracked.length, all.repos.length], [2, 1, 2, 2])
  const web = buildDashboard(data, request({ window: '24h', filter: 'area:product' }), now)
  assert.deepEqual([web.total.open, web.factory.stations.ready.count, web.tracked.length, web.repos.length], [1, 1, 2, 1])
  assert.deepEqual(web.noArea, ['a/docs'])
})

test('a request reads enough history for the comparison and for the forecast', () => {
  assert.equal(prsSince(request({ window: '30d' })), now - 60 * DAY)
  assert.equal(prsSince(request({ last: String(100 * DAY) })), now - 200 * DAY)
  assert.equal(samplesSince(request({ from: String(now - DAY), to: String(now - HOUR) }), now), now - DAY)
  assert.equal(samplesSince(request({ last: String(5 * 60_000) }), now), now - HOUR / 4)
  assert.equal(readRequest({ stale: '0' }, now), 'Bad stale value')
})

test('the calculation can run in a browser', () => {
  const seen = new Set<string>()
  const visit = (file: string) => {
    if (seen.has(file)) return
    seen.add(file)
    const code = readFileSync(new URL(`../src/${file}`, import.meta.url), 'utf8')
    const imports = /\b(?:import|export)\s+(type\s+)?(?:[^'";]*?\sfrom\s*)?['"]([^'"]+)['"]|\bimport\(\s*['"]([^'"]+)['"]\s*\)/g
    for (const [, type, from, dynamic] of code.matchAll(imports)) {
      if (type) continue
      const target = from ?? dynamic
      assert.match(target, /^\.\//, `${file} imports ${target}`)
      visit(target.slice(2))
    }
  }
  visit('dashboard.ts')
  assert.ok(seen.has('trend.ts') && !seen.has('store.ts'))
})
