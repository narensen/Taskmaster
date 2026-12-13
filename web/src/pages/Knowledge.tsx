// Unified Knowledge destination (`/knowledge`, plus deep links `/dictionary`, `/errorography`, `/skills`).
// Combines Codebase Atlas, Policy-as-Code, Rules & Pack, Dictionary, Mistakes, and Skills.

import { useCallback, useEffect, useState } from "react";
import {
  BookOpen,
  Bug,
  Flame,
  FolderKanban,
  GitBranch,
  Layers,
  Map as MapIcon,
  Network,
  Puzzle,
  RefreshCw,
  Save,
  Shield,
} from "lucide-react";
import { api, type Atlas, type Policy, type RulesSyncStatus } from "../api";
import { toast } from "../overlay";
import { useSearch } from "../router";
import { Empty, Loading, Problem } from "../ui";
import { Dictionary } from "./Dictionary";
import { Errorography } from "./Errorography";
import { Skills } from "./Skills";
import "./Knowledge.css";

export type KnowledgeTab = "atlas" | "policy" | "rules" | "dictionary" | "mistakes" | "skills";

const TABS: { id: KnowledgeTab; label: string; icon: typeof MapIcon }[] = [
  { id: "atlas", label: "Atlas", icon: MapIcon },
  { id: "policy", label: "Policy", icon: Shield },
  { id: "rules", label: "Rules & Pack", icon: Layers },
  { id: "dictionary", label: "Dictionary", icon: BookOpen },
  { id: "mistakes", label: "Mistakes", icon: Bug },
  { id: "skills", label: "Skills", icon: Puzzle },
];

const LANG_SHADES: Record<string, string> = {
  Rust: "#e5e5e5",
  TypeScript: "#b8b8b8",
  JavaScript: "#8f8f8f",
  Python: "#d4d4d4",
  CSS: "#666666",
  HTML: "#9e9e9e",
  Go: "#c2c2c2",
  JSON: "#525252",
  TOML: "#737373",
  Markdown: "#a3a3a3",
  Shell: "#cccccc",
};

function langShade(lang: string, i: number): string {
  if (LANG_SHADES[lang]) return LANG_SHADES[lang]!;
  const shades = ["#e5e5e5", "#b8b8b8", "#8f8f8f", "#d4d4d4", "#666666", "#a3a3a3"];
  return shades[i % shades.length]!;
}

