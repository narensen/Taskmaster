import { useState } from "react";
import { api, ApiError, type ShareCommentView } from "../api";
import { CHANGE, phaseLabel, usd } from "../format";
import { Loading, Problem, useAction, useLoad } from "../ui";
import "./SharedRun.css";

const date = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
function When({ at }: { at: string }) {
  const time = Date.parse(at);
  return <time dateTime={at}>{Number.isFinite(time) ? date.format(time) : "Date unavailable"}</time>;
}

type ShareLink = { id: string; sig: string };

export function SharedRun({ id }: { id: string }) {
  const sig = new URLSearchParams(window.location.search).get("sig");
  return (
    <main className="shared-run-page" data-testid="shared-run-page">
      <div className="shared-run-inner">
        <div className="muted">Taskmaster · Shared run</div>
        {sig ? <Snapshot key={id + sig} id={id} sig={sig} /> :
          <Problem error="This link is incomplete. Ask the person who shared the run for the full link." />}
      </div>
    </main>
  );
}

function Snapshot({ id, sig }: ShareLink) {
  const { data, error, reload } = useLoad(() => api.readPublicShare(id, sig), [id, sig]);
  const [limit, setLimit] = useState(40);
  if (error instanceof ApiError && error.status === 404) {
    return <Problem error="This link has expired or is no longer available. Ask for a new link." />;
  }
  if (error) return <Problem error="Couldn’t open the shared run." onRetry={reload} />;
  if (!data) return <Loading rows={3} tall label="Opening shared run" />;
  const { meta, bundle } = data;
  const { run, changes = [], events = [], cache_economics: cost } = bundle;
  const prompt = run && "prompt" in run && typeof run.prompt === "string" ? run.prompt : run?.prompt_head;
  return (
    <>
      <header className="shared-run-head">
        <h1>{meta.title || meta.run_id}</h1>
        {prompt && <p>{prompt}</p>}
        <div className="muted">Run {meta.run_id} · {meta.interactive ? "Open for feedback" : "Read only"}</div>
        <div className="muted small">Shared <When at={meta.created_at} /> · Expires <When at={meta.expires_at} /></div>
      </header>
      <dl className="share-facts">
        <div><dt>Status</dt><dd>{run && phaseLabel(run) || "Unavailable"}</dd></div>
        <div><dt>Events</dt><dd>{events.length}</dd></div>
        <div><dt>Changes</dt><dd>{changes.length}</dd></div>
        {typeof cost?.total_cost_usd === "number" && <div><dt>Cost</dt><dd>{usd(cost.total_cost_usd)}</dd></div>}
      </dl>
      <section>
        <h2>Changes</h2>
        {changes.length === 0 ? <p className="muted">No changes were recorded.</p> :
          <ol className="share-changes">
            {changes.slice(0, limit).map((change, i) => (
              <li key={i}>
                <span>{CHANGE[change.kind] ?? "Change"}</span>
                <span className="mono">{change.page ?? ("path" in change ? String(change.path) : "")}</span>
              </li>
            ))}
          </ol>}
        {changes.length > limit &&
          <button className="ghost" onClick={() => setLimit(limit + 40)}>Show more changes ({changes.length - limit} left)</button>}
      </section>
      <Feedback id={id} sig={sig} initial={data.comments ?? []} interactive={!!meta.interactive} />
    </>
  );
}

function Feedback({ id, sig, initial, interactive }: ShareLink & { initial: ShareCommentView[]; interactive: boolean }) {
  const [comments, setComments] = useState(initial);
  return (
    <section data-testid="shared-run-comments">
      <h2>Feedback</h2>
      {comments.length === 0 && <p className="muted">No feedback yet.</p>}
      <ol className="share-comments">
        {comments.map(c => (
          <li key={c.id}>
            <strong>{c.author}</strong> <span className="small muted">{c.kind === "prompt" && "Follow-up · "}<When at={c.created_at} /></span>
            <p>{c.text}</p>
          </li>
        ))}
      </ol>
      {interactive && <FeedbackForm id={id} sig={sig} onSent={setComments} />}
    </section>
  );
}

// Draft keystrokes only render the form, independent of the snapshot and comment history.
function FeedbackForm({ id, sig, onSent }: ShareLink & { onSent: (items: ShareCommentView[]) => void }) {
  const [author, setAuthor] = useState("");
  const [text, setText] = useState("");
  const [kind, setKind] = useState<ShareCommentView["kind"]>("comment");
  const { busy, error, run } = useAction();
  const expired = error instanceof ApiError && error.status === 404;
  return (
    <form className="share-form" onSubmit={event => {
      event.preventDefault();
      if (!text.trim() || busy || expired) return;
      void run("send", async () => {
        const result = await api.postShareComment(id, sig, { author: author.trim() || "Guest", text: text.trim(), kind });
        onSent(result.comments);
        setText("");
      });
    }}>
      <label>Name (optional)
        <input value={author} disabled={!!busy} onChange={e => setAuthor(e.target.value)} maxLength={60} placeholder="Guest" />
      </label>
      <label>Feedback type
        <select value={kind} disabled={!!busy} onChange={e => setKind(e.target.value === "prompt" ? "prompt" : "comment")}>
          <option value="comment">Comment</option>
          <option value="prompt">Run follow-up</option>
        </select>
      </label>
      <label className="share-message">{kind === "prompt" ? "What should the run do next?" : "Comment"}
        <textarea rows={3} value={text} disabled={!!busy} onChange={e => setText(e.target.value)} />
      </label>
      {!!error && <Problem error={expired ? "This link is no longer available. Copy your draft and ask for a new link." :
        "Couldn’t confirm delivery. Your draft is still here."} />}
      <div className="share-send">
        <span className="small muted">Visible to anyone with the link.</span>
        <button type="submit" className="primary" disabled={!!busy || !text.trim() || expired}>
          {busy ? "Sending…" : kind === "prompt" ? "Send follow-up" : "Send"}
        </button>
      </div>
    </form>
  );
}
