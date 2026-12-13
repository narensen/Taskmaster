import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { api, type ComputerRoutine, type FeedWatch } from "../api";
import { Problem } from "../ui";

export function watchDraft(botId: string, saved?: FeedWatch) {
  const mcp = saved?.sources.find((s) => s.kind === "mcp");
  const urlSources = saved?.sources.filter((s) => s.kind !== "mcp") ?? [];
  const urls = [
    ...urlSources.map((s) => s.url).filter(Boolean),
    ...(mcp?.url ? [mcp.url] : []),
  ].join("\n");
  return {
    botId,
    urls,
    pageMode: urlSources.length > 0 && urlSources.every((s) => s.kind === "url"),
    connector: mcp?.connector ?? "",
    connectorTool: mcp?.tool ?? "",
    connectorQuery: mcp?.query ?? "",
    include: saved?.include?.join(", ") ?? "",
    exclude: saved?.exclude?.join(", ") ?? "",
    authorsAllow: saved?.authors_allow?.join(", ") ?? "",
    authorsBlock: saved?.authors_block?.join(", ") ?? "",
    maxAgeHours: saved?.max_age_hours != null ? String(saved.max_age_hours) : "24",
    alertThreshold: saved?.thresholds?.alert != null ? String(saved.thresholds.alert) : "0.78",
    digestThreshold: saved?.thresholds?.digest != null ? String(saved.thresholds.digest) : "0.45",
    digestTimes: saved?.digest_times?.join(", ") ?? "",
    quietHours: saved?.quiet_hours ?? "",
    itemsFetched: saved?.caps?.items_fetched != null ? String(saved.caps.items_fetched) : "200",
    modelItems: saved?.caps?.model_items != null ? String(saved.caps.model_items) : "20",
    output: saved?.output ?? "draft",
    saved,
  };
}
type Draft = ReturnType<typeof watchDraft>;

function parseNum(raw: string, fallback: number, min: number, max: number): number {
  const n = Number(raw.trim());
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
}

export function watchPayload(draft: Draft): FeedWatch {
  const split = (value: string, separator = ",") =>
    value.split(separator).map((s) => s.trim()).filter(Boolean);
  const saved = draft.saved;
  const urls = split(draft.urls, "\n");
  const connector = draft.connector.trim();
  const sources: FeedWatch["sources"] = [];

  if (connector) {
    const priorMcp = saved?.sources.find((s) => s.kind === "mcp" && s.connector === connector);
    sources.push({
      ...priorMcp,
      kind: "mcp",
      connector,
      tool: draft.connectorTool.trim() || undefined,
      query: draft.connectorQuery.trim() || undefined,
      url: urls[0] || undefined,
    });
    for (const extraUrl of urls.slice(1)) {
      const prior = saved?.sources.find((s) => s.kind !== "mcp" && s.url === extraUrl);
      sources.push(prior ?? { kind: draft.pageMode ? "url" : "rss", url: extraUrl });
    }
  } else {
    for (const url of urls) {
      const prior = saved?.sources.find((s) => s.kind !== "mcp" && s.url === url);
      sources.push(
        prior
          ? { ...prior, kind: draft.pageMode ? "url" : prior.kind === "url" ? "rss" : prior.kind }
          : { kind: draft.pageMode ? "url" : "rss", url },
      );
    }
  }

  const alert = parseNum(draft.alertThreshold, 0.78, 0, 1);
  const digest = parseNum(draft.digestThreshold, 0.45, 0, alert);
  const maxAge = Math.round(parseNum(draft.maxAgeHours, 24, 1, 8760));
  const itemsFetched = Math.round(parseNum(draft.itemsFetched, 200, 1, 1000));
  const modelItems = Math.round(parseNum(draft.modelItems, 20, 1, 100));
  const quiet = draft.quietHours.trim() || undefined;
  const digestTimes = split(draft.digestTimes);

  return {
    ...saved,
    sources,
    include: split(draft.include),
    exclude: split(draft.exclude),
    authors_allow: split(draft.authorsAllow),
    authors_block: split(draft.authorsBlock),
    max_age_hours: maxAge,
    thresholds: { alert, digest },
    caps: {
      source_calls: saved?.caps?.source_calls ?? 12,
      items_fetched: itemsFetched,
      model_items: modelItems,
      wall_secs: saved?.caps?.wall_secs ?? 60,
    },
    digest_times: digestTimes,
    quiet_hours: quiet,
    output: draft.output,
  };
}

