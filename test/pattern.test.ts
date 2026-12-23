import assert from 'node:assert/strict'
import { test } from 'node:test'
import { repoFilter } from '../src/pattern.ts'

const repos = ['my-org/web', 'my-org/.centy', 'me/tool-code', 'me/social', 'acme/app', 'acme/app-web']
const pick = (filter: string) => repos.filter(repoFilter(filter))

test('filter forms', () => {
  assert.deepEqual(pick(''), repos)
  assert.deepEqual(pick('my-org/*'), ['my-org/web', 'my-org/.centy'])
  assert.deepEqual(pick('MY-ORG/*, me/tool-*'), ['my-org/web', 'my-org/.centy', 'me/tool-code'])
  assert.deepEqual(pick('acme/app'), ['acme/app'])
  assert.deepEqual(pick('social'), ['me/social'])
  assert.deepEqual(pick('*/app'), ['acme/app'])
  assert.deepEqual(pick('my-org/(x)*'), [])
})
