/**
 * Keeps the previous object for list rows whose refreshed copy is structurally
 * identical.
 *
 * A refetched list page or account tree parses into brand-new objects. Every
 * row's memoized card compares its `email` (and its `account`) by identity, so a
 * refetch that changed nothing still re-renders every visible row. Reusing the
 * old object when nothing changed lets those rows bail out.
 */
function sameValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false
    for (let index = 0; index < a.length; index += 1) {
      if (!sameValue(a[index], b[index])) return false
    }
    return true
  }
  const keysA = Object.keys(a)
  const keysB = Object.keys(b)
  if (keysA.length !== keysB.length) return false
  for (const key of keysA) {
    if (!Object.hasOwn(b, key)) return false
    if (!sameValue((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key])) return false
  }
  return true
}

/** Structural equality for plain JSON rows such as `EmailSummary` and `Account`. */
export function sameJsonValue(a: unknown, b: unknown): boolean {
  return sameValue(a, b)
}

/**
 * Maps `next` to the previous objects for ids whose content did not change.
 * Returns a fresh array (cheap) even when every row is reused.
 */
export function reuseUnchanged<T extends { id: string }>(
  previous: readonly T[],
  next: readonly T[],
): T[] {
  if (previous.length === 0) return [...next]
  const before = new Map(previous.map((item) => [item.id, item]))
  const result = new Array<T>(next.length)
  for (let index = 0; index < next.length; index += 1) {
    const item = next[index]!
    const old = before.get(item.id)
    result[index] = old !== undefined && old !== item && sameValue(old, item) ? old : item
  }
  return result
}
