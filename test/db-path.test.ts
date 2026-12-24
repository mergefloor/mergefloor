import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { defaultDbPath } from '../src/db-path.ts'

const home = () => mkdtempSync(join(tmpdir(), 'mergefloor-'))
const touch = (file: string) => {
  mkdirSync(join(file, '..'), { recursive: true })
  writeFileSync(file, '')
}

test('a new install uses the MergeFloor file', () => {
  const h = home()
  assert.equal(defaultDbPath(h), join(h, '.local/share/mergefloor/mergefloor.db'))
})

test('an old repo-pace file stays in use until it is moved', () => {
  const h = home()
  touch(join(h, '.local/share/repo-pace/repo-pace.db'))
  assert.equal(defaultDbPath(h), join(h, '.local/share/repo-pace/repo-pace.db'))
})

test('the MergeFloor file wins when both exist', () => {
  const h = home()
  touch(join(h, '.local/share/repo-pace/repo-pace.db'))
  touch(join(h, '.local/share/mergefloor/mergefloor.db'))
  assert.equal(defaultDbPath(h), join(h, '.local/share/mergefloor/mergefloor.db'))
})
