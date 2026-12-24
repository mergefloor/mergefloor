/**
 * Reads the data of one installation in small steps. One run of a Durable Object can make 50 requests on the
 * free plan, so each step makes fewer than that, and the next step goes on where it stopped.
 */
import type { Db } from '../src/db.ts'
import { type GitHub, RateLimited } from '../src/github.ts'
import type { Quotas } from '../src/quota.ts'
import { DAY, HISTORY, HOUR, MINUTE } from '../src/span.ts'
import type { Store } from '../src/store.ts'
import { syncRepo } from '../src/sync.ts'

const REQUESTS_PER_STEP = 36
/** A check for lost webhooks. */
const CHECK_MS = 30 * MINUTE
const INSPECT_MS = 2 * MINUTE
const FULL_INSPECT_MS = 30 * MINUTE
const REPO_LIST_MS = 6 * HOUR
const QUOTA_SAMPLE_MS = 5 * MINUTE
const NEXT_STEP_MS = 1000
/** All customers share 100,000 written rows for each day. One customer can use this many of them. */
export const DAILY_ROWS = 40_000

interface Page { phase: 'open' | 'all'; cursor: string | null; newest: number | null }

export interface StepperDeps {
  db: Db & { rowsWritten(): number }
  store: Store
  github: GitHub
  listRepos: () => Promise<{ name: string; topics: string[] }[]>
}

/** Small values that must survive between two steps. */
export function createState(db: Db) {
  db.exec('CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT')
  const read = db.prepare('SELECT value FROM state WHERE key = ?')
  const write = db.prepare('INSERT OR REPLACE INTO state VALUES (?, ?)')
  const remove = db.prepare('DELETE FROM state WHERE key = ?')
  return {
    get: <T>(key: string): T | null => {
      const row = read.get(key)
      return row ? JSON.parse(String(row.value)) as T : null
    },
    set: (key: string, value: unknown) => write.run(key, JSON.stringify(value)),
    remove: (key: string) => remove.run(key),
    keys: (prefix: string) => db.prepare('SELECT key FROM state WHERE key >= ? AND key < ?').all(prefix, `${prefix}￿`).map((r) => String(r.key).slice(prefix.length)),
  }
}
export type State = ReturnType<typeof createState>

