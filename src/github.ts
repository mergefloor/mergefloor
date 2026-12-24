import { graphql, GraphqlResponseError } from '@octokit/graphql'
import type { Inspection } from './line.ts'
import type { Issue } from './lead.ts'
import type { PullRequest } from './metrics.ts'
import { chooseWay, createCounters, type Quotas, type Way } from './quota.ts'
import { createRest } from './rest.ts'

interface PrNode {
  number: number; title: string; url: string; isDraft: boolean; reviewDecision: string | null
  createdAt: string; updatedAt: string; mergedAt: string | null; closedAt: string | null
  author: { login: string } | null
}
/** GitHub puts null in a list for an item that this app cannot read, so every list of nodes can have nulls. */
const present = <T>(nodes: (T | null)[] | null | undefined): T[] => (nodes ?? []).filter((n): n is T => n !== null)

interface Page<T> { nodes: (T | null)[]; pageInfo: { hasNextPage: boolean; endCursor: string | null } }
interface RateLimit { cost: number; remaining: number; resetAt: string }

/** GitHub asked us to stop until a given time. */
export class RateLimited extends Error {
  until: number
  /** True when one quota is empty. The app can then use the other one. */
  oneQuota: boolean
  constructor(until: number, oneQuota = false) {
    super(`GitHub rate limit. Next try at ${new Date(until).toISOString()}`)
    this.until = until
    this.oneQuota = oneQuota
  }
}

/** Finds the time to try again, or null when the error is not a rate limit. */
export function retryTime(e: unknown, now: number, resetAt: string | undefined): number | null {
  const { status, headers, errors } = e as { status?: number; headers?: Record<string, string>; errors?: { type?: string }[] }
  const limited = errors?.some((x) => x.type === 'RATE_LIMITED' || x.type === 'RATE_LIMIT')
    || status === 429 || (status === 403 && /rate limit/i.test(String((e as Error).message)))
  if (!limited) return null
  const retryAfter = Number(headers?.['retry-after'])
  if (retryAfter > 0) return now + retryAfter * 1000
  const reset = headers?.['x-ratelimit-remaining'] === '0' ? Number(headers['x-ratelimit-reset']) * 1000 : errors ? Date.parse(resetAt ?? '') : NaN
  // GitHub asks for a wait of at least one minute when it gives no time.
  return reset > now ? reset : now + 60_000
}

export interface AvailableRepo {
  name: string; isPrivate: boolean; isFork: boolean; pushedAt: string | null; /** Null when unknown. */ open: number | null; topics: string[]
}

/** The part of GitHub that the app uses. Tests supply a fake one. */
export interface GitHub {
  prPage(repo: string, openOnly: boolean, cursor: string | null): Promise<{ prs: PullRequest[]; next: string | null }>
  /** The newest PR update of each repo. A repo without PRs gives null. A repo that GitHub refuses is not in the map. */
  lastUpdates(repos: string[]): Promise<Map<string, number | null>>
  /** Reads draft, review, CI and conflict states. CI results do not change the update time of a PR, so this is a separate read. */
  inspect(prs: { repo: string; number: number }[]): Promise<(Inspection & { repo: string; number: number })[]>
  /** Reads when each PR had activity. A PR that GitHub refuses is not in the answer. */
  timelines(prs: { repo: string; number: number }[]): Promise<{ repo: string; number: number; times: number[] }[]>
  /** Reads the issues that each PR closes. A PR that GitHub refuses is not in the answer. */
  issues(prs: { repo: string; number: number }[]): Promise<{ repo: string; number: number; issues: Issue[] }[]>
  /** The quotas of the account, for all tools. This request is free. */
  quotas(): Promise<Quotas>
  canonicalName(repo: string): Promise<string>
  availableRepos(): Promise<AvailableRepo[]>
  /** The API that the next request uses. Null when both quotas are low. */
  way(): Way | null
  /** The time when the first of the two quotas resets. */
  resumesAt(): number
  /** Points used since the start, for the pace of the checks. */
  spent(): number
  spentLastHour(): Record<Way, number>
}

const PRS = `query($owner:String!,$name:String!,$cursor:String,$states:[PullRequestState!]) {
  rateLimit { cost remaining resetAt }
  repository(owner:$owner,name:$name) {
    pullRequests(first:100,after:$cursor,states:$states,orderBy:{field:UPDATED_AT,direction:DESC}) {
      pageInfo { hasNextPage endCursor }
      nodes { number title url isDraft reviewDecision createdAt updatedAt mergedAt closedAt author { login } }
    }
  }
}`

