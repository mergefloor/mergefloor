/** The production line: where each open PR waits, and which station holds the most work. */
import { median } from './metrics.ts'

const STATIONS = ['work', 'ci', 'review', 'ready', 'conflict', 'ciFailed', 'changes', 'unknown'] as const
export type Station = typeof STATIONS[number]

export interface Inspection {
  isDraft: boolean
  reviewDecision: string | null
  /** The state of all checks on the last commit. Null when the PR has no checks. */
  ci: string | null
  mergeable: string | null
  /** Null until the first inspection. Then `ci` and `mergeable` have no meaning yet. */
  inspectedAt: number | null
}

/** Finds the one thing that a PR waits for. Rework goes first, because nothing else helps until it is done. */
export function station(p: Inspection): Station {
  if (p.isDraft) return 'work'
  if (p.inspectedAt === null) return 'unknown'
  if (p.mergeable === 'CONFLICTING') return 'conflict'
  if (p.ci === 'FAILURE' || p.ci === 'ERROR') return 'ciFailed'
  if (p.reviewDecision === 'CHANGES_REQUESTED') return 'changes'
  if (p.ci === 'PENDING' || p.ci === 'EXPECTED') return 'ci'
  if (p.reviewDecision === 'REVIEW_REQUIRED') return 'review'
  return 'ready'
}

interface Waiting { repo: string; station: Station; stationSince: number }

function queue(items: Waiting[], now: number) {
  return { count: items.length, medianWaitMs: median(items.map((p) => now - p.stationSince)) }
}

const MAX_BOTTLENECKS = 8

/** Drafts are work in progress, so they never count as a bottleneck. */
const canBlock = (s: Station) => s !== 'work' && s !== 'unknown'

export function productionLine(open: Waiting[], now: number) {
  const byStation = Map.groupBy(open, (p) => p.station)
  const stations = Object.fromEntries(STATIONS.map((s) => [s, queue(byStation.get(s) ?? [], now)])) as Record<Station, ReturnType<typeof queue>>
  const worst = (a: { count: number; medianWaitMs: number | null }, b: typeof a) =>
    b.count - a.count || b.medianWaitMs! - a.medianWaitMs!
  const bottleneck = [...byStation.keys()].filter(canBlock).sort((a, b) => worst(stations[a], stations[b]))[0] ?? null
  const places = [...Map.groupBy(open.filter((p) => canBlock(p.station)), (p) => `${p.repo} ${p.station}`).values()]
    .map((items) => ({ repo: items[0].repo, station: items[0].station, ...queue(items, now) }))
    .sort(worst).slice(0, MAX_BOTTLENECKS)
  return { stations, bottleneck, places }
}
