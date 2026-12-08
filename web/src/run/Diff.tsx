// The diff tab: this attempt, this page, or the whole run against where it started. Find
// in the open diff, mark a file viewed until it changes again, and click a changed line's
// gutter to queue a comment to that page's worker as fix text for its next repair.

import { useEffect, useMemo, useRef, useState } from "react";
import { api, type Attempt, type RunDetail } from "../api";
import { KnownPath, openPathMenu, resolvedPath } from "../paths";
import { toast } from "../overlay";
import { prefs, setPrefs, usePrefs } from "../prefs";
import { globMatch } from "./model";
import { useReviewComments, type ReviewComment } from "./reviewDrafts";
import { SelectMenu } from "../components/SelectMenu";
import {
  DiffCodeText,
  DiffStyleToggle,
  buildSplitRows,
  computeIntralineMap,
  useDiffTokens,
  type DiffStyle,
} from "../components/CodeDiff";

export type Scope = "attempt" | "page" | "run";

interface Line {
  kind: "add" | "del" | "ctx" | "hunk";
  text: string;
  old?: number;
  new?: number;
}

interface FileDiff {
  path: string;
  lines: Line[];
  hash: string;
  added: number;
  removed: number;
}

function hash(text: string): string {
  let h = 5381;
  for (let i = 0; i < text.length; i++) h = ((h << 5) + h + text.charCodeAt(i)) | 0;
  return (h >>> 0).toString(36);
}

export function parseDiff(text: string): FileDiff[] {
  const files: FileDiff[] = [];
  let cur: FileDiff | null = null;
  let raw: string[] = [];
  let oldN = 0;
  let newN = 0;
  const close = () => {
    if (cur) {
      cur.hash = hash(raw.join("\n"));
      files.push(cur);
    }
  };
  for (const line of text.split("\n")) {
    const head = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
    if (head) {
      close();
      cur = { path: head[2]!, lines: [], hash: "", added: 0, removed: 0 };
      raw = [];
      continue;
    }
    if (!cur) {
      // An attempt's diff may start at the --- line.
      const plus = /^\+\+\+ b\/(.+)$/.exec(line);
      if (plus) {
        cur = { path: plus[1]!, lines: [], hash: "", added: 0, removed: 0 };
        raw = [];
      }
      continue;
    }
    raw.push(line);
    if (/^(index |--- |\+\+\+ |new file|deleted file|similarity|rename |old mode|new mode)/.test(line)) {
      const plus = /^\+\+\+ b\/(.+)$/.exec(line);
      if (plus && cur.lines.length > 0) {
        close();
        cur = { path: plus[1]!, lines: [], hash: "", added: 0, removed: 0 };
        raw = [];
      }
      continue;
    }
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line);
    if (hunk) {
      oldN = Number(hunk[1]);
      newN = Number(hunk[2]);
      cur.lines.push({ kind: "hunk", text: line });
    } else if (line.startsWith("+")) {
      cur.lines.push({ kind: "add", text: line.slice(1), new: newN++ });
      cur.added++;
    } else if (line.startsWith("-")) {
      cur.lines.push({ kind: "del", text: line.slice(1), old: oldN++ });
      cur.removed++;
    } else if (line.startsWith(" ")) {
      cur.lines.push({ kind: "ctx", text: line.slice(1), old: oldN++, new: newN++ });
    }
  }
  close();
  return files;
}

const AUTO_COLLAPSE_FILE_LINES = 300;
const AUTO_COLLAPSE_TOTAL_LINES = 800;
const MAX_LINES_PER_FILE = 400;