function splitLines(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function parseTab(raw: string | null): KnowledgeTab | null {
  if (!raw) return null;
  if (raw === "errorography") return "mistakes";
  if (TABS.some((t) => t.id === raw)) return raw as KnowledgeTab;
  return null;
}

function AtlasPanel() {
  const [atlas, setAtlas] = useState<Atlas | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async (refresh = false) => {
    if (refresh) setRefreshing(true);
    else setLoading(true);
    setError(null);
    try {
      const data = await api.atlas(refresh);
      setAtlas(data);
      if (refresh) toast("Atlas rebuilt", `Indexed ${data.total_files} files`, 2500);
    } catch {
      setError("Couldn’t load the codebase atlas.");
    } finally {
      setLoading(false);
      setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  if (loading && !atlas) {
    return <Loading rows={4} tall label="Indexing repository architecture" />;
  }
  if (error && !atlas) {
    return <Problem error={error} onRetry={() => void load(false)} />;
  }
  if (!atlas) {
    return (
      <Empty title="Atlas unavailable" icon={<MapIcon size={18} strokeWidth={1.5} />}>
        Open a project directory to build the architectural map.
      </Empty>
    );
  }

  const totalLangLines = atlas.languages.reduce((n, l) => n + l.lines, 0) || 1;
  const maxChurn = Math.max(1, ...atlas.hotspots.map((h) => h.touches));

  return (
    <div className="stack" style={{ gap: 4 }} data-testid="atlas-view">
      <Problem error={error} onRetry={() => void load(true)} />
      <div className="knowledge-kpis">
        <div className="knowledge-kpi">
          <span className="knowledge-kpi-label"><FolderKanban size={13} aria-hidden /> Source files</span>
          <span className="knowledge-kpi-value mono">{atlas.total_files.toLocaleString()}</span>
          <span className="small muted">{atlas.modules.length} module clusters</span>
        </div>
        <div className="knowledge-kpi">
          <span className="knowledge-kpi-label"><Layers size={13} aria-hidden /> Lines of code</span>
          <span className="knowledge-kpi-value mono">{atlas.total_lines.toLocaleString()}</span>
          <span className="small muted">{atlas.languages.length} languages</span>
        </div>
        <div className="knowledge-kpi">
          <span className="knowledge-kpi-label"><Network size={13} aria-hidden /> Import hubs</span>
          <span className="knowledge-kpi-value mono">{atlas.hubs.length}</span>
          <span className="small muted">High-fan-in files</span>
        </div>
        <div className="knowledge-kpi">
          <span className="knowledge-kpi-label"><GitBranch size={13} aria-hidden /> Indexed commit</span>
          <span className="knowledge-kpi-value mono">{atlas.head ?? "uncommitted"}</span>
          <span className="small muted">.taskmaster/atlas.json</span>
        </div>
      </div>

      <div className="row between wrap gap" style={{ paddingTop: 12 }}>
        <div className="small muted">
          {atlas.conventions.length > 0 ? atlas.conventions.join(" · ") : "No detected conventions"}
        </div>
        <button
          type="button"
          className="small"
          disabled={refreshing}
          onClick={() => void load(true)}
          data-testid="atlas-refresh-btn"
        >
          <RefreshCw size={13} className={refreshing ? "spin-ico" : ""} aria-hidden />{" "}
          {refreshing ? "Re-indexing…" : "Rebuild Atlas"}
        </button>
      </div>

      {atlas.languages.length > 0 && (
        <section className="knowledge-section">
          <h3>Language composition</h3>
          <div className="stacked-bar">
            {atlas.languages.map((l, i) => (
              <div
                key={l.language}
                style={{
                  width: `${Math.max(1.5, (l.lines / totalLangLines) * 100)}%`,
                  backgroundColor: langShade(l.language, i),
                }}
                title={`${l.language}: ${l.files} files, ${l.lines.toLocaleString()} lines`}
              />
            ))}
          </div>
          <div className="stacked-legend mono small">
            {atlas.languages.slice(0, 8).map((l, i) => (
              <span key={l.language}>
                <i className="dot" style={{ backgroundColor: langShade(l.language, i) }} />
                {l.language} {((l.lines / totalLangLines) * 100).toFixed(1)}% ({l.files})
              </span>
            ))}
          </div>
        </section>
      )}

      <section className="knowledge-section">
        <h3>Module clusters</h3>
        {atlas.modules.length === 0 ? (
          <p className="muted small">No module clusters indexed yet.</p>
        ) : (
          <div className="knowledge-modules">
            {atlas.modules.slice(0, 12).map((m) => (
              <div key={m.name} className="knowledge-module-row">
                <div className="row between gap">
                  <strong className="mono clip">{m.name}</strong>
                  <span className="knowledge-meta mono">{m.files} files</span>
                </div>
                <div className="mono small muted">
                  {m.lines.toLocaleString()} loc · {m.exports} exports · {m.tests} tests
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      <div className="knowledge-split">
        <section className="knowledge-section">
          <h3><Network size={14} aria-hidden /> Import hubs</h3>
          {atlas.hubs.length === 0 ? (
            <p className="muted small">No internal relative import hubs detected.</p>
          ) : (
            <div>
              {atlas.hubs.slice(0, 10).map((h) => (
                <div key={h.path} className="knowledge-row">
                  <code className="mono small" title={h.path}>{h.path}</code>
                  <span className="knowledge-meta mono">{h.imports_in} refs · {h.exports} exp</span>
                </div>
              ))}
            </div>
          )}
        </section>

        <section className="knowledge-section">
          <h3><Flame size={14} aria-hidden /> Git churn hotspots</h3>
          {atlas.hotspots.length === 0 ? (
            <p className="muted small">No recent git history hotspots yet.</p>
          ) : (
            <div className="stack" style={{ gap: 10 }}>
              {atlas.hotspots.slice(0, 10).map((h) => (
                <div key={h.path} className="stack" style={{ gap: 4 }}>
                  <div className="row between gap">
                    <code className="mono small" title={h.path}>{h.path}</code>
                    <span className="knowledge-meta mono">{h.touches} touches</span>
                  </div>
                  <div className="heat-track">
                    <div className="heat-fill" style={{ width: `${(h.touches / maxChurn) * 100}%` }} />
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}

function PolicyPanel() {
  const [policy, setPolicy] = useState<Policy | null>(null);
  const [source, setSource] = useState<string | null>(null);
  const [toml, setToml] = useState<string>("");
  const [repoFile, setRepoFile] = useState(true);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [deniedText, setDeniedText] = useState("");
  const [protectedText, setProtectedText] = useState("");
  const [allowedHosts, setAllowedHosts] = useState("");
  const [deniedHosts, setDeniedHosts] = useState("");
  const [redactText, setRedactText] = useState("");
  const [maxRunUsd, setMaxRunUsd] = useState("");
  const [dailyUsd, setDailyUsd] = useState("");
  const [crossFamily, setCrossFamily] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await api.policy();
      setPolicy(res.policy);
      setSource(res.source);
      setToml(res.toml);
      setRepoFile(res.source !== ".taskmaster/policy.json");
      setDeniedText(res.policy.denied_globs.join("\n"));
      setProtectedText(res.policy.protected_globs.join("\n"));
      setAllowedHosts(res.policy.allowed_fetch_hosts.join("\n"));
      setDeniedHosts(res.policy.denied_fetch_hosts.join("\n"));
      setRedactText(res.policy.redact_patterns.join("\n"));
      setMaxRunUsd(res.policy.max_run_cost_usd != null ? String(res.policy.max_run_cost_usd) : "");
      setDailyUsd(res.policy.daily_budget_usd != null ? String(res.policy.daily_budget_usd) : "");
      setCrossFamily(res.policy.require_cross_family_review);
    } catch {
      setError("Couldn’t load repository policy.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const next: Policy = {
        denied_globs: splitLines(deniedText),
        protected_globs: splitLines(protectedText),
        allowed_fetch_hosts: splitLines(allowedHosts),
        denied_fetch_hosts: splitLines(deniedHosts),
        redact_patterns: splitLines(redactText),
        max_run_cost_usd: maxRunUsd.trim() ? Number(maxRunUsd.trim()) : null,
        daily_budget_usd: dailyUsd.trim() ? Number(dailyUsd.trim()) : null,
        require_cross_family_review: crossFamily,
      };
      const res = await api.savePolicy(next, repoFile);
      setPolicy(res.policy);
      setSource(res.source);
      setToml(res.toml);
      toast("Policy saved", `Written to ${res.source}`, 2500);
    } catch {
      setError("Couldn’t save policy. Your edits are still in the form.");
    } finally {
      setSaving(false);
    }
  };

  if (loading && !policy) return <Loading rows={4} tall label="Loading repository policy" />;
  if (error && !policy) return <Problem error={error} onRetry={() => void load()} />;
  if (!policy) return null;

  return (
    <div className="stack" style={{ gap: 16 }} data-testid="policy-view">
      <Problem error={error} />
      <section className="knowledge-section">
        <div className="row between wrap gap">
          <div>
            <h3><Shield size={14} aria-hidden /> Policy guardrails</h3>
            <p className="muted small" style={{ margin: "4px 0 0" }}>
              Source: <code className="mono">{source ?? "built-in defaults"}</code>. Enforced across Code Mode, spend caps, and exports.
            </p>
          </div>
          <div className="row gap wrap">
            <label className="knowledge-check">
              <input type="checkbox" checked={repoFile} onChange={(e) => setRepoFile(e.target.checked)} />
              <span>Commit to taskmaster.policy.toml</span>
            </label>
            <button type="button" className="primary small" disabled={saving} onClick={() => void save()} data-testid="policy-save-btn">
              <Save size={13} aria-hidden /> {saving ? "Saving…" : "Save policy"}
            </button>
          </div>
        </div>

        <div className="policy-grid">
          <label className="workbench-field">
            <span>Denied file globs</span>
            <textarea className="mono" rows={4} value={deniedText} onChange={(e) => setDeniedText(e.target.value)} />
          </label>
          <label className="workbench-field">
            <span>Protected file globs (require review)</span>
            <textarea className="mono" rows={4} value={protectedText} onChange={(e) => setProtectedText(e.target.value)} placeholder="src/auth/**&#10;migrations/**" />
          </label>
          <label className="workbench-field">
            <span>Allowed fetch hosts (optional allowlist)</span>
            <textarea className="mono" rows={3} value={allowedHosts} onChange={(e) => setAllowedHosts(e.target.value)} placeholder="docs.rs&#10;npmjs.org" />
          </label>
          <label className="workbench-field">
            <span>Denied fetch hosts</span>
            <textarea className="mono" rows={3} value={deniedHosts} onChange={(e) => setDeniedHosts(e.target.value)} />
          </label>
          <label className="workbench-field">
            <span>Max run cost cap (USD)</span>
            <input className="mono" type="number" min="0.1" step="0.5" value={maxRunUsd} onChange={(e) => setMaxRunUsd(e.target.value)} placeholder="unlimited" />
          </label>
          <label className="workbench-field">
            <span>Daily budget cap (USD)</span>
            <input className="mono" type="number" min="0.1" step="1" value={dailyUsd} onChange={(e) => setDailyUsd(e.target.value)} placeholder="unlimited" />
          </label>
          <label className="workbench-field policy-span-2">
            <span>Custom secret redaction literals (one per line)</span>
            <textarea className="mono" rows={2} value={redactText} onChange={(e) => setRedactText(e.target.value)} placeholder="INTERNAL_API_TOKEN_PREFIX" />
          </label>
        </div>

        <label className="knowledge-check">
          <input type="checkbox" checked={crossFamily} onChange={(e) => setCrossFamily(e.target.checked)} />
          <span>Require cross-family model provider for code review</span>
        </label>
      </section>

      <section className="knowledge-section">
        <h3>Rendered TOML</h3>
        <pre className="policy-toml mono">{toml}</pre>
      </section>
    </div>
  );
}

function RulesPackPanel() {
  const [status, setStatus] = useState<RulesSyncStatus | null>(null);
  const [pack, setPack] = useState<{ content: string; bytes: number; estimated_tokens: number } | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [syncing, setSyncing] = useState(false);

  const loadAll = useCallback(async () => {
    setLoading(true);
    setError(null);
    const [rStatus, rPack] = await Promise.allSettled([api.rulesStatus(), api.contextPack()]);
    if (rStatus.status === "fulfilled") setStatus(rStatus.value);
    if (rPack.status === "fulfilled") setPack(rPack.value);
    if (rStatus.status === "rejected" && rPack.status === "rejected") {
      setError("Couldn’t load agent rules or context pack.");
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const syncFromPrimary = async () => {
    setSyncing(true);
    try {
      const res = await api.syncRules(status?.primary ?? undefined);
      setStatus(res.status);
      toast("Agent rules synced", `Updated: ${res.written.join(", ") || "already in sync"}`);
    } catch {
      toast("Couldn’t sync agent rules.");
    } finally {
      setSyncing(false);
    }
  };

  const copyPack = async () => {
    if (!pack) return;
    try {
      await navigator.clipboard.writeText(pack.content);
      toast("Context pack copied", `~${pack.estimated_tokens} tokens ready to paste`);
    } catch {
      toast("Copy failed");
    }
  };

  if (loading && !status && !pack) {
    return <Loading rows={3} tall label="Loading rules and context pack" />;
  }

  return (
    <div className="stack" style={{ gap: 8 }} data-testid="rules-pack-panel">
      <Problem error={error} onRetry={() => void loadAll()} />
      <section className="knowledge-section">
        <div className="row between wrap gap">
          <div>
            <h3>Agent instructions sync</h3>
            <p className="muted small" style={{ margin: "4px 0 0" }}>
              Keep <code>AGENTS.md</code>, <code>CLAUDE.md</code>, <code>.cursorrules</code>, and Copilot instructions aligned.
            </p>
          </div>
          <div className="row gap wrap">
            <span className="small muted">
              {status?.in_sync ? "In sync" : status?.primary ? `Primary: ${status.primary}` : "No rule file yet"}
            </span>
            <button
              type="button"
              className="primary small"
              disabled={syncing || !status?.primary}
              onClick={() => void syncFromPrimary()}
              data-testid="sync-rules-btn"
            >
              <RefreshCw size={12} aria-hidden /> {syncing ? "Syncing…" : "Sync across agents"}
            </button>
          </div>
        </div>
        {status && (
          <div>
            {status.files.map((f) => (
              <div key={f.path} className="knowledge-row">
                <code className="mono small">{f.path}</code>
                <span className="knowledge-meta mono">
                  {f.present ? `${f.bytes} B` : "missing"}
                  {f.hash ? ` · ${f.hash}` : ""}
                </span>
              </div>
            ))}
          </div>
        )}
      </section>

      <section className="knowledge-section">
        <div className="row between wrap gap">
          <div>
            <h3>Repo context pack (.flow + AST map)</h3>
            <p className="muted small" style={{ margin: "4px 0 0" }}>
              Compact codebase skeleton for sharing with any external model or MCP client.
            </p>
          </div>
          <div className="row gap wrap">
            {pack && <span className="small muted mono">~{pack.estimated_tokens} tokens</span>}
            <button type="button" className="small" disabled={!pack} onClick={() => void copyPack()} data-testid="copy-context-pack-btn">
              Copy Context Pack
            </button>
          </div>
        </div>
        {pack && <pre className="policy-toml mono context-pack-pre">{pack.content}</pre>}
      </section>
    </div>
  );
}

export function Knowledge({ initialTab }: { initialTab?: KnowledgeTab } = {}) {
  const search = useSearch();
  const queryTab = parseTab(new URLSearchParams(search).get("tab"));
  const [tab, setTab] = useState<KnowledgeTab>(queryTab ?? initialTab ?? "atlas");

  useEffect(() => {
    if (queryTab) setTab(queryTab);
    else if (initialTab) setTab(initialTab);
  }, [queryTab, initialTab]);

  const choose = (next: KnowledgeTab) => {
    setTab(next);
  };

  return (
    <div className="page knowledge-page" data-testid="knowledge-page">
      <header className="page-head">
        <div>
          <h1>Knowledge</h1>
          <p className="page-lede">Architecture map, repository policy, synced rules, shared dictionary, recorded mistakes, and skills.</p>
        </div>
      </header>

      <nav className="knowledge-nav" role="tablist" aria-label="Knowledge sections">
        {TABS.map((t) => {
          const Icon = t.icon;
          return (
            <button
              key={t.id}
              type="button"
              role="tab"
              aria-selected={tab === t.id}
              onClick={() => choose(t.id)}
            >
              <Icon size={14} aria-hidden /> {t.label}
            </button>
          );
        })}
        <select
          aria-label="Knowledge section"
          value={tab}
          onChange={(e) => choose(e.target.value as KnowledgeTab)}
        >
          {TABS.map((t) => (
            <option key={t.id} value={t.id}>{t.label}</option>
          ))}
        </select>
      </nav>

      <div className="knowledge-body">
        {tab === "atlas" && <AtlasPanel />}
        {tab === "policy" && <PolicyPanel />}
        {tab === "rules" && <RulesPackPanel />}
        {tab === "dictionary" && <Dictionary embedded />}
        {tab === "mistakes" && <Errorography embedded />}
        {tab === "skills" && <Skills embedded />}
      </div>
    </div>
  );
}
