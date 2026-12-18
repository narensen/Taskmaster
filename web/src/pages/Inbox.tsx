import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRight, CircleCheck, ChevronDown, ScanLine, RefreshCw } from "lucide-react";
import { api } from "../api";
import { sessionLink, useBotActivity } from "../botActivity";
import { ago } from "../format";
import { BotCardView } from "../components/BotCard";
import { Link, navigate, useSearch } from "../router";
import { groupOf, useRuns } from "../runs";
import "./Inbox.css";

const kinds: Record<string, string> = {
  draft: "Review draft", question: "Answer question", offer: "Review routine", connect: "Connect a service",
};
const outcomes: Record<string, string> = {
  silent: "No alert", paused: "Watch paused", failed: "Scan failed", alert: "Alert", digest: "Digest",
};
const kindNotes: Record<string, string> = {
  draft: "Nothing is sent until you choose Send. Review every field first.",
  question: "Pick an option or write an answer. Your choice is saved to the conversation.",
  offer: "Review the schedule before setting it up. You can change it or decline for now.",
  connect: "Connecting opens Connectors and records your choice here.",
};
const when = (seconds: number) => ago(new Date(seconds * 1000).toISOString());

export default function Inbox() {
  const params = new URLSearchParams(useSearch());
  const card = params.get("card");
  const bot = params.get("bot");
  return card && bot ? <Review key={JSON.stringify([bot, card])} id={card} bot={bot} /> : <Queue />;
}

function Review({ id, bot }: { id: string; bot: string }) {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [pendingLabel, setPendingLabel] = useState("");
  const [result, setResult] = useState("");
  const request = useQuery({
    queryKey: ["inbox-review", bot, id],
    queryFn: async () => (await api.botCards(bot, "open")).cards.find(c => c.bot_id === bot && c.id === id) ?? null,
    retry: false, gcTime: 0, refetchOnWindowFocus: false,
  });
  const card = request.data;
  const chat = new URLSearchParams({ bot });
  if (card?.session_id) chat.set("session", card.session_id);
  async function act(action: () => Promise<unknown>, message: string, pending: string) {
    if (busy) return false;
    setBusy(true);
    setPendingLabel(pending);
    setError("");
    let saved = false;
    try {
      await action();
      saved = true;
    } catch {
      setError(message ? "Couldn’t confirm this action. Check the conversation before trying again." : "Couldn’t save your edit. Your text is still here.");
    }
    if (saved) {
      if (message) setResult(message);
      else {
        // The edit is saved. A failed refresh must not claim the save failed.
        await request.refetch().catch(() => undefined);
      }
    }
    setBusy(false);
    setPendingLabel("");
    return saved;
  }
  return (
    <div className="page inbox inbox-review" aria-busy={busy}>
      <header><h1>{card ? kinds[card.kind] || "Review request" : "Review request"}</h1><Link to="/inbox">Back to Inbox</Link></header>
      {card && (
        <p className="inbox-source">
          <Link to={`/bots?${chat}`}>Open conversation</Link>
          <span className="muted small"> · {card.bot_id}{card.created_at ? ` · ${when(card.created_at)}` : ""}</span>
        </p>
      )}
      {request.isPending && !card ? <p role="status">Checking request…</p>
        : request.isError && !card ? <p role="alert">Couldn’t check this request. <button type="button" disabled={busy || request.isFetching} onClick={() => void request.refetch()}>Try again</button></p>
        : result ? <p role="status" className="inbox-result">{result}</p>
        : !card ? <p role="status">This request is no longer waiting.</p>
        : <>
            {card && <p className="muted small inbox-review-note">{kindNotes[card.kind] ?? "Review this request and choose an action."}</p>}
            {request.isError && !error && (
              <p role="alert">Couldn’t refresh this request. <button type="button" disabled={busy || request.isFetching} onClick={() => void request.refetch()}>Try again</button></p>
            )}
            {busy && pendingLabel && <p role="status" className="inbox-working"><span className="spin" aria-hidden /> {pendingLabel}</p>}
            <BotCardView card={card} busy={busy}
              onOpenConnectors={() => navigate("/connectors")}
              onAnswer={(c, body) => act(
                () => api.answerBotCard(bot, c.id, body),
                body.action === "edit" ? "" : "Response saved.",
                body.action === "edit" ? "Saving edit…"
                  : body.action === "discard" ? "Discarding draft…"
                    : body.action === "skip" ? "Skipping request…"
                      : "Saving response…",
              )}
              onSendDraft={c => act(() => api.sendBotDraftCard(bot, c.id, { via: "tap", reviewed_payload: c.payload }), "Draft sent.", "Sending draft…")} />
          </>}
      {error && <p role="alert">{error} <button type="button" disabled={busy} onClick={() => { setError(""); void request.refetch(); }}>Check request</button></p>}
    </div>
  );
}

