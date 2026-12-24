import assert from 'node:assert/strict'
import { test } from 'node:test'
import { readPath } from '../src/path.ts'

test('reads names, list positions and named items', () => {
  const data = { lead: { p95: 5 }, repos: [{ name: 'my-org/web.app', open: 3 }, { name: 'Docs and site', open: 0 }], none: null }
  assert.equal(readPath(data, 'lead.p95'), 5)
  assert.equal(readPath(data, 'repos[my-org/web.app].open'), 3)
  assert.equal(readPath(data, 'repos[Docs and site].open'), 0)
  assert.equal(readPath(data, 'repos[1].open'), 0)
  assert.equal(readPath(data, 'none'), null)
  for (const path of ['nope', 'lead.p95.x', 'repos[x].open', 'none.x', 'lead.constructor', 'repos.length.x']) assert.equal(readPath(data, path), undefined)
})
