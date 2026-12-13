import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronRight, ExternalLink, Plus, Search, X } from "lucide-react";
import { api, type Judged, type PrHubItem, type TrackerStatusPayload } from "../api";
import { useProviders, useSettings } from "../query";
import { ProviderPicker } from "../components/ProviderPicker";
import { RsiPrompt } from "../components/RsiPrompt";
import { ago } from "../format";
import { Link, navigate } from "../router";
import { Code, Empty, Field, Loading, Problem, useAction, useLoad } from "../ui";
import { confirmDialog, toast } from "../overlay";
import { providerName } from "../providers/logos";
import "./Reviews.css";

export function Reviews() {
  const [tab, setTab] = useState<"reviews" | "prs" | "issues">("reviews");
  const [open, setOpen] = useState(false);

  // One request per visible reviews list every five seconds while a job runs.
  const reviews = useQuery({
    queryKey: ["reviews"], queryFn: api.reviews, gcTime: 0, retry: false, networkMode: "always",
    enabled: tab === "reviews",
    refetchInterval: ({ state }) => !state.error && state.data?.some(r => r.status === "running") ? 5000 : false,
  });
  return (
    <div className="page reviews-page">
      <header className="page-head">
        <div className="grow">
          <h1>{tab === "reviews" ? "Reviews" : tab === "prs" ? "Pull requests" : "Issues"}</h1>
          <p className="page-lede">
            {tab === "reviews"
              ? "Review a branch, pull request or local changes with a second pass to verify findings."
              : tab === "prs"
                ? "Track pull requests, merge readiness, and saved filter views across runs."
                : "Choose an open issue to start a run."}
          </p>
        </div>
        <div className="row gap">
          <button type="button" aria-pressed={tab === "reviews"} className={tab === "reviews" ? "btn" : "btn ghost"} onClick={() => setTab("reviews")}>
            Reviews
          </button>
          <button type="button" aria-pressed={tab === "prs"} className={tab === "prs" ? "btn" : "btn ghost"} data-testid="reviews-tab-prs" onClick={() => setTab("prs")}>
            Pull requests
          </button>
          <button type="button" aria-pressed={tab === "issues"} className={tab === "issues" ? "btn" : "btn ghost"} onClick={() => setTab("issues")}>
            Issues
          </button>
          {tab === "reviews" && (
            <button className={open ? "" : "primary"} onClick={() => setOpen(!open)}>
              {open ? <X size={15} aria-hidden /> : <Plus size={15} aria-hidden />}
              {open ? "Close" : "New review"}
            </button>
          )}
        </div>
      </header>
      {open && <div hidden={tab !== "reviews"}><NewReviewForm /></div>}
      {tab === "issues" ? (
        <IssuesBrowser />
      ) : tab === "prs" ? (
        <PrHubBrowser />
      ) : (
        <>
          {reviews.error && <Problem error={reviews.data ? "Review updates paused." : "Couldn’t load reviews for this project."} onRetry={() => void reviews.refetch()} />}
          {reviews.isPending && <Loading rows={3} tall label="Loading reviews" />}
          {reviews.data?.length === 0 && !open && !reviews.error && (
            <Empty title="No reviews yet">Choose New review to check this project or another repository.</Empty>
          )}
          <div className="cards">
            {(reviews.data ?? []).map((review) => (
              <Link key={review.id} to={`/reviews/${encodeURIComponent(review.id)}`} className="card review-row">
                <div className="grow">
                <div className="row between gap">
                  <strong>{review.target}</strong>
                  <span className="review-status">{review.cancelled ? "Cancelled" : review.status}</span>
                </div>
                <div className="row gap muted small">
                  <span>{ago(review.at)}</span>
                  {review.confirmed !== null && (
                    <span>
                      {review.confirmed} confirmed finding{review.confirmed === 1 ? "" : "s"}
                    </span>
                  )}
                </div>
                </div>
                <ChevronRight size={16} className="row-chev" aria-hidden />
              </Link>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

const PR_VIEWS_KEY = "taskmaster:pr-hub-views:v1";

interface SavedPrView {
  id: string;
  name: string;
  readiness: "all" | "ready" | "blocked" | "unknown" | "watching";
  query: string;
}

function loadSavedPrViews(): SavedPrView[] {
  try {
    const raw = localStorage.getItem(PR_VIEWS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function PrHubBrowser() {
  const hub = useLoad(api.prHub, []);
  const [readiness, setReadiness] = useState<SavedPrView["readiness"]>("all");
  const [query, setQuery] = useState("");
  const [viewName, setViewName] = useState("");
  const [savedViews, setSavedViews] = useState<SavedPrView[]>(loadSavedPrViews);

  const persistViews = (next: SavedPrView[]) => {
    setSavedViews(next);
    try {
      localStorage.setItem(PR_VIEWS_KEY, JSON.stringify(next));
    } catch {
      // ignore storage quota errors
    }
  };

  const saveCurrentView = () => {
    const name = viewName.trim();
    if (!name) return;
    const next: SavedPrView[] = [
      ...savedViews.filter((v) => v.name !== name),
      { id: `${Date.now()}`, name, readiness, query: query.trim() },
    ];
    persistViews(next);
    setViewName("");
    toast("Saved PR view", name, 2000);
  };

  if (hub.error) return <Problem error="Couldn’t load pull requests for this project." onRetry={hub.reload} />;
  if (!hub.data) return <Loading rows={3} tall label="Loading pull requests" />;

  const q = query.trim().toLowerCase();
  const filtered: PrHubItem[] = hub.data.filter((item) => {
    if (readiness === "watching" && !item.watching) return false;
    if (readiness !== "all" && readiness !== "watching" && item.merge_readiness.state !== readiness) return false;
    if (q) {
      const hay = `${item.title} ${item.branch ?? ""} ${item.run_id} ${item.pr_url ?? ""}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  return (
    <div className="stack" data-testid="pr-hub-panel">
      <div className="row gap wrap" role="group" aria-label="Pull request readiness filter">
        {(
          [
            ["all", "All"],
            ["ready", "Ready"],
            ["blocked", "Blocked"],
            ["unknown", "Unknown"],
            ["watching", "Watching"],
          ] as const
        ).map(([k, label]) => (
          <button
            key={k}
            type="button"
            aria-pressed={readiness === k}
            data-testid={`pr-hub-filter-${k}`}
            className={readiness === k ? "" : "ghost"}
            onClick={() => setReadiness(k)}
          >
            {label}
          </button>
        ))}
        <input
          type="search"
          aria-label="Filter pull requests"
          data-testid="pr-hub-search"
          placeholder="Filter by branch, title or run…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      </div>

      <div className="row gap wrap" data-testid="pr-hub-saved-views">
        {savedViews.map((v) => (
          <span key={v.id} className="row gap small">
            <button
              type="button"
              className="ghost small"
              onClick={() => {
                setReadiness(v.readiness);
                setQuery(v.query);
              }}
            >
              {v.name}
            </button>
            <button
              type="button"
              className="icon"
              aria-label={`Remove saved view ${v.name}`}
              onClick={() => persistViews(savedViews.filter((x) => x.id !== v.id))}
            >
              <X size={11} />
            </button>
          </span>
        ))}
        <input
          type="text"
          className="small"
          aria-label="New saved view name"
          data-testid="pr-hub-view-name"
          placeholder="Save filter view as…"
          value={viewName}
          onChange={(e) => setViewName(e.target.value)}
        />
        <button type="button" className="ghost small" data-testid="pr-hub-save-view" disabled={!viewName.trim()} onClick={saveCurrentView}>
          Save view
        </button>
      </div>

      {filtered.length === 0 ? (
        <Empty title="No matching pull requests">
          {hub.data.length === 0
            ? "Runs with branches or pull requests appear here once created."
            : "No pull requests match the current filter."}
        </Empty>
      ) : (
        <div className="cards">
          {filtered.map((item) => (
            <div key={item.run_id} className="card review-row" data-testid={`pr-hub-row-${item.run_id}`}>
              <div className="grow stack">
                <div className="row between gap wrap">
                  <Link to={`/runs/${encodeURIComponent(item.run_id)}`}>
                    <strong>{item.title}</strong>
                  </Link>
                  <span className="review-status" data-testid="pr-hub-readiness">
                    {item.merge_readiness.state === "ready"
                      ? "ready to merge"
                      : item.merge_readiness.state === "blocked"
                        ? "blocked"
                        : "unknown (not green)"}
                  </span>
                </div>
                <div className="row gap wrap muted small">
                  {item.branch && <span className="mono">{item.branch}</span>}
                  {item.remote && item.base_branch && (
                    <span className="mono">
                      {item.remote} → {item.base_branch}
                    </span>
                  )}
                  {item.stale_head && <span>head changed since review</span>}
                  {item.watching && <span>watching CI</span>}
                  {item.pr_url && (
                    <a href={item.pr_url} target="_blank" rel="noreferrer" className="row gap">
                      Open PR <ExternalLink size={12} aria-hidden />
                    </a>
                  )}
                </div>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

const trackerNames = { github: "GitHub", linear: "Linear", jira: "Jira" };
type Tracker = keyof typeof trackerNames;

function IssuesBrowser() {
  const setup = useLoad(api.trackers, []);
  const [chosen, choose] = useState<Tracker>();
  const [editing, setEditing] = useState(false);
  const trackers = setup.data;
  if (setup.error) return <Problem error="Couldn’t load issue tracker settings." onRetry={setup.reload} />;
  if (!trackers) return <Loading label="Loading issue trackers" />;
  const tracker = chosen ?? (trackers.linear.connected ? "linear" : trackers.jira.connected ? "jira" : "github");
  const connected = tracker === "github" ? trackers.github.available : trackers[tracker].connected;
  return (
    <div className="stack">
      <div className="row gap wrap" role="group" aria-label="Issue tracker">
        {(["github", "linear", "jira"] as const).map(k => (
          <button key={k} aria-pressed={tracker === k} className={tracker === k ? "" : "ghost"}
            onClick={() => { choose(k); setEditing(false); }}>{trackerNames[k]}</button>
        ))}
        {tracker !== "github" && connected && (
          <button className="ghost" onClick={() => setEditing(!editing)}>{editing ? "Cancel" : "Edit connection"}</button>
        )}
      </div>
      {tracker !== "github" && (!connected || editing) ? (
        <TrackerForm key={tracker} tracker={tracker} settings={trackers} onSave={data => {
          setup.setData(data);
          choose(tracker);
          setEditing(false);
        }} />
      ) : connected ? <IssueList key={tracker} tracker={tracker} /> :
        <Empty title="No Git remote" action={<button onClick={() => void setup.reload()}>Refresh connection</button>}>
          Open a repository with a GitHub remote to see its issues.
        </Empty>}
    </div>
  );
}

function TrackerForm({ tracker, settings, onSave }: {
  tracker: "linear" | "jira"; settings: TrackerStatusPayload; onSave: (data: TrackerStatusPayload) => void;
}) {
  const action = useAction();
  return (
    <form className="stack tracker-form" onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      const value = (key: string) => String(fields.get(key) || "").trim();
      void action.run("save", async () => {
        const result = await api.saveTracker(tracker === "linear" ? { kind: tracker, api_key: value("key") }
          : { kind: tracker, base_url: value("url"), email: value("email"), api_token: value("key") });
        onSave(result);
      });
    }}>
      <h2>Connect {trackerNames[tracker]}</h2>
      {tracker === "jira" && <>
        <Field label="Jira site"><input name="url" type="url" required defaultValue={settings.jira.base_url ?? ""} /></Field>
        <Field label="Account email"><input name="email" type="email" required defaultValue={settings.jira.email ?? ""} /></Field>
      </>}
      <Field label={tracker === "linear" ? "Linear API key" : "Jira API token"}>
        <input name="key" type="password" required autoComplete="off" />
      </Field>
      {!!action.error && <Problem error="Couldn’t save the connection. Check the details and try again." />}
      <button className="primary" disabled={!!action.busy}>{action.busy ? "Saving…" : "Save connection"}</button>
    </form>
  );
}

function IssueList({ tracker }: { tracker: Tracker }) {
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("");
  const [selected, select] = useState("");
  const issues = useQuery({
    queryKey: ["issues", tracker, filter], gcTime: 0, retry: false, networkMode: "always",
    queryFn: () => api.issues({ tracker, state: "open", q: filter || undefined, limit: 30 }),
  });
  if (selected) return <IssueDetail url={selected} close={() => select("")} />;
  return (
    <div className="stack">
      <form className="row gap" onSubmit={event => {
        event.preventDefault();
        if (filter === search.trim()) void issues.refetch();
        else setFilter(search.trim());
      }}>
        <input className="grow" aria-label="Filter issues by title" placeholder="Filter issues by title"
          type="search" value={search} onChange={e => setSearch(e.target.value)} />
        <button type="submit"><Search size={14} aria-hidden /> Search</button>
      </form>
      {issues.isPending ? <Loading label="Loading issues" /> :
        issues.error ? <Problem error={`Couldn’t load ${trackerNames[tracker]} issues.`} onRetry={() => void issues.refetch()} /> :
        issues.data.length === 0 ? <Empty title={filter ? "No matching issues" : "No open issues"} /> :
        <div className="issue-list">
          {issues.data.map(it => (
            <button key={it.url || it.key} className="ghost" onClick={() => select(it.url || it.key)}>
              <span className="small muted">{it.key} · {it.state}</span>
              <strong>{it.title}</strong>
              {it.labels.length > 0 && <span className="small muted">{it.labels.join(" · ")}</span>}
            </button>
          ))}
        </div>}
    </div>
  );
}

function IssueDetail({ url, close }: { url: string; close: () => void }) {
  const issue = useLoad(() => api.readIssue(url), [url]);
  const action = useAction();
  const details = issue.data?.details;
  const start = () => void action.run("start", async () => {
    if (!issue.data) return;
    const run = await api.createRun({ prompt: issue.data.prompt });
    try {
      await api.linkRunIssue(run.id, issue.data.details.issue.url);
    } catch {
      toast("Run started without an issue link", "You can add the link in Review tools.");
    }
    navigate(`/runs/${encodeURIComponent(run.id)}`);
  });
  return (
    <section className="stack issue-detail">
      <button className="ghost" onClick={close} disabled={!!action.busy}>Back to issues</button>
      {issue.error ? <Problem error="Couldn’t open this issue." onRetry={issue.reload} /> : !details ? <Loading label="Opening issue" /> :
        <>
          <h2>{details.title}</h2>
          <div className="row gap wrap">
            <a href={details.issue.url} target="_blank" rel="noreferrer">{details.issue.key || "Open issue"} <ExternalLink size={12} aria-hidden /></a>
            <button className="primary" disabled={!!action.busy} onClick={start}>{action.busy ? "Starting…" : "Fix in new run"}</button>
          </div>
          {!!action.error && <Problem error="Couldn’t start the run. Check your model connection and try again." />}
          <p>{details.body}</p>
          {details.comments.length > 0 && <h3>Comments</h3>}
          {details.comments.map((comment, index) => <p key={index}><strong>{comment.author}</strong> {comment.body}</p>)}
        </>}
    </section>
  );
}

function NewReviewForm() {
  const [target, setTarget] = useState("");
  const [base, setBase] = useState("");
  const [head, setHead] = useState("");
  const [pr, setPr] = useState("");
  const [dirty, setDirty] = useState(false);
  const settings = useSettings();
  const [reviewer, setReviewer] = useState("");
  const [verifier, setVerifier] = useState("");
  const [reviewerModel, setReviewerModel] = useState<string | null>(null);
  const [verifierModel, setVerifierModel] = useState<string | null>(null);
  const providers = useProviders();
  // The checker the person chose for the project, once it is known; nothing otherwise.
  useEffect(() => {
    if (!reviewer && settings.data?.roles.reviewer) {
      setReviewer(settings.data.roles.reviewer);
      setReviewerModel(settings.data.models?.reviewer ?? null);
    }
    if (!verifier && settings.data?.roles.verifier) {
      setVerifier(settings.data.roles.verifier);
      setVerifierModel(settings.data.models?.verifier ?? null);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settings.data]);
  const action = useAction();

  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    void action.run("review", async () => {
      const { id } = await api.createReview({
        target: target.trim() || undefined,
        base: base.trim() || undefined,
        head: head.trim() || undefined,
        pr: pr.trim() ? Number(pr) : undefined,
        dirty,
        reviewer: reviewer || undefined,
        verifier: verifier || undefined,
        reviewer_model: reviewerModel ?? undefined,
        verifier_model: verifierModel ?? undefined,
      });
      navigate(`/reviews/${encodeURIComponent(id)}`);
    });
  };

  return (
    <form className="card stack review-form" onSubmit={submit}>
      <h2>New review</h2>
      <Field label="What to review" hint="Enter a path, repository or pull request URL. Leave blank to review this project.">
        <input value={target} onChange={(e) => setTarget(e.target.value)} placeholder="https://github.com/owner/repo/pull/12" spellCheck={false} />
      </Field>
      <details className="review-revisions">
        <summary>Branches and pull request number</summary>
        <div className="grid three">
          <Field label="Base">
            <input value={base} onChange={(e) => setBase(e.target.value)} placeholder="main" spellCheck={false} />
          </Field>
          <Field label="Head">
            <input value={head} onChange={(e) => setHead(e.target.value)} placeholder="HEAD" spellCheck={false} />
          </Field>
          <Field label="Pull request">
            <input value={pr} onChange={(e) => setPr(e.target.value.replace(/\D/g, ""))} inputMode="numeric" placeholder="#" />
          </Field>
        </div>
      </details>
      <div className="grid two">
        <Field label="Reviewer">
          <ProviderPicker
            label="Reviewer provider"
            providers={providers.data ?? []}
            loading={providers.isLoading}
            value={reviewer ? { harness: reviewer, model: reviewerModel } : null}
            onChange={(pick) => (setReviewer(pick.harness), setReviewerModel(pick.model))}
          />
        </Field>
        <Field label="Verifier">
          <ProviderPicker
            label="Verifier provider"
            providers={providers.data ?? []}
            loading={providers.isLoading}
            value={verifier ? { harness: verifier, model: verifierModel } : null}
            onChange={(pick) => (setVerifier(pick.harness), setVerifierModel(pick.model))}
          />
        </Field>
      </div>
      <label className="check">
        <input type="checkbox" checked={dirty} onChange={(e) => setDirty(e.target.checked)} />
        <span>Review uncommitted changes</span>
      </label>
      {reviewer && reviewer === verifier && reviewerModel === verifierModel &&
        <p className="muted">The same model will review and verify these changes.</p>}
      {providers.isError && <Problem error="Couldn’t load models." onRetry={() => void providers.refetch()} />}
      {!!action.error && <Problem error="Couldn’t start this review. Check the target, references and model connections." />}
      <button className="primary" disabled={action.busy !== null}>
        {action.busy ? "Starting…" : "Start the review"}
      </button>
    </form>
  );
}

export function ReviewView({ id }: { id: string }) {
  // At most one request every four seconds per visible running review. Final reports are stable.
  const job = useQuery({
    queryKey: ["review", id], queryFn: () => api.review(id), gcTime: 0, retry: false, networkMode: "always",
    refetchInterval: ({ state }) => !state.error && state.data?.status === "running" ? 4000 : false,
  });
  const stop = useAction();
  const cancel = async () => {
    if (!await confirmDialog({ title: "Stop this review?", body: "You’ll need to start a new review to finish checking these changes.", confirmLabel: "Stop review" })) return;
    await stop.run("stop", () => api.cancelReview(id));
    void job.refetch();
  };
  const [showRejected, setShowRejected] = useState(false);
  const back = <Link className="reviews-back" to="/reviews">Back to reviews</Link>;
  if (!job.data) return (
    <div className="page reviews-page">
      {back}
      {job.error ? <Problem error="Couldn’t open this review." onRetry={() => void job.refetch()} />
        : <Loading rows={3} label="Opening the review" />}
    </div>
  );
  const j = job.data;
  const title = j.title || j.target.split("/").filter(Boolean).pop() || "Project review";
  const findings = j.report?.findings ?? [];
  const confirmed = findings.filter((f) => f.outcome === "confirmed");
  const rejected = findings.filter((f) => f.outcome === "rejected");

  return (
    <div className="page reviews-page">
      {back}
      {!!job.error && <Problem error="Review updates paused." onRetry={() => void job.refetch()} />}
      <header className="review-head">
        <div className="row gap wrap">
          <h1>{title}</h1>
          <span role="status" className="review-status">{j.error === "cancelled" ? "Cancelled" : j.status}</span>
        </div>
        {title !== j.target && <div className="mono small muted break">{j.target}</div>}
        <div className="row wrap gap muted small review-meta">
          <span>Reviewer · {providerName(j.reviewer)}</span>
          <span>Verifier · {providerName(j.verifier)}</span>
          <span>{ago(j.at)}</span>
          {j.report && <span className="mono">{j.report.base.slice(0, 10)}..{j.report.dirty ? "working tree" : j.report.head.slice(0, 10)}</span>}
        </div>
        {j.run && <Link to={`/runs/${encodeURIComponent(j.run)}?lens=review`}>See changes in the run</Link>}
      </header>
      {j.status === "running" && <>
        <button className="ghost stop-review" disabled={!!stop.busy} onClick={() => void cancel()}>
          {stop.busy ? "Stopping…" : "Stop review"}
        </button>
        {!!stop.error && <Problem error="Couldn’t stop this review. Try again." />}
      </>}
      {j.status === "failed" && j.error !== "cancelled" && <>
        <Problem error="The review stopped before it finished. Check your model connection and review target." />
        <RsiPrompt kind="review" review={j.id} error={j.error} />
      </>}
      {j.status === "done" && !j.report && !j.text && <Empty title="No report was saved" />}
      {j.report && !j.report.reviewed && <Empty title="No changes to review" />}
      {j.report?.reviewed && (
        <>
          <h2 className="section-title">
            {confirmed.length ? `${confirmed.length} confirmed finding${confirmed.length === 1 ? "" : "s"}` : "No confirmed findings"}
          </h2>
          <div className="list">
            {confirmed.map((finding, i) => (
              <FindingItem key={i} finding={finding} />
            ))}
          </div>
          {rejected.length > 0 && (
            <button className="link" aria-expanded={showRejected} onClick={() => setShowRejected(!showRejected)}>
              {showRejected ? "Hide" : "Show"} {rejected.length} rejected finding{rejected.length === 1 ? "" : "s"}
            </button>
          )}
          {showRejected && (
            <div className="list">
              {rejected.map((finding, i) => (
                <FindingItem key={i} finding={finding} />
              ))}
            </div>
          )}
          {(j.report.dropped > 0 || j.report.duplicates > 0) && (
            <p className="muted small">
              {j.report.dropped} vague report{j.report.dropped === 1 ? "" : "s"} dropped, {j.report.duplicates} duplicate
              {j.report.duplicates === 1 ? "" : "s"}.
            </p>
          )}
        </>
      )}
      {j.text && (
        <details className="report-text">
          <summary className="muted">Text report</summary>
          <Code>{j.text}</Code>
        </details>
      )}
    </div>
  );
}

function FindingItem({ finding }: { finding: Judged }) {
  return (
    <div className={`item finding ${finding.outcome}`}>
      <div className="mono small finding-loc">
        {finding.file}:{finding.line}
      </div>
      <p>{finding.failure}</p>
      {finding.why && <p className="muted small">{finding.why}</p>}
    </div>
  );
}