const REPOS = `query($cursor:String) {
  rateLimit { cost remaining resetAt }
  viewer {
    repositories(first:100,after:$cursor,isArchived:false,orderBy:{field:PUSHED_AT,direction:DESC},
      affiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER],
      ownerAffiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER]) {
      pageInfo { hasNextPage endCursor }
      nodes {
        nameWithOwner isPrivate isFork pushedAt pullRequests(states:OPEN) { totalCount }
        repositoryTopics(first:20) { nodes { topic { name } } }
      }
    }
  }
}`

/** GitHub charges 1 point per 100 connections, so 100 repos or 100 PRs cost 1 point. */
const PROBE_BATCH = 100
const REST_CURSOR = 'rest:'
const DEFAULT_LIMIT = 5000
const INSPECT_BATCH = 50

const ISSUE_BATCH = 100
const ISSUES = 'closingIssuesReferences(first:10) { nodes { url number title createdAt } }'
interface IssuesNode { closingIssuesReferences: { nodes: ({ url: string; number: number; title: string; createdAt: string } | null)[] } }

const TIMELINE_BATCH = 20
const TIMELINE = `timelineItems(last:100) { nodes {
  ... on Comment { createdAt } ... on PullRequestCommit { commit { committedDate } }
  ${['HeadRefForcePushedEvent', 'ReadyForReviewEvent', 'ConvertToDraftEvent', 'LabeledEvent', 'ReopenedEvent', 'ReviewRequestedEvent',
    'RenamedTitleEvent', 'BaseRefChangedEvent'].map((t) => `... on ${t} { createdAt }`).join(' ')}
} }`
interface TimelineNode { timelineItems: { nodes: ({ createdAt?: string; commit?: { committedDate: string } | null } | null)[] } }

const INSPECT = 'isDraft reviewDecision mergeable commits(last:1) { nodes { commit { statusCheckRollup { state } } } }'
interface InspectNode {
  isDraft: boolean; reviewDecision: string | null; mergeable: string
  commits: { nodes: ({ commit: { statusCheckRollup: { state: string } | null } | null } | null)[] }
}

const time = (s: string | null) => (s === null ? null : Date.parse(s))

