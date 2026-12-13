import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, ChevronDown, ChevronUp, FolderOpen, Paperclip, Plus, Quote, RefreshCw, Search, SquareTerminal, X } from "lucide-react";
import {
  api,
  ApiError,
  type FeedbackContextItem,
  type TerminalInfo,
  type WorktreeMissingInfo,
} from "../api";
import { toast } from "../overlay";
import { TerminalSession, type TerminalSessionHandle } from "./Xterm";

const MAX_EXCERPT = 4000;

/** Client-side secret redaction mirror (server also redacts before persisting/delivering). */
export function redactTerminalOutput(raw: string): { text: string; redacted: boolean } {
  let redacted = false;
  let text = raw.replace(
    /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g,
    () => {
      redacted = true;
      return "[REDACTED PRIVATE KEY]";
    },
  );
  text = text.replace(/\b(Bearer|Basic)\s+([^\s"',;)]{6,})/gi, (_m, scheme: string, tok: string) => {
    if (tok === "[REDACTED]") return `${scheme} ${tok}`;
    redacted = true;
    return `${scheme} [REDACTED]`;
  });
  text = text.replace(/([a-zA-Z][a-zA-Z0-9+.-]*:\/\/)([^\s:@/"']+:[^\s@/"']+)@/g, (_m, proto: string) => {
    redacted = true;
    return `${proto}[REDACTED]@`;
  });
  text = text.replace(
    /\b(?:sk-proj-|sk-ant-|sk-live-|sk-test-|sk_live_|sk_test_|sk-|ghp_|gho_|ghu_|ghs_|github_pat_|xoxb-|xoxp-|xoxa-|AIza|AKIA|ASIA|tm-tok-)[A-Za-z0-9._-]{8,}/g,
    () => {
      redacted = true;
      return "[REDACTED]";
    },
  );
  text = text.replace(
    /\b([A-Z0-9_]*(?:SECRET|TOKEN|PASSWORD|PASSWD|API_KEY|APIKEY|PRIVATE_KEY|ACCESS_KEY|CLIENT_SECRET|AUTHORIZATION)[A-Z0-9_]*)(\s*[:=]\s*)(["']?)([^"'\s,;)\r\n]{4,})\3/gi,
    (m, key: string, sep: string, quote: string, val: string) => {
      if (val === "[REDACTED]" || val.startsWith("$")) return m;
      redacted = true;
      return `${key}${sep}${quote}[REDACTED]${quote}`;
    },
  );
  if (text.length > MAX_EXCERPT) {
    text = `...[truncated]\n${text.slice(-(MAX_EXCERPT - 16))}`;
  }
  return { text, redacted };
}

export function isWorktreeMissing(err: unknown): WorktreeMissingInfo | null {
  if (!(err instanceof ApiError)) return null;
  const b = err.body as Partial<WorktreeMissingInfo> | null;
  if (err.status === 409 && b?.code === "worktree_missing" && typeof b.expected_cwd === "string") {
    return b as WorktreeMissingInfo;
  }
  return null;
}

export function RunTerminalPane({
  runId,
  workerId,
  repoId,
  repoName,
  availableWorkers = [],
  onSelectWorker,
  onAttachFeedback,
}: {
  runId: string;
  workerId?: string | null;
  repoId?: string | null;
  repoName?: string | null;
  availableWorkers?: { id: string; label: string }[];
  onSelectWorker?: (workerId: string | null) => void;
  onAttachFeedback?: (item: FeedbackContextItem) => void;
}) {
  const [term, setTerm] = useState<TerminalInfo | null>(null);
  const [loading, setLoading] = useState(false);
  const [missing, setMissing] = useState<WorktreeMissingInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [manualExcerpt, setManualExcerpt] = useState("");
  const [showManualAttach, setShowManualAttach] = useState(false);
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findMatches, setFindMatches] = useState<{ line: number; text: string }[]>([]);
  const [findIndex, setFindIndex] = useState(0);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const handleRef = useRef<TerminalSessionHandle | null>(null);

  const runSearch = useCallback((query: string, jumpTo = 0) => {
    setFindQuery(query);
    if (!query.trim()) {
      setFindMatches([]);
      setFindIndex(0);
      return;
    }
    const found = handleRef.current?.findMatches(query) ?? [];
    setFindMatches(found);
    if (found.length > 0) {
      const idx = ((jumpTo % found.length) + found.length) % found.length;
      setFindIndex(idx);
      handleRef.current?.selectLine(found[idx]!.line);
    } else {
      setFindIndex(0);
    }
  }, []);

  const stepSearch = useCallback(
    (delta: number) => {
      const found = handleRef.current?.findMatches(findQuery) ?? [];
      setFindMatches(found);
      if (found.length === 0) return;
      const nextIdx = ((findIndex + delta) % found.length + found.length) % found.length;
      setFindIndex(nextIdx);
      handleRef.current?.selectLine(found[nextIdx]!.line);
    },
    [findQuery, findIndex],
  );

  const openShell = useCallback(
    async (fallbackProjectRoot = false) => {
      setLoading(true);
      setError(null);
      setMissing(null);
      try {
        const opened = await api.openTerminal(96, 22, {
          run_id: runId,
          worker_id: workerId ?? undefined,
          repo_id: repoId ?? undefined,
          fallback_project_root: fallbackProjectRoot,
        });
        setTerm(opened);
      } catch (err) {
        const wm = isWorktreeMissing(err);
        if (wm) {
          setMissing(wm);
          setTerm(null);
        } else {
          setError(err instanceof Error ? err.message : "Could not open terminal.");
        }
      } finally {
        setLoading(false);
      }
    },
    [runId, workerId, repoId],
  );

  // Reconnect to an already-open live terminal for this exact run/worker/repo, or open a new one.
  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    setMissing(null);
    void api
      .terminals()
      .then((list) => {
        if (!alive) return;
        const wantedWorker = workerId ?? null;
        const wantedRepo = repoId ?? null;
        const match = list.find(
          (t) =>
            t.alive &&
            t.run_id === runId &&
            (t.worker_id ?? null) === wantedWorker &&
            ((t as { repo_id?: string | null }).repo_id ?? null) === wantedRepo,
        );
        if (match) {
          setTerm(match);
          setLoading(false);
        } else {
          void openShell(false);
        }
      })
      .catch(() => {
        if (alive) void openShell(false);
      });
    return () => {
      alive = false;
    };
  }, [runId, workerId, repoId, openShell]);

  const closeShell = async () => {
    if (!term) return;
    const id = term.id;
    setTerm(null);
    await api.closeTerminal(id).catch(() => undefined);
  };

  const attachOutput = (overrideText?: string) => {
    if (!onAttachFeedback) return;
    const selected = overrideText ?? handleRef.current?.getSelection().trim() ?? "";
    const raw = selected || handleRef.current?.getRecentOutput(40).trim() || "";
    if (!raw) {
      setShowManualAttach(true);
      toast("No terminal output yet", "Select terminal text or paste an excerpt to attach.");
      return;
    }
    const { text, redacted } = redactTerminalOutput(raw);
    onAttachFeedback({
      kind: "terminal",
      terminal_id: term?.id,
      run_id: runId,
      worker_id: workerId ?? undefined,
      repo_id: repoId ?? undefined,
      repo_name: repoName ?? undefined,
      cwd: term?.cwd,
      excerpt: text,
      redacted,
    });
    setManualExcerpt("");
    setShowManualAttach(false);
    toast(
      "Attached terminal output",
      redacted ? "Secrets were redacted before attaching." : "Added to your message.",
      2400,
    );
  };

  const sourceLabel =
    term?.source === "multi_repo_worktree"
      ? `repo worktree${repoName ? ` (${repoName})` : ""}`
      : term?.source === "worker_worktree"
        ? "worker worktree"
        : term?.source === "run_worktree"
          ? "run worktree"
          : term?.source === "project_fallback"
            ? "project root (explicit fallback)"
            : "project root";

  return (
    <div
      className="run-term-pane"
      data-testid="run-terminal-pane"
      onKeyDown={(e) => {
        // Only intercept Ctrl+Shift+F or Cmd+F for terminal search — NEVER steal ordinary shell keys
        // (Ctrl+C, Ctrl+R, Ctrl+D, Ctrl+L, Ctrl+A, Ctrl+E, Ctrl+F, Tab, arrows).
        if (((e.ctrlKey && e.shiftKey) || (e.metaKey && !e.ctrlKey)) && e.key.toLowerCase() === "f") {
          e.preventDefault();
          setFindOpen(true);
          requestAnimationFrame(() => findInputRef.current?.focus());
        } else if (e.key === "Escape" && findOpen) {
          setFindOpen(false);
          handleRef.current?.focus();
        }
      }}
    >
      <div className="run-term-bar">
        <div className="run-term-meta">
          <SquareTerminal size={13} aria-hidden />
          {availableWorkers.length > 0 && onSelectWorker && (
            <select
              className="run-term-worker small"
              aria-label="Terminal worktree target"
              data-testid="terminal-worker-select"
              value={workerId ?? ""}
              onChange={(e) => onSelectWorker(e.target.value || null)}
            >
              <option value="">Run worktree</option>
              {availableWorkers.map((w) => (
                <option key={w.id} value={w.id}>
                  {w.label}
                </option>
              ))}
            </select>
          )}
          <span
            className="run-term-cwd mono clip"
            data-testid="terminal-cwd"
            title={term?.cwd ?? missing?.expected_cwd ?? ""}
          >
            {term?.cwd ?? (missing ? missing.expected_cwd : loading ? "Resolving worktree…" : "No shell")}
          </span>
          {term && (
            <span className="muted small" data-testid="terminal-source">
              {sourceLabel}
            </span>
          )}
        </div>
        <div className="run-term-actions">
          {term && (
            <button
              type="button"
              className="ghost small"
              data-testid="terminal-search-toggle"
              aria-pressed={findOpen}
              onClick={() => {
                setFindOpen((prev) => {
                  const next = !prev;
                  if (next) requestAnimationFrame(() => findInputRef.current?.focus());
                  else handleRef.current?.focus();
                  return next;
                });
              }}
              title="Find in terminal output (Ctrl+Shift+F)"
            >
              <Search size={12} aria-hidden /> Find
            </button>
          )}
          {onAttachFeedback && term && (
            <button
              type="button"
              className="ghost small"
              data-testid="terminal-attach-output"
              onClick={() => attachOutput()}
              title="Quote selected terminal text (or recent output) into the message composer"
            >
              <Paperclip size={12} aria-hidden /> Attach output
            </button>
          )}
          {term ? (
            <button
              type="button"
              className="icon"
              aria-label="Close shell"
              onClick={() => void closeShell()}
            >
              <X size={13} />
            </button>
          ) : (
            <button
              type="button"
              className="ghost small"
              disabled={loading}
              onClick={() => void openShell(false)}
            >
              <Plus size={12} aria-hidden /> Open shell
            </button>
          )}
        </div>
      </div>

      {findOpen && term && (
        <div className="run-term-find row gap wrap" data-testid="terminal-search-bar">
          <input
            ref={findInputRef}
            type="search"
            className="small"
            data-testid="terminal-search-input"
            aria-label="Search terminal output"
            placeholder="Find in terminal…"
            value={findQuery}
            onChange={(e) => runSearch(e.target.value, 0)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                stepSearch(e.shiftKey ? -1 : 1);
              }
            }}
          />
          <span className="small muted mono" data-testid="terminal-search-count">
            {findQuery.trim()
              ? findMatches.length > 0
                ? `${findIndex + 1} / ${findMatches.length}`
                : "0 matches"
              : ""}
          </span>
          <button
            type="button"
            className="ghost small"
            data-testid="terminal-search-prev"
            disabled={findMatches.length === 0}
            aria-label="Previous match"
            onClick={() => stepSearch(-1)}
          >
            <ChevronUp size={13} aria-hidden />
          </button>
          <button
            type="button"
            className="ghost small"
            data-testid="terminal-search-next"
            disabled={findMatches.length === 0}
            aria-label="Next match"
            onClick={() => stepSearch(1)}
          >
            <ChevronDown size={13} aria-hidden />
          </button>
          {onAttachFeedback && (
            <button
              type="button"
              className="ghost small"
              data-testid="terminal-quote-selection"
              onClick={() => {
                const matchedText = findMatches[findIndex]?.text;
                const sel = handleRef.current?.getSelection().trim() || matchedText || "";
                attachOutput(sel || undefined);
              }}
              title="Quote current selection or matched line into the composer"
            >
              <Quote size={12} aria-hidden /> Quote selection
            </button>
          )}
          <button
            type="button"
            className="icon"
            aria-label="Close terminal search"
            onClick={() => {
              setFindOpen(false);
              handleRef.current?.focus();
            }}
          >
            <X size={13} />
          </button>
        </div>
      )}

      {showManualAttach && onAttachFeedback && (
        <div className="run-term-manual" data-testid="terminal-manual-attach">
          <textarea
            className="mono small"
            rows={3}
            placeholder="Paste terminal output to attach (secrets are redacted automatically)…"
            value={manualExcerpt}
            onChange={(e) => setManualExcerpt(e.target.value)}
          />
          <div className="row between gap">
            <span className="muted small">Secrets and tokens are redacted before sending.</span>
            <div className="row gap">
              <button type="button" className="ghost small" onClick={() => setShowManualAttach(false)}>
                Cancel
              </button>
              <button
                type="button"
                className="primary small"
                disabled={!manualExcerpt.trim()}
                onClick={() => attachOutput(manualExcerpt)}
              >
                Attach excerpt
              </button>
            </div>
          </div>
        </div>
      )}

      {missing && (
        <div className="run-term-missing" role="alert" data-testid="terminal-worktree-missing">
          <div className="row gap">
            <AlertTriangle size={15} aria-hidden />
            <strong>Worktree unavailable</strong>
          </div>
          <p className="small">{missing.error}</p>
          <p className="mono small muted">Expected: {missing.expected_cwd}</p>
          <p className="mono small muted">Project root: {missing.project_root}</p>
          <div className="row gap" style={{ marginTop: 10 }}>
            <button
              type="button"
              className="primary small"
              data-testid="terminal-fallback-project-root"
              disabled={loading}
              onClick={() => void openShell(true)}
            >
              <FolderOpen size={13} aria-hidden /> Open in project root
            </button>
            <button
              type="button"
              className="ghost small"
              disabled={loading}
              onClick={() => void openShell(false)}
            >
              <RefreshCw size={12} aria-hidden /> Retry worktree
            </button>
          </div>
        </div>
      )}

      {!missing && error && (
        <div className="run-term-missing" role="alert">
          <p className="small">{error}</p>
          <button type="button" className="ghost small" onClick={() => void openShell(false)}>
            Retry
          </button>
        </div>
      )}

      {!missing && !error && term && (
        <div className="run-term-body">
          <TerminalSession
            id={term.id}
            active
            handleRef={handleRef}
            onExit={(code) => {
              setTerm((prev) => (prev && prev.id === term.id ? { ...prev, alive: false, code } : prev));
            }}
          />
        </div>
      )}
    </div>
  );
}
