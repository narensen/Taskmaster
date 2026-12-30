import { useCallback, useRef, useSyncExternalStore } from "react";
import { NextStore } from "./actions";
import type { StoreState, StreamSlice } from "./types";

export const store = new NextStore();

export function useStore<T>(selector: (state: StoreState) => T): T {
  const selectorRef = useRef(selector);
  selectorRef.current = selector;
  const getSnapshot = useCallback(() => selectorRef.current(store.getState()), []);
  return useSyncExternalStore(store.subscribe, getSnapshot);
}

/** Subscribe only to fast-streaming deltas for a single session so other turns never re-render. */
export function useSessionStream(sessionId: string): StreamSlice {
  const subscribe = useCallback((cb: () => void) => store.subscribeStream(sessionId, cb), [sessionId]);
  const getSnapshot = useCallback(() => store.getStream(sessionId), [sessionId]);
  return useSyncExternalStore(subscribe, getSnapshot);
}

/** Subscribe only to streamed reply text so thought deltas never re-render the markdown body. */
export function useSessionStreamText(sessionId: string): string {
  const subscribe = useCallback((cb: () => void) => store.subscribeStream(sessionId, cb), [sessionId]);
  const getSnapshot = useCallback(() => store.getStream(sessionId).text, [sessionId]);
  return useSyncExternalStore(subscribe, getSnapshot);
}

/** Subscribe only to streamed thought text so reply text deltas never re-render the thought cloud. */
export function useSessionStreamThought(sessionId: string): string {
  const subscribe = useCallback((cb: () => void) => store.subscribeStream(sessionId, cb), [sessionId]);
  const getSnapshot = useCallback(() => store.getStream(sessionId).thought, [sessionId]);
  return useSyncExternalStore(subscribe, getSnapshot);
}
