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
      setData((old) => JSON.stringify(old) === JSON.stringify(next) ? old : next);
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
