import type { TaskmasterClient } from "../../mobile/src/transport/client";

const key = "taskmaster.t3.pending";

export async function startLogin(client: TaskmasterClient, machine: string) {
  const { authorize_url } = await client.startT3Login(location.origin);
  const url = new URL(authorize_url);
  const state = url.searchParams.get("state");
  if (url.protocol !== "https:" || url.username || url.password || url.pathname !== "/oauth/mcp/authorize" ||
      !state || url.searchParams.get("redirect_uri") !== location.origin + "/" ||
      url.searchParams.get("resource") !== url.origin + "/mcp") {
    throw new Error("Check the T3 Connect URL on your computer.");
  }
  sessionStorage.setItem(key, JSON.stringify({ machine, state, issuer: url.origin, expires: Date.now() + 600000 }));
  location.assign(url.href);
}

// Consume the callback before rendering. Keep its single-use code out of browser storage.
export function readLogin(machine?: string) {
  const query = new URLSearchParams(location.search);
  if (!query.has("code") && !query.has("error")) return;
  history.replaceState(null, "", location.pathname);
  const raw = sessionStorage.getItem(key);
  const pending = raw && JSON.parse(raw);
  const code = query.get("code");
  const state = query.get("state");
  const iss = query.get("iss");
  if (!machine || !pending || !state || pending.machine !== machine || pending.state !== state ||
      pending.expires <= Date.now() || (iss !== null && iss !== pending.issuer)) {
    return { error: "Sign-in expired or belongs to another phone. Start again." };
  }
  sessionStorage.removeItem(key);
  if (!code || query.has("error")) return { error: "T3 sign-in cancelled. Access is unchanged." };
  return { reply: { code, state, iss } };
}
