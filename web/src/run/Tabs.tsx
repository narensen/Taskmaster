// The side panel's tabs other than the diff and the files: the browser preview and
// screenshots, web search, and the terminal transcript.

import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { api, searchWeb, type AgentEntry, type RunDetail } from "../api";
import { ExternalLink, Rich } from "../paths";
import { emit, openMenu, toast } from "../overlay";
import { usePrefs } from "../prefs";
import { SelectMenu } from "../components/SelectMenu";
import { DevicePanel } from "../components/DevicePanel";

// Browser.

export function BrowserTab({
  run,
  detail,
  entries,
  liveRunning = false,
  activeRoute,
  onSelectRoute,
}: {
  run: string;
  detail: RunDetail | null;
  entries: AgentEntry[];
  liveRunning?: boolean;
  activeRoute?: string;
  onSelectRoute?: (route: string) => void;
}) {
  const routes = useMemo(() => {
    const fromPlan = detail?.plan?.pages.map((p) => ({ page: p.id, route: p.route })) ?? [];
    return fromPlan.length ? fromPlan : (detail?.pages ?? []).map((p) => ({ page: p.id, route: p.route ?? "/" }));
  }, [detail]);
  const [page, setPage] = useState<string>("");
  const [shots, setShots] = useState<string[]>([]);
  const [variant, setVariant] = useState<"desktop" | "mobile" | "before" | "diff">("desktop");
  const [img, setImg] = useState<string | null>(null);
  const key = `taskmaster.preview.${run}`;
  const [base, setBase] = useState(() => localStorage.getItem(key) ?? "");
  const [customOpen, setCustomOpen] = useState(() => Boolean(localStorage.getItem(key)));
  const [pane, setPane] = useState<string | null>(null);
  const [showDevices, setShowDevices] = useState(false);
  const checks = entries.filter((e) => e.kind === "preview");

  useEffect(() => {
    api.screens(run).then(setShots).catch(() => setShots([]));
  }, [run, detail?.phase]);
  useEffect(() => {
    if (!page && routes[0]) setPage(routes[0].page);
  }, [routes, page]);
  useEffect(() => {
    if (!activeRoute) return;
    const matched = routes.find((r) => r.route === activeRoute);
    if (matched && matched.page !== page) setPage(matched.page);
  }, [activeRoute, page, routes]);
  const variantKey = (basePage: string, suffix: string) => {
    const tail = `--${suffix}`;
    return `${basePage.slice(0, Math.max(0, 64 - tail.length))}${tail}`;
  };
  const availableVariants = useMemo(() => {
    if (!page) return [] as Array<{ id: "desktop" | "mobile" | "before" | "diff"; label: string; key: string }>;
    const list: Array<{ id: "desktop" | "mobile" | "before" | "diff"; label: string; key: string }> = [];
    if (shots.includes(page)) list.push({ id: "desktop", label: "Desktop", key: page });
    const mobileKey = variantKey(page, "mobile");
    if (shots.includes(mobileKey)) list.push({ id: "mobile", label: "Mobile 390px", key: mobileKey });
    const beforeKey = variantKey(page, "before");
    if (shots.includes(beforeKey)) list.push({ id: "before", label: "Before", key: beforeKey });
    const diffKey = variantKey(page, "diff");
    if (shots.includes(diffKey)) list.push({ id: "diff", label: "Visual diff", key: diffKey });
    return list;
  }, [page, shots]);
  const activeShotKey = availableVariants.find((v) => v.id === variant)?.key ?? (page && shots.includes(page) ? page : "");

  useEffect(() => {
    setImg(null);
    if (!activeShotKey) return;
    let url: string | null = null;
    api
      .screen(run, activeShotKey)
      .then((u) => {
        url = u;
        setImg(u);
      })
      .catch(() => setImg(null));
    return () => {
      if (url) URL.revokeObjectURL(url);
    };
  }, [run, activeShotKey]);

  const route = routes.find((r) => r.page === page)?.route ?? "/";
  const address = base ? base.replace(/\/+$/, "") + route : "";

  const handleSelectPage = (nextPage: string) => {
    setPage(nextPage);
    const r = routes.find((item) => item.page === nextPage);
    if (r) onSelectRoute?.(r.route);
  };

  return (
    <div className="browser-tab">
      <div className="toolbar">
        <SelectMenu
          variant="inline"
          ariaLabel="Route"
          value={page}
          options={routes.map((r) => ({
            value: r.page,
            label: `${r.route} · ${r.page}`,
            note: shots.includes(r.page) ? undefined : "no picture",
          }))}
          onChange={handleSelectPage}
        />
        {customOpen ? (
          <>
            <input
              className="grow"
              placeholder="Custom URL, e.g. http://127.0.0.1:3000"
              value={base}
              onChange={(e) => {
                setBase(e.target.value);
                localStorage.setItem(key, e.target.value);
              }}
            />
            {base && (
              <button
                type="button"
                className="ghost small"
                onClick={() => {
                  setBase("");
                  setPane(null);
                  localStorage.removeItem(key);
                }}
              >
                Clear
              </button>
            )}
            <button type="button" className="ghost small" onClick={() => setCustomOpen(false)}>
              Hide
            </button>
          </>
        ) : (
          <button
            type="button"
            className="ghost small"
            onClick={() => setCustomOpen(true)}
            title="Optional: point route links at an external dev server address"
          >
            Custom URL
          </button>
        )}
        <button
          type="button"
          className={`ghost small ${showDevices ? "on" : ""}`}
          onClick={() => setShowDevices((s) => !s)}
          data-testid="toggle-device-panel"
        >
          {showDevices ? "Hide simulators" : "Simulators"}
        </button>
      </div>
      {showDevices && (
        <div className="pad-x" style={{ paddingBottom: 10 }}>
          <DevicePanel />
        </div>
      )}
      <div className="muted small pad-x">
        {checks.length
          ? `Verification opened ${checks[checks.length - 1]!.routes?.length ?? 0} route(s); captures appear below.`
          : "No verification screenshot captured yet."}{" "}
        {liveRunning ? "Select a route below to switch both the live preview and its capture." : ""}
      </div>
      <div className="route-links small">
        {routes.map((r) => {
          const href = base ? base.replace(/\/+$/, "") + r.route : "";
          const active = r.page === page || r.route === activeRoute;
          return (
            <a
              key={r.page}
              className={`${href || onSelectRoute ? "link-word" : "muted"}${active ? " on" : ""}`}
              href={href || undefined}
              onClick={(e) => {
                e.preventDefault();
                handleSelectPage(r.page);
                if (href) setPane(href);
              }}
              onContextMenu={(e) => {
                if (!href) return;
                e.preventDefault();
                openMenu(e.clientX, e.clientY, [
                  { label: "Open in the pane", run: () => (handleSelectPage(r.page), setPane(href)) },
                  { label: "Open in the system browser", run: () => window.open(href, "_blank", "noopener") },
                ]);
              }}
            >
              {r.route}
            </a>
          );
        })}
      </div>
      {pane && address && (
        <div className="preview-frame">
          <div className="row between small pad-x">
            <ExternalLink href={pane} />
            <button className="ghost small" onClick={() => setPane(null)}>
              close preview
            </button>
          </div>
          <iframe title="Preview" src={pane} sandbox="allow-scripts allow-same-origin allow-forms" />
        </div>
      )}
      {availableVariants.length > 1 && (
        <div className="row gap wrap pad-x" style={{ paddingBottom: 6 }} role="group" aria-label="Screenshot view">
          {availableVariants.map((v) => (
            <button
              key={v.id}
              type="button"
              className={`ghost small ${variant === v.id || (variant === "desktop" && activeShotKey === v.key) ? "on" : ""}`}
              onClick={() => setVariant(v.id)}
              data-testid={`shot-variant-${v.id}`}
            >
              {v.label}
            </button>
          ))}
        </div>
      )}
      <div className="shot-wrap">
        {img ? (
          <img className={`shot-full ${variant === "mobile" ? "is-mobile-shot" : ""}`} src={img} alt={`Screenshot of ${route} (${variant})`} />
        ) : (
          <div className="frame typed" data-testid="no-picture">
            <div className="typed-line">{route}</div>
            <div className="typed-phase">No picture of this route</div>
          </div>
        )}
      </div>
    </div>
  );
}

