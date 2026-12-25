import { useSyncExternalStore } from "react";
import { crossesAppBoundary } from "../routes";
import { DEFAULT_BOT_ID } from "./selectors";

export type NextLocation =
  | { view: "room"; botId: string | null; sessionId: string | null; pageId: string | null }
  | { view: "needs" }
  | { view: "promises"; focusRoutineId: string | null }
  | { view: "settings"; section: string | null };

const listeners = new Set<() => void>();

function notify() {
  for (const l of listeners) l();
}

let cachedHref = "";
let cachedLoc: NextLocation = { view: "room", botId: null, sessionId: null, pageId: null };

function parseLocation(): NextLocation {
  const href = window.location.pathname + window.location.search;
  if (href === cachedHref) return cachedLoc;
  cachedHref = href;
  const path = window.location.pathname.replace(/\/+$/, "") || "/";
  const params = new URLSearchParams(window.location.search);

  if (path === "/needs") {
    cachedLoc = { view: "needs" };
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
      sessionId: params.get("session"),
      pageId: params.get("page"),
    };
  } else {
    // `/` and legacy `/?bot=<id>`
    const qBot = params.get("bot")?.trim() || null;
    cachedLoc = {
      view: "room",
      botId: qBot,
      sessionId: params.get("session"),
      pageId: params.get("page"),
    };
  }
  return cachedLoc;
}

if (typeof window !== "undefined") {
  window.addEventListener("popstate", notify);
}

export function go(to: string, replace = false) {
  if (crossesAppBoundary(window.location.pathname, to)) {
    if (replace) window.location.replace(to);
    else window.location.assign(to);
    return;
  }
  const current = window.location.pathname + window.location.search;
  if (to === current) return;
  if (replace) window.history.replaceState(null, "", to);
  else window.history.pushState(null, "", to);
  notify();
}

function subscribeLocation(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function useNextLocation(): NextLocation {
  return useSyncExternalStore(subscribeLocation, parseLocation);
}