/** `token` runs for each request, so it can give a new token when the old one ends. */
export function createGitHub(token: () => Promise<string>): GitHub {
  const counters = { graphql: createCounters(), rest: createCounters() }
  let total = 0
  let recent: { at: number; cost: number; way: Way }[] = []

  const lowest = (): Quotas | null => {
    const now = Date.now()
    const [graphql, rest] = [counters.graphql.lowest(now), counters.rest.lowest(now)]
    return graphql && rest && { graphql, rest }
  }
  const way = () => chooseWay(lowest(), Date.now())
  const update = (which: Way, remaining: number, resetAt: number) =>
    counters[which].see({ limit: counters[which].lowest(Date.now())?.limit ?? DEFAULT_LIMIT, remaining, resetAt })
  const record = (which: Way, cost: number) => void recent.push({ at: Date.now(), cost, way: which })

  /** Changes a rate limit answer to one error type, and notes an empty quota. */
  function limited(e: unknown, which: Way): unknown {
    const quotas = lowest()
    const until = retryTime(e, Date.now(), quotas ? new Date(quotas[which].resetAt).toISOString() : undefined)
    if (until === null) return e
    const { headers, errors } = e as { headers?: Record<string, string>; errors?: { type?: string }[] }
    const empty = headers?.['x-ratelimit-remaining'] === '0' || Boolean(errors?.some((x) => x.type === 'RATE_LIMITED'))
    if (empty) update(which, 0, until)
    return new RateLimited(until, empty && quotas !== null)
  }

  const rest = createRest(token, ({ headers, paid, known }) => {
    if (headers['x-ratelimit-resource'] === 'core') {
      update('rest', Number(headers['x-ratelimit-remaining']), Number(headers['x-ratelimit-reset']) * 1000)
    }
    if (!paid) return
    record('rest', 1)
    // The first check of each repo has no old answer to compare. It occurs once, so it does not slow the checks.
    if (known) total++
  })
  const viaRest = async <T>(read: () => Promise<T>): Promise<T> => {
    try {
      return await read()
    } catch (e) {
      throw limited(e, 'rest')
    }
  }

  async function query<T extends { rateLimit: RateLimit }>(text: string, vars: Record<string, unknown>): Promise<T> {
    const count = (r: RateLimit | undefined) => {
      if (!r) return
      update('graphql', r.remaining, Date.parse(r.resetAt))
      total += r.cost
      record('graphql', r.cost)
    }
    try {
      const data = await graphql<T>(text, {
        ...vars,
        headers: { authorization: `bearer ${await token()}` },
        request: { signal: AbortSignal.timeout(30_000) },
      })
      count(data.rateLimit)
      return data
    } catch (e) {
      if (e instanceof GraphqlResponseError) count((e.data as T | null)?.rateLimit)
      throw limited(e, 'graphql')
    }
  }

  /** Runs a query of many aliases. One refused repo makes an error, but the answer still holds the others. */
  async function queryAliases<N>(fields: string[]): Promise<Record<string, N | null>> {
    type Answer = Record<string, N | null>
    try {
      return await query<Answer & { rateLimit: RateLimit }>(`{ rateLimit { cost remaining resetAt } ${fields.join('\n')} }`, {})
    } catch (e) {
      if (!(e instanceof GraphqlResponseError) || !e.data) throw e
      return e.data as Answer
    }
  }
  const repoField = (alias: string, repo: string, body: string) => {
    const [owner, name] = repo.split('/').map((s) => JSON.stringify(s))
    return `${alias}: repository(owner:${owner},name:${name}) { ${body} }`
  }

  /** Reads the same fields of many PRs. */
  async function readPrs<N>(prs: { repo: string; number: number }[], batch: number, body: string) {
    const found: { repo: string; number: number; node: N; readAt: number }[] = []
    for (let i = 0; i < prs.length; i += batch) {
      const groups = [...Map.groupBy(prs.slice(i, i + batch), (p) => p.repo)]
      const data = await queryAliases<Record<string, N | null>>(groups.map(([repo, items], n) =>
        repoField(`r${n}`, repo, items.map((p) => `p${p.number}: pullRequest(number:${p.number}) { ${body} }`).join(' '))))
      const readAt = Date.now()
      groups.forEach(([repo, items], n) => {
        for (const { number } of items) {
          const node = data[`r${n}`]?.[`p${number}`]
          if (node) found.push({ repo, number, node, readAt })
        }
      })
    }
    return found
  }

  return {
    async quotas() {
      const res = await fetch('https://api.github.com/rate_limit', {
        headers: { authorization: `bearer ${await token()}`, 'user-agent': 'mergefloor' }, signal: AbortSignal.timeout(10_000),
      })
      if (!res.ok) throw new Error(`GitHub quota request failed (${res.status})`)
      const { resources } = await res.json() as { resources: Record<string, { limit: number; remaining: number; reset: number }> }
      const read = (r: { limit: number; remaining: number; reset: number }) => ({ limit: r.limit, remaining: r.remaining, resetAt: r.reset * 1000 })
      counters.graphql.see(read(resources.graphql))
      counters.rest.see(read(resources.core))
      return lowest()!
    },
    async issues(prs) {
      const found = await readPrs<IssuesNode>(prs, ISSUE_BATCH, ISSUES)
      return found.map(({ repo, number, node }) => ({
        repo, number, issues: present(node.closingIssuesReferences.nodes).map((i) => ({ ...i, createdAt: Date.parse(i.createdAt) })),
      }))
    },
    async timelines(prs) {
      const found = await readPrs<TimelineNode>(prs, TIMELINE_BATCH, TIMELINE)
      return found.map(({ repo, number, node }) => ({
        repo, number,
        times: present(node.timelineItems.nodes).map((n) => n.createdAt ?? n.commit?.committedDate).filter((t) => t !== undefined).map((t) => Date.parse(t)),
      }))
    },
    async inspect(prs) {
      const found = await readPrs<InspectNode>(prs, INSPECT_BATCH, INSPECT)
      return found.map(({ repo, number, node, readAt }) => ({
        repo, number, inspectedAt: readAt, isDraft: node.isDraft, reviewDecision: node.reviewDecision, mergeable: node.mergeable,
        ci: present(node.commits.nodes)[0]?.commit?.statusCheckRollup?.state ?? null,
      }))
    },
    way,
    resumesAt: () => {
      const quotas = lowest()
      return quotas ? Math.min(quotas.graphql.resetAt, quotas.rest.resetAt) : Date.now()
    },
    spent: () => total,
    spentLastHour() {
      recent = recent.filter((r) => r.at > Date.now() - 3_600_000)
      const sum = (which: Way) => recent.reduce((n, r) => (r.way === which ? n + r.cost : n), 0)
      return { graphql: sum('graphql'), rest: sum('rest') }
    },
    async prPage(repo, openOnly, cursor) {
      // A cursor belongs to the API that made it, so a list ends on the API where it started.
      if (cursor?.startsWith(REST_CURSOR) || (cursor === null && way() === 'rest')) {
        const page = await viaRest(() => rest.prPage(repo, openOnly, cursor === null ? 1 : Number(cursor.slice(REST_CURSOR.length))))
        return { prs: page.prs, next: page.next === null ? null : `${REST_CURSOR}${page.next}` }
      }
      const [owner, name] = repo.split('/')
      const data = await query<{ rateLimit: RateLimit; repository: { pullRequests: Page<PrNode> } }>(PRS, {
        owner, name, cursor, states: openOnly ? ['OPEN'] : null,
      })
      const { nodes, pageInfo } = data.repository.pullRequests
      return {
        prs: present(nodes).map((n) => ({
          repo, number: n.number, title: n.title, url: n.url, author: n.author?.login ?? 'ghost',
          isDraft: n.isDraft, reviewDecision: n.reviewDecision,
          createdAt: Date.parse(n.createdAt), updatedAt: Date.parse(n.updatedAt),
          mergedAt: time(n.mergedAt), closedAt: time(n.closedAt),
        })),
        next: pageInfo.hasNextPage ? pageInfo.endCursor : null,
      }
    },
    async lastUpdates(repos) {
      if (way() === 'rest') return viaRest(() => rest.lastUpdates(repos))
      const found = new Map<string, number | null>()
      for (let i = 0; i < repos.length; i += PROBE_BATCH) {
        const batch = repos.slice(i, i + PROBE_BATCH)
        const data = await queryAliases<{ pullRequests: { nodes: ({ updatedAt: string } | null)[] } }>(batch.map((repo, n) =>
          repoField(`r${n}`, repo, 'pullRequests(first:1,orderBy:{field:UPDATED_AT,direction:DESC}) { nodes { updatedAt } }')))
        batch.forEach((repo, n) => {
          const answer = data[`r${n}`]
          if (answer) found.set(repo, time(present(answer.pullRequests.nodes)[0]?.updatedAt ?? null))
        })
      }
      return found
    },
    async canonicalName(repo) {
      if (way() === 'rest') return viaRest(() => rest.canonicalName(repo))
      const [owner, name] = repo.split('/')
      const data = await query<{ rateLimit: RateLimit; repository: { nameWithOwner: string } }>(
        'query($owner:String!,$name:String!) { rateLimit { cost remaining resetAt } repository(owner:$owner,name:$name) { nameWithOwner } }',
        { owner, name })
      return data.repository.nameWithOwner
    },
    async availableRepos() {
      if (way() === 'rest') return viaRest(() => rest.availableRepos())
      const found: AvailableRepo[] = []
      let cursor: string | null = null
      do {
        type R = { nameWithOwner: string; isPrivate: boolean; isFork: boolean; pushedAt: string | null; pullRequests: { totalCount: number }; repositoryTopics: { nodes: ({ topic: { name: string } } | null)[] } }
        const data: { rateLimit: RateLimit; viewer: { repositories: Page<R> } } = await query(REPOS, { cursor })
        const { nodes, pageInfo } = data.viewer.repositories
        found.push(...present(nodes).map((n) => ({
          name: n.nameWithOwner, isPrivate: n.isPrivate, isFork: n.isFork, pushedAt: n.pushedAt, open: n.pullRequests.totalCount,
          topics: present(n.repositoryTopics.nodes).map((t) => t.topic.name),
        })))
        cursor = pageInfo.hasNextPage ? pageInfo.endCursor : null
      } while (cursor)
      return found
    },
  }
}
