import { useEffect, useState } from "react";
import { Bug, ChevronRight, ClipboardList, ExternalLink, GitCompare, Plus, Search, X } from "lucide-react";
import { api, type IssueSummaryItem, type Judged, type TrackerStatusPayload } from "../api";
import { useProviders, useSettings } from "../query";
import { ProviderPicker } from "../components/ProviderPicker";
import { RsiPrompt } from "../components/RsiPrompt";
import { ago } from "../format";
import { Link, navigate } from "../router";
import { Badge, Code, Empty, Field, Loading, Problem, Spinner, useAction, useLoad } from "../ui";
import { toast } from "../overlay";

export function Reviews() {
  const reviews = useLoad(api.reviews, [], 5000);
  const [tab, setTab] = useState<"reviews" | "issues">("reviews");
  const [open, setOpen] = useState(false);

  return (
    <div className="page">
      <header className="page-head">
        <div className="grow">
          <h1>Reviews & Issues</h1>
          <p className="page-lede">
            Review repositories and pull requests with dual-harness verification, or browse Linear, Jira, and GitHub issues to launch fixes.
          </p>
        </div>
        <div className="row gap">
          <button type="button" className={tab === "reviews" ? "btn" : "btn ghost"} onClick={() => setTab("reviews")}>
            Reviews
          </button>
          <button type="button" className={tab === "issues" ? "btn" : "btn ghost"} onClick={() => setTab("issues")}>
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
      {tab === "issues" ? (
        <IssuesBrowser />
      ) : (
        <>
          {open && <NewReviewForm />}
          <Problem error={reviews.error} onRetry={reviews.reload} />
          {reviews.loading && !reviews.data && <Loading rows={3} tall label="Loading reviews" />}
          {reviews.data && reviews.data.length === 0 && !open && (
            <Empty
              title="No reviews yet"
              icon={<ClipboardList size={18} strokeWidth={1.5} />}
              action={
                <button className="primary" onClick={() => setOpen(true)}>
                  <Plus size={15} aria-hidden /> New review
                </button>
              }
            >
              Point a reviewer at a repository, a branch or a pull request. A finished run also has a Review button of its own.
            </Empty>
          )}
          <div className="cards">
            {(reviews.data ?? []).map((review) => (
              <Link key={review.id} to={`/reviews/${encodeURIComponent(review.id)}`} className="card review-row">
                <span className="review-ico" aria-hidden>
                  <GitCompare size={15} />
                </span>
                <div className="grow">
                <div className="row between gap">
                  <span className="mono clip strong">{review.target}</span>
                  <StatusBadge status={review.status} />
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

function IssuesBrowser() {
  const [trackers, setTrackers] = useState<TrackerStatusPayload | null>(null);
  const [tracker, setTracker] = useState<string>("github");
  const [query, setQuery] = useState("");
  const [issues, setIssues] = useState<IssueSummaryItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [selectedUrl, setSelectedUrl] = useState<string | null>(null);
  const [detail, setDetail] = useState<Awaited<ReturnType<typeof api.readIssue>> | null>(null);
  const [connectKind, setConnectKind] = useState<"linear" | "jira" | null>(null);
  const [linKey, setLinKey] = useState("");
  const [jiraUrl, setJiraUrl] = useState("");
  const [jiraEmail, setJiraEmail] = useState("");
  const [jiraToken, setJiraToken] = useState("");

  const loadIssues = async (tr = tracker, q = query) => {
    setLoading(true);
    try {
      const list = await api.issues({ tracker: tr, state: "open", q: q || undefined, limit: 30 });
      setIssues(list);
    } catch (e) {
      toast("Issue load failed", e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void api.trackers().then((t) => {
      setTrackers(t);
      const initial = t.linear.connected ? "linear" : t.jira.connected ? "jira" : "github";
      setTracker(initial);
      void loadIssues(initial, "");
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const fixInRun = async (url: string, prompt: string) => {
    try {
      const res = await api.createRun({ prompt });
      await api.linkRunIssue(res.id, url).catch(() => null);
      navigate(`/runs/${encodeURIComponent(res.id)}`);
    } catch (e) {
      toast("Could not start run", e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div className="stack" style={{ gap: 14 }}>
      <div className="card row between gap wrap">
        <div className="row gap wrap">
          {(["github", "linear", "jira"] as const).map((k) => {
            const on =
              k === "github"
                ? !!trackers?.github.available
                : k === "linear"
                  ? !!trackers?.linear.connected
                  : !!trackers?.jira.connected;
            return (
              <button
                key={k}
                type="button"
                className={tracker === k ? "btn small" : "btn small ghost"}
                onClick={() => {
                  setTracker(k);
                  void loadIssues(k, query);
                }}
              >
                <Bug size={13} aria-hidden /> {k.toUpperCase()} {on ? "· Connected" : ""}
              </button>
            );
          })}
        </div>
        <div className="row gap">
          <button type="button" className="btn small ghost" onClick={() => setConnectKind(connectKind === "linear" ? null : "linear")}>
            Configure Linear
          </button>
          <button type="button" className="btn small ghost" onClick={() => setConnectKind(connectKind === "jira" ? null : "jira")}>
            Configure Jira
          </button>
        </div>
      </div>

      {connectKind === "linear" && (
        <form
          className="card row gap wrap"
          onSubmit={(e) => {
            e.preventDefault();
            void api.saveTracker({ kind: "linear", api_key: linKey }).then((t) => {
              setTrackers(t);
              setLinKey("");
              setConnectKind(null);
              setTracker("linear");
              void loadIssues("linear", query);
              toast("Linear connected");
            }).catch((err) => toast("Linear failed", String(err)));
          }}
        >
          <input className="grow" type="password" placeholder="Linear Personal API Key (lin_api_...)" value={linKey} onChange={(e) => setLinKey(e.target.value)} />
          <button type="submit" className="btn primary small">Save Linear</button>
        </form>
      )}

      {connectKind === "jira" && (
        <form
          className="card stack"
          style={{ gap: 8 }}
          onSubmit={(e) => {
            e.preventDefault();
            void api.saveTracker({ kind: "jira", base_url: jiraUrl, email: jiraEmail, api_token: jiraToken }).then((t) => {
              setTrackers(t);
              setJiraToken("");
              setConnectKind(null);
              setTracker("jira");
              void loadIssues("jira", query);
              toast("Jira connected");
            }).catch((err) => toast("Jira failed", String(err)));
          }}
        >
          <div className="row gap wrap">
            <input className="grow" placeholder="https://your-site.atlassian.net" value={jiraUrl} onChange={(e) => setJiraUrl(e.target.value)} />
            <input className="grow" placeholder="Account email" value={jiraEmail} onChange={(e) => setJiraEmail(e.target.value)} />
            <input className="grow" type="password" placeholder="Jira API token" value={jiraToken} onChange={(e) => setJiraToken(e.target.value)} />
            <button type="submit" className="btn primary small">Save Jira</button>
          </div>
        </form>
      )}

      <form
        className="row gap"
        onSubmit={(e) => {
          e.preventDefault();
          void loadIssues(tracker, query);
        }}
      >
        <input className="grow" placeholder="Filter issues by title…" value={query} onChange={(e) => setQuery(e.target.value)} />
        <button type="submit" className="btn small">
          <Search size={13} aria-hidden /> Search
        </button>
      </form>

      {loading && <Loading rows={3} label="Loading issues" />}

      <div className="grid two" style={{ alignItems: "start" }}>
        <div className="cards">
          {issues.map((it) => (
            <button
              key={it.url || it.key}
              type="button"
              className={`card ${selectedUrl === (it.url || it.key) ? "on" : ""}`}
              style={{ textAlign: "left" }}
              onClick={() => {
                const target = it.url || it.key;
                setSelectedUrl(target);
                void api.readIssue(target).then(setDetail).catch((err) => toast("Read failed", String(err)));
              }}
            >
              <div className="row between gap">
                <span className="mono small muted">{it.key}</span>
                <span className="chip small">{it.state}</span>
              </div>
              <div className="strong small" style={{ marginTop: 4 }}>{it.title}</div>
              {it.labels.length > 0 && (
                <div className="row gap wrap" style={{ marginTop: 6 }}>
                  {it.labels.slice(0, 4).map((l) => (
                    <span key={l} className="chip small muted">{l}</span>
                  ))}
                </div>
              )}
            </button>
          ))}
          {!loading && issues.length === 0 && (
            <div className="card muted small">No open issues found for {tracker}.</div>
          )}
        </div>

        {detail && (
          <div className="card stack" style={{ gap: 10 }}>
            <div className="row between gap wrap">
              <strong className="mono">{detail.details.issue.key ?? detail.details.issue.url}</strong>
              <div className="row gap">
                <a className="small muted row" style={{ gap: 4 }} href={detail.details.issue.url} target="_blank" rel="noreferrer">
                  Open <ExternalLink size={12} />
                </a>
                <button
                  type="button"
                  className="btn primary small"
                  onClick={() => void fixInRun(detail.details.issue.url, detail.prompt)}
                >
                  Fix in new run
                </button>
              </div>
            </div>
            <div className="strong">{detail.details.title}</div>
            {detail.details.body && (
              <pre className="small" style={{ whiteSpace: "pre-wrap", margin: 0, maxHeight: 240, overflow: "auto" }}>
                {detail.details.body}
              </pre>
            )}
            {detail.details.comments.length > 0 && (
              <div className="stack" style={{ gap: 6, borderTop: "1px solid var(--line)", paddingTop: 8 }}>
                <span className="small muted">Comments</span>
                {detail.details.comments.map((c, idx) => (
                  <div key={idx} className="small">
                    <strong>{c.author}:</strong> {c.body}
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function StatusBadge({ status }: { status: "running" | "done" | "failed" }) {
  return (
    <Badge tone={status === "done" ? "good" : status === "failed" ? "bad" : "busy"}>
      {status === "running" && <span className="pulse" aria-hidden />}
      {status}
    </Badge>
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
      <Field label="What to review" hint="A path, a repository URL or a pull request URL. Empty: this project.">
        <input value={target} onChange={(e) => setTarget(e.target.value)} placeholder="https://github.com/owner/repo/pull/12" spellCheck={false} />
      </Field>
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
      {reviewer === verifier && <p className="warning">The same harness checking its own report shares its blind spots.</p>}
      <Problem error={action.error} />
      <button className="primary" disabled={action.busy !== null}>
        {action.busy ? "Starting…" : "Start the review"}
      </button>
    </form>
  );
}

export function ReviewView({ id }: { id: string }) {
  const job = useLoad(() => api.review(id), [id], 4000);
  const [showRejected, setShowRejected] = useState(false);
  if (!job.data) return <div className="page">{job.error ? <Problem error={job.error} onRetry={job.reload} /> : <Loading rows={3} label="Opening the review" />}</div>;
  const j = job.data;
  const findings = j.report?.findings ?? [];
  const confirmed = findings.filter((f) => f.outcome === "confirmed");
  const rejected = findings.filter((f) => f.outcome === "rejected");

  return (
    <div className="page">
      <nav className="crumbs back-crumbs" aria-label="Breadcrumb">
        <Link to="/reviews">Reviews</Link>
        <span className="crumb-sep">/</span>
        <span className="mono crumb-here">{j.id}</span>
      </nav>
      <header className="review-head">
        <div className="row gap wrap">
          <h1 className="clip">{j.target.split("/").filter(Boolean).pop() ?? j.target}</h1>
          <StatusBadge status={j.status} />
        </div>
        <div className="mono small muted break">{j.target}</div>
        <div className="row wrap gap muted small review-meta">
          <span>
            {j.reviewer} reviewed, {j.verifier} checked
          </span>
          <span>{ago(j.at)}</span>
          {j.report && (
            <span className="mono">
              {j.report.base.slice(0, 10)}..{j.report.dirty ? "working tree" : j.report.head.slice(0, 10)}
            </span>
          )}
        </div>
      </header>
      {j.status === "running" && (
        <div className="banner status-strip" role="status">
          <Spinner label="Reviewing. This takes a few minutes." />
        </div>
      )}
      {j.error && <p className="error-line">{j.error}</p>}
      {j.status === "failed" && j.error !== "cancelled" && (
        <RsiPrompt kind="review" review={j.id} error={j.error} />
      )}
      {j.report && !j.report.reviewed && <Empty title="Nothing changed, so nothing was reviewed" icon={<GitCompare size={18} strokeWidth={1.5} />} />}
      {j.report?.reviewed && (
        <>
          <h2 className="section-title">
            {confirmed.length ? `${confirmed.length} confirmed finding${confirmed.length === 1 ? "" : "s"}` : "No finding held up"}
          </h2>
          <div className="list">
            {confirmed.map((finding, i) => (
              <FindingItem key={i} finding={finding} />
            ))}
          </div>
          {rejected.length > 0 && (
            <button className="link" onClick={() => setShowRejected(!showRejected)}>
              {showRejected ? "Hide" : "Show"} {rejected.length} finding{rejected.length === 1 ? "" : "s"} the verifier disproved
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
          <summary className="muted">The report as text</summary>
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
      {finding.why && <p className="muted small">Disproved: {finding.why}</p>}
    </div>
  );
}
