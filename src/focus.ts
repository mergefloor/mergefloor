/** Focus: which share of the work each area gets. The user puts repos in areas with patterns. */
import { isOpenAt, type PullRequest } from './metrics.ts'
import { repoFilter, TRACKABLE } from './pattern.ts'
import { bucketAt, bucketCount, isIn, type Span } from './span.ts'

export interface Area {
  name: string
  /** Comma-separated repo names, patterns, and `topic:name` rules. */
  patterns: string
  /** The color of the area. It stays the same when other areas change. */
  slot: number
}

/** The name for repos that are in no area. */
export const OTHER = 'Other'
/** More areas than colors make the chart hard to read. */
export const MAX_AREAS = 7

const TOPIC = 'topic:'
const TOPIC_RULE = /^topic:[a-z0-9][a-z0-9-]*$/

/** One area can hold many patterns, but not so many that its row is too big for the database. */
const MAX_PATTERNS = 50
const MAX_PATTERN_LENGTH = 100

const split = (patterns: string) => patterns.split(',').map((s) => s.trim()).filter(Boolean)

/** Checks areas from the page. Returns a text when something is wrong. */
export function readAreas(input: unknown): Area[] | string {
  if (!Array.isArray(input)) return 'Send a list of areas'
  if (input.length > MAX_AREAS) return `Use at most ${MAX_AREAS} areas`
  const names = new Set([OTHER.toLowerCase()])
  const used = new Set<number>()
  const areas: { name: string; patterns: string; slot: number | null }[] = []
  for (const item of input as { name?: unknown; patterns?: unknown; slot?: unknown }[]) {
    const name = typeof item?.name === 'string' ? item.name.trim() : ''
    if (!name || name.length > 40 || name.includes(',')) return 'Each area needs a name of 1 to 40 characters, without a comma'
    if (names.has(name.toLowerCase())) return `The name ${name} is not available. Use a different name`
    names.add(name.toLowerCase())
    const parts = typeof item.patterns === 'string' ? split(item.patterns) : []
    if (parts.length > MAX_PATTERNS || parts.some((p) => p.length > MAX_PATTERN_LENGTH)) return `${name}: use at most ${MAX_PATTERNS} patterns of ${MAX_PATTERN_LENGTH} characters`
    const wrong = parts.find((p) => !TRACKABLE.test(p) && !TOPIC_RULE.test(p))
    if (!parts.length || wrong) return `${name}: use owner/repo, owner/name-* or topic:name${wrong ? `, not ${wrong}` : ''}`
    const slot = Number.isInteger(item.slot) && (item.slot as number) >= 0 && (item.slot as number) < MAX_AREAS && !used.has(item.slot as number)
      ? item.slot as number : null
    if (slot !== null) used.add(slot)
    areas.push({ name, patterns: parts.join(', '), slot })
  }
  const free = Array.from({ length: MAX_AREAS }, (_, i) => i).filter((i) => !used.has(i))
  return areas.map((a) => ({ ...a, slot: a.slot ?? free.shift()! }))
}

/** A repo topic such as `focus-social` puts the repo in the area Social, and makes the area when it is new. */
const FOCUS_TOPIC = /^focus-(.+)$/
const slug = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, '-')

export interface TaggedRepo { name: string; topics: string[] }

/** Adds the areas that only GitHub topics name. They take the free colors in the order of their names. */
export function withTopicAreas(areas: Area[], repos: TaggedRepo[]): Area[] {
  const known = new Set([...areas.map((a) => slug(a.name)), slug(OTHER)])
  const found = new Set(repos.flatMap((r) => r.topics).map((t) => FOCUS_TOPIC.exec(t)?.[1]).filter((t) => t !== undefined))
  const free = Array.from({ length: MAX_AREAS }, (_, i) => i).filter((i) => !areas.some((a) => a.slot === i))
  const extra = [...found].filter((t) => !known.has(t)).sort().slice(0, free.length)
  return [...areas, ...extra.map((t, i) => ({ name: t[0].toUpperCase() + t.slice(1).replaceAll('-', ' '), patterns: '', slot: free[i] }))]
}

/**
 * Finds the area of a repo. The first rule that matches wins:
 * a `focus-` topic, the exact repo name, `topic:x`, then patterns from the most exact to the least exact.
 */
export function areaFinder(areas: Area[], repos: TaggedRepo[] = []): (repo: string) => string {
  const topicsOf = new Map(repos.map((r) => [r.name, r.topics]))
  const bySlug = new Map(areas.map((a) => [slug(a.name), a.name]))
  const rules = areas.flatMap((a) => split(a.patterns).map((p) => {
    if (p.startsWith(TOPIC)) {
      const topic = p.slice(TOPIC.length)
      return { area: a.name, exact: 1e6, matches: (repo: string) => topicsOf.get(repo)?.includes(topic) ?? false }
    }
    return { area: a.name, exact: p.includes('*') ? p.replaceAll('*', '').length : 1e9, matches: repoFilter(p) }
  })).sort((a, b) => b.exact - a.exact)
  return (repo) => {
    for (const topic of (topicsOf.get(repo) ?? []).toSorted()) {
      const area = bySlug.get(FOCUS_TOPIC.exec(topic)?.[1] ?? '')
      if (area) return area
    }
    return rules.find((r) => r.matches(repo))?.area ?? OTHER
  }
}

/** The last time in the period that a PR opened, merged or closed. Null when it did none of these. */
function workedAt(p: PullRequest, from: number, to: number): number | null {
  const times = [p.createdAt, p.closedAt].filter((t) => isIn(t, from, to))
  return times.length ? Math.max(...times) : null
}

const MAX_TOP_REPOS = 3

export function focus(prs: PullRequest[], repos: string[], areas: Area[], areaOf: (repo: string) => string, span: Span) {
  const { start, end } = span
  const homes = new Map(repos.map((r) => [r, areaOf(r)]))
  const rows = [...areas.toSorted((a, b) => a.slot - b.slot), { name: OTHER, patterns: '', slot: null }].map((a) => ({
    name: a.name, slot: a.slot, repos: 0, worked: 0, before: 0, merged: 0, opened: 0, open: 0,
    buckets: Array<number>(bucketCount(span)).fill(0), perRepo: new Map<string, number>(),
  }))
  const byName = new Map(rows.map((r) => [r.name, r]))
  for (const home of homes.values()) byName.get(home)!.repos++
  for (const p of prs) {
    const row = byName.get(homes.get(p.repo) ?? OTHER)!
    if (isOpenAt(p, end)) row.open++
    if (isIn(p.createdAt, start, end)) row.opened++
    if (isIn(p.mergedAt, start, end)) row.merged++
    if (workedAt(p, start - (end - start), start) !== null) row.before++
    const at = workedAt(p, start, end)
    if (at === null) continue
    row.worked++
    row.buckets[bucketAt(span, at)]++
    row.perRepo.set(p.repo, (row.perRepo.get(p.repo) ?? 0) + 1)
  }
  const total = rows.reduce((n, r) => n + r.worked, 0)
  const totalBefore = rows.reduce((n, r) => n + r.before, 0)
  return {
    total,
    rows: rows.filter((r) => r.name !== OTHER || r.repos > 0).map(({ perRepo, before, ...r }) => ({
      ...r,
      share: total ? r.worked / total : 0,
      shareBefore: totalBefore ? before / totalBefore : null,
      top: [...perRepo].sort((a, b) => b[1] - a[1]).slice(0, MAX_TOP_REPOS).map(([name, worked]) => ({ name, worked })),
    })),
  }
}
