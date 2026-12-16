// O5: a race side by side. Each provider ran the same request on its own branch; here are
// their checks, their diff, their cost and their preview. Merging one removes the others.

import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink, Loader2, Play } from "lucide-react";
import { useEffect, useState } from "react";
import { api, ApiError, type RaceRow } from "../api";
import { phaseLabel, usd } from "../format";
import { confirmDialog, toast } from "../overlay";
import { ProviderLogo, providerName } from "../providers/logos";
import { Link } from "../router";
import { Empty, Loading, Problem } from "../ui";
import "./Race.css";

function Preview({ run }: { run: string }) {
  const [url, setUrl] = useState<string | null>(null);
  const [state, setState] = useState<"idle" | "starting" | "failed">("idle");
  const [watch, setWatch] = useState(false);
  useEffect(() => {
    if (!watch) return;
    let closed = false;
    let timer = 0;
    const deadline = Date.now() + 60_000;
    // Only previews opened by the user poll, one request in flight per preview.
    const poll = async () => {
      const view = await api.preview(run).catch(() => null);
      if (closed) return;
      if (view?.state === "starting" && Date.now() < deadline) {
        timer = window.setTimeout(poll, 1000);
        return;
      }
      setWatch(false);
      if (view?.state === "running") setUrl(api.previewProxyUrl(run));
      setState(view?.state === "running" ? "idle" : "failed");
    };
    timer = window.setTimeout(poll, 1000);
    return () => { closed = true; window.clearTimeout(timer); };
  }, [run, watch]);
  const start = async () => {
    setState("starting");
    const view = await api.startPreview(run).catch(() => null);
    if (view?.state === "starting") return setWatch(true);
    if (view?.state === "running") setUrl(api.previewProxyUrl(run));
    setState(view?.state === "running" ? "idle" : "failed");
  };
  if (url) return <iframe className="race-frame" title={`Preview of ${run}`} src={url} />;
  return (
    <button type="button" className="ghost small race-preview-btn" onClick={() => void start()} disabled={state === "starting"}>
      {state === "starting" ? <Loader2 size={13} className="spin-ico" aria-hidden /> : <Play size={13} aria-hidden />}
      {state === "starting" ? "Starting the preview…" : state === "failed" ? "Retry preview" : "Preview"}
    </button>
  );
}

