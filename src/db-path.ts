import { existsSync } from 'node:fs'
import { join } from 'node:path'

/**
 * The default database file. Before version 0.10.0 the app was named repo-pace, and its file sits in the old folder.
 * Use that file until the Mac installer or the user moves it, so an update with `git pull` keeps the tracked repos.
 */
export function defaultDbPath(home: string): string {
  const current = join(home, '.local/share/mergefloor/mergefloor.db')
  const legacy = join(home, '.local/share/repo-pace/repo-pace.db')
  return !existsSync(current) && existsSync(legacy) ? legacy : current
}
