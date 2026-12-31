import { useSyncExternalStore } from "react";
import { crossesAppBoundary } from "../routes";
import { DEFAULT_BOT_ID } from "./selectors";

export type NextLocation =
  | { view: "room"; botId: string | null; sessionId: string | null; pageId: string | null; focusSeq: number }
  | { view: "needs" }
  | { view: "history" }
  /** `/code` is the list, `/code/new` an empty thread. */
  | { view: "code"; threadId: string | null; fresh: boolean }
  | { view: "promises"; focusRoutineId: string | null }
  | { view: "settings"; section: string | null };

const listeners = new Set<() => void>();

function notify() {
  for (const l of listeners) l();
}

let cachedHref = "";
let focusSeqCounter = 0;
let cachedFocusSeq = 0;
let cachedLoc: NextLocation = { view: "room", botId: null, sessionId: null, pageId: null, focusSeq: 0 };

function parseLocation(): NextLocation {
  const href = window.location.pathname + window.location.search;
  if (href === cachedHref && cachedFocusSeq === focusSeqCounter) return cachedLoc;
  cachedHref = href;
  cachedFocusSeq = focusSeqCounter;
  const path = window.location.pathname.replace(/\/+$/, "") || "/";
  const params = new URLSearchParams(window.location.search);
  const turnOrSession = params.get("turn")?.trim() || params.get("session")?.trim() || null;

  if (path === "/needs") {
    cachedLoc = { view: "needs" };
  } else if (path === "/history") {
    cachedLoc = { view: "history" };
  } else if (path === "/code" || path.startsWith("/code/")) {
    const id = decodeURIComponent(path.slice("/code/".length));
    cachedLoc = { view: "code", threadId: id && id !== "new" ? id : null, fresh: id === "new" };
  } else if (path === "/promises") {
    cachedLoc = { view: "promises", focusRoutineId: params.get("id") };
  } else if (path === "/settings") {
    cachedLoc = { view: "settings", section: null };
  } else if (path.startsWith("/settings/")) {
    cachedLoc = { view: "settings", section: decodeURIComponent(path.slice("/settings/".length)) };
  } else if (path.startsWith("/bot/")) {
    const id = decodeURIComponent(path.slice("/bot/".length));
    cachedLoc = {
      view: "room",
      botId: id || DEFAULT_BOT_ID,
      sessionId: turnOrSession,
      pageId: params.get("page"),
      focusSeq: focusSeqCounter,
    };
  } else {
    // `/` and `/?bot=<id>&turn=<session_id>`
    const qBot = params.get("bot")?.trim() || null;
    cachedLoc = {
      view: "room",
      botId: qBot,
      sessionId: turnOrSession,
      pageId: params.get("page"),
      focusSeq: focusSeqCounter,
    };
  }
  return cachedLoc;
}

if (typeof window !== "undefined") {
  window.addEventListener("popstate", () => {
    focusSeqCounter += 1;
    notify();
  });
}

export function go(to: string, replace = false) {
  if (crossesAppBoundary(window.location.pathname, to)) {
    if (replace) window.location.replace(to);
    else window.location.assign(to);
    return;
  }
  const current = window.location.pathname + window.location.search;
  const hasTurnParam = /[?&](?:turn|session)=/.test(to);
  if (to === current) {
    if (hasTurnParam) {
      focusSeqCounter += 1;
      notify();
    }
    return;
  }
  if (replace) window.history.replaceState(null, "", to);
  else window.history.pushState(null, "", to);
  if (!replace && hasTurnParam) focusSeqCounter += 1;
  notify();
}

function subscribeLocation(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function useNextLocation(): NextLocation {
  return useSyncExternalStore(subscribeLocation, parseLocation);
}
