import { useEffect, useMemo, useState } from "react";
import { ArrowLeft, Bot, Search, ShieldCheck, SquareTerminal } from "lucide-react";
import { api, type ComputerSession } from "../api";
import { subscribeComputerStream } from "../computerStream";
import { BotMarkdown } from "../components/BotMarkdown";
import { Link } from "../router";
import {
  AgentActivity,
  Since,
  StatusGlyph,
  SubagentInlineLink,
  botSubagentRoute,
  byline,
  formatDuration,
  statusWord,
  subagentRoute,
} from "../run/Flow";
import { turnSurfaces, useRun, useSurfaces, useTurns, type Surface } from "../run/model";
import { Rich } from "../paths";
import { Loading, Problem, useAction } from "../ui";
import "./SubagentView.css";
import { usd } from "../format";

function SubagentHeaderIcon({ kind }: { kind?: string }) {
  const k = (kind ?? "").toLowerCase();
  const Icon =
    k === "research"
      ? Search
      : k === "review"
        ? ShieldCheck
        : k === "test" || k === "implementation"
          ? SquareTerminal
          : Bot;
  return <Icon size={16} strokeWidth={1.8} className="subagent-page-ico" aria-hidden />;
}

type RunAgent = { runId: string; subId: string };

export function RunSubagentView(props: RunAgent) {
  const [attempt, retry] = useState(0);
  // A failed transcript request needs the event and transcript windows again, as well as metadata.
  return <RunActivity key={attempt} {...props} retry={() => retry(attempt + 1)} />;
}

