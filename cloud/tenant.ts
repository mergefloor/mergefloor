/** All data of one installation. Each installation has its own object, and each object has its own database. */
import { DurableObject } from 'cloudflare:workers'
import { buildDashboard, prsSince, readRequest, samplesSince, type Query } from '../src/dashboard.ts'
import { readAreas, type Area } from '../src/focus.ts'
import { createGitHub } from '../src/github.ts'
import { readPath } from '../src/path.ts'
import type { Quotas } from '../src/quota.ts'
import { MINUTE } from '../src/span.ts'
import { createStore, type Store } from '../src/store.ts'
import { createDurableDb } from './durable-db.ts'
import type { Env } from './env.ts'
import { GitHubError, installationToken, installedRepos, reposOf } from './github-app.ts'
import { createState, createStepper, type State } from './stepper.ts'

/** How long the app remembers which repos a person can see. A person who loses access keeps it for this time at most. */
const ACCESS_MS = 10 * MINUTE
const WEBHOOK_WAIT_MS = 5000

export interface Person { userId: number; token: string }
export interface Answer { status: number; body: string }
export interface Change { repo?: string; inspect?: boolean; repos?: boolean }

const json = (body: unknown, status = 200): Answer => ({ status, body: JSON.stringify(body) })
const DENIED = json({ error: 'You have no access to this account' }, 403)

/** An issue link such as https://github.com/owner/repo/issues/1 gives `owner/repo`. */
const repoOfIssue = (url: string) => new URL(url).pathname.split('/').slice(1, 3).join('/')