function Queue() {
  const runs = useRuns();
  const activity = useBotActivity();
  const handoffs = activity.data?.sessions.filter(s => s.status === "needs_human") ?? [];
  const pending = runs.runs.filter(run => groupOf(run) === "Needs you");
  const [offset, setOffset] = useState(0);
  const feed = useQuery({
    queryKey: ["bot-inbox", offset],
    queryFn: () => api.botInbox(offset),
    retry: false,
    refetchOnMount: "always",
    gcTime: 0,
  });
  const data = feed.data;
  const names = new Map(data?.bots.map(bot => [bot.id, bot.name]));
  const end = offset + (data?.cards.length ?? 0);
  const refreshing = feed.isFetching || activity.isFetching;
  return (
    <div className="page inbox">
      <header>
        <h1>Inbox</h1>
        <button type="button" className="ghost" disabled={refreshing} aria-busy={refreshing} onClick={() => {
          runs.reload();
          void activity.refetch();
          if (offset) setOffset(0);
          else void feed.refetch();
        }}>
          <RefreshCw size={15} className={refreshing ? "spin-ico" : undefined} aria-hidden /> Refresh
        </button>
      </header>
      <section aria-labelledby="pending-heading">
        <h2 id="pending-heading">Waiting for you</h2>
        {runs.status === "pending" && <p role="status">Checking runs…</p>}
        {runs.status === "error" && <p role="alert">Couldn’t check runs. <button type="button" onClick={runs.reload}>Retry runs</button></p>}
        {activity.isPending && <p role="status">Checking bot runs…</p>}
        {activity.isError && <p role="alert">Couldn’t check bot runs. <button type="button" disabled={activity.isFetching} onClick={() => void activity.refetch()}>Retry activity</button></p>}
        {handoffs.map(s => (
          <Link key={s.id} to={sessionLink(s)}>
            <span><small>{s.bot_name || names.get(s.bot_id || "") || "Taskmaster"} · Needs you · {when(s.created_at)}</small>
              <span className="inbox-preview">{s.task}</span>
              {s.status_line && <span className="inbox-preview">{s.status_line}</span>}
            </span><ArrowRight size={16} aria-hidden />
          </Link>
        ))}
        {pending.map(run => (
          <Link key={run.id} to={`/runs/${encodeURIComponent(run.id)}`}>
            <span><small>Run · {run.id}</small>{run.state_reason || "Review this run"}</span><ArrowRight size={16} aria-hidden />
          </Link>
        ))}
        {feed.isPending && <p role="status">Checking bots…</p>}
        {feed.isError && <p role="alert">Couldn’t refresh bot requests. <button type="button" disabled={feed.isFetching} onClick={() => void feed.refetch()}>Try again</button></p>}
        {data && !feed.isError && !data.open_count && !pending.length && activity.isSuccess && !handoffs.length && runs.status === "ready" &&
          <div className="inbox-empty"><CircleCheck size={24} aria-hidden /><div><strong>No decisions waiting</strong><p>Run approvals, questions and drafts appear here.</p></div></div>}
        {data?.cards.map(card => (
          <Link key={card.id} to={`/inbox?${new URLSearchParams({ bot: card.bot_id, card: card.id })}`}>
            <span><small>{names.get(card.bot_id) || card.bot_id} · {kinds[card.kind] || "Review request"} · {when(card.created_at)}</small>
              <span className="inbox-preview">{card.prompt || kinds[card.kind]}</span>
            </span><ArrowRight size={16} aria-hidden />
          </Link>
        ))}
        {(offset > 0 || (data && data.cards.length > 0 && end < data.open_count)) && <footer>
          {offset > 0 && <button type="button" onClick={() => setOffset(Math.max(0, offset - 80))}>Newer requests</button>}
          {data && data.cards.length > 0 && end < data.open_count && <button type="button" onClick={() => setOffset(end)}>Older requests</button>}
        </footer>}
      </section>
      {data && !offset && <section aria-labelledby="watch-heading">
        <h2 id="watch-heading">Recent watch scans</h2>
        {!data.watch_runs.length && <div className="inbox-empty"><ScanLine size={24} aria-hidden /><div><strong>No scans yet.</strong><p><Link to="/routines">View routines</Link></p></div></div>}
        {data.watch_runs.map(scan => (
          <details key={scan.id}>
            <summary>
              <ChevronDown size={16} aria-hidden />
              <small>{names.get(scan.bot_id) || scan.bot_id || "Taskmaster"} · {scan.routine_id} · {when(scan.ended_at)}</small>
              {outcomes[scan.outcome] || "Scan complete"} · {scan.scanned} checked · {scan.new_items} new
            </summary>
            <p>{scan.kept_alert} for alerts · {scan.kept_digest} for the digest · {scan.model_scored} scored by a model</p>
            <p><Link to="/routines">Manage routines</Link></p>
          </details>
        ))}
      </section>}
    </div>
  );
}
