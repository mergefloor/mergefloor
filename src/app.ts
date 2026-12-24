import { hostname } from 'node:os'
import { serveStatic } from '@hono/node-server/serve-static'
import { Hono } from 'hono'
import { csrf } from 'hono/csrf'
import { HTTPException } from 'hono/http-exception'
import { secureHeaders } from 'hono/secure-headers'
import { streamSSE } from 'hono/streaming'
import { areaFinder, focus, OTHER, readAreas, withTopicAreas } from './focus.ts'
import type { GitHub } from './github.ts'
import { leadTimes } from './lead.ts'
import { productionLine } from './line.ts'
import { paceLine, summarize, tape } from './metrics.ts'
import { isPattern, repoFilter, TRACKABLE } from './pattern.ts'
import { LOOK_BACK, quotaGraph, runsOutAt } from './quota.ts'
import { DAY, readSpan } from './span.ts'
import { readPath } from './path.ts'
import type { Store } from './store.ts'
import type { Syncer } from './sync.ts'
import { trends } from './trend.ts'

const MAX_OPEN_ROWS = 1000
/** The last merge of a repo can be before a short span, so read at least this much. */
const LEAST_READ = 60 * DAY
const TAPE_ROWS = 60
const PING_MS = 25_000

export function createApp(deps: { store: Store; github: GitHub; syncer: Syncer; hosts: string[]; root: string }) {
  const { store, github, syncer, hosts, root } = deps
  const app = new Hono()

  // The page shows private repo data. The Host check stops DNS rebinding from other sites.
  app.use(async (c, next) => {
    const host = new URL(c.req.url).hostname
    return hosts.includes(host) ? next() : c.text('Unknown host', 403)
  })
  app.use(csrf())
  app.use(secureHeaders({ contentSecurityPolicy: { defaultSrc: ["'self'"], styleSrc: ["'self'", "'unsafe-inline'"], imgSrc: ["'self'", 'data:'] } }))

  app.get('/api/dashboard', (c) => {
    const staleDays = Number(c.req.query('stale') ?? 3)
    const areas = store.areas()
    const tracked = store.repos()
    const allAreas = withTopicAreas(areas, tracked)
    const areaOf = areaFinder(allAreas, tracked)
    const matches = repoFilter(c.req.query('filter') ?? '', areaOf)
    const now = Date.now()
    const span = readSpan(c.req.query(), now)
    if (typeof span === 'string') return c.json({ error: span }, 400)
    if (!(staleDays > 0)) return c.json({ error: 'Bad stale value' }, 400)
    const since = Math.min(span.start - (span.end - span.start), span.end - LEAST_READ)
    const all = store.prs(since)
    const byRepo = Map.groupBy(all, (p) => p.repo)
    const repos = tracked.filter((r) => matches(r.name))
    const prs = repos.flatMap((r) => byRepo.get(r.name) ?? [])
    const activity = store.activity(since)
    const open = prs.filter((p) => p.closedAt === null).sort((a, b) => a.updatedAt - b.updatedAt)
    const recent = store.quotaSamples(now - LOOK_BACK, now)
    const answer = {
      now,
      host: hostname(),
      quota: {
        points: quotaGraph(store.quotaSamples(span.start, span.end), span),
        runsOutAt: { graphql: runsOutAt(recent, 'graphql', now), rest: runsOutAt(recent, 'rest', now) },
      },
      span,
      historyLoads: tracked.filter((r) => r.watermark === null && r.syncedAt !== null).length,
      patterns: store.patterns(),
      tracked: tracked.map((r) => r.name),
      sync: syncer.status(),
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
      lead: leadTimes(prs, store.issueLinks(), span),
      factory: productionLine(open, now),
      open: open.slice(0, MAX_OPEN_ROWS),
    }
    // An agent can ask for one value, so it does not have to read the full answer.
    const path = c.req.query('path')
    if (path === undefined) return c.json(answer)
    const value = readPath(answer, path)
    return value === undefined ? c.json({ error: `Nothing at ${path}` }, 404) : c.json({ path, value })
  })

  // Tells the page when data changes. An open stream also switches the server to live checks.
  app.get('/api/live', (c) =>
    streamSSE(c, async (stream) => {
      const send = (event: string) => void stream.writeSSE({ event, data: JSON.stringify(syncer.status()) })
      const stop = syncer.watch(send)
      const ping = setInterval(() => send('status'), PING_MS)
      send('status')
      await new Promise<void>((done) => stream.onAbort(done))
      clearInterval(ping)
      stop()
    }))

  app.get('/api/available', async (c) => c.json(await syncer.available()))

  app.post('/api/repos', async (c) => {
    const body = await c.req.json<{ name?: unknown }>().catch(() => null)
    const name = body?.name
    if (typeof name !== 'string' || !TRACKABLE.test(name)) return c.json({ error: 'Use the form owner/repo or owner/name-*' }, 400)
    if (isPattern(name)) {
      store.addPattern(name)
      await syncer.applyPatterns()
      void syncer.sync()
      return c.json({ name }, 201)
    }
    let canonical: string
    try {
      canonical = await github.canonicalName(name)
    } catch (e) {
      return c.json({ error: e instanceof Error ? e.message : 'GitHub request failed' }, 502)
    }
    store.addRepo(canonical)
    void syncer.sync()
    return c.json({ name: canonical }, 201)
  })

  app.delete('/api/repos/:owner/:name', async (c) => {
    const name = `${c.req.param('owner')}/${c.req.param('name')}`
    if (isPattern(name)) {
      store.removePattern(name)
      await syncer.applyPatterns()
    } else {
      const pattern = store.patterns().find((p) => repoFilter(p)(name))
      if (pattern) return c.json({ error: `The pattern ${pattern} tracks this repo` }, 409)
      store.removeRepo(name)
    }
    return c.body(null, 204)
  })

  app.put('/api/areas', async (c) => {
    const areas = readAreas(await c.req.json().catch(() => null))
    if (typeof areas === 'string') return c.json({ error: areas }, 400)
    store.setAreas(areas)
    return c.json(areas)
  })

  app.post('/api/sync', (c) => {
    syncer.forgetCatalog()
    void syncer.sync()
    return c.body(null, 202)
  })

  app.onError((e, c) => {
    if (e instanceof HTTPException) return e.getResponse()
    console.error(e)
    return c.json({ error: e.message }, 500)
  })

  app.get('/vendor/chart.js', serveStatic({ path: `${root}/node_modules/chart.js/dist/chart.umd.js` }))
  app.use(serveStatic({ root: `${root}/public` }))
  return app
}
