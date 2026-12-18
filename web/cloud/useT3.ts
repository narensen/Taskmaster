import { useEffect, useState } from "react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";

type State = "checking" | "connected" | "disconnected" | "unknown" | "offline";

export function useT3(client: TaskmasterClient, online: boolean, signingIn: boolean, revision: number) {
  const [state, setState] = useState<State>("checking");
  useEffect(() => {
    if (!online || signingIn) return;
    let alive = true, busy = false, failures = 0;
    let timer: ReturnType<typeof setTimeout>;
    // One visible workspace × one outstanding probe. Back off on relay errors.
    async function check() {
      clearTimeout(timer);
      if (!alive || busy || document.hidden) return;
      busy = true;
      let delay = 30000;
      try {
        const t3 = await client.getT3CodeStatus();
        if (!alive) return;
        const connected = t3.mcp_reachable && !t3.connection_error && !!t3.discovered_tools?.length;
        setState(connected ? "connected" : "disconnected");
        failures = 0;
        delay = connected ? 45000 : 20000;
      } catch {
        if (alive) setState("unknown");
        delay = Math.min(120000, 15000 * 2 ** Math.min(failures++, 3));
      } finally {
        busy = false;
        if (alive && !document.hidden) timer = setTimeout(check, delay);
      }
    }
    const resume = () => { clearTimeout(timer); if (!document.hidden) { setState("checking"); void check(); } };
    document.addEventListener("visibilitychange", resume);
    window.addEventListener("online", resume);
    resume();
    return () => {
      alive = false;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", resume);
      window.removeEventListener("online", resume);
    };
  }, [client, online, signingIn, revision]);
  return online ? state : "offline";
}