export function FeedWatchFields({ draft, setDraft }: { draft: Draft; setDraft: (next: Draft) => void }) {
  const bots = useQuery({ queryKey: ["bots", "directory"], queryFn: api.bots, retry: false });
  const mcpList = useQuery({ queryKey: ["mcp-servers"], queryFn: api.mcpServers, retry: false, staleTime: 30_000 });
  const preview = useMutation({
    mutationFn: (payload: FeedWatch) => api.previewWatch(payload, draft.botId),
  });
  const update = (patch: Partial<Draft>) => {
    preview.reset();
    setDraft({ ...draft, ...patch });
  };
  const watch = watchPayload(draft);
  const selectedBot = bots.data?.bots.find((bot) => bot.id === draft.botId);
  const missing = bots.data && !selectedBot;
  const grantedConnectors = (mcpList.data ?? []).filter((srv) => {
    if (!srv.enabled) return false;
    const grants = selectedBot?.custom_mcps ?? ["*"];
    return grants.some((g) => g === "*" || g.toLowerCase() === srv.name.toLowerCase());
  });
  const hasAdvanced = Boolean(
    draft.authorsAllow.trim()
      || draft.authorsBlock.trim()
      || draft.digestTimes.trim()
      || draft.quietHours.trim()
      || draft.maxAgeHours !== "24"
      || draft.alertThreshold !== "0.78"
      || draft.digestThreshold !== "0.45",
  );

  return (
    <div className="watch-fields">
      <div className="comp-routine-inputs">
        <label>Bot
          <select required value={missing ? "" : draft.botId} onChange={(e) => update({ botId: e.target.value })}>
            {bots.isPending && <option value="">Loading bots…</option>}
            {missing && <option value="">Choose an available bot</option>}
            {bots.data?.bots.map((bot) => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
          </select>
        </label>
        <label>When items match
          <select value={draft.output} onChange={(e) => update({ output: e.target.value as FeedWatch["output"] })}>
            <option value="draft">Draft replies for review</option>
            <option value="summary">Summarize in chat</option>
            <option value="page">Create a digest page</option>
          </select>
        </label>
      </div>
      <Problem error={bots.error && "Couldn’t load bots."} onRetry={() => void bots.refetch()} />

      <label>Feed addresses
        <textarea
          required={!draft.connector.trim()}
          rows={2}
          aria-describedby="watch-source-help"
          value={draft.urls}
          onChange={(e) => update({ urls: e.target.value })}
          placeholder={draft.pageMode ? "https://example.org/changelog" : "https://example.org/feed.xml"}
        />
      </label>

      <div className="row between gap wrap">
        <span className="small muted" id="watch-source-help">
          {draft.connector.trim()
            ? "Optional fallback URL if the connector needs sign-in or is unreachable."
            : draft.pageMode
              ? "One public web page per line. Up to 12 sources."
              : "One public RSS, Atom or JSON feed per line. Up to 12 feeds."}
        </span>
        <button
          type="button"
          className="small"
          disabled={preview.isPending || !watch.sources.length}
          onClick={() => preview.mutate(watch)}
        >
          {preview.isPending ? "Checking…" : "Preview matches"}
        </button>
      </div>

      <label className="comp-live-check small muted">
        <input
          type="checkbox"
          checked={draft.pageMode}
          onChange={(e) => update({ pageMode: e.target.checked })}
        />
        <span>Monitor ordinary web pages (HTML) instead of feeds</span>
      </label>

      <div className="comp-routine-inputs">
        <label>Include any of
          <input placeholder="Separate phrases with commas" value={draft.include} onChange={(e) => update({ include: e.target.value })} />
        </label>
        <label>Exclude
          <input placeholder="Separate phrases with commas" value={draft.exclude} onChange={(e) => update({ exclude: e.target.value })} />
        </label>
      </div>

      <details className="routine-options" open={Boolean(draft.connector.trim()) || hasAdvanced}>
        <summary>Connector source, filters &amp; digest schedule</summary>
        <div className="watch-fields" style={{ marginTop: 12 }}>
          <div className="comp-routine-inputs">
            <label>Connector source (read-only)
              <select
                aria-label="Connector source"
                value={draft.connector}
                onChange={(e) => update({ connector: e.target.value })}
              >
                <option value="">None (use feed or page URLs)</option>
                {draft.connector && !grantedConnectors.some((s) => s.name === draft.connector) && (
                  <option value={draft.connector}>{draft.connector} (not granted)</option>
                )}
                {grantedConnectors.map((srv) => (
                  <option key={srv.name} value={srv.name}>
                    {srv.name} · {srv.health ?? "not checked"}
                  </option>
                ))}
              </select>
            </label>
            <label>Connector search query
              <input
                placeholder="Optional query or topic"
                value={draft.connectorQuery}
                disabled={!draft.connector.trim()}
                onChange={(e) => update({ connectorQuery: e.target.value })}
              />
            </label>
          </div>
          {draft.connector.trim() && (
            <label>Connector read-only tool (optional)
              <input
                className="mono"
                placeholder="Auto-select verified read-only tool"
                value={draft.connectorTool}
                onChange={(e) => update({ connectorTool: e.target.value })}
              />
            </label>
          )}
          <div className="comp-routine-inputs">
            <label>Allow authors
              <input placeholder="Comma-separated names" value={draft.authorsAllow} onChange={(e) => update({ authorsAllow: e.target.value })} />
            </label>
            <label>Block authors
              <input placeholder="Comma-separated names" value={draft.authorsBlock} onChange={(e) => update({ authorsBlock: e.target.value })} />
            </label>
          </div>
          <div className="comp-routine-inputs">
            <label>Digest times (24h HH:MM)
              <input className="mono" placeholder="09:00, 18:00" value={draft.digestTimes} onChange={(e) => update({ digestTimes: e.target.value })} />
            </label>
            <label>Quiet hours (HH:MM-HH:MM)
              <input className="mono" placeholder="22:00-07:00" value={draft.quietHours} onChange={(e) => update({ quietHours: e.target.value })} />
            </label>
          </div>
          <div className="comp-routine-inputs">
            <label>Max item age (hours)
              <input className="mono" type="number" min={1} max={8760} value={draft.maxAgeHours} onChange={(e) => update({ maxAgeHours: e.target.value })} />
            </label>
            <label>Max items sent to model
              <input className="mono" type="number" min={1} max={100} value={draft.modelItems} onChange={(e) => update({ modelItems: e.target.value })} />
            </label>
          </div>
          <div className="comp-routine-inputs">
            <label>Alert threshold (0–1)
              <input className="mono" type="number" min={0} max={1} step={0.01} value={draft.alertThreshold} onChange={(e) => update({ alertThreshold: e.target.value })} />
            </label>
            <label>Digest threshold (0–1)
              <input className="mono" type="number" min={0} max={1} step={0.01} value={draft.digestThreshold} onChange={(e) => update({ digestThreshold: e.target.value })} />
            </label>
          </div>
        </div>
      </details>

      <Problem error={preview.error && "Couldn’t preview these feeds. Check the addresses and try again."} />
      {preview.data && <div role="status" className="watch-results">
        <strong>{preview.data.matches.length} {preview.data.matches.length === 1 ? "match" : "matches"} from {preview.data.scanned} items</strong>
        {preview.data.skipped > 0 && <p>Preview stopped at the scan limit. Remaining sources: {preview.data.skipped}.</p>}
        {preview.data.failed > 0 && <p>{preview.data.failed} sources couldn’t be read.</p>}
        {preview.data.matches.map((item, i) => <p key={i}>{item.title} · {item.delivery}</p>)}
        <span className="muted small">Preview leaves items unread and sends nothing.</span>
      </div>}
    </div>
  );
}

export function WatchHistory({ routine }: { routine: ComputerRoutine }) {
  const [open, setOpen] = useState(false);
  return <details onToggle={(e) => setOpen(e.currentTarget.open)}>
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
  return <ol className="watch-results">{scans.data.runs.slice(0, 20).map((run) => <li key={run.id}>
    <time>{new Date(run.started_at * 1000).toLocaleString()}</time> · {run.outcome} · {run.scanned} scanned · {run.new_items} new
    {run.kept_alert > 0 && <> · {run.kept_alert} alert</>}
    {run.kept_digest > 0 && <> · {run.kept_digest} digest</>}
    {run.fallback && <> · {run.fallback}</>}
    {run.error && <> · {run.error}</>}
  </li>)}</ol>;
}
