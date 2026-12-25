import { useCallback, useSyncExternalStore } from "react";
import { NextStore } from "./actions";
import type { StoreState, StreamSlice } from "./types";

export const store = new NextStore();

export function useStore<T>(selector: (state: StoreState) => T): T {
  return useSyncExternalStore(store.subscribe, () => selector(store.getState()));
}

/** Subscribe only to fast-streaming deltas for a single session so other turns never re-render. */
export function useSessionStream(sessionId: string): StreamSlice {
  const subscribe = useCallback((cb: () => void) => store.subscribeStream(sessionId, cb), [sessionId]);
  const getSnapshot = useCallback(() => store.getStream(sessionId), [sessionId]);
  return useSyncExternalStore(subscribe, getSnapshot);
}
