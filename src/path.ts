/**
 * Reads one part of an answer, for example `lead.current.p95` or `repos[my-org/web].current`.
 * Brackets hold a position in a list, or the `name` of an item. Undefined means that nothing is there.
 */
export function readPath(value: unknown, path: string): unknown {
  let found = value
  for (const [, inBrackets, key] of path.matchAll(/\[([^\]]*)\]|([^.[\]]+)/g)) {
    if (typeof found !== 'object' || found === null) return undefined
    if (inBrackets !== undefined && Array.isArray(found)) {
      found = found.find((item) => item?.name === inBrackets) ?? (/^\d+$/.test(inBrackets) ? found[Number(inBrackets)] : undefined)
    } else {
      const name = inBrackets ?? key
      found = Object.hasOwn(found, name) ? (found as Record<string, unknown>)[name] : undefined
    }
  }
  return found
}
