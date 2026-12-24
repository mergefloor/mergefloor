import { execFile } from 'node:child_process'
import { promisify } from 'node:util'

/** Reads the token from the gh CLI for each call, so a new `gh auth login` needs no restart. */
export async function ghToken(): Promise<string> {
  if (process.env.GITHUB_TOKEN) return process.env.GITHUB_TOKEN
  const { stdout } = await promisify(execFile)('gh', ['auth', 'token'])
  return stdout.trim()
}
