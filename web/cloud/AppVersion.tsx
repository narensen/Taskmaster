import { useEffect, useState } from "react";
import { rpc } from "./embedded";
import { touch } from "./feel";
import type { UpdateState } from "../../mobile/src/updateLogic";

const mb = (bytes = 0) => Math.round(bytes / 1_000_000);

/** The app's version, and how a new one from the computer is coming along. */
export function AppVersion({ computer }: { computer: string }) {
  const [now, setNow] = useState<UpdateState | null>(null);
  const [lost, setLost] = useState(false);
  const moving = now?.phase === "checking" || now?.phase === "fetching" || now?.phase === "installing";
  async function ask(what: "updateState" | "checkUpdate" | "installUpdate") {
    try {
      setNow(await rpc<UpdateState | null>(what));
      setLost(false);
    } catch {
      setLost(true);
    }
  }
  useEffect(() => { void ask("updateState"); }, []);
  // Twice a second, only while something moves and this sheet is open.
  useEffect(() => {
    if (!moving) return;
    const timer = setInterval(() => void ask("updateState"), 500);
    return () => clearInterval(timer);
  }, [moving]);
  if (!now) return null;
  const part = now.phase === "fetching" && now.size ? Math.min(1, (now.got ?? 0) / now.size) : 0;
  const says = lost ? "Couldn’t ask. Try again."
    : now.phase === "checking" ? "Asking " + computer + "…"
    : now.phase === "fetching" ? `Getting ${now.next}: ${mb(now.got)} of ${mb(now.size)} MB`
    : now.phase === "ready" ? now.next + " is here. The app closes, then you open it again."
    : now.phase === "installing" ? "Installing. The app closes when it’s done."
    : now.phase === "latest" ? "This is the newest version"
    : now.phase === "failed" ? now.problem
    : "New versions come from " + computer;
  return (
    <div className="ph-version">
      <button type="button" className="ph-item" disabled={moving} aria-label={now.phase === "ready" ? "Install " + now.next : "Check for updates"}
        onClick={() => { touch("tick"); void ask(now.phase === "ready" ? "installUpdate" : "checkUpdate"); }}>
        <span>Taskmaster {now.version}<small role="status">{says}</small></span>
        <b data-ready={now.phase === "ready" || undefined}>{now.phase === "ready" ? "Install" : now.phase === "failed" ? "Try again" : "Check"}</b>
      </button>
      {now.phase === "fetching" && <i className="ph-fetch" aria-hidden><i style={{ transform: `scaleX(${part})` }} /></i>}
    </div>
  );
}
