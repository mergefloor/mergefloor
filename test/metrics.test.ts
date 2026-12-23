import assert from 'node:assert/strict'
import { test } from 'node:test'
import { median, paceLine, status, summarize, tape, type PullRequest } from '../src/metrics.ts'
import { DAY, HOUR, presetSpan } from '../src/span.ts'

const now = 1_000 * DAY
export const pr = (o: Partial<PullRequest>): PullRequest => ({
  repo: 'a/b', number: 1, title: 't', url: 'u', author: 'x', isDraft: false, reviewDecision: null,
  createdAt: now - 2 * HOUR, updatedAt: now - HOUR, mergedAt: null, closedAt: null, ...o,
})

test('median', () => {
  assert.equal(median([]), null)
  assert.equal(median([3, 1, 2]), 2)
  assert.equal(median([4, 1, 2, 3]), 2.5)
})

test('counts merges per hour, and compares with the window before', () => {
  const merged = (hoursAgo: number) => pr({ createdAt: now - (hoursAgo + 3) * HOUR, mergedAt: now - hoursAgo * HOUR, closedAt: now - hoursAgo * HOUR })
  const s = summarize([merged(1), merged(2), merged(23), merged(25), merged(49)], presetSpan('24h', now), 3)
  assert.equal(s.current.merged, 3)
  assert.equal(s.current.mergedPerHour, 3 / 24)
  assert.equal(s.previous.merged, 1)
  assert.equal(s.current.medianMergeMs, 3 * HOUR)
  assert.equal(s.buckets.length, 24)
  assert.equal(s.buckets.reduce((n, b) => n + b.merged, 0), 3)
  assert.equal(s.lastMergedAt, now - HOUR)
})

test('a PR on the window edges lands in exactly one window and one bucket', () => {
  const at = (t: number) => pr({ mergedAt: t, closedAt: t, createdAt: t })
  const s = summarize([at(now), at(now - DAY)], presetSpan('24h', now), 3)
  assert.equal(s.current.merged, 1)
  assert.equal(s.previous.merged, 1)
  assert.equal(s.buckets.at(-1)!.merged, 1)
})

test('stale counts open PRs only', () => {
  const old = now - 4 * DAY
  const s = summarize([pr({ updatedAt: old }), pr({}), pr({ updatedAt: old, closedAt: old })], presetSpan('7d', now), 3)
  assert.equal(s.open, 2)
  assert.equal(s.stale, 1)
  assert.equal(s.current.closedUnmerged, 1)
})

test('status', () => {
  assert.equal(status(0, 9, 2), 'stalled')
  assert.equal(status(0, 9, 0), 'quiet')
  assert.equal(status(1, 2, 0), 'steady')
  assert.equal(status(5, 10, 0), 'slowing')
  assert.equal(status(13, 10, 0), 'faster')
  assert.equal(status(10, 10, 0), 'steady')
})

test('the pace line ends at the current pace, and the tape is newest first', () => {
  const at = (n: number, t: number) => pr({ number: n, createdAt: t - HOUR, mergedAt: t, closedAt: t })
  const prs = [at(1, now - HOUR), at(2, now - 2 * HOUR), at(3, now - 10 * HOUR), pr({ number: 4, createdAt: now - 30 })]
  const line = paceLine(prs, presetSpan('24h', now))
  assert.equal(line.at(-1)!.perHour, 2 / 3)
  assert.equal(line[0].perHour, 0)
  assert.deepEqual(tape(prs, now, 3).map((e) => [e.type, e.number]), [['opened', 4], ['merged', 1], ['opened', 1]])
})
