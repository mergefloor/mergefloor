import assert from 'node:assert/strict'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { after, test } from 'node:test'
import { ghToken } from '../src/gh-token.ts'
import { openStore } from '../src/node-db.ts'

const folder = mkdtempSync(join(tmpdir(), 'mergefloor-test-'))
after(() => rmSync(folder, { recursive: true, force: true }))

test('an old database reads its full history once', () => {
  const path = join(folder, 'old.db')
  const first = openStore(path)
  first.addRepo('a/b')
  first.saveSync('a/b', [], 5, 5)
  first.close()
  const old = new DatabaseSync(path)
  old.exec('PRAGMA user_version = 0')
  old.close()
  const upgraded = openStore(path)
  assert.equal(upgraded.repos()[0].watermark, null)
  upgraded.saveSync('a/b', [], 6, 6)
  upgraded.close()
  const again = openStore(path)
  assert.equal(again.repos()[0].watermark, 6)
  again.close()
})

test('a failed write changes nothing', () => {
  const store = openStore(':memory:')
  store.setAreas([{ name: 'Old', patterns: 'a/*', slot: 0 }])
  assert.throws(() => store.setAreas([{ name: 'A', patterns: 'a/*', slot: 1 }, { name: 'B', patterns: 'b/*', slot: 1 }]))
  assert.deepEqual(store.areas().map((a) => a.name), ['Old'])
})

test('GITHUB_TOKEN goes before the gh command', async () => {
  const before = process.env.GITHUB_TOKEN
  process.env.GITHUB_TOKEN = 'from-env'
  assert.equal(await ghToken(), 'from-env')
  if (before === undefined) delete process.env.GITHUB_TOKEN
  else process.env.GITHUB_TOKEN = before
})
