/**
 * The data of one account, in the memory of its Durable Object. It goes to the database in blocks of many PRs,
 * because the free plan counts each row that the app reads or writes, for all customers together.
 */
import type { Issue, IssueLink } from '../src/lead.ts'
import { station, type Inspection } from '../src/line.ts'
import { prKey, type Activity, type PullRequest, type StoredPr } from '../src/metrics.ts'
import type { Quotas, QuotaSample } from '../src/quota.ts'
import { DAY } from '../src/span.ts'
import type { Repo } from '../src/store.ts'

/** A block has at most this many PRs, so it stays far below the limit of 2 MB for a row. */
const BLOCK_PRS = 256
const QUOTA_DAYS = 31
/** A PR that changes very often keeps its newest activity only, so its block stays small. */
const MOST_ACTIVITY = 300
/** All customers share 100,000 written rows and 5 million read rows for each day. One account can use this many. */
const DAILY_WRITES = 15_000
const DAILY_READS = 500_000
const ROWS = 'rows'
export interface RowsToday { day: number; read: number; written: number; at: number }

interface Entry { pr: StoredPr; activity: number[]; issues: Issue[]; issuesAt: number | null; timelineAt: number | null }
type PrName = { repo: string; number: number }

export interface Usage { read: number; written: number }

export function createBlockStore(sql: SqlStorage) {
  const usage: Usage = { read: 0, written: 0 }
  /** After a removal, a step that is still running must not write its data back. */
  let isDisposed = false
  const execute = (text: string, ...values: (string | number)[]) => {
    if (isDisposed) return []
    const cursor = sql.exec(text, ...values)
    const rows = cursor.toArray()
    usage.read += cursor.rowsRead
    usage.written += cursor.rowsWritten
    return rows
  }
  execute('CREATE TABLE IF NOT EXISTS docs (key TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT, WITHOUT ROWID')
  execute('CREATE TABLE IF NOT EXISTS blocks (repo TEXT NOT NULL, block INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY (repo, block)) STRICT, WITHOUT ROWID')

  /** Small values. A change goes to the database at the next `flush`. */
  const docs = new Map(execute('SELECT key, body FROM docs').map((r) => [String(r.key), String(r.body)]))
  const changedDocs = new Set<string>()
  const doc = {
    get: <T>(key: string): T | null => (docs.has(key) ? JSON.parse(docs.get(key)!) as T : null),
    set(key: string, value: unknown) {
      const body = JSON.stringify(value)
      if (docs.get(key) === body) return
      docs.set(key, body)
      changedDocs.add(key)
    },
    remove(key: string) {
      if (docs.delete(key)) changedDocs.add(key)
    },
    keys: (prefix: string) => [...docs.keys()].filter((k) => k.startsWith(prefix)).map((k) => k.slice(prefix.length)),
  }

  const repos = new Map((doc.get<Repo[]>('repos') ?? []).map((r) => [r.name, r]))
  const entries = new Map<string, Map<number, Entry>>([...repos.keys()].map((name) => [name, new Map()]))
  for (const row of execute('SELECT repo, body FROM blocks')) {
    const found = entries.get(String(row.repo))
    if (found) for (const e of JSON.parse(String(row.body)) as Entry[]) found.set(e.pr.number, e)
  }
  const changedBlocks = new Set<string>()
  const blockOf = (number: number) => Math.floor(number / BLOCK_PRS)
  const changed = (e: Entry) => void changedBlocks.add(`${blockOf(e.pr.number)} ${e.pr.repo}`)
  const all = function* () { for (const list of entries.values()) yield* list.values() }
  const find = (p: PrName) => entries.get(p.repo)?.get(p.number)

  /** The wait at a station starts at the move. For a first look, it starts at the last activity. */
  function move(e: Entry, now: number) {
    if (e.pr.closedAt !== null) return
    const next = station(e.pr)
    if (next === e.pr.station) return
    const isFirst = !e.pr.station || e.pr.station === 'unknown'
    e.pr.station = next
    e.pr.stationSince = isFirst ? e.pr.updatedAt : now
  }

  function savePrs(name: string, prs: PullRequest[], now: number) {
    const list = entries.get(name)!
    for (const p of prs) {
      const old = list.get(p.number)
      const entry: Entry = old ?? {
        pr: { ...p, repo: name, reviewDecision: null, ci: null, mergeable: null, inspectedAt: null, station: 'unknown', stationSince: p.updatedAt },
        activity: [], issues: [], issuesAt: null, timelineAt: null,
      }
      // REST does not give the review state. The old value then stays.
      entry.pr = { ...entry.pr, ...p, repo: name, reviewDecision: p.reviewDecision === undefined ? entry.pr.reviewDecision : p.reviewDecision }
      if (!entry.activity.includes(p.updatedAt)) entry.activity = [...entry.activity, p.updatedAt].slice(-MOST_ACTIVITY)
      move(entry, now)
      list.set(p.number, entry)
      changed(entry)
    }
  }
  /** Adds the rows since the last call to the count of the day. The write of the count itself is one more row. */
  function countRows(now: number) {
    if (usage.read === 0 && usage.written === 0) return
    const old = rowsOf(now)
    const rows: RowsToday = { ...old, read: old.read + usage.read, written: old.written + usage.written + 1, at: now }
    docs.set(ROWS, JSON.stringify(rows))
    execute('INSERT OR REPLACE INTO docs VALUES (?, ?)', ROWS, docs.get(ROWS)!)
    usage.read = 0
    usage.written = 0
  }
  function rowsOf(now: number): RowsToday {
    const day = Math.floor(now / DAY)
    const old = doc.get<RowsToday>(ROWS)
    return old?.day === day ? old : { day, read: 0, written: 0, at: 0 }
  }
  const setRepo = (name: string, change: Partial<Repo>) => {
    const repo = repos.get(name)
    if (repo) Object.assign(repo, change)
  }

  return {
    doc,
    countRows,
    rowsOf,
    /** True when this account used its part of the free rows of the day. */
    isOverLimit(now: number) {
      const { read, written } = rowsOf(now)
      return written >= DAILY_WRITES || read >= DAILY_READS
    },
    /** Stops all writes of this store. The data in its memory is not used again. */
    dispose() {
      isDisposed = true
    },
    /** Writes all changes. One call costs a few rows, however many PRs changed. */
    flush() {
      doc.set('repos', [...repos.values()])
      for (const key of changedBlocks) {
        const space = key.indexOf(' ')
        const [block, repo] = [Number(key.slice(0, space)), key.slice(space + 1)]
        const list = [...entries.get(repo)?.values() ?? []].filter((e) => blockOf(e.pr.number) === block)
        if (list.length) execute('INSERT OR REPLACE INTO blocks VALUES (?, ?, ?)', repo, block, JSON.stringify(list))
      }
      changedBlocks.clear()
      for (const key of changedDocs) {
        if (docs.has(key)) execute('INSERT OR REPLACE INTO docs VALUES (?, ?)', key, docs.get(key)!)
        else execute('DELETE FROM docs WHERE key = ?', key)
      }
      changedDocs.clear()
      countRows(Date.now())
    },

    repos: (): Repo[] => [...repos.values()].sort((a, b) => (a.name < b.name ? -1 : 1)),
    /** Makes the list of repos equal to the list of GitHub, and deletes the data of all others. */
    setRepos(found: { name: string; topics: string[] }[]) {
      const wanted = new Set(found.map((r) => r.name))
      for (const name of repos.keys()) {
        if (wanted.has(name)) continue
        repos.delete(name)
        entries.delete(name)
        execute('DELETE FROM blocks WHERE repo = ?', name)
      }
      for (const { name, topics } of found) {
        if (repos.has(name)) setRepo(name, { topics })
        else {
          repos.set(name, { name, topics, watermark: null, syncedAt: null, error: null, auto: 1 })
          entries.set(name, new Map())
        }
      }
    },
    savePage(name: string, prs: PullRequest[], syncedAt: number) {
      if (!repos.has(name)) return
      savePrs(name, prs, syncedAt)
      setRepo(name, { syncedAt, error: null })
    },
    saveSync(name: string, prs: PullRequest[], watermark: number, syncedAt: number) {
      if (!repos.has(name)) return
      savePrs(name, prs, syncedAt)
      setRepo(name, { watermark, syncedAt, error: null })
    },
    saveError: (name: string, error: string) => setRepo(name, { error }),
    /** Reads all PRs of a repo again, in steps. The known PRs stay until then. */
    readAgain: (name: string) => setRepo(name, { watermark: null }),
    clearError: (name: string) => setRepo(name, { error: null }),
    openPrs: (): PrName[] => [...all()].filter((e) => e.pr.closedAt === null).map(({ pr }) => ({ repo: pr.repo, number: pr.number })),
    saveInspections(found: (Inspection & PrName)[], now: number) {
      for (const { repo, number, ...inspection } of found) {
        const entry = find({ repo, number })
        if (!entry) continue
        const before = JSON.stringify([entry.pr.isDraft, entry.pr.reviewDecision, entry.pr.ci, entry.pr.mergeable, entry.pr.inspectedAt === null])
        Object.assign(entry.pr, inspection)
        move(entry, now)
        // Most inspections find nothing new. Then there is nothing to write.
        if (before !== JSON.stringify([entry.pr.isDraft, entry.pr.reviewDecision, entry.pr.ci, entry.pr.mergeable, false])) changed(entry)
      }
    },
    /** Merged PRs whose issues the app did not read yet, newest first. */
    prsWithoutIssues: (limit: number): PrName[] => [...all()].filter((e) => e.pr.mergedAt !== null && e.issuesAt === null)
      .sort((a, b) => b.pr.mergedAt! - a.pr.mergedAt!).slice(0, limit).map(({ pr }) => ({ repo: pr.repo, number: pr.number })),
    saveIssues(asked: PrName[], found: (PrName & { issues: Issue[] })[], now: number) {
      for (const f of found) {
        const entry = find(f)
        if (entry) entry.issues = f.issues
      }
      for (const entry of asked.map(find)) if (entry) { entry.issuesAt = now; changed(entry) }
    },
    /** PRs that lived for `minAge` or longer, ended after `since`, and have no timeline yet. */
    prsWithoutTimeline: (minAge: number, since: number, now: number, limit: number): PrName[] => [...all()]
      .filter((e) => e.timelineAt === null && (e.pr.closedAt ?? now) - e.pr.createdAt >= minAge && (e.pr.closedAt ?? now) > since)
      .sort((a, b) => (b.pr.closedAt ?? Infinity) - (a.pr.closedAt ?? Infinity) || 0).slice(0, limit).map(({ pr }) => ({ repo: pr.repo, number: pr.number })),
    saveTimelines(asked: PrName[], found: (PrName & { times: number[] })[], now: number) {
      for (const f of found) {
        const entry = find(f)
        if (entry) entry.activity = [...new Set([...entry.activity, ...f.times])].sort((a, b) => a - b)
      }
      for (const entry of asked.map(find)) if (entry) { entry.timelineAt = now; changed(entry) }
    },
    saveQuotas(at: number, quotas: Quotas) {
      const day = Math.floor(at / DAY)
      doc.set(`quotas:${day}`, [...doc.get<QuotaSample[]>(`quotas:${day}`) ?? [], { at, ...quotas }])
      for (const old of doc.keys('quotas:')) if (Number(old) < day - QUOTA_DAYS) doc.remove(`quotas:${old}`)
    },
    quotaSamples: (from: number, to: number): QuotaSample[] => doc.keys('quotas:').sort((a, b) => Number(a) - Number(b))
      .filter((day) => (Number(day) + 1) * DAY > from).flatMap((day) => doc.get<QuotaSample[]>(`quotas:${day}`)!).filter((s) => s.at > from && s.at <= to),

    /** The PRs that were open after `since`, in the repos that `canSee` allows, with their activity and issues. */
    read(since: number, canSee: (repo: string) => boolean) {
      const prs: StoredPr[] = []
      const activity: Activity = new Map()
      const issueLinks: IssueLink[] = []
      for (const [name, list] of entries) {
        if (!canSee(name)) continue
        for (const { pr, activity: times, issues } of list.values()) {
          if (pr.mergedAt !== null) for (const i of issues) issueLinks.push({ ...i, repo: name, pr: pr.number, mergedAt: pr.mergedAt })
          if (pr.closedAt !== null && pr.closedAt <= since) continue
          prs.push(pr)
          activity.set(prKey(pr), times)
        }
      }
      return { prs, activity, issueLinks }
    },
  }
}
export type BlockStore = ReturnType<typeof createBlockStore>
