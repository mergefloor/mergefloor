/**
 * Reads the data of one installation in small steps. One run of a Durable Object can make 50 requests on the
 * free plan, so each step makes fewer than that, and the next step goes on where it stopped.
 */
import { type GitHub, RateLimited } from '../src/github.ts'
import type { Quotas } from '../src/quota.ts'
import { DAY, HISTORY, HOUR, MINUTE } from '../src/span.ts'
import { syncRepo } from '../src/sync.ts'
import type { BlockStore } from './block-store.ts'

const REQUESTS_PER_STEP = 36
/** A check for lost webhooks. */
const CHECK_MS = 30 * MINUTE
const INSPECT_MS = 2 * MINUTE
const FULL_INSPECT_MS = 30 * MINUTE
const REPO_LIST_MS = 6 * HOUR
const QUOTA_SAMPLE_MS = 5 * MINUTE
const NEXT_STEP_MS = 1000
/** All customers share 100,000 written rows and 5 million read rows for each day. One customer can use this many. */
export const DAILY_WRITES = 15_000
export const DAILY_READS = 500_000

interface Page { phase: 'open' | 'all'; cursor: string | null; newest: number | null }

export interface StepperDeps {
  store: BlockStore
  github: GitHub
  listRepos: () => Promise<{ name: string; topics: string[] }[]>
}

/** Adds the rows of this run to the count of the day. Returns true when the account used its part of the day. */
export function countRows(store: BlockStore, now: number): boolean {
  const day = Math.floor(now / DAY)
  const old = store.doc.get<{ day: number; read: number; written: number }>('rows')
  const { read, written } = store.usage
  // The write of this count is not in it yet, so add one row.
  const rows = { day, read: (old?.day === day ? old.read : 0) + read, written: (old?.day === day ? old.written : 0) + written + 1 }
  store.usage.read = 0
  store.usage.written = 0
  store.doc.set('rows', rows)
  return rows.written >= DAILY_WRITES || rows.read >= DAILY_READS
}

export function createStepper({ store, github, listRepos }: StepperDeps) {
  const state = store.doc
  let left = 0
  /** Takes requests from the budget of this step. */
  const take = (count = 1) => {
    if (left < count) return false
    left -= count
    return true
  }
  const age = (key: string, now: number) => now - (state.get<number>(key) ?? 0)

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
      store.setRepos(await listRepos())
      state.set('reposAt', now)
    }
    if (age('checkedAt', now) >= CHECK_MS) {
      const known = store.repos().filter((r) => r.watermark !== null)
      if (known.length && take(Math.ceil(known.length / 100))) {
        const updates = await github.lastUpdates(known.map((r) => r.name))
        for (const r of known) if ((updates.get(r.name) ?? 0) > r.watermark!) state.set(`dirty:${r.name}`, 1)
      }
      // Try the repos again that failed before their first sync was complete.
      for (const r of store.repos()) if (r.watermark === null && r.error) store.clearError(r.name)
      state.set('checkedAt', now)
    }
    const repos = new Map(store.repos().map((r) => [r.name, r]))
    for (const name of state.keys('dirty:')) {
      const repo = repos.get(name)
      // The first sync reads everything, so the mark has no use there. Without this, a repo that fails repeats the step for ever.
      if (!repo || repo.watermark === null) {
        state.remove(`dirty:${name}`)
        continue
      }
      if (!take(3)) return true
      // Remove the mark first. A webhook during the read then sets it again.
      state.remove(`dirty:${name}`)
      await guarded(name, () => syncRepo(github, store, repo))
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
      store.flush()
      // Stop until midnight UTC, so one customer cannot use up the day of the others.
      if (countRows(store, now)) wait = Math.max(wait, (Math.floor(now / DAY) + 1) * DAY - now + MINUTE)
      state.set('nextAt', now + Math.max(NEXT_STEP_MS, wait))
      store.flush()
      return now + Math.max(NEXT_STEP_MS, wait)
    },
  }
}