export function Race({ id }: { id: string }) {
  const cache = useQueryClient();
  const key = ["race", id];
  const [busy, setBusy] = useState<string | null>(null);
  const [mergeError, setMergeError] = useState(false);
  // One comparison request every three seconds per visible, active race.
  const race = useQuery({
    queryKey: key, queryFn: () => api.race(id), retry: false, gcTime: 0,
    enabled: !busy, networkMode: "always",
    refetchInterval: ({ state }) => state.data?.runs.some((r) => r.active) && !state.error ? 3000 : false,
  });
  const view = race.data;
  const working = view?.runs.some((r) => r.active);
  const retry = () => void race.refetch();

  const pick = async (row: RaceRow) => {
    const name = providerName(row.provider);
    const ok = await confirmDialog({
      title: `Merge the ${name} run?`,
      body: `Taskmaster will merge ${row.run}, archive the other runs and remove their branches.`,
      confirmLabel: "Merge winner",
    });
    if (!ok) return;
    setBusy(row.run);
    setMergeError(false);
    try {
      await cache.cancelQueries({ queryKey: key });
      cache.setQueryData(key, await api.pickRace(id, row.run));
      toast(`Merged the ${name} run`);
    } catch {
      setMergeError(true);
      retry();
    } finally {
      setBusy(null);
    }
  };

  if (!view) {
    const missing = race.error instanceof ApiError && race.error.status === 404;
    return <div className="page race-page">
      <h1>Race</h1>
      {missing ? <Empty title="Race unavailable" action={<Link to="/runs">Go to Runs</Link>}>Check the project or open a current race.</Empty>
        : race.error ? <Problem error="Couldn’t load this race." onRetry={retry} />
        : <Loading rows={3} tall label="Loading race" />}
    </div>;
  }
  const winner = view.race.winner;
  const chosen = view.runs.find((r) => r.run === winner);
  // In cents, so two runs that cost the same are both the least.
  const cents = (usd: number) => Math.round(usd * 100);
  const done = view.runs.filter((r) => r.phase === "done" && r.cost_usd > 0);
  const cheapest = Math.min(...done.map((r) => cents(r.cost_usd)));
  const allSame = done.every((r) => cents(r.cost_usd) === cheapest);
  return (
    <div className="page race-page" data-testid="race">
      <header className="race-head">
        <h1>Compare runs</h1>
        <p className="race-prompt">{view.race.prompt}</p>
        {view.runs.length > 0 && <p className="muted small" role="status">
          {winner
            ? `Merged ${chosen ? providerName(chosen.provider) : winner}. The other runs are archived.`
            : working
              ? "Each provider works on a separate branch. You can merge one when all runs stop."
              : view.runs.some(r => r.phase === "done")
                ? "Compare the results and merge one branch. The other runs will be archived."
                : "No run finished. Open a run to see what needs attention."}
        </p>}
      </header>
      {race.error && <Problem error="Updates paused. Refresh the results before merging." onRetry={retry} />}
      {mergeError && !winner && <Problem error="Couldn’t confirm the merge. Check the run and its branch before trying again." />}
      {!view.runs.length && <Empty title="No runs to compare" action={<button onClick={retry}>Refresh race</button>} />}
      <div className="race-grid">
        {view.runs.map((row) => {
          const won = winner === row.run;
          const lost = !!winner && !won;
          return (
            <section key={row.run} className={`race-col ${won ? "won" : ""} ${lost ? "lost" : ""}`} data-testid="race-col" aria-label={`${row.provider} run`}>
              <div className="race-col-head">
                <ProviderLogo id={row.provider} size={16} />
                <strong>{providerName(row.provider)}</strong>
                {row.model && <span className="muted small mono">{row.model}</span>}
              </div>
              <dl className="race-facts">
                <dt>State</dt>
                <dd data-testid="race-state">
                  {won ? "Merged" : lost ? "Archived" : phaseLabel(row)}
                </dd>
                <dt>Units</dt>
                <dd>
                  {row.pages ? `${row.passed} of ${row.pages} passed` : "No units yet"}{row.review_rounds ? `, ${row.review_rounds} review round${row.review_rounds === 1 ? "" : "s"}` : ""}
                </dd>
                <dt>Diff</dt>
                <dd className="mono">
                  {row.diff?.files === 0 ? "No changes" : row.diff ? (
                    <>
                      {row.diff.files} file{row.diff.files === 1 ? "" : "s"} <span className="diff-add">+{row.diff.added}</span> <span className="diff-del">-{row.diff.removed}</span>
                    </>
                  ) : won ? (
                    "merged"
                  ) : (
                    "—"
                  )}
                </dd>
                <dt>Cost</dt>
                <dd className="mono">
                  {row.tokens && !row.cost_usd ? "Unpriced" : usd(row.cost_usd)}
                  {row.phase === "done" && cents(row.cost_usd) === cheapest && done.length > 1 && !allSame ? " · least" : ""}
                </dd>
                {row.error && (
                  <>
                    <dt>Error</dt>
                    <dd className="race-error">Open the run for details.</dd>
                  </>
                )}
              </dl>
              <div className="race-actions">
                <Link to={`/runs/${encodeURIComponent(row.run)}`} className="button ghost small">
                  <ExternalLink size={13} aria-hidden /> Open the run
                </Link>
                {!winner && row.phase === "done" && (
                  <button
                    type="button"
                    className="primary small"
                    data-testid="race-pick"
                    disabled={working || !!busy || !!race.error}
                    title={working ? "Wait until every run has stopped" : undefined}
                    onClick={() => void pick(row)}
                  >
                    {busy === row.run ? "Merging…" : "Merge this run"}
                  </button>
                )}
              </div>
              {!lost && row.phase === "done" && <Preview run={row.run} />}
            </section>
          );
        })}
      </div>
    </div>
  );
}