export class Tenant extends DurableObject<Env> {
  private db = createDurableDb(this.ctx.storage)
  private store!: Store
  private state!: State
  private installationKey: { token: string; expiresAt: number } | null = null

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env)
    this.prepare()
  }

  private prepare() {
    this.store = createStore(this.db)
    this.state = createState(this.db)
    this.db.exec('CREATE TABLE IF NOT EXISTS access (userId INTEGER PRIMARY KEY, repos TEXT NOT NULL, at INTEGER NOT NULL) STRICT')
    this.db.exec('CREATE TABLE IF NOT EXISTS userAreas (userId INTEGER PRIMARY KEY, areas TEXT NOT NULL) STRICT')
  }

  private async token(): Promise<string> {
    const installation = this.state.get<number>('installation')
    if (installation === null) throw new Error('This installation is not known')
    if (!this.installationKey || this.installationKey.expiresAt < Date.now() + 5 * MINUTE) {
      this.installationKey = await installationToken(this.env, installation)
    }
    return this.installationKey.token
  }

  /** Starts the first read. A second call changes nothing. */
  async begin(installation: number): Promise<void> {
    if (this.state.get('installation') === null) this.state.set('installation', installation)
    if (await this.ctx.storage.getAlarm() === null) await this.ctx.storage.setAlarm(Date.now())
  }

  /** The repos that GitHub shows to this person. Null when GitHub shows none. */
  private async reposFor(person: Person): Promise<Set<string> | null> {
    const row = this.db.prepare('SELECT repos, at FROM access WHERE userId = ?').get(person.userId)
    if (row && Number(row.at) > Date.now() - ACCESS_MS) return new Set(JSON.parse(String(row.repos)) as string[])
    const installation = this.state.get<number>('installation')
    if (installation === null) return null
    try {
      const repos = await reposOf(person.token, installation)
      if (repos.length === 0) throw new GitHubError(404, 'No repos')
      this.db.prepare('INSERT OR REPLACE INTO access VALUES (?, ?, ?)').run(person.userId, JSON.stringify(repos), Date.now())
      return new Set(repos)
    } catch (e) {
      // Remove the old answer, so a person without access cannot use it. Other errors go to the page.
      if (e instanceof GitHubError && [401, 403, 404].includes(e.status)) {
        this.db.prepare('DELETE FROM access WHERE userId = ?').run(person.userId)
        return null
      }
      throw e
    }
  }

  private areasOf(userId: number): Area[] {
    const row = this.db.prepare('SELECT areas FROM userAreas WHERE userId = ?').get(userId)
    return row ? JSON.parse(String(row.areas)) as Area[] : []
  }

  async dashboard(person: Person, query: Query): Promise<Answer> {
    const visible = await this.reposFor(person)
    if (!visible) return DENIED
    const now = Date.now()
    const request = readRequest(query, now)
    if (typeof request === 'string') return json({ error: request }, 400)
    const since = prsSince(request)
    const canSee = (repo: string) => visible.has(repo)
    // Everything below must come from the repos that this person can see.
    const answer = {
      ...buildDashboard({
        repos: this.store.repos().filter((r) => canSee(r.name)),
        patterns: [],
        areas: this.areasOf(person.userId),
        prs: this.store.prs(since).filter((p) => canSee(p.repo)),
        activity: this.store.activity(since),
        issueLinks: this.store.issueLinks().filter((l) => canSee(l.repo) && canSee(repoOfIssue(l.url))),
        quotaSamples: this.store.quotaSamples(samplesSince(request, now), now),
      }, request, now),
      sync: this.status(now),
    }
    if (query.path === undefined) return json(answer)
    const value = readPath(answer, query.path)
    return value === undefined ? json({ error: `Nothing at ${query.path}` }, 404) : json({ path: query.path, value })
  }

  private status(now: number) {
    const nextAt = this.state.get<number>('nextAt')
    const steppedAt = this.state.get<number>('steppedAt')
    return {
      running: steppedAt === null || (nextAt !== null && nextAt - steppedAt < MINUTE),
      checkedAt: steppedAt, nextAt,
      pausedUntil: nextAt !== null && steppedAt !== null && nextAt - steppedAt > 35 * MINUTE && nextAt > now ? nextAt : null,
      quotas: this.state.get<Quotas>('quotas'), way: 'graphql',
    }
  }

  async setAreas(person: Person, input: unknown): Promise<Answer> {
    if (!await this.reposFor(person)) return DENIED
    const areas = readAreas(input)
    if (typeof areas === 'string') return json({ error: areas }, 400)
    this.db.prepare('INSERT OR REPLACE INTO userAreas VALUES (?, ?)').run(person.userId, JSON.stringify(areas))
    return json(areas)
  }

  /** Reads the repo list and all changes now. */
  async refresh(person: Person): Promise<Answer> {
    if (!await this.reposFor(person)) return DENIED
    await this.changed({ repos: true, inspect: true })
    return json({}, 202)
  }

  /** Notes what a webhook reported. The next step reads the new data, so the content of a webhook is never trusted as data. */
  async changed({ repo, inspect, repos }: Change): Promise<void> {
    if (this.state.get('installation') === null) return
    if (repo) this.state.set(`dirty:${repo}`, 1)
    if (inspect) this.state.set('inspect', 1)
    if (repos) {
      this.state.remove('reposAt')
      this.state.remove('checkedAt')
      this.db.exec('DELETE FROM access')
    }
    const next = await this.ctx.storage.getAlarm()
    const soon = Date.now() + WEBHOOK_WAIT_MS
    if ((next === null || next > soon) && !this.status(Date.now()).pausedUntil) await this.ctx.storage.setAlarm(soon)
  }

  /** Deletes all data of this installation. */
  async wipe(): Promise<void> {
    await this.ctx.storage.deleteAlarm()
    await this.ctx.storage.deleteAll()
    this.installationKey = null
    this.prepare()
  }

  async alarm(): Promise<void> {
    if (this.state.get('installation') === null) return
    const stepper = createStepper({
      db: this.db, store: this.store, github: createGitHub(() => this.token()),
      listRepos: async () => (await installedRepos(await this.token())).filter((r) => !r.archived).map((r) => ({ name: r.full_name, topics: r.topics ?? [] })),
    }, this.state)
    const next = await stepper.step()
    // A webhook during the step can ask for an earlier run, and a removal leaves nothing to do.
    if (this.state.get('installation') === null) return
    const asked = await this.ctx.storage.getAlarm()
    if (asked === null || asked > next) await this.ctx.storage.setAlarm(next)
  }
}
