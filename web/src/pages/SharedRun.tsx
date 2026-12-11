import { useEffect, useState } from "react";
import { MessageSquare, ShieldCheck } from "lucide-react";
import { api, type ShareCommentView, type ShareMeta } from "../api";
import { Problem, Spinner } from "../ui";

/** Public trajectory viewer (`/share/:id?sig=...`). Requires no daemon login. */
export function SharedRun({ id }: { id: string }) {
  const [meta, setMeta] = useState<ShareMeta | null>(null);
  const [bundle, setBundle] = useState<Record<string, unknown> | null>(null);
  const [comments, setComments] = useState<ShareCommentView[]>([]);
  const [author, setAuthor] = useState("");
  const [text, setText] = useState("");
  const [kind, setKind] = useState<"comment" | "prompt">("comment");
  const [posting, setPosting] = useState(false);
  const [error, setError] = useState<unknown>(null);

  const sig = new URLSearchParams(window.location.search).get("sig") ?? "";

  useEffect(() => {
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
        setComments(res.comments ?? []);
      })
      .catch((err) => {
        if (alive) setError(err);
      });
    return () => {
      alive = false;
    };
  }, [id, sig]);

  const submitComment = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!text.trim() || !sig) return;
    setPosting(true);
    try {
      const res = await api.postShareComment(id, sig, { author: author.trim() || "Guest", kind, text: text.trim() });
      setComments(res.comments);
      setText("");
    } catch (err) {
      setError(err);
    } finally {
      setPosting(false);
    }
  };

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
            <span className="mono small muted">
              Taskmaster Shared Trajectory · Redacted {meta?.interactive ? "Interactive" : "Read-Only"}
            </span>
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

            <section className="shared-run-card stack" data-testid="shared-run-comments">
              <div className="row gap">
                <MessageSquare size={15} aria-hidden />
                <h2 style={{ margin: 0 }}>Feedback &amp; Questions ({comments.length})</h2>
              </div>
              {comments.length > 0 ? (
                <ul className="plain-list stack" style={{ gap: 6 }}>
                  {comments.map((c) => (
                    <li key={c.id} className="card small">
                      <div className="row between muted">
                        <strong>{c.author}</strong>
                        <span className="mono">{c.kind === "prompt" ? "queued follow-up · " : ""}{c.created_at}</span>
                      </div>
                      <div style={{ marginTop: 4 }}>{c.text}</div>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="muted small">No feedback posted yet.</p>
              )}
              {meta?.interactive !== false && (
                <form className="stack" style={{ gap: 8 }} onSubmit={(e) => void submitComment(e)}>
                  <div className="row gap wrap">
                    <input
                      value={author}
                      onChange={(e) => setAuthor(e.target.value)}
                      placeholder="Your name (optional)"
                      style={{ width: 180 }}
                    />
                    <select aria-label="Feedback kind" value={kind} onChange={(e) => setKind(e.target.value as "comment" | "prompt")}>
                      <option value="comment">Comment only</option>
                      <option value="prompt">Queue as run follow-up</option>
                    </select>
                  </div>
                  <div className="row gap">
                    <input
                      value={text}
                      onChange={(e) => setText(e.target.value)}
                      placeholder="Leave review feedback or a follow-up instruction…"
                      style={{ flex: 1 }}
                    />
                    <button type="submit" className="btn small" disabled={posting || !text.trim()}>
                      {posting ? "Sending…" : "Send"}
                    </button>
                  </div>
                </form>
              )}
            </section>
          </div>
        )}
      </div>
    </main>
  );
}
