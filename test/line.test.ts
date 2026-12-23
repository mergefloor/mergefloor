import assert from 'node:assert/strict'
import { test } from 'node:test'
import { productionLine, station, type Inspection } from '../src/line.ts'

const at = (o: Partial<Inspection>) => station({ isDraft: false, reviewDecision: null, ci: 'SUCCESS', mergeable: 'MERGEABLE', inspectedAt: 1, ...o })

test('station: rework goes before waiting', () => {
  assert.equal(at({}), 'ready')
  assert.equal(at({ ci: null }), 'ready')
  assert.equal(at({ inspectedAt: null }), 'unknown')
  assert.equal(at({ isDraft: true, mergeable: 'CONFLICTING' }), 'work')
  assert.equal(at({ mergeable: 'CONFLICTING', ci: 'FAILURE' }), 'conflict')
  assert.equal(at({ ci: 'FAILURE', reviewDecision: 'REVIEW_REQUIRED' }), 'ciFailed')
  assert.equal(at({ ci: 'PENDING', reviewDecision: 'CHANGES_REQUESTED' }), 'changes')
  assert.equal(at({ ci: 'PENDING', reviewDecision: 'REVIEW_REQUIRED' }), 'ci')
  assert.equal(at({ reviewDecision: 'REVIEW_REQUIRED' }), 'review')
})

test('the bottleneck is the longest queue that is not a draft', () => {
  const p = (repo: string, s: 'work' | 'review' | 'ready', stationSince: number) => ({ repo, station: s, stationSince })
  const line = productionLine([p('a/x', 'work', 0), p('a/x', 'work', 0), p('a/x', 'work', 0), p('a/x', 'review', 0), p('a/x', 'ready', 60), p('a/y', 'ready', 80)], 100)
  assert.equal(line.bottleneck, 'ready')
  assert.deepEqual(line.stations.ready, { count: 2, medianWaitMs: 30 })
  assert.deepEqual(line.places.map((x) => [x.repo, x.station]), [['a/x', 'review'], ['a/x', 'ready'], ['a/y', 'ready']])
  assert.equal(productionLine([], 100).bottleneck, null)
})
