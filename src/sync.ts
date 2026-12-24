import { type AvailableRepo, type GitHub, RateLimited } from './github.ts'
import type { PullRequest } from './metrics.ts'
import { repoFilter } from './pattern.ts'
import type { Quotas } from './quota.ts'
import { DAY, HISTORY, HOUR, MINUTE } from './span.ts'
import type { Repo, Store } from './store.ts'

const SECOND = 1000

/** Time between two samples for the quota graph. GitHub does not count this request. */
const QUOTA_SAMPLE_MS = MINUTE

/** How long the list of all repos stays good. New repos that match a pattern appear after this time. */
const CATALOG_MS = 30 * MINUTE

/** An update in the same second as the last sync can hide behind an equal time, so check such a repo again. */
const SETTLE_MS = 10 * SECOND

/** PRs per check for the one-time read of old timelines. 300 PRs cost 15 points. */
const TIMELINES_PER_PASS = 300

/** Merged PRs per check for the read of closed issues. 1,000 PRs cost 10 points. */
const ISSUES_PER_PASS = 1000

export interface Pace {
  /** Shortest time between checks while someone looks at the page. */
  liveMs: number
  /** Time between checks while nobody looks. */
  idleMs: number
  /** Most GitHub points per hour for live checks. The first sync of a repo is extra, and occurs once. */
  hourlyBudget: number
}
export const DEFAULT_PACE: Pace = { liveMs: 30 * SECOND, idleMs: 5 * MINUTE, hourlyBudget: 600 }

/** Shortest time between two inspections of all open PRs. */
const INSPECT_MS = 3 * MINUTE

/** The wait after a pass that used `cost` points. A costly pass gets a longer wait, so the budget holds. */
export function waitAfter(cost: number, watched: boolean, pace: Pace): number {
  return Math.max(watched ? pace.liveMs : pace.idleMs, (cost * HOUR) / pace.hourlyBudget)
}

const unchanged = (repo: Repo, newest: number | null | undefined) =>
  newest !== undefined && repo.watermark !== null && repo.syncedAt !== null &&
  (newest ?? 0) <= repo.watermark && repo.syncedAt - repo.watermark > SETTLE_MS

/** Reads all changes of one repo since its last sync. */
export async function syncRepo(github: GitHub, store: Pick<Store, 'saveSync'>, repo: Repo) {
  const startedAt = Date.now()
  const since = repo.watermark ?? startedAt - HISTORY
  const seen = new Map<number, PullRequest>()
  const collect = async (openOnly: boolean, until: number) => {
    let cursor: string | null = null
    do {
      const page = await github.prPage(repo.name, openOnly, cursor)
      for (const p of page.prs) {
        const old = seen.get(p.number)
        if (!old || p.updatedAt >= old.updatedAt) seen.set(p.number, p)
      }
      const last = page.prs.at(-1)
      cursor = last && last.updatedAt >= until ? page.next : null
    } while (cursor)
  }
  // The first sync also gets open PRs that are older than the history.
  // They go first: a PR that closes between the two passes then ends up closed.
  if (repo.watermark === null) await collect(true, 0)
  await collect(false, since)
  // Save only after all pages arrive. A failed sync then starts again from the old watermark.
  const newest = [...seen.values()].reduce((m, p) => Math.max(m, p.updatedAt), since)
  store.saveSync(repo.name, [...seen.values()], newest, Date.now())
}

