// The files panel: the project tree beside a tabbed viewer. Find in the file (⌘F), go to
// a line (⌘G), search every file (⌘⇧F), and for a run, show the run's change to the open
// file as a diff (D). Open tabs, the active one and the split are remembered.

import { ArrowLeft, ChevronDown, ChevronUp, FileDiff as DiffIcon, ExternalLink, Paperclip, Search, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { api, type GrepHit } from "../api";
import { typing } from "../keys";
import { MOD } from "../desktop";
import { emit, toast } from "../overlay";
import { openPathMenu } from "../paths";
import { setPrefs, prefs, usePrefs } from "../prefs";
import { useFile, useProjectFiles, useRunDiff, useSettings, prefetchFile } from "../query";
import { useNarrow } from "../shell/useNarrow";
import { Problem } from "../ui";
import { DiffStyleToggle, SingleFileDiff } from "../components/CodeDiff";
import { Tip } from "../components/Tip";
import { CodeView, findMatches } from "./CodeView";
import { FileTree } from "./FileTree";
import { RichFileView, extOf, isMarkdownExt, isRichBinaryExt, isRichTextExt } from "./RichFileView";
import { useReviewComments } from "../run/reviewDrafts";

interface Target {
  n: number;
  at: number;
}

/** Split a whole-run patch into one patch per file. */
export function patchesByFile(diff: string): Map<string, { patch: string; mark: string }> {
  const out = new Map<string, { patch: string; mark: string }>();
  const parts = diff.split(/^(?=diff --git )/m);
  for (const part of parts) {
    const head = /^diff --git a\/(.+?) b\/(.+)$/m.exec(part);
    if (!head) continue;
    const mark = /^new file/m.test(part) ? "A" : /^deleted file/m.test(part) ? "D" : "M";
    out.set(head[2]!, { patch: part, mark });
  }
  return out;
}

function relative(path: string, project: string): string {
  if (project && path.startsWith(project + "/")) return path.slice(project.length + 1);
  return path.replace(/^\.\//, "");
}

export function FilesPanel({ run, open: openRequest, layout = "horizontal", visible = true }: { run?: string; open?: { path: string; line?: number; n: number } | null; layout?: "horizontal" | "vertical"; visible?: boolean }) {
  const p = usePrefs();
  const settings = useSettings();
  const project = settings.data?.project ?? "";
  const files = useProjectFiles();
  const runDiff = useRunDiff(run ?? null, visible);
  const saved = p.openFiles[project] ?? { tabs: [], active: null };
  const [tabs, setTabsState] = useState<string[]>(saved.tabs);
  const [active, setActiveState] = useState<string | null>(saved.active);
  const [target, setTarget] = useState<Record<string, Target>>({});
  const [filter, setFilter] = useState("");
  const [mode, setMode] = useState<"tree" | "search">("tree");
  const [find, setFind] = useState<{ open: boolean; q: string; i: number }>({ open: false, q: "", i: 0 });
  const [goto, setGoto] = useState<string | null>(null);
  const [reveal, setReveal] = useState<{ path: string; n: number } | null>(null);
  const [selectedTabs, setSelectedTabs] = useState<string[]>([]);
  const [rawOverrides, setRawOverrides] = useState<Record<string, boolean>>({});
  const [commentLine, setCommentLine] = useState<number | null>(null);
  const [commentText, setCommentText] = useState("");
  const [issueCache, setIssueCache] = useState<{ ref: string; title: string }[]>([]);
  const lastClickedTab = useRef<string | null>(null);
  const { comments, drafts, sending: sendingDrafts, addDraft, removeComment, sendDrafts } = useReviewComments(run ?? "__workspace__");
  const root = useRef<HTMLDivElement>(null);
  const narrow = useNarrow();
  const singlePane = narrow && layout === "horizontal";
  const [mobileBrowse, setMobileBrowse] = useState(false);
  const layoutId = layout === "vertical" ? "taskmaster-files-run" : "taskmaster-files";
  const split = useDefaultLayout({ id: layoutId, storage: localStorage });

  const findInput = useRef<HTMLInputElement>(null);
  const gotoInput = useRef<HTMLInputElement>(null);

  // Tabs saved for this project come back when the project is known.
  useEffect(() => {
    const s = prefs().openFiles[project];
    if (s) {
      setTabsState(s.tabs);
      setActiveState(s.active);
    }
  }, [project]);

  const persist = useCallback(
    (nextTabs: string[], nextActive: string | null) => {
      setPrefs((x) => ({ openFiles: { ...x.openFiles, [project]: { tabs: nextTabs.slice(-20), active: nextActive } } }));
    },
    [project],
  );

  const openFile = useCallback(
    (raw: string, line?: number) => {
      const path = relative(raw, project);
      setTabsState((all) => {
        const next = all.includes(path) ? all : [...all, path];
        persist(next, path);
        return next;
      });
      setActiveState(path);
      setMobileBrowse(false);
      if (line) setTarget((t) => ({ ...t, [path]: { n: line, at: Date.now() } }));
    },
    [project, persist],
  );

  useEffect(() => {
    if (openRequest) openFile(openRequest.path, openRequest.line);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openRequest?.n]);

  const closeTab = (path: string) => {
    setSelectedTabs((sel) => sel.filter((s) => s !== path));
    setTabsState((all) => {
      const i = all.indexOf(path);
      const next = all.filter((t) => t !== path);
      const nextActive = active === path ? (next[Math.min(i, next.length - 1)] ?? null) : active;
      setActiveState(nextActive);
      persist(next, nextActive);
      return next;
    });
  };

  const closeSelectedTabs = () => {
    if (!selectedTabs.length) return;
    const drop = new Set(selectedTabs);
    setSelectedTabs([]);
    setTabsState((all) => {
      const next = all.filter((t) => !drop.has(t));
      const nextActive = active && !drop.has(active) ? active : (next[0] ?? null);
      setActiveState(nextActive);
      persist(next, nextActive);
      return next;
    });
  };

  const file = useFile(active);
  const changed = useMemo(() => {
    const map = new Map<string, string>();
    if (runDiff.data) for (const [path, v] of patchesByFile(runDiff.data.diff)) map.set(path, v.mark);
    return map;
  }, [runDiff.data]);
  const patch = active && runDiff.data ? patchesByFile(runDiff.data.diff).get(active)?.patch : undefined;
  const showDiff = !!run && p.fileDiff;
  const activeExt = active ? extOf(active) : "";
  const isRichBin = isRichBinaryExt(activeExt);
  const isRichStruct = isRichTextExt(activeExt);
  const isMd = isMarkdownExt(activeExt);
  const isBinaryError = Boolean(
    file.error && (file.error instanceof Error ? file.error.message : String(file.error)).toLowerCase().includes("binary"),
  );
  const wantRichView = Boolean(
    active &&
      !showDiff &&
      (isRichBin ||
        isBinaryError ||
        (file.data && (isRichStruct ? !rawOverrides[active] : isMd ? !!rawOverrides[active] : false))),
  );
  const lines = useMemo(() => (file.data ? file.data.content.split("\n") : []), [file.data]);
  const matchCount = useMemo(() => (find.q ? findMatches(lines, find.q).length : 0), [lines, find.q]);
  const activeFileComments = useMemo(
    () => (active ? comments.filter((c) => c.file === active && c.status !== "resolved") : []),
    [comments, active],
  );
  const commentedLines = useMemo(() => new Set(activeFileComments.map((c) => c.line)), [activeFileComments]);

  // Lazy-fetch issues once when typing `#` inside an inline annotation.
  useEffect(() => {
    if (!/(^|\s)#\S*$/.test(commentText) || issueCache.length > 0) return;
    void api
      .issues()
      .then((res) => {
        setIssueCache(res.slice(0, 40).map((it) => ({ ref: `${it.host}#${it.key}`, title: it.title })));
      })
      .catch(() => undefined);
  }, [commentText, issueCache.length]);

  const mentionToken = useMemo(() => {
    const m = /(?:^|\s)([@#])([^\s]*)$/.exec(commentText);
    return m ? { kind: m[1] as "@" | "#", q: m[2]!.toLowerCase() } : null;
  }, [commentText]);

  const mentionHits = useMemo(() => {
    if (!mentionToken) return [];
    if (mentionToken.kind === "@") {
      return (files.data ?? [])
        .filter((f) => f.toLowerCase().includes(mentionToken.q))
        .slice(0, 6)
        .map((f) => ({ insert: `@${f}`, label: f, sub: "" }));
    }
    return issueCache
      .filter((it) => it.ref.toLowerCase().includes(mentionToken.q) || it.title.toLowerCase().includes(mentionToken.q))
      .slice(0, 6)
      .map((it) => ({ insert: `#${it.ref}`, label: `#${it.ref}`, sub: it.title }));
  }, [mentionToken, files.data, issueCache]);

  // Keys work while focus is anywhere in the panel.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!root.current?.contains(document.activeElement) && document.activeElement !== document.body) return;
      if (!root.current?.offsetParent) return;
      const mod = e.metaKey || e.ctrlKey;
      const k = e.key.toLowerCase();
      if (mod && e.shiftKey && k === "f") {
        e.preventDefault();
        setMode("search");
      } else if (mod && k === "f" && active) {
        e.preventDefault();
        setFind((f) => ({ ...f, open: true }));
        requestAnimationFrame(() => findInput.current?.select());
      } else if (mod && k === "g" && active) {
        e.preventDefault();
        setGoto("");
        requestAnimationFrame(() => gotoInput.current?.focus());
      } else if (!mod && k === "d" && run && !typing(e.target)) {
        e.preventDefault();
        setPrefs({ fileDiff: !prefs().fileDiff });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, run]);

  const crumbs = active ? active.split("/") : [];

  const treeBody = (
    <>
      <div className="files-side-head">
        <div className="seg mini" role="tablist" aria-label="Browse">
          <button type="button" role="tab" aria-selected={mode === "tree"} className={`seg-item ${mode === "tree" ? "on" : ""}`} onClick={() => setMode("tree")}>
            <span className="seg-text">Files</span>
          </button>
          <button type="button" role="tab" aria-selected={mode === "search"} className={`seg-item ${mode === "search" ? "on" : ""}`} onClick={() => setMode("search")}>
            <span className="seg-text">Search</span>
          </button>
        </div>
      </div>
      {mode === "tree" ? (
        <>
          <div className="files-filter">
            <Search size={12} aria-hidden />
            <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter files" aria-label="Filter files" spellCheck={false} />
          </div>
          {files.error ? (
            <div className="pad">
              <Problem error="Couldn’t load project files." onRetry={() => void files.refetch()} />
            </div>
          ) : files.isLoading ? (
            <div className="tree-skel" aria-label="Loading files" role="status">
              {Array.from({ length: 9 }, (_, i) => (
                <span key={i} className="skeleton" style={{ width: `${70 - ((i * 13) % 40)}%`, marginLeft: (i % 3) * 12 }} />
              ))}
            </div>
          ) : (
            <FileTree files={files.data ?? []} active={active} changed={changed} filter={filter} reveal={reveal} onOpen={(f) => openFile(f)} />
          )}
        </>
      ) : (
        <ProjectSearch onOpen={openFile} />
      )}
    </>
  );

  const showMobileTree = singlePane && (!active || mobileBrowse);

  return (
    <div className="files" ref={root}>
      <Group orientation={layout} id={layoutId} className={`files-split ${layout === "vertical" ? "stacked" : ""}`} defaultLayout={split.defaultLayout} onLayoutChanged={split.onLayoutChanged}>
        {(!singlePane || showMobileTree) && (
        <Panel id="tree" defaultSize={singlePane ? "100%" : "36%"} minSize={singlePane ? "100%" : layout === "vertical" ? "22%" : "28%"} maxSize={singlePane ? "100%" : layout === "vertical" ? "70%" : "55%"} className="files-side">
          {treeBody}
        </Panel>
        )}
        {!singlePane && <Separator className="split-handle" />}
        {(!singlePane || !showMobileTree) && (
        <Panel id="viewer" minSize={singlePane ? "100%" : layout === "vertical" ? "30%" : "40%"} className="files-main">
          {tabs.length > 0 && (
            <div className="ftabs" role="tablist" aria-label="Open files">
              {tabs.map((t) => {
                const selected = selectedTabs.includes(t);
                return (
                  <div key={t} className={`ftab ${t === active ? "on" : ""} ${selected ? "selected" : ""}`} onMouseEnter={() => prefetchFile(t)}>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={t === active}
                      className="ftab-name"
                      title={t}
                      onClick={(e) => {
                        if (e.shiftKey && lastClickedTab.current && tabs.includes(lastClickedTab.current)) {
                          const a = tabs.indexOf(lastClickedTab.current);
                          const b = tabs.indexOf(t);
                          const [lo, hi] = a <= b ? [a, b] : [b, a];
                          setSelectedTabs(tabs.slice(lo, hi + 1));
                        } else {
                          setSelectedTabs([]);
                          lastClickedTab.current = t;
                        }
                        setActiveState(t);
                        persist(tabs, t);
                      }}
                      onAuxClick={(e) => e.button === 1 && closeTab(t)}
                    >
                      {t.split("/").pop()}
                      {changed.has(t) && <span className="tree-mark">{changed.get(t)}</span>}
                    </button>
                    <button type="button" className="ftab-x" aria-label={`Close ${t}`} onClick={() => closeTab(t)}>
                      <X size={11} />
                    </button>
                  </div>
                );
              })}
              {selectedTabs.length > 1 && (
                <button
                  type="button"
                  className="ghost small ftab-close-sel"
                  data-testid="files-close-selected"
                  onClick={closeSelectedTabs}
                >
                  Close {selectedTabs.length}
                </button>
              )}
            </div>
          )}
          {active ? (
            <>
              <div className="fbar">
                {singlePane && (
                  <button type="button" className="ghost small" onClick={() => setMobileBrowse(true)} aria-label="Back to file tree">
                    <ArrowLeft size={13} aria-hidden /> Files
                  </button>
                )}
                <nav className="fcrumbs" aria-label="File path">
                  {crumbs.map((part, i) => {
                    const sub = crumbs.slice(0, i + 1).join("/");
                    const last = i === crumbs.length - 1;
                    return (
                      <span key={sub} className={last ? "here" : ""}>
                        {i > 0 && <span className="crumb-sep">/</span>}
                        {last ? (
                          <span>{part}</span>
                        ) : (
                          <button type="button" className="fcrumb" onClick={() => (setMode("tree"), setFilter(""), setReveal({ path: sub, n: Date.now() }))}>
                            {part}
                          </button>
                        )}
                      </span>
                    );
                  })}
                </nav>
                <div className="fbar-actions">
                  {run && showDiff && (
                    <DiffStyleToggle value={p.diffStyle} onChange={(diffStyle) => setPrefs({ diffStyle })} />
                  )}
                  {(isRichStruct || isMd) && active && !showDiff && (
                    <button
                      type="button"
                      className={`chip small ${wantRichView ? "on" : ""}`}
                      data-testid="files-rich-toggle"
                      onClick={() => setRawOverrides((prev) => ({ ...prev, [active]: !prev[active] }))}
                    >
                      {isMd ? (rawOverrides[active] ? "Source" : "Preview") : rawOverrides[active] ? "Rich" : "Raw"}
                    </button>
                  )}
                  {run && drafts.length > 0 && (
                    <button
                      type="button"
                      className="btn small"
                      disabled={sendingDrafts}
                      data-testid="files-send-comments"
                      onClick={() =>
                        void sendDrafts().then((res) => {
                          if (res.count > 0) toast(`Sent ${res.count} file comment${res.count === 1 ? "" : "s"}`);
                        })
                      }
                    >
                      Send {drafts.length} note{drafts.length === 1 ? "" : "s"}
                    </button>
                  )}
                  {run && (
                    <Tip label={showDiff ? "Show the file" : "Show this run's change"} keys="D">
                      <button
                        type="button"
                        className={`tb-btn ${showDiff ? "on" : ""}`}
                        aria-pressed={showDiff}
                        aria-label="Show the run's change as a diff"
                        onClick={() => setPrefs({ fileDiff: !p.fileDiff })}
                      >
                        <DiffIcon size={14} />
                      </button>
                    </Tip>
                  )}
                  <Tip label="Find in file" keys={`${MOD} F`}>
                    <button type="button" className="tb-btn" aria-label="Find in file" onClick={() => (setFind((f) => ({ ...f, open: true })), requestAnimationFrame(() => findInput.current?.select()))}>
                      <Search size={14} />
                    </button>
                  </Tip>
                  <Tip label="Add file to prompt">
                    <button
                      type="button"
                      className="tb-btn"
                      aria-label="Add file to prompt"
                      data-testid="files-add-to-prompt"
                      onClick={() => {
                        emit("chip", { kind: "file", label: `@${active.split("/").pop()}`, value: active });
                        toast("Added to prompt", active, 2000);
                      }}
                    >
                      <Paperclip size={14} />
                    </button>
                  </Tip>
                  <Tip label="Open in your editor">
                    <button
                      type="button"
                      className="tb-btn"
                      aria-label="Open in your editor"
                      onClick={(e) => {
                        const r = e.currentTarget.getBoundingClientRect();
                        openPathMenu(r.left, r.bottom + 4, file.data?.full ?? active, { raw: active, line: target[active]?.n });
                      }}
                    >
                      <ExternalLink size={14} />
                    </button>
                  </Tip>
                </div>
              </div>
              {(find.open || goto !== null) && (
                <div className="findbar">
                  {goto !== null ? (
                    <form
                      className="findbar-row"
                      onSubmit={(e) => {
                        e.preventDefault();
                        const n = Number(goto);
                        if (n >= 1) setTarget((t) => ({ ...t, [active]: { n: Math.min(n, lines.length), at: Date.now() } }));
                        setGoto(null);
                      }}
                    >
                      <span className="findbar-label">Go to line</span>
                      <input
                        ref={gotoInput}
                        autoFocus
                        inputMode="numeric"
                        value={goto}
                        onChange={(e) => setGoto(e.target.value.replace(/\D/g, ""))}
                        onKeyDown={(e) => e.key === "Escape" && (e.preventDefault(), setGoto(null))}
                        placeholder={`1 to ${lines.length}`}
                        aria-label="Line number"
                      />
                    </form>
                  ) : (
                    <div className="findbar-row">
                      <input
                        ref={findInput}
                        autoFocus
                        value={find.q}
                        onChange={(e) => setFind({ open: true, q: e.target.value, i: 0 })}
                        onKeyDown={(e) => {
                          if (e.key === "Escape") {
                            e.preventDefault();
                            setFind({ open: false, q: "", i: 0 });
                          } else if (e.key === "Enter" && matchCount) {
                            e.preventDefault();
                            setFind((f) => ({ ...f, i: (f.i + (e.shiftKey ? matchCount - 1 : 1)) % matchCount }));
                          }
                        }}
                        placeholder="Find in this file"
                        aria-label="Find in this file"
                        spellCheck={false}
                      />
                      <span className="findbar-count">{find.q ? (matchCount ? `${find.i + 1} of ${matchCount}` : "none") : ""}</span>
                      <button type="button" className="icon" aria-label="Previous match" disabled={!matchCount} onClick={() => setFind((f) => ({ ...f, i: (f.i + matchCount - 1) % matchCount }))}>
                        <ChevronUp size={14} />
                      </button>
                      <button type="button" className="icon" aria-label="Next match" disabled={!matchCount} onClick={() => setFind((f) => ({ ...f, i: (f.i + 1) % matchCount }))}>
                        <ChevronDown size={14} />
                      </button>
                      <button type="button" className="icon" aria-label="Close find" onClick={() => setFind({ open: false, q: "", i: 0 })}>
                        <X size={14} />
                      </button>
                    </div>
                  )}
                </div>
              )}
              {commentLine !== null && (
                <div className="fcomment-bar" data-testid="file-inline-comment">
                  <form
                    className="fcomment-form"
                    onSubmit={(e) => {
                      e.preventDefault();
                      const txt = commentText.trim();
                      if (!txt) return;
                      if (run) {
                        addDraft(active, commentLine, txt, "master");
                        toast("Drafted comment", `${active}:${commentLine}`, 1800);
                      } else {
                        emit("chip", { kind: "file", label: `@${active.split("/").pop()}:${commentLine}`, value: `${active}:${commentLine} — ${txt}` });
                        toast("Added annotated reference to prompt", `${active}:${commentLine}`, 1800);
                      }
                      setCommentLine(null);
                      setCommentText("");
                    }}
                  >
                    <span className="fcomment-loc mono">{active.split("/").pop()}:{commentLine}</span>
                    <input
                      autoFocus
                      value={commentText}
                      onChange={(e) => setCommentText(e.target.value)}
                      placeholder={run ? "Note on this line… (@file or #issue)" : "Note for prompt… (@file or #issue)"}
                      aria-label={`Comment on line ${commentLine}`}
                    />
                    <button type="submit" className="btn small" disabled={!commentText.trim()}>
                      {run ? "Save draft" : "Add to prompt"}
                    </button>
                    <button type="button" className="ghost small" onClick={() => (setCommentLine(null), setCommentText(""))}>
                      Cancel
                    </button>
                  </form>
                  {mentionHits.length > 0 && (
                    <div className="fcomment-suggest">
                      {mentionHits.map((m) => (
                        <button
                          key={m.insert}
                          type="button"
                          className="chip small"
                          onClick={() => setCommentText((prev) => prev.replace(/([@#])([^\s]*)$/, `${m.insert} `))}
                        >
                          <span className="mono">{m.label}</span>
                          {m.sub && <span className="muted" style={{ marginLeft: 4 }}>{m.sub.slice(0, 32)}</span>}
                        </button>
                      ))}
                    </div>
                  )}
                  {activeFileComments.filter((c) => c.line === commentLine).map((c) => (
                    <div key={c.id} className="fcomment-existing">
                      <span className="small">{c.text}</span>
                      <span className="muted small mono">({c.status})</span>
                      {c.status === "draft" && (
                        <button type="button" className="ghost small" onClick={() => removeComment(c.id)}>
                          Delete
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              )}
              <div className="fview">
                {showDiff ? (
                  runDiff.isLoading ? (
                    <CodeSkeleton />
                  ) : patch ? (
                    <div className="fdiff">
                      <SingleFileDiff path={active} patch={patch} style={p.diffStyle} find={find.open ? find.q : ""} />
                    </div>
                  ) : (
                    <div className="tab-empty">This run did not change {active.split("/").pop()}.</div>
                  )
                ) : (isRichBin || isBinaryError) ? (
                  <RichFileView path={active} />
                ) : file.error ? (
                  <div className="pad error-line">{file.error instanceof Error ? file.error.message : String(file.error)}</div>
                ) : !file.data ? (
                  <CodeSkeleton />
                ) : wantRichView ? (
                  <RichFileView path={active} textContent={file.data.content} />
                ) : (
                  <CodeView
                    path={active}
                    content={file.data.content}
                    line={target[active] ?? null}
                    query={find.open ? find.q : ""}
                    current={find.i}
                    commentedLines={commentedLines}
                    onLineComment={(ln) => {
                      setCommentLine(ln);
                      setCommentText("");
                    }}
                  />
                )}
              </div>
              {file.data?.truncated && !showDiff && <div className="fnote">Showing the first 512 KiB, read-only.</div>}
            </>
          ) : (
            <div className="files-empty">
              <p>Pick a file from the tree, or press {MOD} K and type its name.</p>
            </div>
          )}
        </Panel>
        )}
      </Group>
    </div>
  );
}

function CodeSkeleton() {
  return (
    <div className="code-skel" role="status" aria-label="Loading the file">
      {Array.from({ length: 14 }, (_, i) => (
        <span key={i} className="skeleton" style={{ width: `${30 + ((i * 37) % 55)}%`, marginLeft: (i % 4) * 14 }} />
      ))}
    </div>
  );
}

function ProjectSearch({ onOpen }: { onOpen: (path: string, line?: number) => void }) {
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<GrepHit[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [more, setMore] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  useEffect(() => {
    const text = q.trim();
    if (text.length < 2) {
      setHits(null);
      return;
    }
    setBusy(true);
    const timer = window.setTimeout(() => {
      void api
        .grep(text)
        .then((r) => {
          setHits(r.hits);
          setMore(r.truncated);
        })
        .catch(() => setHits([]))
        .finally(() => setBusy(false));
    }, 160);
    return () => window.clearTimeout(timer);
  }, [q]);
  const grouped = useMemo(() => {
    const map = new Map<string, GrepHit[]>();
    for (const h of hits ?? []) map.set(h.path, [...(map.get(h.path) ?? []), h]);
    return [...map];
  }, [hits]);
  return (
    <div className="psearch">
      <div className="files-filter">
        <Search size={12} aria-hidden />
        <input ref={input} value={q} onChange={(e) => setQ(e.target.value)} placeholder="Search every file" aria-label="Search every file" spellCheck={false} />
      </div>
      <div className="psearch-list" role="list">
        {busy && !hits && (
          <div className="tree-skel" role="status" aria-label="Searching">
            <span className="skeleton" style={{ width: "60%" }} />
            <span className="skeleton" style={{ width: "80%" }} />
          </div>
        )}
        {hits && hits.length === 0 && <div className="tree-empty">Nothing contains “{q.trim()}”.</div>}
        {grouped.map(([path, list]) => (
          <div key={path} className="psearch-file" role="listitem">
            <div className="psearch-path clip" title={path}>
              {path}
            </div>
            {list.slice(0, 20).map((h) => (
              <button key={`${h.line}:${h.column}`} type="button" className="psearch-hit" onClick={() => onOpen(h.path, h.line)} onMouseEnter={() => prefetchFile(h.path)}>
                <span className="psearch-n">{h.line}</span>
                <span className="clip">{h.text.trim()}</span>
              </button>
            ))}
          </div>
        ))}
        {more && <div className="tree-empty">Showing the first 400 lines. Search for more words to narrow it.</div>}
      </div>
    </div>
  );
}
