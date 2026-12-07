import { useEffect, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { api, type ShareMeta } from "../api";
import { Problem, Spinner } from "../ui";

/** Public read-only trajectory viewer (`/share/:id?sig=...`). Requires no daemon login. */
export function SharedRun({ id }: { id: string }) {
  const [meta, setMeta] = useState<ShareMeta | null>(null);
  const [bundle, setBundle] = useState<Record<string, unknown> | null>(null);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    const sig = new URLSearchParams(window.location.search).get("sig") ?? "";
    if (!sig) {
      setError(new Error("Missing share signature (?sig=...)."));
      return;
    }
    let alive = true;
    api
      .readPublicShare(id, sig)
      .then((res) => {
        if (!alive) return;
        setMeta(res.meta);
        setBundle(res.bundle);
      })
      .catch((err) => {
        if (alive) setError(err);
      });
    return () => {
      alive = false;
    };
  }, [id]);

  const run = (bundle?.run ?? null) as Record<string, unknown> | null;
  const econ = (bundle?.cache_economics ?? null) as Record<string, unknown> | null;
  const events = Array.isArray(bundle?.events) ? (bundle.events as Record<string, unknown>[]) : [];
  const changes = Array.isArray(bundle?.changes) ? (bundle.changes as Record<string, unknown>[]) : [];

  return (
    <main className="shared-run-page" data-testid="shared-run-page">
      <div className="shared-run-inner">
        <header className="shared-run-head">
          <div className="row gap">
            <ShieldCheck size={16} aria-hidden />
            <span className="mono small muted">Taskmaster Shared Trajectory · Redacted Read-Only</span>
          </div>
          <h1>{meta?.title ?? `Shared Run ${id}`}</h1>
          {meta && (
            <p className="muted small mono">
              Run {meta.run_id} · Shared {meta.created_at} · Expires {meta.expires_at}
            </p>
          )}
        </header>

        {!meta && !error && <Spinner label="Verifying signed trajectory" />}
        <Problem error={error} />

        {bundle && (
          <div className="stack">
            <section className="shared-run-card">
              <h2>Summary</h2>
              <div className="row gap wrap mono small">
                <span>Phase: <strong>{String(run?.phase ?? "—")}</strong></span>
                <span>Events: <strong>{events.length}</strong></span>
                <span>Changes: <strong>{changes.length}</strong></span>
                {econ && typeof econ.total_cost_usd === "number" && (
                  <span>Cost: <strong>${econ.total_cost_usd.toFixed(4)}</strong></span>
                )}
              </div>
              {typeof run?.prompt === "string" && run.prompt && (
                <pre className="shared-run-pre">{run.prompt}</pre>
              )}
            </section>

            {changes.length > 0 && (
              <section className="shared-run-card">
                <h2>Changes ({changes.length})</h2>
                <ul className="plain-list mono small">
                  {changes.slice(0, 40).map((c, idx) => (
                    <li key={idx}>
                      {String(c.kind ?? "change")} · {String(c.path ?? c.page ?? "")}
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>
        )}
      </div>
    </main>
  );
}
