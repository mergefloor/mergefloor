/** Small graphs for the summary tiles. Each graph has the same points in time. */
import { median, prKey, type Activity, type PullRequest } from './metrics.ts'
import { DAY, HOUR, isIn, type Span } from './span.ts'

const POINTS = 24

/** Counts, for each point in time, the intervals that hold it. An interval holds its start and not its end. */
function countAt(times: number[], intervals: [number, number][]): number[] {
  return times.map((t) => intervals.reduce((n, [from, to]) => (from <= t && t < to ? n + 1 : n), 0))
}

/**
 * A PR is stale from `staleDays` after an activity
 * until the next activity, or until it closes.
 */
export function trends(prs: PullRequest[], activity: Activity, span: Span, staleDays: number) {
  const { start, trail } = span
  const at = Array.from({ length: POINTS + 1 }, (_, i) => start + (i * (span.end - start)) / POINTS)
  const openTimes: [number, number][] = []
  const staleTimes: [number, number][] = []
  for (const p of prs) {
    const end = p.closedAt ?? Infinity
    openTimes.push([p.createdAt, end])
    if (end < at[0] || Math.min(end, span.end) - p.createdAt < staleDays * DAY) continue
    const times = [p.createdAt, ...(activity.get(prKey(p)) ?? []), p.updatedAt].filter((t) => t >= p.createdAt && t < end).sort((a, b) => a - b)
    times.forEach((t, i) => {
      const from = t + staleDays * DAY
      const to = times[i + 1] ?? end
      if (from < to) staleTimes.push([from, to])
    })
  }
  const merged = prs.filter((p) => p.mergedAt !== null)
  const recent = (list: PullRequest[], time: (p: PullRequest) => number | null, t: number) =>
    list.filter((p) => isIn(time(p), t - trail, t))
  return {
    at,
    perHour: at.map((t) => recent(merged, (p) => p.mergedAt, t).length / (trail / HOUR)),
    merged: at.map((t) => recent(merged, (p) => p.mergedAt, t).length),
    opened: at.map((t) => recent(prs, (p) => p.createdAt, t).length),
    mergeMs: at.map((t) => median(recent(merged, (p) => p.mergedAt, t).map((p) => p.mergedAt! - p.createdAt))),
    open: countAt(at, openTimes),
    stale: countAt(at, staleTimes),
  }
}
