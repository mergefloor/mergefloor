import assert from 'node:assert/strict'
import { test } from 'node:test'
import { areaFinder, focus, readAreas, withTopicAreas, type Area } from '../src/focus.ts'
import type { PullRequest } from '../src/metrics.ts'
import { repoFilter } from '../src/pattern.ts'
import { openStore } from '../src/node-db.ts'
import { DAY, HOUR, presetSpan } from '../src/span.ts'

const areas: Area[] = [
  { name: 'Coding', patterns: 'fl/*', slot: 0 },
  { name: 'Docs', patterns: 'fl/docs-*, fl/landing', slot: 2 },
  { name: 'Factory', patterns: 'me/tool-*', slot: 1 },
]
const now = 1000 * DAY
const pr = (repo: string, createdAt: number, closedAt: number | null = null): PullRequest => ({
  repo, number: 1, title: 't', url: 'u', author: 'x', isDraft: false, reviewDecision: null, createdAt, updatedAt: createdAt, mergedAt: closedAt, closedAt,
})

test('the most exact pattern wins, and the area filter uses the same rule', () => {
  const areaOf = areaFinder(areas)
  assert.deepEqual(['fl/web', 'fl/docs-site', 'fl/landing', 'me/tool-x', 'me/social'].map(areaOf), ['Coding', 'Docs', 'Docs', 'Factory', 'Other'])
  const pick = repoFilter('area:coding, me/social', areaOf)
  assert.deepEqual(['fl/web', 'fl/landing', 'me/social'].filter(pick), ['fl/web', 'me/social'])
})

test('a PR that opens and merges in the period counts once, and shares add up', () => {
  const f = focus([
    pr('fl/web', now - 3 * HOUR, now - HOUR), pr('fl/web', now - 2 * HOUR), pr('fl/landing', now - HOUR),
    pr('me/tool-x', now - 40 * DAY, now - 2 * HOUR), pr('me/tool-x', now - 30 * HOUR), pr('me/tool-x', now - 40 * DAY),
  ], ['fl/web', 'fl/landing', 'me/tool-x'], areas, areaFinder(areas), presetSpan('24h', now))
  const by = Object.fromEntries(f.rows.map((r) => [r.name, r]))
  assert.equal(f.total, 4)
  assert.deepEqual(f.rows.map((r) => r.name), ['Coding', 'Factory', 'Docs'])
  assert.equal(by.Coding.share, 0.5)
  assert.equal(by.Factory.worked, 1)
  assert.equal(by.Factory.shareBefore, 1)
  assert.equal(by.Factory.open, 2)
  assert.equal(by.Coding.buckets.reduce((a, b) => a + b, 0), 2)
})

test('areas: checks input, keeps colors, and survives the store', () => {
  assert.equal(typeof readAreas([{ name: 'Other', patterns: 'a/b' }]), 'string')
  assert.equal(typeof readAreas([{ name: 'A', patterns: 'nope' }]), 'string')
  assert.equal(typeof readAreas([{ name: 'A', patterns: 'a/b' }, { name: 'a', patterns: 'a/c' }]), 'string')
  const read = readAreas([{ name: 'New', patterns: 'a/b' }, { name: 'Old', patterns: 'a/c,a/d-*', slot: 0 }]) as Area[]
  assert.deepEqual(read, [{ name: 'New', patterns: 'a/b', slot: 1 }, { name: 'Old', patterns: 'a/c, a/d-*', slot: 0 }])
  const store = openStore(':memory:')
  store.setAreas(read)
  assert.deepEqual(store.areas().map((a) => a.name), ['Old', 'New'])
})

test('topics: a focus topic makes an area and wins over all rules', () => {
  const repos = [
    { name: 'fl/web', topics: ['rust'] }, { name: 'fl/ads', topics: ['focus-social-media'] },
    { name: 'me/tool-x', topics: ['focus-coding'] }, { name: 'zz/tool', topics: ['cli'] }, { name: 'fl/docs-x', topics: ['cli'] },
  ]
  const rules = readAreas([...areas, { name: 'Tools', patterns: 'topic:cli' }]) as Area[]
  const all = withTopicAreas(rules, repos)
  assert.deepEqual(all.at(-1), { name: 'Social media', patterns: '', slot: 4 })
  assert.equal(all.length, 5)
  assert.deepEqual(repos.map((r) => areaFinder(all, repos)(r.name)), ['Coding', 'Social media', 'Coding', 'Tools', 'Tools'])
})
