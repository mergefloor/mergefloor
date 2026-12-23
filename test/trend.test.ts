import assert from 'node:assert/strict'
import { test } from 'node:test'
import { summarize, type PullRequest } from '../src/metrics.ts'
import { trends } from '../src/trend.ts'
import { DAY, HOUR, presetSpan } from '../src/span.ts'

const now = 1000 * DAY
const pr = (number: number, o: Partial<PullRequest>): PullRequest => ({
  repo: 'a/b', number, title: 't', url: 'u', author: 'x', isDraft: false, reviewDecision: null,
  createdAt: now - 20 * DAY, updatedAt: now - 20 * DAY, mergedAt: null, closedAt: null, ...o,
})

test('the stale graph follows activity, and ends at the stale count', () => {
  const prs = [
    pr(1, {}), // Stale during the full period.
    pr(2, { updatedAt: now - HOUR }), // Stale until its update 1 hour ago.
    pr(3, { updatedAt: now - 3 * DAY - 12 * HOUR }), // Became stale 12 hours ago.
    pr(4, { closedAt: now - 6 * HOUR, updatedAt: now - 6 * HOUR }), // Stale until it closed.
  ]
  const activity = new Map([['a/b#2', [now - 10 * DAY]], ['a/b#3', [now - 5 * DAY]]])
  const t = trends(prs, activity, presetSpan('24h', now), 3)
  const at = (hoursAgo: number) => t.stale[24 - hoursAgo]
  assert.equal(at(24), 3)
  assert.equal(at(12), 4)
  assert.equal(at(6), 3)
  assert.equal(at(1), 2)
  assert.equal(at(0), summarize(prs, presetSpan('24h', now), 3).stale)
  assert.equal(t.open[0], 4)
  assert.equal(t.open.at(-1), 3)
})
