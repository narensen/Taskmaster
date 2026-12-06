// Swarm Control Board: spawn parallel isolated-worktree workers from any run (Direct Agent or Swarm),
// watch live worker state/cost/diffs, merge finished branches back, kill runaway tasks, and share notes.

import { useCallback, useEffect, useState } from "react";
import {
  CheckCircle2,
  CircleDot,
  GitBranch,
  GitMerge,
  MessageSquare,
  Network,
  Plus,
  Send,
  Square,
  Trash2,
  XCircle,
} from "lucide-react";
import { api, type Provider, type RunDetail, type SwarmBoard, type SwarmWorker } from "../api";
import { ProviderPicker } from "../components/ProviderPicker";
import { usd } from "../format";
import { confirmDialog, toast } from "../overlay";
import { useProviders } from "../query";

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

export function SwarmLens({
  id,
  detail,
  signal,
  onReload,
}: {
  id: string;
  detail: RunDetail;
  signal: number;
  onReload: () => void;
}) {
  const providers = useProviders();
  const providerList: Provider[] = providers.data ?? [];
  const [board, setBoard] = useState<SwarmBoard>({ workers: {}, posts: [] });
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [, setTick] = useState(0);

  // Add worker form
  const [showAdd, setShowAdd] = useState(false);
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

  const load = useCallback(() => {
    api
      .swarm(id)
      .then((b) => setBoard(b))
      .catch(() => {})
      .finally(() => setLoading(false));
  }, [id]);

  useEffect(() => {
    load();
  }, [load, signal]);

  const workers = Object.values(board.workers ?? {});
  const anyWorking = workers.some((w) => w.state === "working" || w.state === "waiting");

  useEffect(() => {
    if (!anyWorking) return;
    const t = window.setInterval(() => {
      setTick((v) => v + 1);
      load();
    }, 2500);
    return () => window.clearInterval(t);
  }, [anyWorking, load]);

  const spawnWorker = async () => {
    const cleanName = name.trim().replace(/\s+/g, "-");
    if (!cleanName || !brief.trim()) {
      toast("Worker needs a name and assignment brief");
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
      toast("Swarm worker started", `@${cleanName} (${pick.harness})`, 2500);
      onReload();
    } catch (err) {
      toast("Could not spawn swarm worker", err instanceof Error ? err.message : String(err));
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
      toast("Merged swarm worker", `@${w.name}`, 2500);
      onReload();
    } catch (err) {
      toast("Merge failed", err instanceof Error ? err.message : String(err));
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
      toast("Stopped swarm worker", `@${w.name}`, 2200);
      onReload();
    } catch (err) {
      toast("Could not stop worker", err instanceof Error ? err.message : String(err));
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
    } catch (err) {
      toast("Could not post update", err instanceof Error ? err.message : String(err));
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
    } catch (err) {
      toast("Could not update swarm title", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="swarm-lens" data-testid="swarm-lens">
      <header className="studio-card swarm-header">
        <div className="row between gap wrap">
          <div className="row gap">
            <Network size={16} aria-hidden />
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
                  placeholder="Swarm objective…"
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
                  {board.title || "Swarm Board"}{" "}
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
                    ? "Spawn optional parallel specialists (each with an isolated git worktree) on top of any Direct Agent or Orchestrator thread."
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
            <Plus size={13} aria-hidden /> Spawn worker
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
                  <option value="worktree">Isolated Worktree (writable + merge)</option>
                  <option value="inherit">Shared Root (read-only observer)</option>
                </select>
              </label>
              <div className="swarm-field">
                <span className="small muted">Provider / model</span>
                <ProviderPicker
                  label="Swarm worker provider"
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
              placeholder="What owns this worker slice and what does done look like?"
              data-testid="swarm-worker-brief"
            />
            <div className="row between">
              <span className="muted small">
                {workspace === "worktree" ? "Creates branch tm-swarm/… with automatic diff & 1-click merge back." : "Runs read-only analysis without modifying repo files."}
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
                  {busy === "add" ? "Spawning…" : "Launch worker"}
                </button>
              </div>
            </div>
          </div>
        )}
      </header>

      {/* Roster Grid */}
      {loading ? (
        <p className="muted small">Loading swarm roster…</p>
      ) : workers.length > 0 ? (
        <section className="swarm-grid" aria-label="Swarm workers" data-testid="swarm-workers-grid">
          {workers.map((w) => {
            const elapsed = w.state === "working" ? elapsedLabel(w.started_at) : null;
            return (
              <article key={w.name} className={`studio-card swarm-worker st-${w.state}`} data-testid={`swarm-worker-${w.name}`}>
                <header className="row between gap">
                  <div className="row gap">
                    <WorkerGlyph state={w.state} />
                    <strong className="mono">@{w.name}</strong>
                    <span className="studio-pill">{w.state}{elapsed ? ` · ${elapsed}` : ""}</span>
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
                      onClick={() => setPostText((cur) => (cur.includes(`@${w.name}`) ? cur : `@${w.name} ${cur}`.trimStart()))}
                    >
                      <MessageSquare size={12} aria-hidden /> @mention
                    </button>
                    {w.branch && !w.merged && w.state !== "killed" && (
                      <button
                        type="button"
                        className="small primary"
                        disabled={busy !== null || w.state === "working"}
                        onClick={() => void mergeWorker(w)}
                        data-testid={`swarm-merge-${w.name}`}
                      >
                        <GitMerge size={12} aria-hidden /> {busy === `merge:${w.name}` ? "Merging…" : "Merge branch"}
                      </button>
                    )}
                    {w.merged && <span className="studio-pill tone-emerald">Merged</span>}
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
      <section className="studio-card swarm-board" aria-label="Swarm message board" data-testid="swarm-board">
        <div className="row between">
          <h3>Shared Message Board</h3>
          <span className="muted small mono">{board.posts.length} post{board.posts.length === 1 ? "" : "s"}</span>
        </div>
        {board.posts.length === 0 ? (
          <p className="muted small">Messages posted by coordinator agents, workers, or you appear here.</p>
        ) : (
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
            value={postText}
            onChange={(e) => setPostText(e.target.value)}
            placeholder="Post an instruction or status note to the swarm board…"
            data-testid="swarm-post-input"
          />
          <button type="submit" className="primary small" disabled={busy === "post" || !postText.trim()} data-testid="swarm-post-send">
            <Send size={12} aria-hidden /> Post
          </button>
        </form>
      </section>
    </div>
  );
}
