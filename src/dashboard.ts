/**
 * Makes the full answer for the page from plain data. It has no server, database or network code,
 * so the local server and a browser can run the same calculation.
 */
import { areaFinder, focus, OTHER, withTopicAreas, type Area } from './focus.ts'
import { leadTimes, type IssueLink } from './lead.ts'
import { productionLine } from './line.ts'
import { paceLine, summarize, tape, type Activity, type StoredPr } from './metrics.ts'
import { repoFilter } from './pattern.ts'
import { LOOK_BACK, quotaGraph, runsOutAt, type QuotaSample } from './quota.ts'
import { DAY, readSpan, type Span } from './span.ts'
import { trends } from './trend.ts'

const MAX_OPEN_ROWS = 1000
const TAPE_ROWS = 60
const DEFAULT_STALE_DAYS = 3
/** The last merge of a repo can be before a short span, so read at least this much. */
const LEAST_READ = 60 * DAY

export type Query = Record<string, string | undefined>
export interface Request { span: Span; staleDays: number; filter: string }

export interface TrackedRepo { name: string; watermark: number | null; syncedAt: number | null; error: string | null; topics: string[] }

/** All data that the page needs. Read it from `prsSince` and `samplesSince`: older or newer data changes the answer. */
export interface DashboardData {
  repos: TrackedRepo[]
  patterns: string[]
  areas: Area[]
  prs: StoredPr[]
  activity: Activity
  issueLinks: IssueLink[]
  quotaSamples: QuotaSample[]
}

/** Reads the fields of a request. Returns a text when something is wrong. */
export function readRequest(query: Query, now: number): Request | string {
  const span = readSpan(query, now)
  if (typeof span === 'string') return span
  const staleDays = Number(query.stale ?? DEFAULT_STALE_DAYS)
  if (!(staleDays > 0)) return 'Bad stale value'
  return { span, staleDays, filter: query.filter ?? '' }
}

/** The start of the PR data that a request needs: the span, the span before it, and the last merges. */
export const prsSince = ({ span }: Request) => Math.min(span.start - (span.end - span.start), span.end - LEAST_READ)

/** The start of the quota samples that a request needs: the span, and the last minutes for the forecast. */
export const samplesSince = ({ span }: Request, now: number) => Math.min(span.start, now - LOOK_BACK)

export function buildDashboard(data: DashboardData, { span, staleDays, filter }: Request, now: number) {
  const { repos: tracked, patterns, areas, activity, quotaSamples } = data
  const allAreas = withTopicAreas(areas, tracked)
  const areaOf = areaFinder(allAreas, tracked)
  const keep = repoFilter(filter, areaOf)
  const repos = tracked.filter((r) => keep(r.name))
  const byRepo = Map.groupBy(data.prs, (p) => p.repo)
  const prs = repos.flatMap((r) => byRepo.get(r.name) ?? [])
  const open = prs.filter((p) => p.closedAt === null).sort((a, b) => a.updatedAt - b.updatedAt)
  const recent = quotaSamples.filter((s) => s.at > now - LOOK_BACK && s.at <= now)
  return {
    now,
    quota: {
      points: quotaGraph(quotaSamples, span),
      runsOutAt: { graphql: runsOutAt(recent, 'graphql', now), rest: runsOutAt(recent, 'rest', now) },
    },
    span,
    historyLoads: tracked.filter((r) => r.watermark === null && r.syncedAt !== null).length,
    patterns,
    tracked: tracked.map((r) => r.name),
    line: paceLine(prs, span),
    tape: tape(prs, span.end, TAPE_ROWS),
    total: summarize(prs, span, staleDays, activity),
    repos: repos.map((r) => ({
      name: r.name, syncedAt: r.syncedAt, error: r.error,
      ...summarize(byRepo.get(r.name) ?? [], span, staleDays, activity),
    })),
    areas,
    noArea: tracked.map((r) => r.name).filter((n) => areaOf(n) === OTHER),
    topicAreas: allAreas.slice(areas.length).map((a) => a.name),
    trends: trends(prs, activity, span, staleDays),
    focus: focus(prs, repos.map((r) => r.name), allAreas, areaOf, span),
    lead: leadTimes(prs, data.issueLinks, span),
    factory: productionLine(open, now),
    open: open.slice(0, MAX_OPEN_ROWS),
  }
}
