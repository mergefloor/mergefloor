/** The period that the page shows: a preset, the last N, or an exact start and end. */
export const MINUTE = 60_000
export const HOUR = 60 * MINUTE
export const DAY = 24 * HOUR

export interface Span {
  start: number
  end: number
  /** The length of one step in the bar charts. */
  bucket: number
  bucketLabel: string
  /** The time that one point of a line looks back. */
  trail: number
  trailLabel: string
}

/** The app keeps this much history. A span plus the span before it must fit in it. */
export const HISTORY = 2 * 366 * DAY
const OLDEST_START = HISTORY / 2
const SHORTEST = 5 * MINUTE
const MOST_BUCKETS = 60

const STEPS: { length: number; label: string }[] = [
  { length: MINUTE, label: 'minute' }, { length: 5 * MINUTE, label: '5 minutes' }, { length: 15 * MINUTE, label: '15 minutes' },
  { length: 30 * MINUTE, label: '30 minutes' }, { length: HOUR, label: 'hour' }, { length: 3 * HOUR, label: '3 hours' },
  { length: 6 * HOUR, label: '6 hours' }, { length: 12 * HOUR, label: '12 hours' }, { length: DAY, label: 'day' },
  { length: 3 * DAY, label: '3 days' }, { length: 7 * DAY, label: '7 days' }, { length: 30 * DAY, label: '30 days' }, { length: 91 * DAY, label: '91 days' },
]
const stepFrom = (length: number) => STEPS.find((s) => s.length >= length) ?? STEPS.at(-1)!

export function makeSpan(start: number, end: number): Span {
  const bucket = stepFrom((end - start) / MOST_BUCKETS)
  const trail = stepFrom((end - start) / 8)
  return { start, end, bucket: bucket.length, bucketLabel: bucket.label, trail: trail.length, trailLabel: trail.label }
}

const step = (length: number, name: 'bucket' | 'trail') => {
  const s = stepFrom(length)
  return { [name]: s.length, [`${name}Label`]: s.label }
}
const PRESETS: Record<string, { length: number; bucket: number }> = {
  '1h': { length: HOUR, bucket: MINUTE }, '24h': { length: DAY, bucket: HOUR },
  '7d': { length: 7 * DAY, bucket: 6 * HOUR }, '30d': { length: 30 * DAY, bucket: DAY },
}
export function presetSpan(name: string, now: number): Span {
  const { length, bucket } = PRESETS[name]
  return { ...makeSpan(now - length, now), ...step(bucket, 'bucket') }
}

/** Reads `window=24h`, `last=<ms>`, or `from=<ms>&to=<ms>`. Returns a text when something is wrong. */
export function readSpan(query: Record<string, string | undefined>, now: number): Span | string {
  if (query.last === undefined && query.from === undefined) {
    const name = query.window ?? '7d'
    return Object.hasOwn(PRESETS, name) ? presetSpan(name, now) : `Unknown window ${name}`
  }
  const end = query.last === undefined && query.to ? Math.min(Number(query.to), now) : now
  const start = query.last === undefined ? Number(query.from) : now - Number(query.last)
  if (!Number.isFinite(start) || !Number.isFinite(end)) return 'The time span is not valid'
  if (end - start < SHORTEST) return 'The time span must be 5 minutes or longer, and the start must be before the end'
  if (start < now - OLDEST_START) return 'The start can be one year ago at most'
  return makeSpan(start, end)
}

export const bucketCount = (s: Span) => Math.ceil((s.end - s.start) / s.bucket)
export const bucketAt = (s: Span, t: number) => Math.min(bucketCount(s) - 1, Math.floor((t - s.start) / s.bucket))
export const isIn = (t: number | null, from: number, to: number): t is number => t !== null && t > from && t <= to
