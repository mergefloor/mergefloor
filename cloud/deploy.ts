/** Deploys the Worker. The secrets come from the environment, and go to wrangler in a file that only this user can read. */
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const NAMES = ['APP_CLIENT_SECRET', 'APP_PRIVATE_KEY', 'APP_WEBHOOK_SECRET', 'SESSION_SECRET', 'ALLOWED_ACCOUNTS']
const missing = NAMES.filter((name) => !process.env[name])
if (missing.length) throw new Error(`Set these secrets first: ${missing.join(', ')}`)

const folder = mkdtempSync(join(tmpdir(), 'mergefloor-'))
const file = join(folder, 'secrets.json')
const root = join(import.meta.dirname, '..')
const wrangler = (...args: string[]) => execFileSync(join(root, 'node_modules/.bin/wrangler'), args, { cwd: root, stdio: 'inherit' })
try {
  writeFileSync(file, JSON.stringify(Object.fromEntries(NAMES.map((name) => [name, process.env[name]]))), { mode: 0o600 })
  wrangler('deploy')
  wrangler('secret', 'bulk', file)
} finally {
  rmSync(folder, { recursive: true, force: true })
}