function RunActivity({ runId, subId, retry }: RunAgent & { retry: () => void }) {
  const { detail, entries, entriesVersion, events, ledger, error, hasOlder, loadOlder, loadingOlder } = useRun(runId);
  const history = useAction();
  const ledgerEntries = useMemo(() => ledger?.entries ?? [], [ledger]);
  const turns = useTurns(entries, entriesVersion, events, detail);
  const current = turns[turns.length - 1];
  const turnLedger = useMemo(
    () => (current?.at ? ledgerEntries.filter((e) => e.at >= current.at!) : ledgerEntries),
    [ledgerEntries, current?.at],
  );
  const currentSurfaces = useSurfaces(detail, entries, turnLedger, entriesVersion, current?.start ?? 0);

  const allSubagents = useMemo(() => {
    const byId = new Map<string, Surface>();
    if (detail) {
      for (let i = 0; i < turns.length - 1; i++) {
        const t = turns[i]!;
        const until = turns[i + 1]?.at ?? null;
        for (const s of turnSurfaces(entries, t, detail, ledgerEntries, until)) {
          if (s.role === "subagent") byId.set(s.id, s);
        }
      }
    }
    for (const s of currentSurfaces) {
      if (s.role === "subagent") byId.set(s.id, s);
    }
    return [...byId.values()];
  }, [detail, turns, entries, ledgerEntries, currentSurfaces]);

  const surface = useMemo(() => {
    return allSubagents.find((s) => s.id === subId) ?? currentSurfaces.find((s) => s.id === subId) ?? null;
  }, [allSubagents, currentSurfaces, subId]);

  const children = useMemo(() => {
    if (!surface) return [];
    return allSubagents.filter((s) => s.parent === surface.id);
  }, [allSubagents, surface]);

  const siblings = useMemo(() => {
    if (!surface) return allSubagents;
    return allSubagents.filter((s) => s.parent === surface.parent);
  }, [allSubagents, surface]);

  if (error || !detail || !surface) {
    return (
      <div className="page subagent-page" data-testid="subagent-page">
        <Link to={`/runs/${encodeURIComponent(runId)}`} className="subagent-back-link">
          <ArrowLeft size={14} aria-hidden /> Back to run
        </Link>
        <h1>Subagent</h1>
        {error ? <Problem error="Couldn’t load this subagent’s activity." onRetry={retry} />
          : !detail ? <Loading rows={3} label="Loading subagent" />
          : hasOlder ? <div className="stack">
            <p>This subagent may be in an earlier part of the run.</p>
            {!!history.error && <Problem error="Couldn’t load earlier activity." />}
            <button disabled={loadingOlder} onClick={() => void history.run("history", loadOlder)}>
              {loadingOlder ? "Loading…" : "Load earlier activity"}
            </button>
          </div> : <p className="muted">This run has no recorded activity for that subagent.</p>}
      </div>
    );
  }

  const state = statusWord(surface, detail.phase);
  const openCall = surface.calls.length ? surface.calls[surface.calls.length - 1] : undefined;
  const running = openCall && !openCall.end && surface.state === "working" ? openCall : undefined;
  const dur = !running ? formatDuration(surface.summary.latestStart, surface.summary.latestEnd) : null;
  const brief = surface.calls.find((c) => c.brief?.trim())?.brief?.trim();
  const modelLine = byline(surface, detail);

  return (
    <div className="page subagent-page" data-testid="subagent-page">
      <div className="subagent-nav-row">
        <Link to={`/runs/${encodeURIComponent(runId)}`} className="subagent-back-link" data-testid="subagent-back">
          <ArrowLeft size={14} aria-hidden /> Back to run
        </Link>
        {surface.parent && surface.parent.startsWith("delegate") && (
          <Link to={subagentRoute(runId, surface.parent)} className="subagent-back-link">
            Parent subagent
          </Link>
        )}
      </div>

      {siblings.length > 1 && (
        <details className="subagent-switcher">
          <summary>Other subagents ({siblings.length - 1})</summary>
          <nav className="subagent-siblings" aria-label="Other subagents">
            {siblings.filter(sib => sib.id !== surface.id).map((sib) => (
              <Link
                key={sib.id}
                to={subagentRoute(runId, sib.id)}
                className="subagent-sibling-link"
              >
                <StatusGlyph state={statusWord(sib, detail.phase)} />
                <span className="clip">{sib.title}</span>
              </Link>
            ))}
          </nav>
        </details>
      )}

      <header className="subagent-page-head">
        <div className="subagent-page-title-row">
          <SubagentHeaderIcon kind={surface.subagentKind} />
          <h1>{surface.title}</h1>
          <StatusGlyph state={state} />
          <span className="muted">{state}</span>
          {running && <Since at={running.at} />}
          {!running && dur && <span className="mono muted small">{dur}</span>}
        </div>
        <div className="subagent-page-meta mono small muted">
          {surface.subagentKind && <span>{surface.subagentKind}</span>}
          {surface.isolation === "worktree" && <span>isolated worktree</span>}
          {modelLine && <span>{modelLine}</span>}
          {surface.cost > 0 && <span>{usd(surface.cost)}</span>}
        </div>
        {surface.summary.headline && (
          <p className="subagent-page-headline">{surface.summary.headline}</p>
        )}
      </header>

      {brief && (
        <section className="subagent-brief">
          <div className="subagent-section-label">Task</div>
          <div className="subagent-brief-body">
            <Rich text={brief} />
          </div>
        </section>
      )}

      {children.length > 0 && (
        <section className="subagent-children">
          <div className="subagent-section-label">Nested subagents ({children.length})</div>
          <div className="subagent-children-list">
            {children.map((c) => (
              <div key={c.id} className="subagent-row-line">
                <StatusGlyph state={statusWord(c, detail.phase)} />
                <SubagentInlineLink
                  runId={runId}
                  subagent={{
                    id: c.id,
                    title: c.title,
                    kind: c.subagentKind,
                    state: c.state === "failed" ? "failed" : c.state === "done" ? "done" : "working",
                  }}
                />
                <span className="muted clip">{c.summary.headline}</span>
              </div>
            ))}
          </div>
        </section>
      )}

      <section className="subagent-body">
        <AgentActivity runId={runId} surface={surface} force={true} />
      </section>
    </div>
  );
}