export function createSyncer(github: GitHub, store: Store, pace: Pace = DEFAULT_PACE) {
  let running: Promise<void> | null = null
  let again = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let started = false
  let checkedAt: number | null = null
  let nextAt: number | null = null
  let pausedUntil = 0
  let inspectedAt = 0
  let quotas: Quotas | null = null
  let catalog: { at: number; repos: AvailableRepo[] } | null = null
  const watchers = new Set<(event: 'change' | 'status') => void>()
  const emit = (event: 'change' | 'status') => watchers.forEach((w) => w(event))

  async function available(): Promise<AvailableRepo[]> {
    if (!catalog || Date.now() - catalog.at > CATALOG_MS) catalog = { at: Date.now(), repos: await github.availableRepos() }
    return catalog.repos
  }

  /** Adds repos that match a pattern, removes repos that no longer match, and saves the topics. */
  async function applyPatterns() {
    const repos = await available()
    // Read the patterns after the wait, because the user can change them during it.
    const patterns = store.patterns()
    const matches = repoFilter(patterns.join(','))
    store.setAutoRepos(patterns.length ? repos.map((r) => r.name).filter(matches) : [])
    store.saveTopics(repos)
  }

  function mustPause(): boolean {
    if (github.way() === null) pausedUntil = Math.max(pausedUntil, github.resumesAt())
    return pausedUntil > Date.now()
  }

  function failed(what: string, e: unknown): string {
    // An empty quota needs no pause here. The next check uses the other API, or `mustPause` stops it.
    if (e instanceof RateLimited && !e.oneQuota) pausedUntil = Math.max(pausedUntil, e.until)
    const message = e instanceof Error ? e.message : String(e)
    console.error(`${what} failed: ${message}`)
    return message
  }

  /** Checks all repos once. Returns the points that count against the hourly budget. */
  async function pass(): Promise<number> {
    if (mustPause()) return 0
    let before = github.spent()
    let firstSyncs = 0
    let updates: Map<string, number | null>
    try {
      await applyPatterns()
      // The repo list costs about 40 points per hour. That is fixed, so it does not delay the next check.
      before = github.spent()
      const known = store.repos().filter((r) => r.watermark !== null)
      updates = known.length ? await github.lastUpdates(known.map((r) => r.name)) : new Map()
    } catch (e) {
      // Stop here. A full read of each repo during a GitHub problem wastes quota.
      failed('Check for changes', e)
      return github.spent() - before
    }
    checkedAt = Date.now()
    emit('status')
    // Known repos go first, so a long first sync does not delay live data.
    const repos = store.repos().sort((a, b) => Number(a.watermark === null) - Number(b.watermark === null))
    for (const repo of repos) {
      if (unchanged(repo, updates.get(repo.name))) {
        store.touch(repo.name, Date.now())
        continue
      }
      if (mustPause()) break
      if (!store.has(repo.name)) continue
      const start = github.spent()
      try {
        await syncRepo(github, store, repo)
      } catch (e) {
        const message = failed(`Sync of ${repo.name}`, e)
        if (e instanceof RateLimited) break
        store.saveError(repo.name, message)
      }
      if (repo.watermark === null) firstSyncs += github.spent() - start
      emit('change')
    }
    // REST needs two requests for each PR here, so these two reads wait for GraphQL.
    if (Date.now() - inspectedAt >= INSPECT_MS && !mustPause() && github.way() === 'graphql') {
      // Set the time first, so a failed inspection also waits the full time.
      inspectedAt = Date.now()
      try {
        store.saveInspections(await github.inspect(store.openPrs()), Date.now())
        emit('change')
      } catch (e) {
        failed('Inspection of open PRs', e)
      }
    }
    if (!mustPause() && github.way() === 'graphql') {
      const now = Date.now()
      const merged = store.prsWithoutIssues(ISSUES_PER_PASS)
      try {
        if (merged.length) {
          store.saveIssues(merged, await github.issues(merged), now)
          if (merged.length === ISSUES_PER_PASS) again = true
          emit('change')
        }
      } catch (e) {
        failed('Read of closed issues', e)
      }
      const asked = store.prsWithoutTimeline(DAY, now - HISTORY, now, TIMELINES_PER_PASS)
      const start = github.spent()
      try {
        if (asked.length) {
          store.saveTimelines(asked, await github.timelines(asked), now)
          // More PRs wait, so do the next part at once.
          if (asked.length === TIMELINES_PER_PASS) again = true
          emit('change')
        }
      } catch (e) {
        failed('Read of old timelines', e)
      }
      firstSyncs += github.spent() - start
    }
    return github.spent() - before - firstSyncs
  }

  async function readQuotas() {
    try {
      quotas = await github.quotas()
      store.saveQuotas(Date.now(), quotas)
      emit('status')
    } catch (e) {
      failed('Quota check', e)
    }
  }

  function schedule(wait: number) {
    if (!started) return
    if (timer !== undefined) clearTimeout(timer)
    nextAt = Math.max(Date.now() + wait, pausedUntil)
    timer = setTimeout(() => void sync(), nextAt - Date.now())
  }

  /** Starts a sync. A call during a sync adds one more pass, so a new repo is not missed. */
  function sync(): Promise<void> {
    if (running) {
      again = true
      return running
    }
    if (timer !== undefined) clearTimeout(timer)
    let cost = 0
    running = (async () => {
      emit('status')
      // Read the quotas first, because they decide which API the check uses.
      await readQuotas()
      try {
        do {
          again = false
          cost += await pass()
        } while (again && pausedUntil <= Date.now())
      } catch (e) {
        failed('Sync', e)
      } finally {
        await readQuotas()
        running = null
        minWait = waitAfter(cost, true, pace)
        lastEnd = Date.now()
        schedule(waitAfter(cost, watchers.size > 0, pace))
        emit('status')
      }
    })()
    return running
  }
  let minWait = 0
  let lastEnd = 0

  return {
    available,
    /** Reads the repo list and the topics again at the next check. */
    forgetCatalog: () => void (catalog = null),
    applyPatterns,
    sync,
    start() {
      started = true
      setInterval(() => void readQuotas(), QUOTA_SAMPLE_MS)
      return sync()
    },
    status: () => ({
      running: running !== null,
      checkedAt,
      nextAt,
      pausedUntil: pausedUntil > Date.now() ? pausedUntil : null,
      spentLastHour: github.spentLastHour(),
      hourlyBudget: pace.hourlyBudget,
      quotas,
      way: github.way(),
    }),
    /** Reports changes until the returned function is called. The first watcher starts live checks. */
    watch(listener: (event: 'change' | 'status') => void): () => void {
      watchers.add(listener)
      if (watchers.size === 1 && !running) schedule(Math.max(0, lastEnd + minWait - Date.now()))
      return () => void watchers.delete(listener)
    },
  }
}
export type Syncer = ReturnType<typeof createSyncer>
