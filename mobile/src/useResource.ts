import { useCallback, useEffect, useRef, useState } from "react";

export function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export type Resource<T> = {
  data: T;
  loading: boolean;
  error: string | null;
  refresh: () => Promise<void>;
};

function quickRecordDiffers(a: Record<string, unknown>, b: Record<string, unknown>): boolean {
  if (a.id !== b.id) return true;
  if (a.updated_at !== b.updated_at) return true;
  if (a.state !== b.state) return true;
  if (a.phase !== b.phase) return true;
  return false;
}

function isSameSnapshot<T>(a: T, b: T): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b)) return false;
    if (a.length !== b.length) return false;
    if (a.length === 0) return true;
    const firstA = a[0];
    const firstB = b[0];
    if (firstA && firstB && typeof firstA === "object" && typeof firstB === "object") {
      if (quickRecordDiffers(firstA as Record<string, unknown>, firstB as Record<string, unknown>)) {
        return false;
      }
    } else if (!Object.is(firstA, firstB)) {
      return false;
    }
    if (a.length > 1) {
      const lastA = a[a.length - 1];
      const lastB = b[b.length - 1];
      if (lastA && lastB && typeof lastA === "object" && typeof lastB === "object") {
        if (quickRecordDiffers(lastA as Record<string, unknown>, lastB as Record<string, unknown>)) {
          return false;
        }
      } else if (!Object.is(lastA, lastB)) {
        return false;
      }
    }
    return JSON.stringify(a) === JSON.stringify(b);
  }
  const recA = a as Record<string, unknown>;
  const recB = b as Record<string, unknown>;
  if (quickRecordDiffers(recA, recB)) return false;
  const keysA = Object.keys(recA);
  const keysB = Object.keys(recB);
  if (keysA.length !== keysB.length) return false;
  let allShallowPrimitives = true;
  for (let i = 0; i < keysA.length; i += 1) {
    const k = keysA[i]!;
    if (!Object.prototype.hasOwnProperty.call(recB, k)) return false;
    const va = recA[k];
    const vb = recB[k];
    if (typeof va === "object" && va !== null) {
      allShallowPrimitives = false;
      break;
    }
    if (!Object.is(va, vb)) return false;
  }
  if (allShallowPrimitives) return true;
  return JSON.stringify(a) === JSON.stringify(b);
}

// Keep a successful snapshot during refresh. Only the latest request can publish.
export function useResource<T>(load: () => Promise<T>, initial: T): Resource<T> {
  const [data, setData] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const generation = useRef(0);

  const refresh = useCallback(async () => {
    const id = ++generation.current;
    try {
      const next = await load();
      if (id !== generation.current) return;
      // A list that came back the same is the same list, so a quiet poll redraws nothing.
      setData((old) => (isSameSnapshot(old, next) ? old : next));
      setError(null);
    } catch (err) {
      if (id === generation.current) setError(messageOf(err));
    } finally {
      if (id === generation.current) setLoading(false);
    }
  }, [load]);

  useEffect(() => {
    void refresh();
    return () => { generation.current++; };
  }, [refresh]);
  return { data, loading, error, refresh };
}
