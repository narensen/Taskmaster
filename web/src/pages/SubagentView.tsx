// Dedicated page for inspecting an individual coding-run or bot subagent (T3 Code thread UX),
// reached by clicking an inline subagent link without cluttering the parent conversation.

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
import { Problem } from "../ui";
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

export function RunSubagentView({ runId, subId }: { runId: string; subId: string }) {
  const { detail, entries, entriesVersion, events, ledger, error } = useRun(runId);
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

  if (error) {
    return (
      <div className="page subagent-page">
        <div className="subagent-nav-row">
          <Link to={`/runs/${encodeURIComponent(runId)}`} className="subagent-back-link">
            <ArrowLeft size={14} aria-hidden /> Back to run
          </Link>
        </div>
        <Problem error={error} />
      </div>
    );
  }

  if (!detail || !surface) {
    return (
      <div className="page subagent-page" data-testid="subagent-page">
        <div className="subagent-nav-row">
          <Link to={`/runs/${encodeURIComponent(runId)}`} className="subagent-back-link">
            <ArrowLeft size={14} aria-hidden /> Back to run
          </Link>
        </div>
        <p className="muted">{detail ? `Subagent \`${subId}\` not found yet.` : "Loading subagent…"}</p>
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
        <div className="subagent-siblings" aria-label="Sibling subagents">
          {siblings.map((sib) => (
            <Link
              key={sib.id}
              to={subagentRoute(runId, sib.id)}
              className={`subagent-sibling-link ${sib.id === surface.id ? "active" : ""}`}
            >
              <StatusGlyph state={statusWord(sib, detail.phase)} />
              <span className="clip">{sib.title}</span>
            </Link>
          ))}
        </div>
      )}

      <header className="subagent-page-head">
        <div className="subagent-page-title-row">
          <SubagentHeaderIcon kind={surface.subagentKind} />
          <h1>{surface.title}</h1>
          <StatusGlyph state={state} />
          <span className="flow-state">{state}</span>
          {running && <Since at={running.at} />}
          {!running && dur && <span className="mono muted small">{dur}</span>}
        </div>
        <div className="subagent-page-meta mono small muted">
          <span>{surface.id}</span>
          {surface.subagentKind && <span>kind: {surface.subagentKind}</span>}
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
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    let stopStream: (() => void) | null = null;
    void api
      .getComputerSession(sessionId)
      .then((s) => {
        if (cancelled) return;
        setSession(s);
        if (s.status === "running") {
          stopStream = subscribeComputerStream(sessionId, {
            onSnapshot: (snap) => {
              if (!cancelled) setSession(snap);
            },
            onEvent: () => {
              if (cancelled) return;
              void api.getComputerSession(sessionId).then((fresh) => {
                if (!cancelled) setSession(fresh);
              }, () => {});
            },
          });
        }
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
      stopStream?.();
    };
  }, [sessionId]);

  const backTo = session?.bot_id
    ? `/bots?bot=${encodeURIComponent(session.bot_id)}&session=${encodeURIComponent(sessionId)}`
    : `/bots?session=${encodeURIComponent(sessionId)}`;

  if (error) {
    return (
      <div className="page subagent-page">
        <div className="subagent-nav-row">
          <Link to={backTo} className="subagent-back-link">
            <ArrowLeft size={14} aria-hidden /> Back to bot chat
          </Link>
        </div>
        <Problem error={error} />
      </div>
    );
  }

  const sp = session?.agents.find((a) => a.id === agentId);
  const siblings = session?.agents.filter((a) => a.id !== "main") ?? [];
  if (!session || !sp) {
    return (
      <div className="page subagent-page" data-testid="bot-subagent-page">
        <div className="subagent-nav-row">
          <Link to={backTo} className="subagent-back-link">
            <ArrowLeft size={14} aria-hidden /> Back to bot chat
          </Link>
        </div>
        <p className="muted">{session ? `Subagent \`${agentId}\` not found.` : "Loading subagent…"}</p>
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

      {siblings.length > 1 && (
        <div className="subagent-siblings" aria-label="Session subagents">
          {siblings.map((sib) => (
            <Link
              key={sib.id}
              to={botSubagentRoute(sessionId, sib.id)}
              className={`subagent-sibling-link ${sib.id === sp.id ? "active" : ""}`}
            >
              <span className="clip">{sib.name}</span>
              <span className="muted small">· {sib.status}</span>
            </Link>
          ))}
        </div>
      )}

      <header className="subagent-page-head">
        <div className="subagent-page-title-row">
          <SubagentHeaderIcon kind={sp.role} />
          <h1>{sp.name}</h1>
          <span className={`comp-status-tag comp-status-${sp.status}`}>{sp.status}</span>
        </div>
        <div className="subagent-page-meta mono small muted">
          <span>role: {sp.role}</span>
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
          <BotMarkdown text={sp.report} />
        </section>
      )}
    </div>
  );
}