// Web search.

interface Result {
  title: string;
  url: string;
  snippet: string;
  engine: string;
}

export function SearchTab() {
  const { searchEndpoint } = usePrefs();
  const [q, setQ] = useState("");
  const [results, setResults] = useState<Result[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [via, setVia] = useState("local SearXNG (127.0.0.1:8888)");
  const search = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!q.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const found = await searchWeb(q.trim(), searchEndpoint);
      setVia(found.endpoint);
      setResults(found.results.map((r) => ({ title: r.title, url: r.url, snippet: r.content, engine: r.engine })));
    } catch (err) {
      setError(`${err instanceof Error ? err.message : String(err)}`);
      setResults(null);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="search-tab">
      <form className="toolbar" onSubmit={search}>
        <input className="grow" placeholder="Search the web" value={q} onChange={(e) => setQ(e.target.value)} />
        <button className="primary small" disabled={busy}>
          {busy ? <span className="spin" aria-hidden /> : null}
          Search
        </button>
      </form>
      <div className="muted small pad-x">via {via}</div>
      {error && <div className="pad error-line">{error}</div>}
      {results && results.length === 0 && <div className="tab-empty">No results. Try fewer or different words.</div>}
      {!results && !error && <div className="tab-empty">Search the web from inside the run. Attach a result and it rides along with your next note.</div>}
      <ol className="results">
        {results?.map((r) => (
          <li key={r.url} className="result">
            <ExternalLink href={r.url}>{r.title}</ExternalLink>
            <div className="muted small break result-url">
              {r.url}
              {r.engine && <span className="muted small"> · {r.engine}</span>}
            </div>
            {r.snippet && <p className="small">{r.snippet}</p>}
            <button
              className="ghost small"
              onClick={() => {
                emit("chip", { kind: "search", label: r.title.slice(0, 40), value: r.url, url: r.url });
                toast("Attached to the next note", r.url, 2500);
              }}
            >
              Attach to next note
            </button>
          </li>
        ))}
      </ol>
    </div>
  );
}

