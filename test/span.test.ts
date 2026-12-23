import assert from 'node:assert/strict'
import { test } from 'node:test'
import { isStale, summarize, type PullRequest } from '../src/metrics.ts'
import { bucketCount, DAY, HOUR, makeSpan, MINUTE, readSpan, type Span } from '../src/span.ts'

const now = 10_000 * DAY
const read = (query: Record<string, string>) => readSpan(query, now) as Span

test('reads presets, the last N, and exact times', () => {
  assert.equal(read({ window: '24h' }).bucketLabel, 'hour')
  assert.equal(read({}).start, now - 7 * DAY)
  assert.deepEqual([read({ last: String(6 * HOUR) }).start, read({ last: String(6 * HOUR) }).end], [now - 6 * HOUR, now])
  assert.deepEqual([read({ from: String(now - 3 * DAY), to: String(now - DAY) }).end], [now - DAY])
  assert.equal(read({ from: String(now - DAY) }).end, now)
  assert.equal(read({ from: String(now - DAY), to: String(now + DAY) }).end, now)
  for (const bad of [{ window: 'toString' }, { last: 'x' }, { last: '1000' }, { from: String(now), to: String(now - DAY) }, { last: String(400 * DAY) }]) {
    assert.equal(typeof read(bad as unknown as Record<string, string>), 'string')
  }
})

test('all lengths give a chart with 60 bars or fewer', () => {
  for (const length of [5 * MINUTE, HOUR, 7 * HOUR, 2 * DAY, 45 * DAY, 366 * DAY]) {
    const count = bucketCount(makeSpan(now - length, now))
    assert.ok(count >= 5 && count <= 60, `${length}: ${count}`)
  }
})

test('a period in the past shows the state at its end', () => {
  const p: PullRequest = {
    repo: 'a/b', number: 1, title: 't', url: 'u', author: 'x', isDraft: false,
    createdAt: now - 20 * DAY, updatedAt: now - DAY, mergedAt: now - DAY, closedAt: now - DAY,
  }
  const activity = new Map([['a/b#1', [now - 12 * DAY]]])
  assert.equal(isStale(p, now - 10 * DAY, 3, activity), false)
  assert.equal(isStale(p, now - 9 * DAY, 3, activity), true)
  assert.equal(isStale(p, now, 3, activity), false)
  const s = summarize([p], makeSpan(now - 8 * DAY, now - 5 * DAY), 3, activity)
  assert.deepEqual([s.open, s.stale, s.current.merged, s.lastMergedAt], [1, 1, 0, null])
})
