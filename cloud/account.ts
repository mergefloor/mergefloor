/** All data of one installation. Each installation has its own object, and each object has its own database. */
import { DurableObject } from 'cloudflare:workers'
import { buildDashboard, prsSince, readRequest, samplesSince, type Query } from '../src/dashboard.ts'
import { readAreas, type Area } from '../src/focus.ts'
import { createGitHub } from '../src/github.ts'
import { readPath } from '../src/path.ts'
import type { Quotas } from '../src/quota.ts'
import { MINUTE } from '../src/span.ts'
import { createBlockStore, type BlockStore } from './block-store.ts'
import { isAllowed, type Env } from './env.ts'
import { GitHubError, installationToken, installedRepos, reposOf } from './github-app.ts'
import { createStepper } from './stepper.ts'

/** How long the app remembers which repos a person can see. A person who loses access keeps it for this time at most. */
const ACCESS_MS = 10 * MINUTE
/** Many webhooks arrive together. One step reads them all, because each step writes rows. */
const WEBHOOK_WAIT_MS = 20_000

/** Shortest time between two reads that people ask for. Each one costs GitHub points and rows for everyone in the account. */
const REFRESH_MS = MINUTE

export interface Person { userId: number; token: string }
export interface Answer { status: number; body: string }
export interface Change { repo?: string; inspect?: boolean; repos?: boolean; /** The repos of the app changed, so ask again what people can see. */ access?: boolean }

const json = (body: unknown, status = 200): Answer => ({ status, body: JSON.stringify(body) })
const DENIED = json({ error: 'You have no access to this account' }, 403)

const LIMIT = json({ error: 'This account used its free limit for today. It works again at 00:00 UTC.' }, 429)
/** The rows that a sleeping object reads when it wakes up go into the count of the day this often. */
const COUNT_MS = 10 * MINUTE

/** An issue link such as https://github.com/owner/repo/issues/1 gives `owner/repo`. */
const repoOfIssue = (url: string) => URL.parse(url)?.pathname.split('/').slice(1, 3).join('/') ?? ''

