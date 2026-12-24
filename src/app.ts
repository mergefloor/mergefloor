import { hostname } from 'node:os'
import { serveStatic } from '@hono/node-server/serve-static'
import { Hono } from 'hono'
import { csrf } from 'hono/csrf'
import { HTTPException } from 'hono/http-exception'
import { secureHeaders } from 'hono/secure-headers'
import { streamSSE } from 'hono/streaming'
import { buildDashboard, prsSince, readRequest, samplesSince } from './dashboard.ts'
import { readAreas } from './focus.ts'
import type { GitHub } from './github.ts'
import { readPath } from './path.ts'
import { isPattern, repoFilter, TRACKABLE } from './pattern.ts'
import type { Store } from './store.ts'
import type { Syncer } from './sync.ts'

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
    const now = Date.now()
    const request = readRequest(c.req.query(), now)
    if (typeof request === 'string') return c.json({ error: request }, 400)
    const since = prsSince(request)
    const data = {
      repos: store.repos(), patterns: store.patterns(), areas: store.areas(), prs: store.prs(since), activity: store.activity(since),
      issueLinks: store.issueLinks(), quotaSamples: store.quotaSamples(samplesSince(request, now), now),
    }
    const answer = { ...buildDashboard(data, request, now), host: hostname(), sync: syncer.status() }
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
