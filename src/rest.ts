/** The REST way to read GitHub. The app uses it when the GraphQL quota is low. */
import type { AvailableRepo } from './github.ts'
import type { PullRequest } from './metrics.ts'

interface RestPr {
  number: number; title: string; html_url: string; draft: boolean; user: { login: string } | null
  created_at: string; updated_at: string; merged_at: string | null; closed_at: string | null
}
interface RestRepo { full_name: string; private: boolean; fork: boolean; archived: boolean; pushed_at: string | null; topics: string[] }

const PAGE = 100
const PARALLEL = 8
const time = (s: string | null) => (s === null ? null : Date.parse(s))

export class RestError extends Error {
  status: number
  headers: Record<string, string>
  constructor(status: number, message: string, headers: Record<string, string>) {
    super(message)
    this.status = status
    this.headers = headers
  }
}

export interface RestAnswer { headers: Record<string, string>; /** False for a "not changed" answer, which is free. */ paid: boolean; known: boolean }

export function createRest(token: () => Promise<string>, onAnswer: (a: RestAnswer) => void) {
  /** Answers of the change checks. GitHub does not count a request whose answer did not change. */
  const cache = new Map<string, { etag: string; body: unknown }>()

  async function get<T>(path: string, keep = false): Promise<T> {
    const old = keep ? cache.get(path) : undefined
    const res = await fetch(`https://api.github.com${path}`, {
      headers: {
        authorization: `bearer ${await token()}`, accept: 'application/vnd.github+json', 'user-agent': 'mergefloor',
        ...(old && { 'if-none-match': old.etag }),
      },
      signal: AbortSignal.timeout(30_000),
    })
    const headers = Object.fromEntries(res.headers)
    onAnswer({ headers, paid: res.status !== 304, known: !keep || old !== undefined })
    if (res.status === 304 && old) return old.body as T
    const body = await res.json().catch(() => null) as { message?: string } | null
    if (!res.ok) throw new RestError(res.status, body?.message ?? `GitHub request failed (${res.status})`, headers)
    if (keep && headers.etag) cache.set(path, { etag: headers.etag, body })
    return body as T
  }

  const list = (repo: string, state: 'all' | 'open', size: number, page: number) =>
    `/repos/${repo}/pulls?state=${state}&sort=updated&direction=desc&per_page=${size}&page=${page}`

  return {
    async prPage(repo: string, openOnly: boolean, page: number): Promise<{ prs: PullRequest[]; next: number | null }> {
      const prs = await get<RestPr[]>(list(repo, openOnly ? 'open' : 'all', PAGE, page))
      return {
        prs: prs.map((p) => ({
          repo, number: p.number, title: p.title, url: p.html_url, author: p.user?.login ?? 'ghost', isDraft: p.draft,
          createdAt: Date.parse(p.created_at), updatedAt: Date.parse(p.updated_at), mergedAt: time(p.merged_at), closedAt: time(p.closed_at),
        })),
        next: prs.length === PAGE ? page + 1 : null,
      }
    },
    async lastUpdates(repos: string[]): Promise<Map<string, number | null>> {
      const found = new Map<string, number | null>()
      const waiting = [...repos]
      const worker = async () => {
        for (let repo = waiting.shift(); repo !== undefined; repo = waiting.shift()) {
          try {
            const [newest] = await get<RestPr[]>(list(repo, 'all', 1, 1), true)
            found.set(repo, newest ? Date.parse(newest.updated_at) : null)
          } catch (e) {
            // A repo that GitHub refuses is not in the map. All other errors stop the check.
            if (!(e instanceof RestError) || ![404, 451].includes(e.status)) {
              waiting.length = 0
              throw e
            }
          }
        }
      }
      await Promise.all(Array.from({ length: PARALLEL }, worker))
      return found
    },
    canonicalName: async (repo: string) => (await get<RestRepo>(`/repos/${repo}`)).full_name,
    async availableRepos(): Promise<AvailableRepo[]> {
      const found: AvailableRepo[] = []
      for (let page = 1; ; page++) {
        const repos = await get<RestRepo[]>(`/user/repos?affiliation=owner,collaborator,organization_member&sort=pushed&per_page=${PAGE}&page=${page}`)
        found.push(...repos.filter((r) => !r.archived).map((r) => ({
          name: r.full_name, isPrivate: r.private, isFork: r.fork, pushedAt: r.pushed_at, open: null, topics: r.topics,
        })))
        if (repos.length < PAGE) return found
      }
    },
  }
}