export class Account extends DurableObject<Env> {
  private store: BlockStore
  private installationKey: { token: string; expiresAt: number } | null = null

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env)
    this.store = createBlockStore(ctx.storage.sql)
  }

  private async token(): Promise<string> {
    const installation = this.store.doc.get<number>('installation')
    if (installation === null) throw new Error('This installation is not known')
    if (!this.installationKey || this.installationKey.expiresAt < Date.now() + 5 * MINUTE) {
      this.installationKey = await installationToken(this.env, installation)
    }
    return this.installationKey.token
  }

  /** Starts the first read. A second call changes nothing. */
  async begin(installation: number, account: string): Promise<void> {
    this.store.doc.set('installation', installation)
    this.store.doc.set('account', account)
    this.store.flush()
    if (await this.ctx.storage.getAlarm() === null) await this.ctx.storage.setAlarm(Date.now())
  }

  /** The repos that GitHub shows to this person. Null when GitHub shows none. */
  private async reposFor(person: Person): Promise<Set<string> | null> {
    // A removal can replace the store while this waits for GitHub, so the answer must go to the store that asked.
    const store = this.store
    const key = `access:${person.userId}`
    const known = store.doc.get<{ repos: string[]; at: number }>(key)
    if (known && known.at > Date.now() - ACCESS_MS) return new Set(known.repos)
    const installation = store.doc.get<number>('installation')
    if (installation === null) return null
    try {
      const repos = await reposOf(person.token, installation)
      if (repos.length === 0) throw new GitHubError(404, 'No repos')
      store.doc.set(key, { repos, at: Date.now() })
      store.flush()
      return new Set(repos)
    } catch (e) {
      // Remove the old answer, so a person without access cannot use it. Other errors go to the page.
      if (e instanceof GitHubError && [401, 403, 404].includes(e.status)) {
        store.doc.remove(key)
        store.flush()
        return null
      }
      throw e
    }
  }


  private areasOf(userId: number): Area[] {
    return this.store.doc.get<Area[]>(`areas:${userId}`) ?? []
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
    const { prs, activity, issueLinks } = this.store.read(since, canSee)
    if (now - this.store.rowsOf(now).at > COUNT_MS) this.store.countRows(now)
    const answer = {
      ...buildDashboard({
        repos: this.store.repos().filter((r) => canSee(r.name)),
        patterns: [],
        areas: this.areasOf(person.userId),
        prs, activity,
        // A PR can close an issue of a repo that this person cannot see.
        issueLinks: issueLinks.filter((l) => canSee(repoOfIssue(l.url))),
        quotaSamples: this.store.quotaSamples(samplesSince(request, now), now),
      }, request, now),
      sync: this.status(now),
    }
    if (query.path === undefined) return json(answer)
    const value = readPath(answer, query.path)
    return value === undefined ? json({ error: `Nothing at ${query.path}` }, 404) : json({ path: query.path, value })
  }

  private status(now: number) {
    const nextAt = this.store.doc.get<number>('nextAt')
    const steppedAt = this.store.doc.get<number>('steppedAt')
    return {
      running: steppedAt === null || (nextAt !== null && nextAt - steppedAt < MINUTE),
      checkedAt: steppedAt, nextAt,
      pausedUntil: nextAt !== null && steppedAt !== null && nextAt - steppedAt > 35 * MINUTE && nextAt > now ? nextAt : null,
      quotas: this.store.doc.get<Quotas>('quotas'), way: 'graphql',
    }
  }

  /** Forgets what this person could see, so a copy of the session cookie of a signed-out person gets nothing. */
  async forget(userId: number): Promise<void> {
    this.store.doc.remove(`access:${userId}`)
    this.store.flush()
  }

  async setAreas(person: Person, input: unknown): Promise<Answer> {
    if (!await this.reposFor(person)) return DENIED
    const areas = readAreas(input)
    if (typeof areas === 'string') return json({ error: areas }, 400)
    if (this.store.isOverLimit(Date.now())) return LIMIT
    this.store.doc.set(`areas:${person.userId}`, areas)
    this.store.flush()
    return json(areas)
  }

  /** Reads the repo list and all changes now. */
  async refresh(person: Person): Promise<Answer> {
    if (!await this.reposFor(person)) return DENIED
    const now = Date.now()
    if (this.store.isOverLimit(now)) return LIMIT
    if (now - (this.store.doc.get<number>('refreshedAt') ?? 0) < REFRESH_MS) return json({}, 202)
    this.store.doc.set('refreshedAt', now)
    // Ask GitHub again what this person can see. The others keep their answer until it is old.
    this.store.doc.remove(`access:${person.userId}`)
    await this.changed({ repos: true, inspect: true })
    return json({}, 202)
  }

  /** Notes what a webhook reported. The next step reads the new data, so the content of a webhook is never trusted as data. */
  async changed({ repo, inspect, repos, access }: Change): Promise<void> {
    if (this.store.doc.get('installation') === null) return
    if (repo) this.store.doc.set(`dirty:${repo}`, 1)
    if (inspect) this.store.doc.set('inspect', 1)
    if (repos) {
      this.store.doc.remove('reposAt')
      this.store.doc.remove('checkedAt')
    }
    if (access) for (const user of this.store.doc.keys('access:')) this.store.doc.remove(`access:${user}`)
    this.store.flush()
    const next = await this.ctx.storage.getAlarm()
    const soon = Date.now() + Number(this.env.WEBHOOK_WAIT_MS ?? WEBHOOK_WAIT_MS)
    if ((next === null || next > soon) && !this.status(Date.now()).pausedUntil) await this.ctx.storage.setAlarm(soon)
  }

  /** Deletes all data of this installation. */
  async wipe(): Promise<void> {
    // First, so that a step that waits for GitHub cannot write its data back after the delete.
    this.store.dispose()
    await this.ctx.storage.deleteAlarm()
    await this.ctx.storage.deleteAll()
    this.installationKey = null
    this.store = createBlockStore(this.ctx.storage.sql)
  }

  async alarm(): Promise<void> {
    const account = this.store.doc.get<string>('account')
    // An account that is not allowed any more makes no reads. Its next sign-in or webhook can start them again.
    if (this.store.doc.get('installation') === null || account === null || !isAllowed(this.env, account)) return
    try {
      await this.token()
    } catch (e) {
      // The app is not installed any more, for example when an old webhook arrived after the removal.
      if (e instanceof GitHubError && e.status === 404) return this.wipe()
    }
    const stepper = createStepper({
      store: this.store, github: createGitHub(() => this.token()),
      listRepos: async () => (await installedRepos(await this.token())).filter((r) => !r.archived).map((r) => ({ name: r.full_name, topics: r.topics ?? [] })),
    })
    const next = await stepper.step()
    // A webhook during the step can ask for an earlier run, and a removal leaves nothing to do.
    if (this.store.doc.get('installation') === null) return
    const asked = await this.ctx.storage.getAlarm()
    if (asked === null || asked > next) await this.ctx.storage.setAlarm(next)
  }

  /** How many rows of data are stored now. The tests check that a removal leaves none. */
  storedRows(): number {
    return this.ctx.storage.sql.exec("SELECT (SELECT count(*) FROM docs) + (SELECT count(*) FROM blocks) AS n").one().n as number
  }

  /** The rows that this account used today. The tests check them. */
  rowsToday() {
    this.store.flush()
    return this.store.rowsOf(Date.now())
  }
}