export function DiffTab({
  run,
  detail,
  request,
  visible = true,
}: {
  run: string;
  detail: RunDetail | null;
  request: { scope: Scope; page?: string; attempt?: number; n: number } | null;
  visible?: boolean;
}) {
  const pages = detail?.plan?.pages ?? [];
  const [scope, setScope] = useState<Scope>(request?.scope ?? "run");
  const [page, setPage] = useState<string>(request?.page ?? pages[0]?.id ?? "");
  const [attempt, setAttempt] = useState<number>(request?.attempt ?? 0);
  const [attempts, setAttempts] = useState<Attempt[]>([]);
  const [text, setText] = useState<string>("");
  const [error, setError] = useState<string | null>(null);
  const [find, setFind] = useState("");
  const [hit, setHit] = useState(0);
  const [comment, setComment] = useState<{ file: string; line: number; text: string } | null>(null);
  const { comments, drafts, sending: sendingDrafts, addDraft, removeComment, toggleResolve, sendDrafts } = useReviewComments(run);
  const [openFiles, setOpenFiles] = useState<Record<string, boolean>>({});
  const [fullFiles, setFullFiles] = useState<Record<string, boolean>>({});
  const body = useRef<HTMLDivElement>(null);
  const p = usePrefs();

  useEffect(() => {
    setOpenFiles({});
    setFullFiles({});
  }, [text]);

  useEffect(() => {
    if (!request) return;
    setScope(request.scope);
    if (request.page) setPage(request.page);
    if (request.attempt !== undefined) setAttempt(request.attempt);
  }, [request]);

  useEffect(() => {
    if (!page && pages[0]) setPage(pages[0].id);
  }, [pages, page]);

  useEffect(() => {
    if (!visible || !page) return;
    api.attempts(run, page).then(setAttempts).catch(() => setAttempts([]));
  }, [visible, run, page]);

  useEffect(() => {
    if (!visible) return;
    setError(null);
    if (scope === "attempt") {
      const a = attempts[attempt];
      setText(a?.diff ?? "");
      if (!a) setError(attempts.length ? "Pick an attempt." : "This page has no stored attempt.");
      else if (!a.diff) setError("This attempt kept no diff.");
      return;
    }
    api
      .diff(run, scope, scope === "page" ? page : undefined)
      .then((d) => setText(d.diff))
      .catch((err) => {
        setText("");
        setError(err instanceof Error ? err.message : String(err));
      });
  }, [visible, run, scope, page, attempt, attempts, detail?.phase]);

  const files = useMemo(() => parseDiff(text), [text]);
  const totalLines = useMemo(() => files.reduce((n, f) => n + f.lines.length, 0), [files]);
  const { hits, matchedFiles } = useMemo(() => {
    if (!find) return { hits: 0, matchedFiles: new Set<string>() };
    const re = new RegExp(find.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "gi");
    let count = 0;
    const matched = new Set<string>();
    for (const f of files) {
      let fileHits = 0;
      for (const l of f.lines) {
        fileHits += l.text.match(re)?.length ?? 0;
      }
      if (fileHits > 0) {
        matched.add(f.path);
        count += fileHits;
      }
    }
    return { hits: count, matchedFiles: matched };
  }, [files, find]);

  useEffect(() => {
    const marks = body.current?.querySelectorAll("mark");
    if (!marks?.length) return;
    marks.forEach((m) => m.classList.remove("current"));
    const m = marks[hit % marks.length];
    m?.classList.add("current");
    m?.scrollIntoView({ block: "center" });
  }, [hit, find, files]);

  const owner = (file: string): string | null => {
    if (scope !== "run") return page || null;
    return pages.find((pg) => globMatch(pg.owned_glob, file))?.id ?? null;
  };

  const ownerTarget = (file: string): string => {
    const pg = owner(file);
    return pg ? `page:${pg}` : "master";
  };

  const viewedKey = (file: string) => `${run}:${file}`;
  const isViewed = (f: FileDiff) => p.viewed[viewedKey(f.path)] === f.hash;

  const submit = () => {
    if (!comment || !comment.text.trim()) return;
    addDraft(comment.file, comment.line, comment.text.trim(), ownerTarget(comment.file));
    setComment(null);
  };

  const sendAll = async () => {
    try {
      const res = await sendDrafts();
      if (res.count > 0) {
        toast(
          `Sent ${res.owners} note${res.owners === 1 ? "" : "s"}`,
          `${res.count} comment${res.count === 1 ? "" : "s"} grouped by owning worker in one turn.`,
        );
      }
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  };

  const draftOwnerCount = useMemo(() => new Set(drafts.map((d) => d.owner)).size, [drafts]);

  return (
    <div className="diff-tab">
      <div className="toolbar">
        <div className="seg" role="radiogroup" aria-label="Diff scope">
          {(["attempt", "page", "run"] as Scope[]).map((s) => (
            <button key={s} role="radio" aria-checked={scope === s} className={scope === s ? "on" : ""} onClick={() => setScope(s)}>
              {s === "attempt" ? "this attempt" : s === "page" ? "this page" : "whole run"}
            </button>
          ))}
        </div>
        {scope !== "run" && (
          <SelectMenu
            variant="inline"
            ariaLabel="Page"
            value={page}
            options={pages.map((pg) => ({ value: pg.id, label: pg.id }))}
            onChange={setPage}
          />
        )}
        {scope === "attempt" && (
          <SelectMenu
            variant="inline"
            ariaLabel="Attempt"
            value={String(attempt)}
            options={attempts.map((a, i) => ({ value: String(i), label: `#${i + 1} ${a.outcome}` }))}
            onChange={(v) => setAttempt(Number(v))}
          />
        )}
        <input
          className="find"
          placeholder="Find in diff"
          value={find}
          onChange={(e) => {
            setFind(e.target.value);
            setHit(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") setHit((h) => (e.shiftKey ? h - 1 + hits : h + 1) % Math.max(1, hits));
          }}
        />
        {find && <span className="muted small">{hits ? `${(hit % hits) + 1}/${hits}` : "0/0"}</span>}
        <DiffStyleToggle value={p.diffStyle} onChange={(diffStyle) => setPrefs({ diffStyle })} />
        {drafts.length > 0 && (
          <button
            type="button"
            className="primary small"
            data-testid="send-review-notes"
            disabled={sendingDrafts}
            onClick={() => void sendAll()}
            title={`Send ${drafts.length} draft comment${drafts.length === 1 ? "" : "s"} as ${draftOwnerCount} worker note${draftOwnerCount === 1 ? "" : "s"}`}
          >
            {sendingDrafts ? "Sending…" : `Send ${draftOwnerCount} note${draftOwnerCount === 1 ? "" : "s"} (${drafts.length})`}
          </button>
        )}
      </div>
      {error && <div className="tab-empty">{error}</div>}
      {!error && files.length === 0 && <div className="tab-empty">No changes in this scope.</div>}
      <div className="diff-body" ref={body}>
        {files.map((f) => {
          const viewed = isViewed(f);
          const autoCollapsed = f.lines.length > AUTO_COLLAPSE_FILE_LINES || totalLines > AUTO_COLLAPSE_TOTAL_LINES;
          const explicit = openFiles[f.path];
          const collapsed = viewed || (matchedFiles.has(f.path) ? false : explicit !== undefined ? !explicit : autoCollapsed);
          const showFull = !!fullFiles[f.path] || matchedFiles.has(f.path) || f.lines.length <= MAX_LINES_PER_FILE;
          const visibleLines = showFull ? f.lines : f.lines.slice(0, MAX_LINES_PER_FILE);
          return (
            <section key={f.path} className={`diff-file ${viewed ? "viewed" : ""} ${collapsed ? "collapsed" : ""}`}>
              <header
                className="diff-file-head"
                onContextMenu={(e) => {
                  const full = resolvedPath(f.path);
                  if (!full) return;
                  e.preventDefault();
                  openPathMenu(e.clientX, e.clientY, full, { raw: f.path });
                }}
              >
                {!viewed && (
                  <button
                    type="button"
                    className="diff-fold-btn"
                    aria-expanded={!collapsed}
                    aria-label={collapsed ? `Expand ${f.path}` : `Collapse ${f.path}`}
                    onClick={() => setOpenFiles((m) => ({ ...m, [f.path]: collapsed }))}
                  >
                    {collapsed ? "▸" : "▾"}
                  </button>
                )}
                <KnownPath path={f.path} />
                <span className="small">
                  <span className="diff-add">+{f.added}</span> <span className="diff-del">−{f.removed}</span>
                </span>
                {collapsed && !viewed && (
                  <button
                    type="button"
                    className="link small"
                    onClick={() => setOpenFiles((m) => ({ ...m, [f.path]: true }))}
                  >
                    Show {f.lines.length} lines
                  </button>
                )}
                <label className="check small">
                  <input
                    type="checkbox"
                    checked={viewed}
                    onChange={(e) =>
                      setPrefs({ viewed: { ...prefs().viewed, [viewedKey(f.path)]: e.target.checked ? f.hash : "" } })
                    }
                  />
                  viewed
                </label>
              </header>
              {!collapsed && (
                <DiffFileLines
                  file={f}
                  visibleLines={visibleLines}
                  showFull={showFull}
                  diffStyle={p.diffStyle}
                  find={find}
                  comment={comment}
                  comments={comments}
                  ownerTarget={ownerTarget}
                  setComment={setComment}
                  submit={submit}
                  removeComment={removeComment}
                  toggleResolve={toggleResolve}
                  onShowAll={() => setFullFiles((m) => ({ ...m, [f.path]: true }))}
                />
              )}
            </section>
          );
        })}
      </div>
    </div>
  );
}

function DiffFileLines({
  file: f,
  visibleLines,
  showFull,
  diffStyle,
  find,
  comment,
  comments,
  ownerTarget,
  setComment,
  submit,
  removeComment,
  toggleResolve,
  onShowAll,
}: {
  file: FileDiff;
  visibleLines: Line[];
  showFull: boolean;
  diffStyle: DiffStyle;
  find: string;
  comment: { file: string; line: number; text: string } | null;
  comments: ReviewComment[];
  ownerTarget: (path: string) => string;
  setComment: (next: { file: string; line: number; text: string } | null) => void;
  submit: () => void;
  removeComment: (id: string) => void;
  toggleResolve: (id: string) => void;
  onShowAll: () => void;
}) {
  const tokens = useDiffTokens(f.path, visibleLines);
  const intra = useMemo(() => computeIntralineMap(visibleLines), [visibleLines]);
  const splitRows = useMemo(() => (diffStyle === "split" ? buildSplitRows(visibleLines) : []), [visibleLines, diffStyle]);

  if (diffStyle === "split") {
    return (
      <table className="diff-split-table" data-diff-style="split">
        <tbody>
          {splitRows.map((row, idx) => {
            if (row.kind === "hunk") {
              return (
                <tr key={idx} className="dl hunk">
                  <td colSpan={4} className="hunk">
                    {row.hunkText}
                  </td>
                </tr>
              );
            }
            const target = row.right?.new ?? row.left?.old ?? 0;
            const canComment = !!row.right && (row.right.kind === "add" || row.right.kind === "ctx");
            const open = comment && comment.file === f.path && comment.line === target && canComment;
            const pinned = canComment ? comments.filter((q) => q.file === f.path && q.line === target) : [];
            return (
              <FragmentRow key={idx}>
                <tr className="dl-split-row">
                  <td className={`gutter ${row.left ? row.left.kind : "empty"}`}>{row.left?.old ?? ""}</td>
                  <td className={`code-cell split-half ${row.left ? row.left.kind : "empty"}`}>
                    {row.left && (
                      <>
                        <span className="sign">{row.left.kind === "del" ? "−" : " "}</span>
                        <DiffCodeText
                          text={row.left.text}
                          tokens={row.leftIdx !== undefined ? tokens?.get(row.leftIdx) : null}
                          intra={row.leftIdx !== undefined ? intra.get(row.leftIdx) : null}
                          kind={row.left.kind === "hunk" ? "ctx" : row.left.kind}
                          find={find}
                        />
                      </>
                    )}
                  </td>
                  <td
                    className={`gutter split-mid ${row.right ? row.right.kind : "empty"} ${canComment ? "commentable" : ""}`}
                    title={canComment ? "Comment on this line" : undefined}
                    onClick={() => canComment && setComment({ file: f.path, line: target, text: "" })}
                  >
                    {row.right?.new ?? ""}
                  </td>
                  <td className={`code-cell split-half ${row.right ? row.right.kind : "empty"}`}>
                    {row.right && (
                      <>
                        <span className="sign">{row.right.kind === "add" ? "+" : " "}</span>
                        <DiffCodeText
                          text={row.right.text}
                          tokens={row.rightIdx !== undefined ? tokens?.get(row.rightIdx) : null}
                          intra={row.rightIdx !== undefined ? intra.get(row.rightIdx) : null}
                          kind={row.right.kind === "hunk" ? "ctx" : row.right.kind}
                          find={find}
                        />
                      </>
                    )}
                  </td>
                </tr>
                {pinned.map((q) => (
                  <tr key={q.id} className={`dl queued review-pin is-${q.status}`}>
                    <td colSpan={4}>
                      <div className="draft small row between gap">
                        <span>
                          <strong className="mono">{q.status}</strong> → <span className="mono">{q.owner}</span>: {q.text}
                        </span>
                        <span className="row gap">
                          {q.status === "draft" ? (
                            <button type="button" className="ghost small" onClick={() => removeComment(q.id)}>
                              Remove
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="ghost small"
                              data-testid="resolve-review-comment"
                              onClick={() => toggleResolve(q.id)}
                            >
                              {q.status === "resolved" ? "Reopen" : "Resolve"}
                            </button>
                          )}
                        </span>
                      </div>
                    </td>
                  </tr>
                ))}
                {open && (
                  <tr className="dl commenting">
                    <td colSpan={4}>
                      <div className="comment-box">
                        <textarea
                          autoFocus
                          rows={2}
                          placeholder={`Draft comment for ${ownerTarget(f.path)}, about line ${target}`}
                          value={comment.text}
                          onChange={(e) => setComment({ ...comment, text: e.target.value })}
                          onKeyDown={(e) => {
                            if (e.key === "Enter" && !e.shiftKey) {
                              e.preventDefault();
                              submit();
                            }
                            if (e.key === "Escape") setComment(null);
                          }}
                        />
                        <div className="row gap">
                          <button className="primary small" onClick={submit}>
                            Add draft
                          </button>
                          <button className="ghost small" onClick={() => setComment(null)}>
                            Cancel
                          </button>
                        </div>
                      </div>
                    </td>
                  </tr>
                )}
              </FragmentRow>
            );
          })}
          {!showFull && (
            <tr className="dl diff-more-row">
              <td colSpan={4}>
                <button type="button" className="link small diff-more-btn" onClick={onShowAll}>
                  Show all {f.lines.length} lines ({f.lines.length - visibleLines.length} more)
                </button>
              </td>
            </tr>
          )}
        </tbody>
      </table>
    );
  }

  return (
    <table className="diff-lines" data-diff-style="unified">
      <tbody>
        {visibleLines.map((l, i) => {
          const target = l.new ?? l.old ?? 0;
          const canComment = l.kind === "add" || l.kind === "ctx";
          const open = comment && comment.file === f.path && comment.line === target && canComment;
          const pinned = comments.filter((q) => q.file === f.path && q.line === target);
          return (
            <FragmentRow key={i}>
              <tr className={`dl ${l.kind}`}>
                {l.kind === "hunk" ? (
                  <td colSpan={3} className="hunk">
                    {l.text}
                  </td>
                ) : (
                  <>
                    <td
                      className={`gutter ${canComment ? "commentable" : ""}`}
                      title={canComment ? "Comment on this line" : undefined}
                      onClick={() => canComment && setComment({ file: f.path, line: target, text: "" })}
                    >
                      {l.old ?? ""}
                    </td>
                    <td
                      className={`gutter ${canComment ? "commentable" : ""}`}
                      onClick={() => canComment && setComment({ file: f.path, line: target, text: "" })}
                    >
                      {l.new ?? ""}
                    </td>
                    <td className="code-cell">
                      <span className="sign">{l.kind === "add" ? "+" : l.kind === "del" ? "−" : " "}</span>
                      <DiffCodeText text={l.text} tokens={tokens?.get(i)} intra={intra.get(i)} kind={l.kind} find={find} />
                    </td>
                  </>
                )}
              </tr>
              {pinned.map((q) => (
                <tr key={q.id} className={`dl queued review-pin is-${q.status}`}>
                  <td colSpan={3}>
                    <div className="draft small row between gap">
                      <span>
                        <strong className="mono">{q.status}</strong> → <span className="mono">{q.owner}</span>: {q.text}
                      </span>
                      <span className="row gap">
                        {q.status === "draft" ? (
                          <button type="button" className="ghost small" onClick={() => removeComment(q.id)}>
                            Remove
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="ghost small"
                            data-testid="resolve-review-comment"
                            onClick={() => toggleResolve(q.id)}
                          >
                            {q.status === "resolved" ? "Reopen" : "Resolve"}
                          </button>
                        )}
                      </span>
                    </div>
                  </td>
                </tr>
              ))}
              {open && (
                <tr className="dl commenting">
                  <td colSpan={3}>
                    <div className="comment-box">
                      <textarea
                        autoFocus
                        rows={2}
                        placeholder={`Draft comment for ${ownerTarget(f.path)}, about line ${target}`}
                        value={comment.text}
                        onChange={(e) => setComment({ ...comment, text: e.target.value })}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && !e.shiftKey) {
                            e.preventDefault();
                            submit();
                          }
                          if (e.key === "Escape") setComment(null);
                        }}
                      />
                      <div className="row gap">
                        <button className="primary small" onClick={submit}>
                          Add draft
                        </button>
                        <button className="ghost small" onClick={() => setComment(null)}>
                          Cancel
                        </button>
                      </div>
                    </div>
                  </td>
                </tr>
              )}
            </FragmentRow>
          );
        })}
        {!showFull && (
          <tr className="dl diff-more-row">
            <td colSpan={3}>
              <button type="button" className="link small diff-more-btn" onClick={onShowAll}>
                Show all {f.lines.length} lines ({f.lines.length - visibleLines.length} more)
              </button>
            </td>
          </tr>
        )}
      </tbody>
    </table>
  );
}

function FragmentRow({ children }: { children: React.ReactNode }) {
  return <>{children}</>;
}
