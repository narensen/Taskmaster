// The list of computer runs, asked for once when several screens want it together.

import { api } from "./api";

type SessionsResponse = Awaited<ReturnType<typeof api.computerSessions>>;
let sessionsInFlight: Promise<SessionsResponse> | null = null;
let sessionsCached: { at: number; data: SessionsResponse } | null = null;

/** A changed handoff invalidates earlier snapshots, including any pending read. */
export function invalidateComputerSessions() {
  sessionsCached = null;
  sessionsInFlight = null;
}

/** Coalesce simultaneous `/api/computer/sessions` fetches across sidebar and handoff polling. */
export function fetchComputerSessions(force = false): Promise<SessionsResponse> {
  const now = Date.now();
  if (!force && sessionsCached && now - sessionsCached.at < 1500) {
    return Promise.resolve(sessionsCached.data);
  }
  if (!force && sessionsInFlight) {
    return sessionsInFlight;
  }
  const req = api
    .computerSessions()
    .then((res) => {
      if (sessionsInFlight === req) sessionsCached = { at: Date.now(), data: res };
      return res;
    })
    .finally(() => {
      if (sessionsInFlight === req) sessionsInFlight = null;
    });
  sessionsInFlight = req;
  return req;
}
