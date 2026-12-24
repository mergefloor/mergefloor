/** Requests to GitHub as the app, as an installation, or as a person who signed in. */
import { importPKCS8, SignJWT } from 'jose'
import type { Env } from './env.ts'

const API = 'https://api.github.com'
const PAGE = 100
/** Each `GitHubError` starts like this. */
export const GITHUB_ERROR = /^GitHub answered/

export class GitHubError extends Error {
  status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

export async function github<T>(path: string, token: string, init: RequestInit = {}): Promise<T> {
  const res = await fetch(API + path, {
    ...init,
    headers: { authorization: `Bearer ${token}`, accept: 'application/vnd.github+json', 'user-agent': 'mergefloor' },
    signal: AbortSignal.timeout(20_000),
  })
  if (!res.ok) {
    // GitHub also answers 403 for a rate limit. That does not mean that a person has no access.
    const isLimit = res.status === 429 || (res.status === 403 && (res.headers.get('x-ratelimit-remaining') === '0' || res.headers.has('retry-after')))
    throw new GitHubError(isLimit ? 429 : res.status, `GitHub answered ${res.status} for ${path.split('?')[0]}`)
  }
  return res.json<T>()
}

/** Reads all pages of a list, up to `mostPages`. */
async function allPages<T>(path: string, field: string, token: string, mostPages: number): Promise<T[]> {
  const found: T[] = []
  for (let page = 1; page <= mostPages; page++) {
    const answer = await github<Record<string, T[]>>(`${path}?per_page=${PAGE}&page=${page}`, token)
    found.push(...answer[field])
    if (answer[field].length < PAGE) break
  }
  return found
}

export interface Installation { id: number; account: string }
export interface InstalledRepo { full_name: string; topics?: string[]; archived: boolean }
const MOST_REPO_PAGES = 15

/** A token for one installation. GitHub ends it after one hour. */
export async function installationToken(env: Env, installation: number): Promise<{ token: string; expiresAt: number }> {
  const key = await importPKCS8(env.APP_PRIVATE_KEY, 'RS256')
  const now = Math.floor(Date.now() / 1000)
  const jwt = await new SignJWT().setProtectedHeader({ alg: 'RS256' }).setIssuer(env.APP_ID).setIssuedAt(now - 60).setExpirationTime(now + 300).sign(key)
  const answer = await github<{ token: string; expires_at: string }>(`/app/installations/${installation}/access_tokens`, jwt, { method: 'POST' })
  return { token: answer.token, expiresAt: Date.parse(answer.expires_at) }
}

export const installedRepos = (token: string) => allPages<InstalledRepo>('/installation/repositories', 'repositories', token, MOST_REPO_PAGES)

/** The installations that this person can see. */
export async function installationsOf(userToken: string): Promise<Installation[]> {
  const found = await allPages<{ id: number; account: { login: string } }>('/user/installations', 'installations', userToken, 3)
  return found.map((i) => ({ id: i.id, account: i.account.login }))
}

/** The repos of an installation that this person can see. GitHub refuses the request when there is no access. */
export async function reposOf(userToken: string, installation: number): Promise<string[]> {
  const found = await allPages<InstalledRepo>(`/user/installations/${installation}/repositories`, 'repositories', userToken, MOST_REPO_PAGES)
  return found.map((r) => r.full_name)
}

/** Ends the token of a person at GitHub. A failure does not stop the sign-out, because the token ends by itself after 8 hours. */
export async function endToken(env: Env, token: string): Promise<void> {
  await fetch(`${API}/applications/${env.APP_CLIENT_ID}/token`, {
    method: 'DELETE',
    headers: { authorization: `Basic ${btoa(`${env.APP_CLIENT_ID}:${env.APP_CLIENT_SECRET}`)}`, accept: 'application/vnd.github+json', 'user-agent': 'mergefloor' },
    body: JSON.stringify({ access_token: token }),
    signal: AbortSignal.timeout(5000),
  }).catch(() => undefined)
}

/** Exchanges the code from the sign-in for a token of the person. Null when GitHub refuses the code. */
export async function userToken(env: Env, code: string, redirect: string, verifier: string): Promise<string | null> {
  const res = await fetch('https://github.com/login/oauth/access_token', {
    method: 'POST',
    headers: { accept: 'application/json', 'content-type': 'application/json', 'user-agent': 'mergefloor' },
    body: JSON.stringify({ client_id: env.APP_CLIENT_ID, client_secret: env.APP_CLIENT_SECRET, code, redirect_uri: redirect, code_verifier: verifier }),
    signal: AbortSignal.timeout(20_000),
  })
  if (!res.ok) throw new GitHubError(res.status, `GitHub answered ${res.status} for the sign-in`)
  const answer = await res.json<{ access_token?: string }>()
  return answer.access_token ?? null
}