export function BotSubagentView({ sessionId, agentId }: { sessionId: string; agentId: string }) {
  const [session, setSession] = useState<ComputerSession | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const retry = () => { setFailed(false); setAttempt(attempt + 1); };

  useEffect(() => {
    let cancelled = false;
    let stop: (() => void) | undefined;
    let timer = 0;
    let inFlight = false;
    let pending = false;
    let revision = 0;
    const close = () => {
      cancelled = true;
      stop?.();
      clearTimeout(timer);
    };
    const fail = () => {
      if (cancelled) return;
      setFailed(true);
      close();
    };
    const apply = (next: ComputerSession) => {
      if (cancelled) return;
      revision++;
      setSession(next);
      if (next.status !== "running") close();
    };
    // Open subagent views × stream events/sec. Ignore parent text and coalesce activity
    // into at most one session read per second, never overlapping a previous read.
    const schedule = () => {
      if (cancelled || timer) return;
      if (inFlight) { pending = true; return; }
      timer = window.setTimeout(() => {
        timer = 0;
        void refresh();
      }, 1000);
    };
    const refresh = async () => {
      const before = revision;
      inFlight = true;
      try {
        const next = await api.getComputerSession(sessionId);
        if (before === revision) apply(next);
        if (!cancelled && !stop) {
          stop = subscribeComputerStream(sessionId, {
            onSnapshot: apply,
            onEvent: name => {
              if (name !== "text_delta" && name !== "thought_delta") schedule();
            },
            onError: fail,
          });
        }
      } catch {
        if (before === revision) fail();
      } finally {
        inFlight = false;
        if (pending) { pending = false; schedule(); }
      }
    };
    void refresh();
    return close;
  }, [sessionId, attempt]);

  const backTo = session?.bot_id
    ? `/bots?bot=${encodeURIComponent(session.bot_id)}&session=${encodeURIComponent(sessionId)}`
    : `/bots?session=${encodeURIComponent(sessionId)}`;

  const sp = session?.agents.find((a) => a.id === agentId);
  const siblings = session?.agents.filter((a) => a.id !== "main") ?? [];
  const warning = failed && <Problem error={session ? "Live updates stopped. Showing the last activity." : "Couldn’t load this bot conversation."} onRetry={retry} />;
  if (!session || !sp) {
    return (
      <div className="page subagent-page" data-testid="bot-subagent-page">
        <Link to={backTo} className="subagent-back-link">
          <ArrowLeft size={14} aria-hidden /> Back to bot chat
        </Link>
        <h1>Subagent</h1>
        {warning || (session ? <p className="muted">This conversation has no recorded activity for that subagent.</p>
          : <Loading rows={3} label="Loading subagent" />)}
      </div>
    );
  }

  return (
    <div className="page subagent-page" data-testid="bot-subagent-page">
      <div className="subagent-nav-row">
        <Link to={backTo} className="subagent-back-link" data-testid="bot-subagent-back">
          <ArrowLeft size={14} aria-hidden /> Back to bot chat
        </Link>
      </div>

      {warning}
      {siblings.length > 1 && (
        <details className="subagent-switcher">
          <summary>Other subagents ({siblings.length - 1})</summary>
          <nav className="subagent-siblings" aria-label="Other subagents">
            {siblings.filter(sib => sib.id !== sp.id).map((sib) => (
              <Link
                key={sib.id}
                to={botSubagentRoute(sessionId, sib.id)}
                className="subagent-sibling-link"
              >
                <span className="clip">{sib.name}</span>
                <span className="muted small">· {sib.status}</span>
              </Link>
            ))}
          </nav>
        </details>
      )}

      <header className="subagent-page-head">
        <div className="subagent-page-title-row">
          <SubagentHeaderIcon kind={sp.role} />
          <h1>{sp.name}</h1>
          <span className="muted">{sp.status}</span>
        </div>
        <div className="subagent-page-meta mono small muted">
          <span>{sp.role}</span>
          {sp.harness && <span>{sp.harness}{sp.model ? ` · ${sp.model}` : ""}</span>}
        </div>
      </header>

      {sp.task && (
        <section className="subagent-brief">
          <div className="subagent-section-label">Task</div>
          <div className="subagent-brief-body">
            <Rich text={sp.task} />
          </div>
        </section>
      )}

      {sp.activity && sp.activity.length > 0 && (
        <section className="subagent-brief">
          <div className="subagent-section-label">Activity</div>
          <ul className="comp-trail-list">
            {sp.activity.map((line, idx) => (
              <li key={idx}>{line}</li>
            ))}
          </ul>
        </section>
      )}

      {sp.report && (
        <section className="subagent-body">
          <div className="subagent-section-label">Report</div>
          <BotMarkdown text={sp.report} />
        </section>
      )}
    </div>
  );
}
