/** Pure calculations. All times are epoch milliseconds. */
import type { Inspection, Station } from './line.ts'
import { bucketAt, bucketCount, DAY, HOUR, isIn, type Span } from './span.ts'


export interface PullRequest {
  repo: string
  number: number
  title: string
  url: string
  author: string
  isDraft: boolean
  /** Missing when the answer came from REST, which does not have it. The store then keeps the old value. */
  reviewDecision?: string | null
  createdAt: number
  updatedAt: number
  mergedAt: number | null
  closedAt: number | null
}

/** A PR from the store, with its place on the production line. */
export interface StoredPr extends Omit<PullRequest, 'reviewDecision'>, Inspection {
  station: Station
  stationSince: number
}

export type Status = 'stalled' | 'slowing' | 'steady' | 'faster' | 'quiet'

export function median(values: number[]): number | null {
  if (values.length === 0) return null
  const s = values.toSorted((a, b) => a - b)
  const mid = s.length >> 1
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2
}

export function status(merged: number, previous: number, open: number): Status {
  if (merged === 0) return open > 0 ? 'stalled' : 'quiet'
  // Under 3 merges in both windows, a ratio is noise.
  if (Math.max(merged, previous) < 3) return 'steady'
  if (merged <= previous * 0.7) return 'slowing'
  if (merged >= previous * 1.3) return 'faster'
  return 'steady'
}

function flow(prs: PullRequest[], from: number, to: number) {
  const merged = prs.filter((p) => isIn(p.mergedAt, from, to))
  return {
    merged: merged.length,
    mergedPerHour: merged.length / ((to - from) / HOUR),
    opened: prs.filter((p) => isIn(p.createdAt, from, to)).length,
    closedUnmerged: prs.filter((p) => p.mergedAt === null && isIn(p.closedAt, from, to)).length,
    medianMergeMs: median(merged.map((p) => p.mergedAt! - p.createdAt)),
  }
}

/** The times when a PR had activity. The key comes from `prKey`. */
export type Activity = Map<string, number[]>
export const prKey = (p: { repo: string; number: number }) => `${p.repo}#${p.number}`

export const isOpenAt = (p: PullRequest, t: number) => p.createdAt <= t && (p.closedAt === null || p.closedAt > t)

/** Tells if a PR was open at `t`, with no activity for `staleDays` before it. */
export function isStale(p: PullRequest, t: number, staleDays: number, activity?: Activity): boolean {
  if (!isOpenAt(p, t)) return false
  const last = p.updatedAt <= t ? p.updatedAt
    : (activity?.get(prKey(p)) ?? []).reduce((m, a) => (a <= t && a > m ? a : m), p.createdAt)
  return t - last >= staleDays * DAY
}

export function summarize(prs: PullRequest[], span: Span, staleDays: number, activity?: Activity) {
  const { start, end, bucket } = span
  const current = flow(prs, start, end)
  const previous = flow(prs, start - (end - start), start)
  const open = prs.filter((p) => isOpenAt(p, end))
  const buckets = Array.from({ length: bucketCount(span) }, (_, i) => ({ start: start + i * bucket, merged: 0, opened: 0 }))
  const slot = (t: number) => buckets[bucketAt(span, t)]
  for (const p of prs) {
    if (isIn(p.mergedAt, start, end)) slot(p.mergedAt).merged++
    if (isIn(p.createdAt, start, end)) slot(p.createdAt).opened++
  }
  return {
    current,
    previous,
    open: open.length,
    stale: open.filter((p) => isStale(p, end, staleDays, activity)).length,
    lastMergedAt: prs.reduce<number | null>((m, p) => (isIn(p.mergedAt, m ?? 0, end) ? p.mergedAt : m), null),
    status: status(current.merged, previous.merged, open.length),
    buckets,
  }
}

const LINE_POINTS = 96

/** Merged PRs per hour over the period. Each point counts the merges in the `trail` before it. */
export function paceLine(prs: PullRequest[], { start, end, trail }: Span) {
  const merges = prs.flatMap((p) => (p.mergedAt === null ? [] : [p.mergedAt])).sort((a, b) => a - b)
  let from = 0
  let to = 0
  return Array.from({ length: LINE_POINTS + 1 }, (_, i) => {
    const t = start + (i * (end - start)) / LINE_POINTS
    while (to < merges.length && merges[to] <= t) to++
    while (from < to && merges[from] <= t - trail) from++
    return { t, perHour: (to - from) / (trail / HOUR) }
  })
}

export interface TapeEvent { type: 'merged' | 'opened' | 'closed'; at: number; repo: string; number: number; title: string; url: string }

/** The newest PR events until `end`, newest first. */
export function tape(prs: PullRequest[], end: number, limit: number): TapeEvent[] {
  return prs.flatMap((p) => {
    const event = (type: TapeEvent['type'], at: number) => ({ type, at, repo: p.repo, number: p.number, title: p.title, url: p.url })
    const events = [event('opened', p.createdAt)]
    if (p.mergedAt !== null) events.push(event('merged', p.mergedAt))
    else if (p.closedAt !== null) events.push(event('closed', p.closedAt))
    return events
  }).filter((e) => e.at <= end).sort((a, b) => b.at - a.at).slice(0, limit)
}