export function createStepper({ db, store, github, listRepos }: StepperDeps, state: State) {
  let left = 0
  /** Takes requests from the budget of this step. */
  const take = (count = 1) => {
    if (left < count) return false
    left -= count
    return true
  }
  const age = (key: string, now: number) => now - (state.get<number>(key) ?? 0)

  function countRows(before: number, now: number): number {
    const day = Math.floor(now / DAY)
    const old = state.get<{ day: number; rows: number }>('rows')
    const rows = (old?.day === day ? old.rows : 0) + db.rowsWritten() - before
    state.set('rows', { day, rows })
    return rows
  }

  /** Reads the pages of a repo without a watermark. Returns false when the budget ends first. */
  async function firstSync(name: string): Promise<boolean> {
    const page: Page = state.get<Page>(`page:${name}`) ?? { phase: 'open', cursor: null, newest: null }
    const since = Date.now() - HISTORY
    while (take()) {
      const { prs, next } = await github.prPage(name, page.phase === 'open', page.cursor)
      store.savePage(name, prs, Date.now())
      if (page.phase === 'all') page.newest ??= prs[0]?.updatedAt ?? since
      const last = prs.at(-1)
      if (next && last && (page.phase === 'open' || last.updatedAt >= since)) page.cursor = next
      else if (page.phase === 'open') Object.assign(page, { phase: 'all', cursor: null })
      else {
        store.saveSync(name, [], page.newest!, Date.now())
        state.remove(`page:${name}`)
        // PRs can change during a long first sync, so read the changes once more.
        state.set(`dirty:${name}`, 1)
        return true
      }
      state.set(`page:${name}`, page)
    }
    return false
  }

  /** Returns true when more work waits for the next step. */
  async function work(now: number): Promise<boolean> {
    if (age('reposAt', now) > REPO_LIST_MS && take(16)) {
      const repos = await listRepos()
      store.setAutoRepos(repos.map((r) => r.name))
      store.saveTopics(repos)
      state.set('reposAt', now)
    }
    if (age('checkedAt', now) >= CHECK_MS) {
      const known = store.repos().filter((r) => r.watermark !== null)
      if (known.length && take(Math.ceil(known.length / 100))) {
        const updates = await github.lastUpdates(known.map((r) => r.name))
        for (const r of known) if ((updates.get(r.name) ?? 0) > r.watermark!) state.set(`dirty:${r.name}`, 1)
      }
      state.set('checkedAt', now)
    }
    const repos = new Map(store.repos().map((r) => [r.name, r]))
    for (const name of state.keys('dirty:')) {
      const repo = repos.get(name)
      if (repo && repo.watermark === null) continue
      if (repo && !take(3)) return true
      // Remove the mark first. A webhook during the read then sets it again.
      state.remove(`dirty:${name}`)
      if (repo) await guarded(name, () => syncRepo(github, store, repo))
    }
    for (const repo of repos.values()) {
      if (repo.watermark !== null || repo.error) continue
      let done = true
      await guarded(repo.name, async () => { done = await firstSync(repo.name) })
      if (!done) return true
    }
    const inspectAge = age('inspectedAt', now)
    if (inspectAge >= FULL_INSPECT_MS || (state.get('inspect') && inspectAge >= INSPECT_MS)) {
      const open = store.openPrs().slice(0, 1000)
      if (!take(Math.ceil(open.length / 50))) return true
      state.remove('inspect')
      state.set('inspectedAt', now)
      store.saveInspections(await github.inspect(open), Date.now())
    }
    const merged = store.prsWithoutIssues(Math.min(500, left * 100))
    if (merged.length) {
      take(Math.ceil(merged.length / 100))
      store.saveIssues(merged, await github.issues(merged), now)
    }
    const old = store.prsWithoutTimeline(DAY, now - HISTORY, now, Math.min(300, left * 20))
    if (old.length) {
      take(Math.ceil(old.length / 20))
      store.saveTimelines(old, await github.timelines(old), now)
    }
    return merged.length > 0 || old.length > 0 || left === 0 || state.keys('dirty:').length > 0
  }

  /** One refused repo must not stop the others. A rate limit stops the full step. */
  async function guarded(name: string, read: () => Promise<void>) {
    try {
      await read()
    } catch (e) {
      if (e instanceof RateLimited) throw e
      store.saveError(name, e instanceof Error ? e.message : String(e))
    }
  }

  return {
    /** Runs one step. Returns the time for the next one. */
    async step(): Promise<number> {
      const now = Date.now()
      const before = db.rowsWritten()
      left = REQUESTS_PER_STEP
      let wait = NEXT_STEP_MS
      try {
        const quotas: Quotas = await github.quotas()
        state.set('quotas', quotas)
        if (age('sampledAt', now) >= QUOTA_SAMPLE_MS) {
          store.saveQuotas(now, quotas)
          state.set('sampledAt', now)
        }
        if (github.way() === null) wait = github.resumesAt() - now
        else if (!await work(now)) wait = state.get('inspect') ? INSPECT_MS : CHECK_MS
        state.remove('failures')
      } catch (e) {
        console.error(`Step failed: ${e instanceof Error ? e.message : e}`)
        const failures = (state.get<number>('failures') ?? 0) + 1
        state.set('failures', failures)
        wait = e instanceof RateLimited ? e.until - now : Math.min(HOUR, MINUTE * 2 ** Math.min(failures, 6))
      }
      state.set('steppedAt', now)
      const rows = countRows(before, now)
      // Stop until midnight UTC, so one customer cannot use up the day of the others.
      if (rows >= DAILY_ROWS) wait = Math.max(wait, (Math.floor(now / DAY) + 1) * DAY - now + MINUTE)
      state.set('nextAt', now + Math.max(NEXT_STEP_MS, wait))
      return now + Math.max(NEXT_STEP_MS, wait)
    },
  }
}
