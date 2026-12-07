// Interactive Git Workbench popover anchored to the checked-out branch chip in the TitleBar.
// Supports staging, unstaging, committing, branch creation/switching, stashing, and conflict resolution.

import { useCallback, useEffect, useState } from "react";
import * as Popover from "@radix-ui/react-popover";
import {
  AlertTriangle,
  Archive,
  Check,
  GitBranch,
  GitCommitHorizontal,
  Minus,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
  Upload,
} from "lucide-react";
import { api, type GitBranchInfo, type GitDetailedStatus, type GitStashEntry } from "../api";
import { toast } from "../overlay";
import { keys, queryClient, useSettings } from "../query";
import { useLoad } from "../ui";

type WorkbenchTab = "changes" | "branches" | "stash" | "conflicts";

export function GitChip() {
  const settings = useSettings();
  const project = settings.data?.project ?? "";
  const git = useLoad(api.git, [project], 8000);
  const data = git.data;

  const [open, setOpen] = useState(false);
  const [tab, setTab] = useState<WorkbenchTab>("changes");
  const [status, setStatus] = useState<GitDetailedStatus | null>(null);
  const [branches, setBranches] = useState<GitBranchInfo[]>([]);
  const [stashes, setStashes] = useState<GitStashEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);

  const [commitMsg, setCommitMsg] = useState("");
  const [amend, setAmend] = useState(false);
  const [newBranch, setNewBranch] = useState("");
  const [stashMsg, setStashMsg] = useState("");
  const [stashUntracked, setStashUntracked] = useState(true);

  const refreshWorkbench = useCallback(async () => {
    setLoading(true);
    try {
      const [st, br, sh] = await Promise.all([
        api.gitStatus(),
        api.gitBranches(),
        api.gitStashes(),
      ]);
      setStatus(st);
      setBranches(br);
      setStashes(sh);
      if (st.conflicted.length > 0 && tab === "changes") {
        setTab("conflicts");
      }
      void queryClient.invalidateQueries({ queryKey: keys.git });
      void git.reload();
    } catch (err) {
      toast("Git status failed", err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [git, tab]);

  useEffect(() => {
    if (open) {
      void refreshWorkbench();
    }
  }, [open, project]);

  if (!data?.repo) return null;
  const label = status?.branch ?? (data.detached || !data.branch ? "detached" : data.branch);
  const dirty = status
    ? status.staged.length > 0 || status.unstaged.length > 0 || status.untracked.length > 0 || status.conflicted.length > 0
    : data.dirty;
  const conflictCount = status?.conflicted.length ?? 0;

  const runMut = async (tag: string, work: () => Promise<void>, successTitle?: string) => {
    setBusy(tag);
    try {
      await work();
      if (successTitle) toast(successTitle, undefined, 2000);
      await refreshWorkbench();
    } catch (err) {
      toast("Git operation failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <Popover.Root modal={false} open={open} onOpenChange={setOpen}>
      <Popover.Trigger asChild>
        <button
          type="button"
          className="git-chip"
          data-testid="git-chip"
          data-dirty={dirty ? "true" : undefined}
          title={dirty ? "Open Git Workbench (uncommitted changes)" : "Open Git Workbench"}
        >
          <GitBranch size={12} strokeWidth={1.75} className="git-chip-ico" aria-hidden />
          <span>{label}</span>
          {conflictCount > 0 ? (
            <span className="git-chip-dirty"> · {conflictCount} conflict{conflictCount === 1 ? "" : "s"}</span>
          ) : dirty ? (
            <span className="git-chip-dirty"> · dirty</span>
          ) : null}
        </button>
      </Popover.Trigger>

      <Popover.Portal>
        <Popover.Content
          align="start"
          sideOffset={6}
          className="git-wb-pop"
          data-testid="git-workbench"
        >
          <header className="git-wb-head">
            <div className="row gap clip">
              <GitBranch size={13} aria-hidden />
              <strong className="mono clip">{label}</strong>
              {status && (status.ahead > 0 || status.behind > 0) && (
                <span className="muted mono small">
                  ↑{status.ahead} ↓{status.behind}
                </span>
              )}
            </div>
            <div className="row gap">
              {data.remotes.length > 0 && (
                <button
                  type="button"
                  className="ghost small"
                  disabled={busy !== null}
                  onClick={() =>
                    void runMut(
                      "push",
                      async () => {
                        await api.pushGit({ branch: label === "detached" ? undefined : label });
                      },
                      `Pushed ${label}`,
                    )
                  }
                >
                  <Upload size={11} aria-hidden /> Push
                </button>
              )}
              <button
                type="button"
                className="icon"
                disabled={loading}
                aria-label="Refresh git workbench"
                onClick={() => void refreshWorkbench()}
              >
                <RefreshCw size={12} />
              </button>
            </div>
          </header>

          <nav className="git-wb-tabs" role="tablist">
            {(
              [
                {
                  id: "changes",
                  label: `Changes${status ? ` (${status.staged.length + status.unstaged.length + status.untracked.length})` : ""}`,
                },
                { id: "branches", label: `Branches (${branches.length})` },
                { id: "stash", label: `Stash (${stashes.length})` },
                { id: "conflicts", label: conflictCount > 0 ? `Conflicts (${conflictCount})` : "Conflicts" },
              ] as Array<{ id: WorkbenchTab; label: string }>
            ).map((t) => (
              <button
                key={t.id}
                type="button"
                role="tab"
                aria-selected={tab === t.id}
                className={`git-wb-tab ${tab === t.id ? "on" : ""}`}
                onClick={() => setTab(t.id)}
              >
                {t.label}
              </button>
            ))}
          </nav>

          <div className="git-wb-body">
            {tab === "changes" && (
              <div className="git-wb-section">
                <div className="git-wb-group">
                  <div className="git-wb-group-head">
                    <span>Staged ({status?.staged.length ?? 0})</span>
                    {(status?.staged.length ?? 0) > 0 && (
                      <button
                        type="button"
                        className="ghost small"
                        disabled={busy !== null}
                        onClick={() => void runMut("unstage-all", async () => { await api.gitUnstage({ all: true }); })}
                      >
                        Unstage all
                      </button>
                    )}
                  </div>
                  {(status?.staged ?? []).map((entry) => (
                    <div key={`st-${entry.path}`} className="git-wb-file">
                      <span className="mono clip" title={entry.path}>
                        <span className="diff-add">{entry.index}</span> {entry.path}
                      </span>
                      <button
                        type="button"
                        className="icon"
                        title="Unstage file"
                        disabled={busy !== null}
                        onClick={() =>
                          void runMut(`unstage:${entry.path}`, async () => {
                            await api.gitUnstage({ paths: [entry.path] });
                          })
                        }
                      >
                        <Minus size={12} />
                      </button>
                    </div>
                  ))}
                </div>

                <div className="git-wb-group">
                  <div className="git-wb-group-head">
                    <span>Changes ({(status?.unstaged.length ?? 0) + (status?.untracked.length ?? 0)})</span>
                    {((status?.unstaged.length ?? 0) + (status?.untracked.length ?? 0)) > 0 && (
                      <button
                        type="button"
                        className="ghost small"
                        data-testid="git-stage-all"
                        disabled={busy !== null}
                        onClick={() => void runMut("stage-all", async () => { await api.gitStage({ all: true }); })}
                      >
                        Stage all
                      </button>
                    )}
                  </div>
                  {(status?.unstaged ?? []).map((entry) => (
                    <div key={`un-${entry.path}`} className="git-wb-file">
                      <span className="mono clip" title={entry.path}>
                        <span className="muted">{entry.worktree}</span> {entry.path}
                      </span>
                      <span className="row gap">
                        <button
                          type="button"
                          className="icon"
                          title="Stage file"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(`stage:${entry.path}`, async () => {
                              await api.gitStage({ paths: [entry.path] });
                            })
                          }
                        >
                          <Plus size={12} />
                        </button>
                        <button
                          type="button"
                          className="icon"
                          title="Discard changes"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(
                              `discard:${entry.path}`,
                              async () => {
                                await api.gitDiscard([entry.path]);
                              },
                              `Discarded ${entry.path}`,
                            )
                          }
                        >
                          <RotateCcw size={11} />
                        </button>
                      </span>
                    </div>
                  ))}
                  {(status?.untracked ?? []).map((path) => (
                    <div key={`ut-${path}`} className="git-wb-file">
                      <span className="mono clip muted" title={path}>
                        ? {path}
                      </span>
                      <span className="row gap">
                        <button
                          type="button"
                          className="icon"
                          title="Stage untracked file"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(`stage:${path}`, async () => {
                              await api.gitStage({ paths: [path] });
                            })
                          }
                        >
                          <Plus size={12} />
                        </button>
                        <button
                          type="button"
                          className="icon"
                          title="Delete untracked file"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(
                              `discard:${path}`,
                              async () => {
                                await api.gitDiscard([path]);
                              },
                              `Removed ${path}`,
                            )
                          }
                        >
                          <Trash2 size={11} />
                        </button>
                      </span>
                    </div>
                  ))}
                  {(status?.staged.length ?? 0) === 0 &&
                    (status?.unstaged.length ?? 0) === 0 &&
                    (status?.untracked.length ?? 0) === 0 && (
                      <div className="muted small git-wb-empty">Working tree clean.</div>
                    )}
                </div>

                <div className="git-wb-commit">
                  <textarea
                    className="git-wb-textarea"
                    rows={2}
                    placeholder="Commit message…"
                    data-testid="git-commit-input"
                    value={commitMsg}
                    onChange={(e) => setCommitMsg(e.target.value)}
                  />
                  <div className="row between gap">
                    <label className="row gap small muted">
                      <input
                        type="checkbox"
                        checked={amend}
                        onChange={(e) => setAmend(e.target.checked)}
                      />
                      Amend
                    </label>
                    <button
                      type="button"
                      className="primary small"
                      data-testid="git-commit-btn"
                      disabled={busy !== null || !commitMsg.trim() || (!amend && (status?.staged.length ?? 0) === 0)}
                      onClick={() =>
                        void runMut(
                          "commit",
                          async () => {
                            await api.gitCommit(commitMsg.trim(), amend);
                            setCommitMsg("");
                            setAmend(false);
                          },
                          "Committed staged changes",
                        )
                      }
                    >
                      <GitCommitHorizontal size={12} aria-hidden /> Commit
                    </button>
                  </div>
                </div>
              </div>
            )}

            {tab === "branches" && (
              <div className="git-wb-section">
                <div className="row gap">
                  <input
                    type="text"
                    className="git-wb-input"
                    placeholder="New branch name…"
                    data-testid="git-new-branch-input"
                    value={newBranch}
                    onChange={(e) => setNewBranch(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && newBranch.trim()) {
                        void runMut(
                          "create-branch",
                          async () => {
                            await api.gitCheckout(newBranch.trim(), true);
                            setNewBranch("");
                          },
                          `Switched to ${newBranch.trim()}`,
                        );
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="primary small"
                    data-testid="git-create-branch-btn"
                    disabled={busy !== null || !newBranch.trim()}
                    onClick={() =>
                      void runMut(
                        "create-branch",
                        async () => {
                          await api.gitCheckout(newBranch.trim(), true);
                          setNewBranch("");
                        },
                        `Created ${newBranch.trim()}`,
                      )
                    }
                  >
                    Create
                  </button>
                </div>

                <div className="git-wb-list">
                  {branches.map((br) => (
                    <div key={br.name} className={`git-wb-file ${br.current ? "is-current" : ""}`}>
                      <button
                        type="button"
                        className="git-wb-branch-btn"
                        disabled={br.current || busy !== null}
                        onClick={() =>
                          void runMut(
                            `checkout:${br.name}`,
                            async () => {
                              await api.gitCheckout(br.name, false);
                            },
                            `Switched to ${br.name}`,
                          )
                        }
                      >
                        <span className="row gap clip">
                          {br.current ? <Check size={12} /> : <GitBranch size={12} className="muted" />}
                          <span className="mono clip">{br.name}</span>
                        </span>
                        <span className="muted mono small clip">{br.last_commit}</span>
                      </button>
                      {!br.current && (
                        <button
                          type="button"
                          className="icon"
                          title={`Delete ${br.name}`}
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(
                              `delete:${br.name}`,
                              async () => {
                                await api.gitDeleteBranch(br.name, false);
                              },
                              `Deleted ${br.name}`,
                            )
                          }
                        >
                          <Trash2 size={11} />
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            )}

            {tab === "stash" && (
              <div className="git-wb-section">
                <div className="row gap">
                  <input
                    type="text"
                    className="git-wb-input"
                    placeholder="Stash message (optional)…"
                    value={stashMsg}
                    onChange={(e) => setStashMsg(e.target.value)}
                  />
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy !== null || !dirty}
                    onClick={() =>
                      void runMut(
                        "stash-push",
                        async () => {
                          await api.gitStashPush({ message: stashMsg.trim() || undefined, include_untracked: stashUntracked });
                          setStashMsg("");
                        },
                        "Saved stash",
                      )
                    }
                  >
                    <Archive size={12} aria-hidden /> Stash
                  </button>
                </div>
                <label className="row gap small muted">
                  <input
                    type="checkbox"
                    checked={stashUntracked}
                    onChange={(e) => setStashUntracked(e.target.checked)}
                  />
                  Include untracked files
                </label>

                <div className="git-wb-list">
                  {stashes.length === 0 ? (
                    <div className="muted small git-wb-empty">No stashes saved.</div>
                  ) : (
                    stashes.map((s) => (
                      <div key={s.reference} className="git-wb-file">
                        <span className="mono clip" title={s.message}>
                          <strong>{s.reference}</strong> {s.message}
                        </span>
                        <span className="row gap">
                          <button
                            type="button"
                            className="ghost small"
                            disabled={busy !== null}
                            onClick={() =>
                              void runMut(
                                `stash-pop:${s.index}`,
                                async () => {
                                  await api.gitStashApply(s.index, true);
                                },
                                `Popped ${s.reference}`,
                              )
                            }
                          >
                            Pop
                          </button>
                          <button
                            type="button"
                            className="ghost small"
                            disabled={busy !== null}
                            onClick={() =>
                              void runMut(
                                `stash-apply:${s.index}`,
                                async () => {
                                  await api.gitStashApply(s.index, false);
                                },
                                `Applied ${s.reference}`,
                              )
                            }
                          >
                            Apply
                          </button>
                          <button
                            type="button"
                            className="icon"
                            title="Drop stash"
                            disabled={busy !== null}
                            onClick={() =>
                              void runMut(
                                `stash-drop:${s.index}`,
                                async () => {
                                  await api.gitStashDrop(s.index);
                                },
                                `Dropped ${s.reference}`,
                              )
                            }
                          >
                            <Trash2 size={11} />
                          </button>
                        </span>
                      </div>
                    ))
                  )}
                </div>
              </div>
            )}

            {tab === "conflicts" && (
              <div className="git-wb-section">
                {(status?.merging || status?.rebasing) && (
                  <div className="git-wb-conflict-bar">
                    <span className="row gap small">
                      <AlertTriangle size={13} />
                      {status.merging ? "Merge in progress" : "Rebase in progress"}
                    </span>
                    <button
                      type="button"
                      className="ghost small"
                      disabled={busy !== null}
                      onClick={() =>
                        void runMut(
                          "abort",
                          async () => {
                            await api.gitAbort();
                          },
                          "Aborted in-progress operation",
                        )
                      }
                    >
                      Abort
                    </button>
                  </div>
                )}

                {conflictCount === 0 ? (
                  <div className="muted small git-wb-empty">No merge or rebase conflicts.</div>
                ) : (
                  (status?.conflicted ?? []).map((path) => (
                    <div key={path} className="git-wb-file">
                      <span className="mono clip" title={path}>
                        {path}
                      </span>
                      <span className="row gap">
                        <button
                          type="button"
                          className="ghost small"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(
                              `ours:${path}`,
                              async () => {
                                await api.gitResolveConflict(path, "ours");
                              },
                              `Kept ours for ${path}`,
                            )
                          }
                        >
                          Ours
                        </button>
                        <button
                          type="button"
                          className="ghost small"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(
                              `theirs:${path}`,
                              async () => {
                                await api.gitResolveConflict(path, "theirs");
                              },
                              `Kept theirs for ${path}`,
                            )
                          }
                        >
                          Theirs
                        </button>
                        <button
                          type="button"
                          className="ghost small"
                          disabled={busy !== null}
                          onClick={() =>
                            void runMut(
                              `mark:${path}`,
                              async () => {
                                await api.gitResolveConflict(path, "mark");
                              },
                              `Marked ${path} resolved`,
                            )
                          }
                        >
                          Mark
                        </button>
                      </span>
                    </div>
                  ))
                )}
              </div>
            )}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
