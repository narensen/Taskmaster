import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { api, type ComputerRoutine, type FeedWatch } from "../api";
import { Problem } from "../ui";

export function watchDraft(botId: string, saved?: FeedWatch) {
  return {
    botId,
    urls: saved?.sources.map(source => source.url).join("\n") ?? "",
    include: saved?.include?.join(", ") ?? "",
    exclude: saved?.exclude?.join(", ") ?? "",
    output: saved?.output ?? "draft",
    saved,
  };
}
type Draft = ReturnType<typeof watchDraft>;

export function watchPayload(draft: Draft): FeedWatch {
  const split = (value: string, separator = ",") => value.split(separator).map(s => s.trim()).filter(Boolean);
  const saved = draft.saved;
  const urls = split(draft.urls, "\n");
  const sources = urls.map(url => saved?.sources.find(source => source.url === url) ?? { kind: "rss" as const, url });
  return { ...saved, sources, include: split(draft.include), exclude: split(draft.exclude), output: draft.output };
}

export function FeedWatchFields({ draft, setDraft }: { draft: Draft; setDraft: (next: Draft) => void }) {
  const bots = useQuery({ queryKey: ["bots", "directory"], queryFn: api.bots, retry: false });
  const preview = useMutation({ mutationFn: api.previewWatch });
  const update = (patch: Partial<Draft>) => {
    preview.reset();
    setDraft({ ...draft, ...patch });
  };
  const watch = watchPayload(draft);
  const missing = bots.data && !bots.data.bots.some(bot => bot.id === draft.botId);
  if (draft.saved?.sources.some(source => source.kind === "mcp")) {
    return <p role="alert">This watch uses a connector. Its sources can’t be edited here yet.</p>;
  }
  return (
    <div className="watch-fields">
      <div className="comp-routine-inputs">
        <label>Bot
          <select required value={missing ? "" : draft.botId} onChange={e => update({ botId: e.target.value })}>
            {bots.isPending && <option value="">Loading bots…</option>}
            {missing && <option value="">Choose an available bot</option>}
            {bots.data?.bots.map(bot => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
          </select>
        </label>
        <label>When items match
          <select value={draft.output} onChange={e => update({ output: e.target.value as FeedWatch["output"] })}>
            <option value="draft">Draft replies for review</option>
            <option value="summary">Summarize in chat</option>
            <option value="page">Create a digest page</option>
          </select>
        </label>
      </div>
      <Problem error={bots.error && "Couldn’t load bots."} onRetry={() => void bots.refetch()} />
      <label>Feed addresses
        <textarea required rows={2} aria-describedby="watch-source-help" value={draft.urls}
          onChange={e => update({ urls: e.target.value })} placeholder="https://example.org/feed.xml" />
      </label>
      <div className="row between gap wrap">
        <span className="small muted" id="watch-source-help">One public RSS, Atom or JSON feed per line. Up to 12 feeds.</span>
        <button type="button" className="small" disabled={preview.isPending || !watch.sources.length}
          onClick={() => preview.mutate(watch)}>{preview.isPending ? "Checking…" : "Preview matches"}</button>
      </div>
      <div className="comp-routine-inputs">
        <label>Include any of<input placeholder="Separate phrases with commas" value={draft.include} onChange={e => update({ include: e.target.value })} /></label>
        <label>Exclude<input placeholder="Separate phrases with commas" value={draft.exclude} onChange={e => update({ exclude: e.target.value })} /></label>
      </div>
      <Problem error={preview.error && "Couldn’t preview these feeds. Check the addresses and try again."} />
      {preview.data && <div role="status" className="watch-results">
        <strong>{preview.data.matches.length} {preview.data.matches.length === 1 ? "match" : "matches"} from {preview.data.scanned} items</strong>
        {preview.data.skipped > 0 && <p>Preview stopped at the scan limit. Remaining feeds: {preview.data.skipped}.</p>}
        {preview.data.failed > 0 && <p>{preview.data.failed} feeds couldn’t be read.</p>}
        {preview.data.matches.map((item, i) => <p key={i}>{item.title} · {item.delivery}</p>)}
        <span className="muted small">Preview leaves items unread and sends nothing.</span>
      </div>}
    </div>
  );
}

export function WatchHistory({ routine }: { routine: ComputerRoutine }) {
  const [open, setOpen] = useState(false);
  return <details onToggle={e => setOpen(e.currentTarget.open)}>
    <summary>Scan history</summary>
    {open && <Scans routine={routine} />}
  </details>;
}

// One request per opened history. Closed rows never subscribe or poll.
function Scans({ routine }: { routine: ComputerRoutine }) {
  const scans = useQuery({
    queryKey: ["watch-runs", routine.bot_id, routine.id, routine.run_count],
    queryFn: () => api.botWatchRuns(routine.bot_id ?? "taskmaster-pa", routine.id),
    retry: false,
  });
  if (scans.isPending) return <p role="status">Loading scans…</p>;
  if (scans.error) return <Problem error="Couldn’t load scans." onRetry={() => void scans.refetch()} />;
  if (!scans.data.runs.length) return <p>No scans yet.</p>;
  return <ol className="watch-results">{scans.data.runs.slice(0, 20).map(run => <li key={run.id}>
    <time>{new Date(run.started_at * 1000).toLocaleString()}</time> · {run.outcome} · {run.scanned} scanned · {run.new_items} new
  </li>)}</ol>;
}
