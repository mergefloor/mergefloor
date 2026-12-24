import assert from 'node:assert/strict'
import { test } from 'node:test'
import { leadTimes, percentile, type IssueLink } from '../src/lead.ts'
import type { PullRequest } from '../src/metrics.ts'
import { DAY, HOUR, presetSpan } from '../src/span.ts'

const now = 1000 * DAY
const pr = (number: number, mergedAt: number, repo = 'a/b'): PullRequest => ({
  repo, number, title: 't', url: 'u', author: 'x', isDraft: false, createdAt: mergedAt - HOUR, updatedAt: mergedAt, mergedAt, closedAt: mergedAt,
})
const link = (issue: number, p: PullRequest, hours: number): IssueLink => ({
  repo: p.repo, pr: p.number, mergedAt: p.mergedAt!, url: `i/${issue}`, number: issue, title: 'i', createdAt: p.mergedAt! - hours * HOUR,
})

test('percentile gives a real value', () => {
  const hundred = Array.from({ length: 100 }, (_, i) => i + 1)
  assert.deepEqual([50, 95, 99].map((p) => percentile(hundred, p)), [50, 95, 99])
  assert.deepEqual([50, 95, 99].map((p) => percentile([7, 3], p)), [3, 7, 7])
  assert.equal(percentile([], 95), null)
})

test('lead time counts an issue once, at the first merge that closes it', () => {
  const [one, two, three, other] = [pr(1, now - 5 * HOUR), pr(2, now - HOUR), pr(3, now - 2 * HOUR), pr(4, now - 30 * HOUR, 'x/y')]
  const again = { ...link(10, two, 0), createdAt: one.mergedAt! - 8 * HOUR }
  const links = [again, link(10, one, 8), link(11, two, 2), link(12, two, -1), link(13, other, 5)]
  const lead = leadTimes([one, two, three], links, presetSpan('24h', now))
  assert.equal(lead.issues, 2)
  assert.deepEqual([lead.linkedPrs, lead.mergedPrs], [2, 3])
  assert.deepEqual(lead.current, { p50: 2 * HOUR, p95: 8 * HOUR, p99: 8 * HOUR })
  assert.equal(lead.previous.p50, null)
  assert.deepEqual(lead.slowest.map((l) => l.number), [10, 11])
  assert.equal(leadTimes([one, other], links, presetSpan('24h', now)).previous.p50, 5 * HOUR)
})
