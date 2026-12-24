import { homedir } from 'node:os'
import { join } from 'node:path'
import { serve } from '@hono/node-server'
import { createApp } from './app.ts'
import { defaultDbPath } from './db-path.ts'
import { ghToken } from './gh-token.ts'
import { createGitHub } from './github.ts'
import { openStore } from './node-db.ts'
import { createSyncer, DEFAULT_PACE } from './sync.ts'

const port = Number(process.env.PORT ?? 4870)
/** The page has no login. Use another address only behind a proxy with a login, or in a container. */
const hostname = process.env.HOST ?? '127.0.0.1'
const pace = {
  ...DEFAULT_PACE,
  liveMs: Number(process.env.LIVE_SECONDS ?? DEFAULT_PACE.liveMs / 1000) * 1000,
  hourlyBudget: Number(process.env.HOURLY_BUDGET ?? DEFAULT_PACE.hourlyBudget),
}
const extraHosts = (process.env.ALLOWED_HOSTS ?? '').split(',').filter(Boolean)

const store = openStore(process.env.DB_PATH ?? defaultDbPath(homedir()))
const github = createGitHub(ghToken)
const syncer = createSyncer(github, store, pace)
const app = createApp({ store, github, syncer, hosts: ['localhost', '127.0.0.1', ...extraHosts], root: join(import.meta.dirname, '..') })

serve({ fetch: app.fetch, port, hostname }, () => console.log(`MergeFloor: http://localhost:${port}`))
void syncer.start()
