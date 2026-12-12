// Swarm Control Board: spawn parallel isolated-worktree workers from any run (Direct Agent or Swarm),
// watch live worker state/cost/diffs, merge finished branches back, kill runaway tasks, and share notes.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  CheckCircle2,
  CircleDot,
  GitBranch,
  GitMerge,
  MessageSquare,
  Plus,
  Send,
  Square,
  Trash2,
  XCircle,
} from "lucide-react";
import { api, type AgentEntry, type Provider, type RunDetail, type SwarmBoard, type SwarmWorker } from "../api";
import { ProviderPicker } from "../components/ProviderPicker";
import { usd } from "../format";
import { confirmDialog, toast } from "../overlay";
import { useProviders } from "../query";
import { Link } from "../router";
import { participants, statusWord, subagentRoute } from "./Flow";
import { shownPageState, type Surface } from "./model";

function elapsedLabel(startedAt?: string): string | null {
  if (!startedAt) return null;
  const start = Date.parse(startedAt);
  if (!Number.isFinite(start)) return null;
  const secs = Math.max(0, Math.round((Date.now() - start) / 1000));
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}m ${s}s`;
}

function WorkerGlyph({ state }: { state: string }) {
  if (state === "working" || state === "waiting") return <CircleDot size={13} className="agent-ico working" aria-hidden />;
  if (state === "done") return <CheckCircle2 size={13} className="agent-ico done" aria-hidden />;
  if (state === "killed") return <Square size={11} className="agent-ico stopped" aria-hidden />;
  return <XCircle size={13} className="agent-ico failed" aria-hidden />;
}

/** One board per open run. Stream batches × newly appended entries, with a
 * single refresh per matching batch. Only running workers need fallback polls. */
export function useWorkerBoard(id: string, entries: AgentEntry[], version: number, phase?: string) {
  const [board, update] = useState<SwarmBoard | null>(null);
  const [failed, setFailed] = useState(false);
  const request = useRef(0);
  const setBoard = useCallback((next: SwarmBoard) => {
    request.current++;
    update(next);
    setFailed(false);
  }, []);
  const reload = useCallback(async () => {
    const n = ++request.current;
    try {
      const next = await api.swarm(id);
      if (n === request.current) setBoard(next);
    } catch {
      if (n === request.current) setFailed(true);
    }
  }, [id, setBoard]);

  const cursor = useRef<{ entries: AgentEntry[]; seen: number; phase?: string }>({ entries, seen: 0 });
  useEffect(() => {
    const last = cursor.current;
    const same = last.entries === entries && entries.length >= last.seen;
    let changed = !same || phase !== last.phase;
    for (let i = same ? last.seen : 0; !changed && i < entries.length; i++) {
      changed = entries[i]!.kind.startsWith("swarm_");
    }
    cursor.current = { entries, seen: entries.length, phase };
    if (phase && changed) void reload();
  }, [entries, version, phase, reload]);

  const workers = useMemo(() => Object.values(board?.workers ?? {}), [board]);
  const active = useMemo(() => workers.filter((w) => w.state === "working" || w.state === "waiting").length, [workers]);
  useEffect(() => {
    if (!active || failed) return;
    const timer = window.setTimeout(() => void reload(), 2500);
    return () => window.clearTimeout(timer);
  }, [active, board, failed, reload]);
  return { active, board, failed, reload, setBoard, workers };
}

export function SwarmLens({
  id, detail, surfaces, later, workersState, onInspect, onReload,
}: {
  id: string;
  detail: RunDetail;
  surfaces: Surface[];
  later: boolean;
  workersState: ReturnType<typeof useWorkerBoard>;
  onInspect: (agent: string) => void;
  onReload: () => void;
}) {
  const { board, workers, setBoard, reload, failed } = workersState;
  // Changed turn snapshots × participants. One page map avoids a scan for each unit.
  const pages = useMemo(() => new Map(detail.pages.map((p) => [p.id, p.state])), [detail.pages]);
  const roster = useMemo(() => participants(surfaces, detail.mode, detail.phase, later)
    .filter((s) => s.id !== "runtime" && !s.id.startsWith("swarm/")), [surfaces, detail.mode, detail.phase, later]);
  const [busy, setBusy] = useState<string | null>(null);

  // Add worker form
  const [showAdd, setShowAdd] = useState(false);
  const providers = useProviders(showAdd);
  const providerList: Provider[] = providers.data ?? [];
  const [name, setName] = useState("specialist-1");
  const [brief, setBrief] = useState("");
  const [workspace, setWorkspace] = useState<"worktree" | "inherit">("worktree");
  const [pick, setPick] = useState<{ harness: string; model: string | null }>({
    harness: detail.roles.worker,
    model: detail.models.worker ?? null,
  });

  // Board post / title state
  const [titleEdit, setTitleEdit] = useState("");
  const [editingTitle, setEditingTitle] = useState(false);
  const [postText, setPostText] = useState("");
  const postInput = useRef<HTMLInputElement>(null);

  const spawnWorker = async () => {
    const cleanName = name.trim().replace(/\s+/g, "-");
    if (!cleanName || !brief.trim()) {
      toast("Enter a worker name and an assignment");
      return;
    }
    setBusy("add");
    try {
      const next = await api.postSwarm(id, {
        action: "add",
        name: cleanName,
        brief: brief.trim(),
        harness: pick.harness,
        model: pick.model ?? undefined,
        workspace,
      });
      setBoard(next);
      setBrief("");
      setShowAdd(false);
      // Bump default worker name cleanly
      const idx = Object.keys(next.workers ?? {}).length + 1;
      setName(`specialist-${idx}`);
      toast("Worker started", `@${cleanName} (${pick.harness})`, 2500);
      onReload();
    } catch {
      toast("Could not start worker", "Check the worker list and try again.");
    } finally {
      setBusy(null);
    }
  };

  const mergeWorker = async (w: SwarmWorker) => {
    const ok = await confirmDialog({
      title: `Merge @${w.name}?`,
      body: `Merge isolated branch ${w.branch ?? w.name} back into the project checkout and clean up its worktree.`,
      confirmLabel: "Merge changes",
    });
    if (!ok) return;
    setBusy(`merge:${w.name}`);
    try {
      const next = await api.postSwarm(id, { action: "merge", worker: w.name });
      setBoard(next);
      toast("Merged worker", `@${w.name}`, 2500);
      onReload();
    } catch {
      toast("Merge failed", "Check the worker list and try again.");
    } finally {
      setBusy(null);
    }
  };

  const killWorker = async (w: SwarmWorker) => {
    const ok = await confirmDialog({
      title: `Stop @${w.name}?`,
      body: "Stops the running task immediately and removes its temporary worktree.",
      confirmLabel: "Stop worker",
      danger: true,
    });
    if (!ok) return;
    setBusy(`kill:${w.name}`);
    try {
      const next = await api.postSwarm(id, { action: "kill", worker: w.name });
      setBoard(next);
      toast("Stopped worker", `@${w.name}`, 2200);
      onReload();
    } catch {
      toast("Could not stop worker", "Check the worker list and try again.");
    } finally {
      setBusy(null);
    }
  };

  const postBoard = async () => {
    if (!postText.trim()) return;
    setBusy("post");
    try {
      const next = await api.postSwarm(id, { action: "post", message: postText.trim() });
      setBoard(next);
      setPostText("");
      onReload();
    } catch {
      toast("Could not post update", "Check the worker list and try again.");
    } finally {
      setBusy(null);
    }
  };

  const saveTitle = async () => {
    if (!titleEdit.trim()) return;
    setBusy("title");
    try {
      const next = await api.postSwarm(id, { action: "title", title: titleEdit.trim() });
      setBoard(next);
      setEditingTitle(false);
    } catch {
      toast("Could not update group name", "Check the worker list and try again.");
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="swarm-lens" data-testid="swarm-lens">
      <section className="run-roster" aria-label="Run agents">
        <h2>{later ? "Agents this turn" : "Run agents"}</h2>
        {!roster.length && <p className="muted">{detail.active ? "Waiting for the first agent to start." : "No agent activity was recorded for this turn."}</p>}
        {roster.map((s) => {
          const page = s.page && !s.calls.length ? shownPageState(pages.get(s.page), detail) : undefined;
          const state = page ?? statusWord(s, detail.phase);
          const summary = s.statusLine || (s.calls.length ? s.summary.headline : "");
          return (
            <div className="run-participant" key={s.id}>
              <div>
                <strong>{s.title}</strong>
                {summary && <p>{summary}</p>}
              </div>
              <span>{state}</span>
              {s.role === "subagent" ? (
                <Link to={subagentRoute(id, s.id)}>Open</Link>
              ) : s.calls.length > 0 && (
                <button type="button" className="ghost small" aria-label={`Inspect ${s.title}`} onClick={() => onInspect(s.id)}>Inspect</button>
              )}
            </div>
          );
        })}
      </section>
      {failed && (
        <div role="alert" className="row gap wrap">
          {board ? "Worker updates are unavailable. Showing the last update." : "Couldn’t load additional workers."}
          <button type="button" className="small" onClick={() => void reload()}>Retry</button>
        </div>
      )}
      {!board && !failed && <p role="status" className="muted small">Loading additional workers…</p>}
      {board && <>
        <header className="swarm-header">
          <div className="row between gap wrap">
            <div className="row gap">
              {editingTitle ? (
                <form
                  className="row gap"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void saveTitle();
                  }}
                >
                  <input
                    type="text"
                    value={titleEdit}
                    onChange={(e) => setTitleEdit(e.target.value)}
                    aria-label="Group name"
                    autoFocus
                  />
                  <button type="submit" className="small primary" disabled={busy === "title"}>
                    Save
                  </button>
                  <button type="button" className="small ghost" onClick={() => setEditingTitle(false)}>
                    Cancel
                  </button>
                </form>
              ) : (
                <div>
                  <h2 className="swarm-title">
                    {board.title || "Additional workers"}{" "}
                    <button
                      type="button"
                      className="link small muted"
                      onClick={() => {
                        setTitleEdit(board.title ?? "");
                        setEditingTitle(true);
                      }}
                    >
                      Rename
                    </button>
                  </h2>
                  <p className="muted small">
                    {workers.length === 0
                      ? "Assign another task to run in parallel."
                      : `${workers.filter((w) => w.state === "working").length} working · ${workers.filter((w) => w.state === "done").length} finished · ${workers.length} total`}
                  </p>
                </div>
              )}
            </div>
            <button
              type="button"
              className="primary small"
              data-testid="swarm-add-toggle"
              onClick={() => setShowAdd((v) => !v)}
            >
              <Plus size={13} aria-hidden /> Add worker
            </button>
          </div>

          {showAdd && (
            <div className="swarm-spawn-box" data-testid="swarm-spawn-form">
              <div className="swarm-spawn-row">
                <label className="swarm-field">
                  <span className="small muted">Worker name</span>
                  <input
                    type="text"
                    className="mono"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="e.g. api-refactor"
                    data-testid="swarm-worker-name"
                  />
                </label>
                <label className="swarm-field">
                  <span className="small muted">Workspace</span>
                  <select
                    value={workspace}
                    onChange={(e) => setWorkspace(e.target.value === "inherit" ? "inherit" : "worktree")}
                    data-testid="swarm-worker-workspace"
                  >
                    <option value="worktree">Separate worktree</option>
                    <option value="inherit">Current project (read-only)</option>
                  </select>
                </label>
                <div className="swarm-field">
                  <span className="small muted">Provider / model</span>
                  <ProviderPicker
                    label="Worker provider"
                    variant="pill"
                    providers={providerList}
                    loading={providers.isLoading}
                    value={pick}
                    onChange={setPick}
                    compact
                  />
                </div>
              </div>
              <textarea
                rows={3}
                value={brief}
                onChange={(e) => setBrief(e.target.value)}
                aria-label="Assignment" placeholder="What should this worker do?"
                data-testid="swarm-worker-brief"
              />
              <div className="row between">
                <span className="muted small">
                  {workspace === "worktree" ? "Review and merge the changes when the worker finishes." : "The worker can read project files."}
                </span>
                <div className="row gap">
                  <button type="button" className="ghost small" onClick={() => setShowAdd(false)}>
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy === "add" || !name.trim() || !brief.trim()}
                    onClick={() => void spawnWorker()}
                    data-testid="swarm-worker-submit"
                  >
                    {busy === "add" ? "Starting…" : "Launch worker"}
                  </button>
                </div>
              </div>
            </div>
          )}
        </header>

        {/* Roster Grid */}
        {workers.length > 0 ? (
          <section className="swarm-grid" aria-label="Additional workers" data-testid="swarm-workers-grid">
            {workers.map((w) => {
              const elapsed = w.state === "working" ? elapsedLabel(w.started_at) : null;
              return (
                <article key={w.name} className={`swarm-worker st-${w.state}`} data-testid={`swarm-worker-${w.name}`}>
                  <header className="row between gap">
                    <div className="row gap">
                      <WorkerGlyph state={w.state} />
                      <strong className="mono">@{w.name}</strong>
                      <span className="muted">{w.state}{elapsed ? ` · ${elapsed}` : ""}</span>
                    </div>
                    <span className="mono small muted">
                      {w.harness}{w.model ? ` · ${w.model}` : ""}
                    </span>
                  </header>

                  <div className="swarm-worker-meta mono small muted">
                    <span>
                      <GitBranch size={11} aria-hidden /> {w.branch ?? w.workspace}
                    </span>
                    {w.diff_stat && <span className="diff-add">{w.diff_stat}</span>}
                    {w.tokens > 0 && <span>{w.tokens.toLocaleString()} tok</span>}
                    {w.cost_usd != null && w.cost_usd > 0 && <span>{usd(w.cost_usd)}</span>}
                  </div>

                  {w.summary && <p className="swarm-worker-summary small">{w.summary}</p>}

                  <footer className="row between gap wrap">
                    <div className="row gap">
                      <button
                        type="button"
                        className="ghost small"
                        onClick={() => {
                          setPostText((cur) => (cur.includes(`@${w.name}`) ? cur : `@${w.name} ${cur}`));
                          const input = postInput.current;
                          if (input) {
                            input.closest("details")?.setAttribute("open", "");
                            input.focus();
                          }
                        }}
                      >
                        <MessageSquare size={12} aria-hidden /> @mention
                      </button>
                      {w.branch && !w.merged && w.state !== "killed" && (
                        <button
                          type="button"
                          className="small primary"
                          disabled={busy !== null || w.state === "working" || w.state === "waiting"}
                          onClick={() => void mergeWorker(w)}
                          data-testid={`swarm-merge-${w.name}`}
                        >
                          <GitMerge size={12} aria-hidden /> {busy === `merge:${w.name}` ? "Merging…" : "Merge branch"}
                        </button>
                      )}
                      {w.merged && <span className="muted">Merged</span>}
                    </div>
                    {w.state === "working" || w.state === "waiting" ? (
                      <button
                        type="button"
                        className="ghost small danger"
                        disabled={busy !== null}
                        onClick={() => void killWorker(w)}
                        data-testid={`swarm-kill-${w.name}`}
                      >
                        <Trash2 size={12} aria-hidden /> Stop
                      </button>
                    ) : null}
                  </footer>
                </article>
              );
            })}
          </section>
        ) : null}

        {/* Shared Message Board */}
        <details className="swarm-board" open={workers.length > 0 || board.posts.length > 0} data-testid="swarm-board">
          <summary>Worker messages{board.posts.length > 0 ? ` · ${board.posts.length}` : ""}</summary>
          {board.posts.length > 0 && (
            <ol className="swarm-posts">
              {board.posts.map((p) => (
                <li key={p.seq} className="swarm-post">
                  <span className="mono swarm-post-author">@{p.author}</span>
                  <span className="swarm-post-msg">{p.message}</span>
                </li>
              ))}
            </ol>
          )}
          <form
            className="swarm-post-form"
            onSubmit={(e) => {
              e.preventDefault();
              void postBoard();
            }}
          >
            <input
              type="text"
              ref={postInput}
              value={postText}
              onChange={(e) => setPostText(e.target.value)}
              aria-label="Worker message" placeholder="Write to the workers…"
              data-testid="swarm-post-input"
            />
            <button type="submit" className="primary small" disabled={busy !== null || !postText.trim()} data-testid="swarm-post-send">
              <Send size={12} aria-hidden /> Post
            </button>
          </form>
        </details>
      </>}
    </div>
  );
}
