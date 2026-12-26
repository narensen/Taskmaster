/** Deep structural equality for JSON-shaped store records; undefined keys match missing keys. */
export function deepEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!deepEqual(a[i], b[i])) return false;
    }
    return true;
  }
  if (Array.isArray(b)) return false;
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  let countA = 0;
  for (const k in ao) {
    if (!Object.hasOwn(ao, k) || ao[k] === undefined) continue;
    countA++;
    if (!deepEqual(ao[k], bo[k])) return false;
  }
  let countB = 0;
  for (const k in bo) {
    if (Object.hasOwn(bo, k) && bo[k] !== undefined) countB++;
  }
  return countA === countB;
}

/**
 * Reuse unchanged keyed entries and keep the previous array reference when nothing changed.
 * Frequency x cardinality: background polls (6/min) or room refreshes x list length (<= a few hundred).
 */
export function reconcileByKey<T>(
  prev: T[],
  next: T[],
  keyOf: (item: T) => string,
  equal: (a: T, b: T) => boolean = deepEqual,
): T[] {
  if (prev === next) return prev;
  if (prev.length === 0 && next.length === 0) return prev;
  if (prev.length === 0) return next;
  const prevByKey = new Map<string, T>();
  for (let i = 0; i < prev.length; i++) {
    const item = prev[i]!;
    prevByKey.set(keyOf(item), item);
  }
  const out: T[] = [];
  let changed = prev.length !== next.length;
  for (let i = 0; i < next.length; i++) {
    const item = next[i]!;
    const existing = prevByKey.get(keyOf(item));
    const chosen = existing !== undefined && equal(existing, item) ? existing : item;
    out.push(chosen);
    if (!changed && chosen !== prev[i]) changed = true;
  }
  return changed ? out : prev;
}

/** Reuse unchanged positional entries and keep the previous array reference when nothing changed. */
export function reconcileList<T>(
  prev: T[],
  next: T[],
  equal: (a: T, b: T) => boolean = deepEqual,
): T[] {
  if (prev === next) return prev;
  if (prev.length === 0 && next.length === 0) return prev;
  if (prev.length === 0) return next;
  const out: T[] = [];
  let changed = prev.length !== next.length;
  for (let i = 0; i < next.length; i++) {
    const item = next[i]!;
    const existing = prev[i];
    const chosen = existing !== undefined && equal(existing, item) ? existing : item;
    out.push(chosen);
    if (!changed && chosen !== existing) changed = true;
  }
  return changed ? out : prev;
}

/** True when two arrays hold the exact same item references in the same order. */
export function sameRefList<T>(a: readonly T[] | undefined, b: readonly T[]): boolean {
  if (!a || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}
