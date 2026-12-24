/** Lead time: from the start of an issue to the merge of the PR that closes it. */
import { prKey, type PullRequest } from './metrics.ts'
import { isIn, type Span } from './span.ts'

export interface Issue { url: string; number: number; title: string; createdAt: number }
/** One issue that one merged PR closes. */
export interface IssueLink extends Issue { repo: string; pr: number; mergedAt: number }

const POINTS = 24
const MOST_SLOW = 5

/** The nearest-rank percentile: the smallest value that `p` percent of the values do not exceed. */
export function percentile(values: number[], p: number): number | null {
  if (values.length === 0) return null
  const sorted = values.toSorted((a, b) => a - b)
  return sorted[Math.max(0, Math.ceil((p / 100) * sorted.length) - 1)]
}

const levels = (times: number[]) => ({ p50: percentile(times, 50), p95: percentile(times, 95), p99: percentile(times, 99) })

/** Each issue counts once, at the first merge that closes it. `links` must hold the links of all repos. */
export function leadTimes(prs: PullRequest[], links: IssueLink[], span: Span) {
  const first = new Map<string, IssueLink>()
  for (const l of links) {
    const old = first.get(l.url)
    if (!old || l.mergedAt < old.mergedAt) first.set(l.url, l)
  }
  const shown = new Set(prs.map((p) => p.repo))
  // An issue that is newer than the merge was linked later, so it has no lead time.
  const done = [...first.values()].filter((l) => shown.has(l.repo) && l.mergedAt >= l.createdAt)
  const between = (from: number, to: number) => done.filter((l) => isIn(l.mergedAt, from, to))
  const times = (list: IssueLink[]) => list.map((l) => l.mergedAt - l.createdAt)

  const { start, end, trail } = span
  const current = between(start, end)
  const linked = new Set(links.map((l) => prKey({ repo: l.repo, number: l.pr })))
  const merged = prs.filter((p) => isIn(p.mergedAt, start, end))
  const at = Array.from({ length: POINTS + 1 }, (_, i) => start + (i * (end - start)) / POINTS)
  const line = at.map((t) => levels(times(between(t - trail, t))))
  return {
    issues: current.length,
    mergedPrs: merged.length,
    linkedPrs: merged.filter((p) => linked.has(prKey(p))).length,
    current: levels(times(current)),
    previous: levels(times(between(start - (end - start), start))),
    line: { p50: line.map((l) => l.p50), p95: line.map((l) => l.p95), p99: line.map((l) => l.p99) },
    slowest: current.toSorted((a, b) => (b.mergedAt - b.createdAt) - (a.mergedAt - a.createdAt)).slice(0, MOST_SLOW),
  }
}