// Terminal.

export function TerminalTab({ run, entries, project, onRan }: { run: string; entries: AgentEntry[]; project: string; onRan: () => void }) {
  const lines = entries.filter((e) => (e.agent.id === "runtime" || e.agent.id === "person") && e.kind !== "preview");
  const [command, setCommand] = useState("");
  const [busy, setBusy] = useState(false);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // Chrome returns a promise from scrollIntoView; an effect may only return a cleanup.
    void end.current?.scrollIntoView({ block: "end" });
  }, [lines.length]);
  const runIt = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!command.trim()) return;
    setBusy(true);
    try {
      await api.terminal(run, command);
      setCommand("");
      onRan();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="terminal-tab">
      <div className="term" aria-label="Commands the daemon ran">
        {lines.length === 0 && <div className="tab-empty">The daemon has not run a command for this run yet.</div>}
        {lines.map((l, i) => (
          <Fragment key={i}>
            {l.kind === "command" ? (
              <div className={`term-cmd ${l.typed ? "typed" : ""}`}>
                <span className="muted">{l.typed ? "you $" : "daemon $"}</span> <Rich text={l.command ?? ""} />
              </div>
            ) : (
              <pre className={`term-out ${l.ok === false ? "bad" : ""}`}>
                <Rich text={l.text ?? ""} />
                {l.typed && l.code !== undefined && <span className="muted">{`\n[exit ${l.code ?? "?"}]`}</span>}
              </pre>
            )}
          </Fragment>
        ))}
        <div ref={end} />
      </div>
      <form className="term-input" onSubmit={runIt}>
        <div className="term-label small">
          <span className="strong">Your commands</span> run on the project machine as you, in {project || "the project"}. Page workers still cannot run shell.
        </div>
        <div className="row gap">
          <span className="muted">$</span>
          <input
            className="grow mono"
            value={command}
            onChange={(e) => setCommand(e.target.value)}
            placeholder="git status"
            aria-label="Command to run on the project machine"
            spellCheck={false}
          />
          <button className="small" disabled={busy}>
            {busy ? "running…" : "Run"}
          </button>
        </div>
      </form>
    </div>
  );
}
