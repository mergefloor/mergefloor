/** What more than one file of the page uses. */

export const $ = (id) => document.getElementById(id)
export const HOUR = 3_600_000
export const DAY = 24 * HOUR

/** The hosted version has a sign-in, and asks for new data instead of a stream. */
export const isHosted = document.documentElement.dataset.mode === 'hosted'

/** Makes an element. Text goes through textContent, because PR titles are untrusted. */
export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag)
  for (const [k, v] of Object.entries(props)) {
    if (k in node) node[k] = v
    else node.setAttribute(k, v)
  }
  node.append(...children.filter((c) => c !== null && c !== undefined))
  return node
}

export function duration(ms) {
  if (ms === null) return '–'
  if (ms < HOUR) return `${Math.max(1, Math.round(ms / 60_000))} min`
  if (ms < 2 * DAY) return `${(ms / HOUR).toFixed(1)} h`
  return `${(ms / DAY).toFixed(1)} d`
}

export async function api(path, options) {
  const res = await fetch(path, options)
  const body = res.headers.get('content-type')?.includes('json') ? await res.json() : null
  if (res.status === 401 && isHosted) location.reload()
  if (!res.ok) throw new Error(body?.error ?? `Request failed (${res.status})`)
  return body
}

export const STATIONS = {
  work: { label: 'In work', hint: 'Draft PRs', does: 'are drafts' },
  ci: { label: 'CI', hint: 'Checks run now', does: 'wait for CI to finish' },
  review: { label: 'Review', hint: 'A review is required', does: 'wait for a review' },
  ready: { label: 'Ready to merge', hint: 'No check, review or conflict blocks the merge', does: 'are ready, and wait for a merge' },
  conflict: { label: 'Conflicts', hint: 'The branch needs a rebase', does: 'have conflicts, and need a rebase' },
  ciFailed: { label: 'CI failed', hint: 'A check is red', does: 'have failed checks' },
  changes: { label: 'Changes requested', hint: 'The review asks for changes', does: 'need the changes from a review' },
  unknown: { label: 'Not inspected', hint: 'The next inspection finds the station', does: 'wait for an inspection' },
}
