/** Starts the page with invented data, without GitHub and without a token: `pnpm demo`. */
import { join } from 'node:path'
import { serve } from '@hono/node-server'
import { createApp } from './app.ts'
import type { GitHub } from './github.ts'
import type { PullRequest } from './metrics.ts'
import { DAY, HOUR, MINUTE } from './span.ts'
import { openStore } from './node-db.ts'
import { createSyncer } from './sync.ts'

/** A small random generator with a fixed seed, so each start shows the same team. */
let seed = 7
function random() {
  seed = (seed * 1_664_525 + 1_013_904_223) % 4_294_967_296
  return seed / 4_294_967_296
}
const pick = <T>(list: T[]) => list[Math.floor(random() * list.length)]
/** Most values are near `middle`, and some are much longer. Real waiting times look like this. */
const wait = (middle: number, spread = 1.1) =>
  middle * Math.exp(spread * Math.sqrt(-2 * Math.log(random() || 0.5)) * Math.cos(2 * Math.PI * random()))

const REPOS = [
  { name: 'acme/web', perDay: 9, topics: ['focus-product'] }, { name: 'acme/api', perDay: 7, topics: ['focus-product'] },
  { name: 'acme/mobile', perDay: 4, topics: ['focus-product'] }, { name: 'acme/ci-tools', perDay: 3, topics: ['focus-factory'] },
  { name: 'acme/infra', perDay: 2.5, topics: ['focus-factory'] }, { name: 'acme/docs', perDay: 2, topics: ['focus-docs'] },
  { name: 'acme/marketing', perDay: 1.2, topics: ['focus-social'] },
]
const VERBS = ['Add', 'Fix', 'Speed up', 'Remove', 'Test', 'Move', 'Simplify']
const THINGS = ['the invoice export', 'the login redirect', 'the search index', 'the retry of failed jobs', 'the image cache', 'the billing webhook',
  'the settings page', 'the nightly build', 'the empty state of the inbox', 'the rate limit of the public API', 'the release notes', 'the onboarding email']
const PEOPLE = ['ada', 'grace', 'linus', 'margaret', 'agent-7', 'agent-12']

const now = Date.now()
const store = openStore(':memory:')
const inspections: Parameters<typeof store.saveInspections>[0] = []

for (const repo of REPOS) {
  store.addRepo(repo.name)
  const prs: PullRequest[] = []
  const issues: Parameters<typeof store.saveIssues>[1] = []
  let number = 100
  for (let day = 75; day >= 0; day--) {
    const date = new Date(now - day * DAY)
    const rest = [0, 6].includes(date.getDay()) ? 0.2 : 1
    // The team gets faster in the last weeks.
    const count = Math.round(repo.perDay * rest * (day < 21 ? 1.5 : 1) * (0.6 + 0.8 * random()))
    for (let i = 0; i < count; i++) {
      const createdAt = Math.round(now - day * DAY - random() * 14 * HOUR)
      const mergedAt = Math.round(createdAt + Math.max(4 * MINUTE, wait(3 * HOUR)))
      const fate = random()
      // Old open PRs are rare, because a team closes them at some time.
      const open = mergedAt > now || random() < 0.22 * Math.exp(-day / 5)
      const closed = !open && fate > 0.92
      number++
      const updatedAt = open ? Math.round(Math.max(createdAt, Math.min(now - random() * HOUR, createdAt + wait(26 * HOUR)))) : mergedAt
      prs.push({
        repo: repo.name, number, title: `${pick(VERBS)} ${pick(THINGS)}`, url: `https://github.com/${repo.name}/pull/${number}`,
        author: pick(PEOPLE), isDraft: open && random() < 0.2, createdAt, updatedAt, reviewDecision: null,
        mergedAt: open || closed ? null : mergedAt, closedAt: open ? null : mergedAt,
      })
      if (open) {
        const place = random()
        inspections.push({
          repo: repo.name, number, isDraft: prs.at(-1)!.isDraft, inspectedAt: now,
          mergeable: place < 0.14 ? 'CONFLICTING' : 'MERGEABLE', ci: place < 0.26 ? 'FAILURE' : place < 0.36 ? 'PENDING' : 'SUCCESS',
          reviewDecision: place < 0.44 ? 'CHANGES_REQUESTED' : place < 0.8 ? 'REVIEW_REQUIRED' : 'APPROVED',
        })
      } else if (!closed && random() < 0.7) {
        issues.push({ repo: repo.name, number, issues: [{
          url: `https://github.com/${repo.name}/issues/${number + 5000}`, number: number + 5000, title: `${pick(VERBS)} ${pick(THINGS)}`, createdAt: Math.round(createdAt - wait(20 * HOUR, 1.3)),
        }] })
      }
    }
  }
  store.saveSync(repo.name, prs, now, now)
  store.saveIssues(prs, issues, now)
}
store.saveInspections(inspections, now)
store.addPattern('acme/*')
store.saveTopics(REPOS)

/** Invented quota use: it grows to a different height in each hour, and then starts again. */
const quota = (at: number, top: number, shift: number) => {
  const part = ((at + shift) % HOUR) / HOUR
  return { limit: 5000, remaining: Math.round(5000 * (1 - part * top * (0.7 + 0.3 * Math.sin((at + shift) / (5 * HOUR))))), resetAt: Math.round(at + (1 - part) * HOUR) }
}
const quotas = (at: number) => ({ graphql: quota(at, 0.45, 0), rest: quota(at, 0.8, 20 * MINUTE) })
for (let at = now - DAY; at < now; at += 2 * MINUTE) store.saveQuotas(at, quotas(at))

const github: GitHub = {
  way: () => 'graphql', resumesAt: () => Date.now(), spent: () => 0, spentLastHour: () => ({ graphql: 212, rest: 0 }),
  quotas: async () => quotas(Date.now()),
  prPage: async () => ({ prs: [], next: null }), inspect: async () => [], timelines: async () => [], issues: async () => [],
  lastUpdates: async () => new Map(),
  canonicalName: async () => { throw new Error('The demo has invented repos only') },
  availableRepos: async () => REPOS.map((r) => ({ name: r.name, topics: r.topics, isPrivate: false, isFork: false, pushedAt: null, open: null })),
}
const syncer = createSyncer(github, store)
const port = Number(process.env.PORT ?? 4880)
const app = createApp({ store, github, syncer, hosts: ['localhost', '127.0.0.1'], root: join(import.meta.dirname, '..') })
serve({ fetch: app.fetch, port, hostname: '127.0.0.1' }, () => console.log(`MergeFloor demo: http://localhost:${port}`))
void syncer.start()
