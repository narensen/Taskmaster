import { useMemo } from "react";
import { Archive, ArchiveRestore, CheckCircle2, CircleAlert, FileDiff, Pin, PinOff, Play } from "lucide-react";
import type { RunSummary } from "../api";
import { isUnpriced, phaseLabel, tokens, usd } from "../format";
import { markRunSeen } from "../prefs";
import { Link } from "../router";
import { flagsOf, toggleFlag, type Group } from "../runs";

interface ColumnDef {
  id: string;
  title: string;
  empty: string;
  tone: string;
  items: { run: RunSummary; group: Group }[];
}

export function RunKanbanBoard({
  list,
  folder,
}: {
  list: { run: RunSummary; group: Group }[];
  folder: string | null;
}) {
  const columns = useMemo<ColumnDef[]>(() => {
    const needsYou: { run: RunSummary; group: Group }[] = [];
    const working: { run: RunSummary; group: Group }[] = [];
    const ready: { run: RunSummary; group: Group }[] = [];
    const settled: { run: RunSummary; group: Group }[] = [];

    for (const item of list) {
      const { run, group } = item;
      if (group === "Needs you") {
        needsYou.push(item);
      } else if (group === "Working") {
        working.push(item);
      } else if (group === "Settled" || (run.merged && run.merge_commit)) {
        settled.push(item);
      } else {
        ready.push(item);
      }
    }

    return [
      {
        id: "needs",
        title: "Needs you",
        empty: "No waiting plans or approvals",
        tone: "ask",
        items: needsYou,
      },
      {
        id: "working",
        title: "In progress",
        empty: "No runs currently executing",
        tone: "live",
        items: working,
      },
      {
        id: "ready",
        title: "Ready to review",
        empty: "Completed runs awaiting review appear here",
        tone: "ready",
        items: ready,
      },
      {
        id: "settled",
        title: "Shipped / Settled",
        empty: "Merged and settled runs land here",
        tone: "done",
        items: settled,
      },
    ];
  }, [list]);

  return (
    <div className="kanban-board" data-testid="run-kanban-board" role="region" aria-label="Run Mission Board">
      {columns.map((col) => (
        <section key={col.id} className="kanban-col" data-kanban-col={col.id} aria-label={col.title}>
          <header className="kanban-col-head">
            <span className={`kanban-dot tone-${col.tone}`} aria-hidden />
            <h3 className="kanban-col-title">{col.title}</h3>
            <span className="kanban-col-count mono">{col.items.length}</span>
          </header>
          <div className="kanban-col-body">
            {col.items.length === 0 ? (
              <div className="kanban-empty small muted">{col.empty}</div>
            ) : (
              col.items.map(({ run }) => {
                const flags = flagsOf(run);
                const passed = run.pages.filter((p) => p.state === "passed").length;
                const spend = isUnpriced(run.spent) ? `${tokens(run.spent.tokens)} tok` : usd(run.spent.cost_usd);
                return (
                  <article key={run.id} className="kanban-card" data-testid={`kanban-card-${run.id}`}>
                    <div className="kanban-card-top">
                      <Link
                        morph
                        to={`/runs/${encodeURIComponent(run.id)}`}
                        onClick={() => markRunSeen(run)}
                        className="kanban-card-title clip"
                      >
                        {run.id}
                      </Link>
                      {run.needs_you || run.phase === "awaiting_approval" ? (
                        <CircleAlert size={13} className="kanban-state-ico ask" aria-label="Needs you" />
                      ) : run.active ? (
                        <Play size={12} className="kanban-state-ico live" aria-label="Running" />
                      ) : run.phase === "done" ? (
                        <CheckCircle2 size={13} className="kanban-state-ico good" aria-label="Done" />
                      ) : null}
                    </div>
                    {run.prompt_head && <p className="kanban-card-prompt">{run.prompt_head}</p>}
                    <div className="kanban-card-meta mono">
                      <span>{phaseLabel(run)}</span>
                      {run.pages.length > 0 && (
                        <span>
                          · {passed}/{run.pages.length} pages
                        </span>
                      )}
                      <span>· {spend}</span>
                    </div>
                    <div className="kanban-card-foot">
                      <span className="kanban-branch clip mono" title={run.branch || folder || undefined}>
                        {run.branch || folder || "workspace"}
                      </span>
                      <div className="kanban-card-acts">
                        <Link
                          to={`/runs/${encodeURIComponent(run.id)}?lens=review`}
                          onClick={() => markRunSeen(run)}
                          className="icon"
                          title="Inspect diff & review"
                          aria-label={`Review ${run.id}`}
                        >
                          <FileDiff size={13} aria-hidden />
                        </Link>
                        <button
                          type="button"
                          className="icon"
                          title={flags.pinned ? "Unpin" : "Pin"}
                          aria-label={flags.pinned ? `Unpin ${run.id}` : `Pin ${run.id}`}
                          onClick={() => toggleFlag(run, "pinned")}
                        >
                          {flags.pinned ? <PinOff size={13} aria-hidden /> : <Pin size={13} aria-hidden />}
                        </button>
                        <button
                          type="button"
                          className="icon"
                          title={flags.archived ? "Unarchive" : "Archive"}
                          aria-label={flags.archived ? `Unarchive ${run.id}` : `Archive ${run.id}`}
                          onClick={() => toggleFlag(run, "archived")}
                        >
                          {flags.archived ? <ArchiveRestore size={13} aria-hidden /> : <Archive size={13} aria-hidden />}
                        </button>
                      </div>
                    </div>
                  </article>
                );
              })
            )}
          </div>
        </section>
      ))}
    </div>
  );
}
