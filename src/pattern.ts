/** `owner/name`, where the name can contain `*`. The owner cannot, so a pattern never tracks all owners. */
export const TRACKABLE = /^[\w.-]+\/[\w.*-]+$/

export const isPattern = (text: string) => text.includes('*')

function glob(pattern: string): RegExp {
  const parts = pattern.split(/\*+/).map((s) => s.replace(/[\\^$.|?+()[\]{}]/g, '\\$&'))
  return new RegExp(`^${parts.join('[^/]*')}$`, 'i')
}

/**
 * Makes a test from a comma-separated filter. A repo passes when one part matches:
 * `my-org/*` is a pattern, `owner/repo` is an exact name, `web` is a part of a name,
 * and `area:Coding` is all repos of an area.
 */
export function repoFilter(filter: string, areaOf?: (repo: string) => string): (repo: string) => boolean {
  const tests = filter.split(',').map((s) => s.trim()).filter(Boolean).map((part) => {
    if (areaOf && /^area:/i.test(part)) {
      const area = part.slice(5).trim().toLowerCase()
      return (repo: string) => areaOf(repo).toLowerCase() === area
    }
    if (isPattern(part) || part.includes('/')) {
      const re = glob(part)
      return (repo: string) => re.test(repo)
    }
    return (repo: string) => repo.toLowerCase().includes(part.toLowerCase())
  })
  return (repo) => tests.length === 0 || tests.some((t) => t(repo))
}
