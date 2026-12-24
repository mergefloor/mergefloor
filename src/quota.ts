/** GitHub counts GraphQL and REST separately. This file decides which one to use, and prepares the quota graph. */
import { DAY, HOUR, MINUTE, type Span } from './span.ts'

export type Way = 'graphql' | 'rest'
export interface Quota { limit: number; remaining: number; resetAt: number }
export type Quotas = Record<Way, Quota>
export interface QuotaSample extends Quotas { at: number }

/** Other tools share the quotas. When fewer points remain, the app uses the other way, or waits. */
export const RESERVED = 1000

export const QUOTA_HISTORY = 31 * DAY

const usable = (q: Quota, now: number) => q.resetAt <= now || q.remaining >= RESERVED

/** GraphQL goes first, because one point reads 100 repos. Null means that both quotas are low. */
export function chooseWay(quotas: Quotas | null, now: number): Way | null {
  if (!quotas || usable(quotas.graphql, now)) return 'graphql'
  return usable(quotas.rest, now) ? 'rest' : null
}

export const LOOK_BACK = HOUR / 4
const SHORTEST_SPAN = HOUR / 20

/** Tells when a quota ends at the current speed. Null when it lasts until the reset. */
export function runsOutAt(samples: QuotaSample[], way: Way, now: number): number | null {
  const last = samples.at(-1)
  if (!last || last[way].resetAt <= now) return null
  // The reset time can differ by a second between two answers of GitHub.
  const first = samples.find((s) => s.at >= now - LOOK_BACK && Math.abs(s[way].resetAt - last[way].resetAt) < 60_000)
  if (!first || last.at - first.at < SHORTEST_SPAN) return null
  const used = first[way].remaining - last[way].remaining
  if (used <= 0) return null
  const end = last.at + (last[way].remaining * (last.at - first.at)) / used
  return end < last[way].resetAt ? end : null
}

/**
 * Follows all counters of one quota. GitHub can keep more than one counter for an account, and each request
 * goes to one of them. The quota request shows only one, so the answers of real requests count too.
 */
export function createCounters() {
  let counters: Quota[] = []
  return {
    see(quota: Quota) {
      // The reset time tells the counters apart. It can differ by a second between two answers.
      counters = [...counters.filter((c) => Math.abs(c.resetAt - quota.resetAt) >= MINUTE), quota]
    },
    /** The counter with the fewest points, because the next request can go to it. */
    lowest(now: number): Quota | null {
      const active = counters.filter((c) => c.resetAt > now)
      if (active.length) counters = active
      return counters.reduce<Quota | null>((low, c) => (low === null || c.remaining < low.remaining ? c : low), null)
    },
  }
}

/** The highest use of each quota in each step, in percent. Null means that the app has no sample there. */
export function quotaGraph(samples: QuotaSample[], { start, end }: Span) {
  const length = end - start
  // The app takes one sample each minute, so a step needs 2 minutes or more.
  const steps = Math.min(96, Math.floor(length / (2 * MINUTE)))
  const points = Array.from({ length: steps }, (_, i) => ({
    at: start + ((i + 1) * length) / steps, graphql: null as number | null, rest: null as number | null,
  }))
  for (const s of samples) {
    if (s.at <= start || s.at > end) continue
    const point = points[Math.min(steps - 1, Math.floor(((s.at - start) * steps) / length))]
    for (const way of ['graphql', 'rest'] as const) {
      point[way] = Math.max(point[way] ?? 0, 100 * (1 - s[way].remaining / s[way].limit))
    }
  }
  return points
}
