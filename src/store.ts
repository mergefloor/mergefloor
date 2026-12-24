import { mkdirSync } from 'node:fs'
import { dirname } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import type { Area } from './focus.ts'
import type { Issue, IssueLink } from './lead.ts'
import { station, type Inspection } from './line.ts'
import { prKey, type Activity, type PullRequest, type StoredPr } from './metrics.ts'
import { QUOTA_HISTORY, type Quotas, type QuotaSample } from './quota.ts'

export interface Repo {
  name: string
  /** Newest PR update that a complete sync has seen. Null before the first sync. */
  watermark: number | null
  syncedAt: number | null
  error: string | null
  /** 1 when only a pattern brought the repo in, 0 when the user chose the repo itself. */
  auto: 0 | 1
  /** The GitHub topics of the repo. */
  topics: string[]
}

export function openStore(path: string) {
  if (path !== ':memory:') mkdirSync(dirname(path), { recursive: true, mode: 0o700 })
  const db = new DatabaseSync(path)
  db.exec(`
    PRAGMA journal_mode = WAL;
    PRAGMA foreign_keys = ON;
    CREATE TABLE IF NOT EXISTS repos (
      name TEXT PRIMARY KEY COLLATE NOCASE, watermark INTEGER, syncedAt INTEGER, error TEXT,
      auto INTEGER NOT NULL DEFAULT 0
    ) STRICT;
    CREATE TABLE IF NOT EXISTS patterns (pattern TEXT PRIMARY KEY COLLATE NOCASE) STRICT;
    CREATE TABLE IF NOT EXISTS areas (name TEXT PRIMARY KEY COLLATE NOCASE, patterns TEXT NOT NULL, slot INTEGER NOT NULL UNIQUE) STRICT;
    CREATE TABLE IF NOT EXISTS quotas (at INTEGER PRIMARY KEY, graphql TEXT NOT NULL, rest TEXT NOT NULL) STRICT;
    CREATE TABLE IF NOT EXISTS issues (
      repo TEXT NOT NULL COLLATE NOCASE REFERENCES repos(name) ON DELETE CASCADE, pr INTEGER NOT NULL,
      url TEXT NOT NULL, number INTEGER NOT NULL, title TEXT NOT NULL, createdAt INTEGER NOT NULL,
      PRIMARY KEY (repo, pr, url)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS activity (
      repo TEXT NOT NULL COLLATE NOCASE REFERENCES repos(name) ON DELETE CASCADE, number INTEGER NOT NULL, at INTEGER NOT NULL,
      PRIMARY KEY (repo, number, at)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS prs (
      repo TEXT NOT NULL COLLATE NOCASE REFERENCES repos(name) ON DELETE CASCADE,
      number INTEGER NOT NULL, title TEXT NOT NULL, url TEXT NOT NULL, author TEXT NOT NULL,
      isDraft INTEGER NOT NULL, reviewDecision TEXT, createdAt INTEGER NOT NULL,
      updatedAt INTEGER NOT NULL, mergedAt INTEGER, closedAt INTEGER,
      PRIMARY KEY (repo, number)
    ) STRICT;
  `)
  // Databases from version 0.1.0 do not have this column.
  if (!db.prepare('PRAGMA table_info(repos)').all().some((c) => c.name === 'auto')) {
    db.exec('ALTER TABLE repos ADD COLUMN auto INTEGER NOT NULL DEFAULT 0')
  }
  // Databases from before version 0.3.0 do not have these columns.
  if (!db.prepare('PRAGMA table_info(prs)').all().some((c) => c.name === 'station')) {
    db.exec(`
      ALTER TABLE prs ADD COLUMN ci TEXT;
      ALTER TABLE prs ADD COLUMN mergeable TEXT;
      ALTER TABLE prs ADD COLUMN inspectedAt INTEGER;
      ALTER TABLE prs ADD COLUMN station TEXT;
      ALTER TABLE prs ADD COLUMN stationSince INTEGER;
    `)
  }
  // Databases from before version 0.5.0 do not have these columns.
  if (!db.prepare('PRAGMA table_info(prs)').all().some((c) => c.name === 'timelineAt')) {
    db.exec("ALTER TABLE prs ADD COLUMN timelineAt INTEGER; ALTER TABLE repos ADD COLUMN topics TEXT NOT NULL DEFAULT '[]'")
  }
  // Databases from before version 0.7.0 have 60 days of history. Read each repo again to get all of it.
  if (Number(db.prepare('PRAGMA user_version').get()!.user_version) < 1) {
    db.exec('UPDATE repos SET watermark = NULL; PRAGMA user_version = 1')
  }
  // Databases from before version 0.8.0 do not have this column.
  if (!db.prepare('PRAGMA table_info(prs)').all().some((c) => c.name === 'issuesAt')) {
    db.exec('ALTER TABLE prs ADD COLUMN issuesAt INTEGER')
  }
  const logActivity = db.prepare('INSERT OR IGNORE INTO activity VALUES (?, ?, ?)')
  const upsert = db.prepare(`
    INSERT INTO prs (repo, number, title, url, author, isDraft, reviewDecision, createdAt, updatedAt, mergedAt, closedAt)
    VALUES (:repo, :number, :title, :url, :author, :isDraft, :reviewDecision, :createdAt, :updatedAt, :mergedAt, :closedAt)
    ON CONFLICT (repo, number) DO UPDATE SET title = excluded.title, url = excluded.url, author = excluded.author,
      isDraft = excluded.isDraft, reviewDecision = iif(:hasReview, excluded.reviewDecision, reviewDecision), updatedAt = excluded.updatedAt,
      mergedAt = excluded.mergedAt, closedAt = excluded.closedAt`)
  const inspect = db.prepare(`
    UPDATE prs SET isDraft = :isDraft, reviewDecision = :reviewDecision, ci = :ci, mergeable = :mergeable, inspectedAt = :inspectedAt
    WHERE repo = :repo AND number = :number`)
  const openPrs = db.prepare('SELECT * FROM prs WHERE closedAt IS NULL')
  const move = db.prepare('UPDATE prs SET station = ?, stationSince = ? WHERE repo = ? AND number = ?')

  /** Moves each open PR to its station. The wait starts at the move; for a first look, it starts at the last activity. */
  function moveToStations(now: number) {
    for (const row of openPrs.all()) {
      const p = { ...row, isDraft: row.isDraft === 1 } as unknown as StoredPr
      const next = station(p)
      if (next === p.station) continue
      const first = !p.station || p.station === 'unknown'
      move.run(next, first ? p.updatedAt : now, p.repo, p.number)
    }
  }
  const has = db.prepare('SELECT 1 FROM repos WHERE name = ?')

  return {
    repos: () => db.prepare('SELECT * FROM repos ORDER BY name').all()
      .map((r) => ({ ...r, topics: JSON.parse(String(r.topics)) })) as unknown as Repo[],
    saveTopics(repos: { name: string; topics: string[] }[]) {
      const save = db.prepare('UPDATE repos SET topics = ?1 WHERE name = ?2 AND topics <> ?1')
      for (const r of repos) save.run(JSON.stringify(r.topics), r.name)
    },
    has: (name: string) => has.get(name) !== undefined,
    addRepo: (name: string) =>
      void db.prepare('INSERT INTO repos (name) VALUES (?) ON CONFLICT (name) DO UPDATE SET auto = 0').run(name),
    patterns: () => db.prepare('SELECT pattern FROM patterns ORDER BY pattern').all().map((r) => String(r.pattern)),
    addPattern: (pattern: string) => void db.prepare('INSERT OR IGNORE INTO patterns VALUES (?)').run(pattern),
    removePattern: (pattern: string) => void db.prepare('DELETE FROM patterns WHERE pattern = ?').run(pattern),
    areas: () => db.prepare('SELECT * FROM areas ORDER BY slot').all().map((r) => ({ ...r })) as unknown as Area[],
    setAreas(areas: Area[]) {
      db.exec('BEGIN')
      try {
        db.exec('DELETE FROM areas')
        for (const a of areas) db.prepare('INSERT INTO areas VALUES (?, ?, ?)').run(a.name, a.patterns, a.slot)
        db.exec('COMMIT')
      } catch (e) {
        db.exec('ROLLBACK')
        throw e
      }
    },
    /** Makes the pattern-tracked repos equal to `names`. Repos that the user chose stay. */
    setAutoRepos(names: string[]) {
      const wanted = new Set(names.map((n) => n.toLowerCase()))
      db.exec('BEGIN')
      try {
        for (const n of names) db.prepare('INSERT OR IGNORE INTO repos (name, auto) VALUES (?, 1)').run(n)
        for (const r of db.prepare('SELECT name FROM repos WHERE auto = 1').all()) {
          if (!wanted.has(String(r.name).toLowerCase())) db.prepare('DELETE FROM repos WHERE name = ?').run(r.name)
        }
        db.exec('COMMIT')
      } catch (e) {
        db.exec('ROLLBACK')
        throw e
      }
    },
    /** Records a sync that found no change. */
    touch: (name: string, syncedAt: number) =>
      void db.prepare('UPDATE repos SET syncedAt = ?, error = NULL WHERE name = ?').run(syncedAt, name),
    removeRepo: (name: string) => void db.prepare('DELETE FROM repos WHERE name = ?').run(name),
    /** Saves one complete sync. Does nothing when the user removed the repo during the sync. */
    saveSync(name: string, prs: PullRequest[], watermark: number, syncedAt: number) {
      if (!has.get(name)) return
      db.exec('BEGIN')
      try {
        for (const p of prs) {
          upsert.run({ ...p, repo: name, isDraft: Number(p.isDraft), reviewDecision: p.reviewDecision ?? null, hasReview: Number(p.reviewDecision !== undefined) })
          logActivity.run(name, p.number, p.updatedAt)
        }
        db.prepare('UPDATE repos SET watermark = ?, syncedAt = ?, error = NULL WHERE name = ?').run(watermark, syncedAt, name)
        moveToStations(syncedAt)
        db.exec('COMMIT')
      } catch (e) {
        db.exec('ROLLBACK')
        throw e
      }
    },
    openPrs: () => db.prepare('SELECT repo, number FROM prs WHERE closedAt IS NULL ORDER BY repo').all() as unknown as { repo: string; number: number }[],
    /** Merged PRs whose issues the app did not read yet, newest first. */
    prsWithoutIssues: (limit: number) =>
      db.prepare('SELECT repo, number FROM prs WHERE mergedAt IS NOT NULL AND issuesAt IS NULL ORDER BY mergedAt DESC LIMIT ?')
        .all(limit) as unknown as { repo: string; number: number }[],
    /** Saves issues, and marks all asked PRs, so a refused PR is not asked again and again. */
    saveIssues(asked: { repo: string; number: number }[], found: { repo: string; number: number; issues: Issue[] }[], now: number) {
      db.exec('BEGIN')
      try {
        const save = db.prepare('INSERT OR REPLACE INTO issues VALUES (?, ?, ?, ?, ?, ?)')
        for (const f of found) if (has.get(f.repo)) for (const i of f.issues) save.run(f.repo, f.number, i.url, i.number, i.title, i.createdAt)
        for (const p of asked) db.prepare('UPDATE prs SET issuesAt = ? WHERE repo = ? AND number = ?').run(now, p.repo, p.number)
        db.exec('COMMIT')
      } catch (e) {
        db.exec('ROLLBACK')
        throw e
      }
    },
    issueLinks: () => db.prepare(`SELECT i.*, p.mergedAt FROM issues i JOIN prs p ON p.repo = i.repo AND p.number = i.pr
      WHERE p.mergedAt IS NOT NULL`).all() as unknown as IssueLink[],
    /** PRs that lived for `minAge` or longer, ended after `since`, and have no timeline yet. */
    prsWithoutTimeline: (minAge: number, since: number, now: number, limit: number) =>
      db.prepare(`SELECT repo, number FROM prs WHERE timelineAt IS NULL AND coalesce(closedAt, :now) - createdAt >= :minAge
        AND coalesce(closedAt, :now) > :since ORDER BY closedAt IS NULL DESC, closedAt DESC LIMIT :limit`)
        .all({ minAge, since, now, limit }) as unknown as { repo: string; number: number }[],
    /** Saves timelines, and marks all asked PRs, so a refused PR is not asked again and again. */
    saveTimelines(asked: { repo: string; number: number }[], found: { repo: string; number: number; times: number[] }[], now: number) {
      db.exec('BEGIN')
      try {
        for (const t of found) if (has.get(t.repo)) for (const at of t.times) logActivity.run(t.repo, t.number, at)
        for (const p of asked) db.prepare('UPDATE prs SET timelineAt = ? WHERE repo = ? AND number = ?').run(now, p.repo, p.number)
        db.exec('COMMIT')
      } catch (e) {
        db.exec('ROLLBACK')
        throw e
      }
    },
    saveQuotas(at: number, q: Quotas) {
      db.prepare('INSERT OR REPLACE INTO quotas VALUES (?, ?, ?)').run(at, JSON.stringify(q.graphql), JSON.stringify(q.rest))
      db.prepare('DELETE FROM quotas WHERE at < ?').run(at - QUOTA_HISTORY)
    },
    quotaSamples: (from: number, to: number): QuotaSample[] => db.prepare('SELECT * FROM quotas WHERE at > ? AND at <= ? ORDER BY at').all(from, to)
      .map((r) => ({ at: Number(r.at), graphql: JSON.parse(String(r.graphql)), rest: JSON.parse(String(r.rest)) })),
    /** The activity of all PRs that were open after `since`. */
    activity(since: number): Activity {
      const found: Activity = new Map()
      const rows = db.prepare(`SELECT a.repo, a.number, a.at FROM activity a JOIN prs p ON p.repo = a.repo AND p.number = a.number
        WHERE p.closedAt IS NULL OR p.closedAt > ?`).all(since) as unknown as { repo: string; number: number; at: number }[]
      for (const a of rows) {
        const times = found.get(prKey(a))
        if (times) times.push(a.at)
        else found.set(prKey(a), [a.at])
      }
      return found
    },
    saveInspections(found: (Inspection & { repo: string; number: number })[], now: number) {
      db.exec('BEGIN')
      try {
        for (const i of found) inspect.run({ ...i, isDraft: Number(i.isDraft) })
        moveToStations(now)
        db.exec('COMMIT')
      } catch (e) {
        db.exec('ROLLBACK')
        throw e
      }
    },
    saveError: (name: string, error: string) => void db.prepare('UPDATE repos SET error = ? WHERE name = ?').run(error, name),
    /** Open PRs, plus PRs that closed after `since`. */
    prs: (since: number) =>
      db.prepare('SELECT * FROM prs WHERE closedAt IS NULL OR closedAt > ?').all(since)
        .map((r) => ({ ...r, isDraft: r.isDraft === 1 })) as unknown as StoredPr[],
    close: () => db.close(),
  }
}
export type Store = ReturnType<typeof openStore>
