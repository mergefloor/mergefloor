/** The store in a local SQLite file. */
import { mkdirSync } from 'node:fs'
import { dirname } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import type { Db } from './db.ts'
import { createStore, type Store } from './store.ts'

export function openStore(path: string): Store {
  if (path !== ':memory:') mkdirSync(dirname(path), { recursive: true, mode: 0o700 })
  const sqlite = new DatabaseSync(path)
  sqlite.exec('PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON')
  const db: Db = {
    exec: (sql) => sqlite.exec(sql),
    prepare: (sql) => sqlite.prepare(sql) as unknown as ReturnType<Db['prepare']>,
    transaction(work) {
      sqlite.exec('BEGIN')
      try {
        work()
        sqlite.exec('COMMIT')
      } catch (e) {
        sqlite.exec('ROLLBACK')
        throw e
      }
    },
    close: () => sqlite.close(),
  }
  const store = createStore(db)
  // Databases from before version 0.7.0 have 60 days of history. Read each repo again to get all of it.
  if (Number(sqlite.prepare('PRAGMA user_version').get()!.user_version) < 1) {
    sqlite.exec('UPDATE repos SET watermark = NULL; PRAGMA user_version = 1')
  }
  return store
}
