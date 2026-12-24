import type { Account } from './account.ts'

export interface Env {
  ASSETS: Fetcher
  ACCOUNTS: DurableObjectNamespace<Account>
  APP_ID: string
  APP_SLUG: string
  APP_CLIENT_ID: string
  /** Secrets. */
  APP_CLIENT_SECRET: string
  APP_PRIVATE_KEY: string
  APP_WEBHOOK_SECRET: string
  SESSION_SECRET: string
  /** The GitHub accounts that can use the service, with commas between them. `*` opens it to everyone. */
  ALLOWED_ACCOUNTS: string
  /** The tests set a short time here. */
  WEBHOOK_WAIT_MS?: string
}

export function isAllowed(env: Env, account: string): boolean {
  const allowed = env.ALLOWED_ACCOUNTS.split(',').map((a) => a.trim().toLowerCase())
  return allowed.includes('*') || allowed.includes(account.toLowerCase())
}
