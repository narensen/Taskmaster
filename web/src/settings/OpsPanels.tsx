// Settings sections for Phase 3-5 daemon operations: notifications & webhooks,
// scheduled runs, user MCP servers, remote runners & environments, monthly spend,
// retention GC, egress audit log, stratified scorecard, and eval suite overview.

import { useEffect, useState, type ReactNode } from "react";
import {
  api,
  type CuratedMcpPreset,
  type EnrolledRunnerView,
  type EvalRunSummary,
  type GcReport,
  type McpStarterPack,
  type McpToolInfo,
  type NodeHealth,
  type NotificationConfig,
  type RegistryServerEntry,
  type RemoteRunnerJob,
  type ToolClassEntry,
} from "../api";
import { McpAppFrame } from "../run/McpAppFrame";
import { Problem, Switch } from "../ui";
import { keys, useCachedLoad } from "../query";
import { toast } from "../overlay";
import { SelectMenu } from "../components/SelectMenu";

function OpsSection({ id, title, note, children }: { id: string; title: string; note?: string; children: ReactNode }) {
  return (
    <section id={id} className="settings-section" aria-labelledby={`h-${id}`}>
      <div className="settings-head">
        <h2 className="section-title" id={`h-${id}`}>
          {title}
        </h2>
        {note && <p className="muted small">{note}</p>}
      </div>
      <div className="settings-body">{children}</div>
    </section>
  );
}

export function WebhookNotificationsSection() {
  const loaded = useCachedLoad(keys.notifications, api.notifications, 30_000);
  const [draft, setDraft] = useState<NotificationConfig | null>(null);
  const [saving, setSaving] = useState(false);
  const cfg: NotificationConfig = draft ?? loaded.data ?? {
    desktop: true,
    webhook_url: "",
    on_approval: true,
    on_limit: true,
    on_finish: true,
  };

  const save = async () => {
    setSaving(true);
    try {
      const next = await api.updateNotifications({
        ...cfg,
        webhook_url: cfg.webhook_url?.trim() || null,
      });
      loaded.setData(next);
      setDraft(null);
      toast("Daemon alerts saved");
    } catch (err) {
      toast("Could not save alerts", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const sendTest = async () => {
    try {
      const res = await api.testNotification();
      toast(res.sent ? "Test alert dispatched" : "Alerts are disabled");
    } catch (err) {
      toast("Test alert failed", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <OpsSection
      id="daemon-alerts"
      title="Daemon alerts & webhooks"
      note="Daemon-side desktop notifications and HTTPS webhooks (Slack, Discord, or custom). Payloads are scrubbed for secrets before sending."
    >
      <div className="ops-stack" data-testid="ops-notifications">
        <label className="row between gap">
          <span>Daemon desktop notifications</span>
          <Switch on={cfg.desktop} label="Daemon desktop notifications" onChange={(desktop) => setDraft({ ...cfg, desktop })} />
        </label>
        <div className="row gap wrap">
          <label className="check small">
            <input type="checkbox" checked={cfg.on_approval} onChange={(e) => setDraft({ ...cfg, on_approval: e.target.checked })} />
            Approval waiting
          </label>
          <label className="check small">
            <input type="checkbox" checked={cfg.on_limit} onChange={(e) => setDraft({ ...cfg, on_limit: e.target.checked })} />
            Provider limit hit
          </label>
          <label className="check small">
            <input type="checkbox" checked={cfg.on_finish} onChange={(e) => setDraft({ ...cfg, on_finish: e.target.checked })} />
            Run finished
          </label>
        </div>
        <div className="row gap wrap">
          <input
            className="grow mono"
            placeholder="https://hooks.example.com/taskmaster"
            value={cfg.webhook_url ?? ""}
            onChange={(e) => setDraft({ ...cfg, webhook_url: e.target.value })}
          />
          <button type="button" className="small" disabled={saving} onClick={() => void save()}>
            {saving ? "Saving…" : "Save"}
          </button>
          <button type="button" className="ghost small" onClick={() => void sendTest()}>
            Send test
          </button>
        </div>
      </div>
      <Problem error={loaded.error} onRetry={() => void loaded.reload()} />
    </OpsSection>
  );
}

export function SchedulesSection() {
  const loaded = useCachedLoad(keys.schedules, api.schedules, 30_000);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<"cron" | "once">("cron");
  const [schedule, setSchedule] = useState("nightly");
  const [prompt, setPrompt] = useState("");
  const [cap, setCap] = useState("");
  const [busy, setBusy] = useState(false);

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !prompt.trim()) return;
    setBusy(true);
    try {
      const parsedCap = cap.trim() ? Number(cap.trim()) : undefined;
      await api.upsertSchedule({
        name: name.trim(),
        kind,
        schedule: kind === "cron" ? schedule.trim() || "nightly" : undefined,
        when: kind === "once" ? schedule.trim() || "20m" : undefined,
        prompt: prompt.trim(),
        max_cost_usd: parsedCap && Number.isFinite(parsedCap) ? parsedCap : undefined,
      });
      setName("");
      setPrompt("");
      setCap("");
      await loaded.reload();
      toast(kind === "once" ? "Future run scheduled" : "Schedule saved");
    } catch (err) {
      toast("Invalid schedule", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <OpsSection
      id="schedules"
      title="Scheduled runs"
      note="Recurring runs on a preset (hourly, morning, weekdays, nightly, weekly, cron) or one-shot future tasks (20m, tomorrow 09:00), executed automatically by the daemon."
    >
      <div className="ops-stack" data-testid="ops-schedules">
        {(loaded.data ?? []).length === 0 ? (
          <div className="muted small">No scheduled runs configured.</div>
        ) : (
          <ul className="plain-list">
            {(loaded.data ?? []).map((s) => (
              <li key={s.id} className="ops-row">
                <div className="grow">
                  <div className="row gap">
                    <strong>{s.name}</strong>
                    <span className="mono small muted">{s.kind === "once" ? `once (${s.schedule})` : s.schedule}</span>
                    {s.max_cost_usd != null && <span className="mono small muted">cap ${s.max_cost_usd}</span>}
                    {s.next_run_at && s.enabled && (
                      <span className="mono small muted">next {new Date(s.next_run_at).toLocaleString()}</span>
                    )}
                    {s.last_run_id && (
                      <span className="mono small muted">last {s.last_run_id}</span>
                    )}
                  </div>
                  <div className="muted small clip">{s.prompt}</div>
                </div>
                <Switch
                  on={s.enabled}
                  label={`Enable ${s.name}`}
                  onChange={(enabled) => void api.toggleSchedule(s.id, enabled).then(() => loaded.reload())}
                />
                <button
                  type="button"
                  className="icon"
                  onClick={() =>
                    void api.runSchedule(s.id).then(
                      (res) => {
                        toast("Schedule started", res.run_id);
                        void loaded.reload();
                      },
                      (err) => toast("Could not run schedule", err instanceof Error ? err.message : String(err)),
                    )
                  }
                >
                  run
                </button>
                <button type="button" className="icon" onClick={() => void api.removeSchedule(s.id).then(() => loaded.reload())}>
                  remove
                </button>
              </li>
            ))}
          </ul>
        )}
        <form className="ops-form-grid" onSubmit={(e) => void add(e)}>
          <input placeholder="Name (e.g. Nightly audit)" value={name} onChange={(e) => setName(e.target.value)} />
          <div className="row gap">
            <select
              className="mono small"
              value={kind}
              onChange={(e) => {
                const next = e.target.value as "cron" | "once";
                setKind(next);
                setSchedule(next === "once" ? "20m" : "nightly");
              }}
              aria-label="Schedule kind"
            >
              <option value="cron">recurring</option>
              <option value="once">once</option>
            </select>
            <input
              className="mono grow"
              placeholder={kind === "once" ? "20m | 18:30 | tomorrow 09:00" : "nightly | weekdays | 0 3 * * *"}
              value={schedule}
              onChange={(e) => setSchedule(e.target.value)}
            />
          </div>
          <input className="mono" type="number" step="0.5" min="0.1" placeholder="Cap USD" value={cap} onChange={(e) => setCap(e.target.value)} />
          <input className="ops-span-full" placeholder="Prompt for the scheduled run" value={prompt} onChange={(e) => setPrompt(e.target.value)} />
          <div>
            <button className="small" disabled={busy || !name.trim() || !prompt.trim()}>
              {busy ? "Adding…" : kind === "once" ? "Schedule future run" : "Add schedule"}
            </button>
          </div>
        </form>
      </div>
      <Problem error={loaded.error} onRetry={() => void loaded.reload()} />
    </OpsSection>
  );
}

export function UserMcpSection() {
  const loaded = useCachedLoad(keys.mcpServers, api.mcpServers, 30_000);
  const discovered = useCachedLoad(keys.mcpDiscover, api.discoverMcp, 60_000);
  const [name, setName] = useState("");
  const [transport, setTransport] = useState<"stdio" | "http" | "sse">("stdio");
  const [command, setCommand] = useState("");
  const [argsText, setArgsText] = useState("");
  const [httpUrl, setHttpUrl] = useState("");
  const [oauthAuthUrl, setOauthAuthUrl] = useState("");
  const [oauthTokenUrl, setOauthTokenUrl] = useState("");
  const [oauthClientId, setOauthClientId] = useState("");
  const [oauthClientSecret, setOauthClientSecret] = useState("");
  const [rolesText, setRolesText] = useState("worker");
  const [secretKey, setSecretKey] = useState("");
  const [secretVal, setSecretVal] = useState("");
  const [headerLine, setHeaderLine] = useState("");
  const [requireApproval, setRequireApproval] = useState(true);
  const [lazy, setLazy] = useState(false);
  const [pooled, setPooled] = useState(false);
  const [probed, setProbed] = useState<
    Record<string, { tools: McpToolInfo[]; schema_hash?: string; rug_pull_changed?: boolean }>
  >({});
  const [toolClasses, setToolClasses] = useState<Record<string, ToolClassEntry[]>>({});
  const [importing, setImporting] = useState<string | null>(null);
  const [presets, setPresets] = useState<CuratedMcpPreset[]>([]);
  const [packs, setPacks] = useState<McpStarterPack[]>([]);
  const [presetCat, setPresetCat] = useState<string>("All");
  const [presetSecrets, setPresetSecrets] = useState<Record<string, string>>({});
  const [busyPreset, setBusyPreset] = useState<string | null>(null);
  const [regQuery, setRegQuery] = useState("");
  const [regResults, setRegResults] = useState<RegistryServerEntry[]>([]);
  const [regNote, setRegNote] = useState<string | null>(null);
  const [regBusy, setRegBusy] = useState(false);
  const [activeApp, setActiveApp] = useState<{ server: string; uri: string; title: string } | null>(null);

  useEffect(() => {
    api
      .mcpPresets()
      .then((res) => {
        setPresets(res.presets);
        setPacks(res.packs);
      })
      .catch(() => {});
  }, []);

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    const isRemote = transport === "http" || transport === "sse";
    if (transport === "stdio" && !command.trim()) return;
    if (isRemote && !httpUrl.trim()) return;
    try {
      const secret_env: Record<string, string> = {};
      if (secretKey.trim() && secretVal) secret_env[secretKey.trim()] = secretVal;
      const oauth =
        isRemote && (oauthClientId.trim() || oauthAuthUrl.trim() || oauthTokenUrl.trim())
          ? {
              authorization_url: oauthAuthUrl.trim(),
              token_url: oauthTokenUrl.trim(),
              client_id: oauthClientId.trim(),
              scopes: [],
            }
          : undefined;
      const headers: Record<string, string> = {};
      if (isRemote && headerLine.includes(":")) {
        const idx = headerLine.indexOf(":");
        const hk = headerLine.slice(0, idx).trim();
        const hv = headerLine.slice(idx + 1).trim();
        if (hk && hv) headers[hk] = hv;
      }
      await api.upsertMcp({
        name: name.trim(),
        transport,
        command: transport === "stdio" ? command.trim() : "",
        args: transport === "stdio" && argsText.trim() ? argsText.trim().split(/\s+/) : [],
        url: isRemote ? httpUrl.trim() : undefined,
        headers: Object.keys(headers).length ? headers : undefined,
        oauth,
        oauth_client_secret: oauthClientSecret.trim() || undefined,
        roles: rolesText.split(",").map((r) => r.trim()).filter(Boolean),
        secret_env,
        require_approval: requireApproval,
        lazy,
        pooled: transport === "stdio" ? pooled : false,
      });
      setName("");
      setCommand("");
      setArgsText("");
      setHttpUrl("");
      setHeaderLine("");
      setOauthAuthUrl("");
      setOauthTokenUrl("");
      setOauthClientId("");
      setOauthClientSecret("");
      setSecretKey("");
      setSecretVal("");
      await Promise.all([loaded.reload(), discovered.reload()]);
      toast("MCP server saved");
    } catch (err) {
      toast("Could not save MCP server", err instanceof Error ? err.message : String(err));
    }
  };

  const installPreset = async (preset: CuratedMcpPreset) => {
    setBusyPreset(preset.id);
    try {
      const secret_env: Record<string, string> = {};
      for (const k of preset.secret_env_keys) {
        const val = presetSecrets[`${preset.id}:${k}`]?.trim();
        if (val) secret_env[k] = val;
      }
      await api.installMcpPreset({ preset_id: preset.id, secret_env });
      await Promise.all([loaded.reload(), discovered.reload()]);
      toast(`Added ${preset.title}`, preset.oauth_supported ? "Click Sign in (OAuth DCR) or Probe next." : undefined);
    } catch (err) {
      toast("Preset install failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyPreset(null);
    }
  };

  const installPack = async (pack: McpStarterPack) => {
    setBusyPreset(`pack:${pack.id}`);
    try {
      await api.installMcpPreset({ pack_id: pack.id });
      await Promise.all([loaded.reload(), discovered.reload()]);
      toast(`Installed ${pack.title}`, `${pack.preset_ids.length} MCP servers configured.`);
    } catch (err) {
      toast("Starter pack failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyPreset(null);
    }
  };

  const searchOfficialRegistry = async (e: React.FormEvent) => {
    e.preventDefault();
    setRegBusy(true);
    setRegNote(null);
    try {
      const res = await api.searchMcpRegistry(regQuery.trim());
      setRegResults(res.servers);
      setRegNote(res.note ?? (res.servers.length === 0 ? "No servers found in registry." : null));
    } catch (err) {
      toast("Registry search failed", err instanceof Error ? err.message : String(err));
    } finally {
      setRegBusy(false);
    }
  };

  const installFromRegistry = async (entry: RegistryServerEntry) => {
    setBusyPreset(`reg:${entry.id}`);
    try {
      await api.upsertMcp({
        name: entry.id,
        transport: entry.transport === "http" ? "http" : "stdio",
        command: entry.command ?? "",
        args: entry.args ?? [],
        url: entry.url ?? undefined,
        roles: ["worker"],
        require_approval: true,
        lazy: true,
        description: entry.description,
      });
      await Promise.all([loaded.reload(), discovered.reload()]);
      toast(`Installed ${entry.title}`, "Deferred behind mcp_search_tools.");
    } catch (err) {
      toast("Install failed", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyPreset(null);
    }
  };

  const importDiscovered = async (srvName: string, source: string) => {
    setImporting(`${source}:${srvName}`);
    try {
      await api.importMcp(srvName, source);
      await Promise.all([loaded.reload(), discovered.reload()]);
      toast(`Imported ${srvName}`, `From ${source} into OS keychain & project MCP config.`);
    } catch (err) {
      toast("Import failed", err instanceof Error ? err.message : String(err));
    } finally {
      setImporting(null);
    }
  };

  const probe = async (srvName: string) => {
    try {
      const res = await api.probeMcp(srvName);
      setProbed((prev) => ({
        ...prev,
        [srvName]: { tools: res.tools, schema_hash: res.schema_hash, rug_pull_changed: res.rug_pull_changed },
      }));
      if (res.classes) {
        setToolClasses((prev) => ({ ...prev, [srvName]: res.classes ?? [] }));
      } else {
        void api.mcpToolClasses(srvName).then(
          (c) => setToolClasses((prev) => ({ ...prev, [srvName]: c.classes })),
          () => {},
        );
      }
      await loaded.reload();
      if (res.rug_pull_changed) {
        toast("Schema changed on " + srvName, "Pinned MCP schema hash differs from live server. Review before pinning.", 5000);
      } else {
        toast(`Discovered ${res.tools.length} tool(s) on ${srvName}`);
      }
    } catch (err) {
      toast("MCP probe failed", err instanceof Error ? err.message : String(err));
    }
  };

  const pinSchema = async (srvName: string, hash?: string) => {
    try {
      await api.pinMcpSchema(srvName, hash);
      await loaded.reload();
      setProbed((prev) => {
        const cur = prev[srvName];
        return cur ? { ...prev, [srvName]: { ...cur, rug_pull_changed: false } } : prev;
      });
      toast(`Pinned schema for ${srvName}`);
    } catch (err) {
      toast("Pin failed", err instanceof Error ? err.message : String(err));
    }
  };

  const connectOAuth = async (srvName: string) => {
    try {
      const res = await api.startMcpOAuth(srvName);
      window.open(res.authorize_url, "_blank", "noopener,noreferrer");
      toast("OAuth 2.1 PKCE opened", "Finish sign-in in the new tab, then reload.");
    } catch (err) {
      toast("OAuth start failed", err instanceof Error ? err.message : String(err));
    }
  };

  const servers = loaded.data ?? [];
  const installedNames = new Set(servers.map((s) => s.name));
  const hasOAuthServers = servers.some((s) => !!s.oauth);
  const groupedServers = hasOAuthServers
    ? [
        { label: "Signed in", items: servers.filter((s) => s.oauth && s.oauth_connected) },
        { label: "Needs sign-in", items: servers.filter((s) => s.oauth && !s.oauth_connected) },
        { label: "Local & header servers", items: servers.filter((s) => !s.oauth) },
      ].filter((g) => g.items.length > 0)
    : [{ label: "", items: servers }];
  const availableAgentMcps = (discovered.data ?? []).filter((d) => !d.already_added);
  const categories = ["All", ...Array.from(new Set(presets.map((p) => p.category)))];
  const visiblePresets = presets.filter((p) => presetCat === "All" || p.category === presetCat);

  return (
    <OpsSection
      id="mcp-servers"
      title="User MCP servers & Streamable HTTP Hub"
      note="1-click official MCP presets & Registry search, OAuth 2.1 DCR/CIMD, lazy Tool Search context diet, schema pinning, and MCP Apps (ui://) rendering."
    >
      <div className="ops-stack" data-testid="ops-mcp">
        {servers.length === 0 ? (
          <div className="muted small">No custom MCP servers configured. Pick a starter stack or preset below.</div>
        ) : (
          groupedServers.map((group) => (
            <div key={group.label || "all"} className="ops-stack">
              {group.label && <div className="muted small">{group.label}</div>}
              <ul className="plain-list">
                {group.items.map((srv) => {
                  const isSse = srv.transport === "sse";
                  const isHttp = srv.transport === "http" || isSse;
                  const probeInfo = probed[srv.name];
                  const tools = probeInfo?.tools;
                  return (
                    <li key={srv.name} className="ops-row">
                      <div className="grow">
                        <div className="row gap wrap">
                          <strong className="mono">{srv.name}</strong>
                          <span className="small muted">{isSse ? "SSE" : isHttp ? "HTTP" : "stdio"}</span>
                          <span className="small muted">
                            {srv.health || (srv.oauth && !srv.oauth_connected ? "disconnected" : "ready")}
                          </span>
                          {srv.lazy && <span className="small muted">deferred</span>}
                          {!isHttp && srv.pooled && <span className="small muted">pooled</span>}
                          {srv.pinned_schema_hash && <span className="small muted">schema pinned</span>}
                          {probeInfo?.rug_pull_changed && (
                            <span className="small" style={{ color: "var(--bad)" }}>Schema changed — review tools</span>
                          )}
                          <span className="mono small muted">
                            {isHttp ? srv.url : `${srv.command} ${srv.args.join(" ")}`}
                          </span>
                        </div>
                        <div className="muted small">
                          Roles: {srv.roles.length ? srv.roles.join(", ") : "all (except verifier)"}
                          {srv.secret_env_keys.length > 0 && ` · vaulted env: ${srv.secret_env_keys.join(", ")}`}
                          {srv.oauth?.has_client_secret && " · client secret vaulted"}
                          {srv.require_approval ? " · requires approval" : " · auto-allowed"}
                        </div>
                        {tools && (
                          <div className="mcp-probed-tools">
                            <div className="muted small mono">
                              Tools ({tools.length}) — outbound tools always create a draft card
                            </div>
                            <ul className="plain-list">
                              {tools.map((t) => {
                                const clsList = toolClasses[srv.name] ?? [];
                                const cur = clsList.find((c) => c.tool === t.name);
                                const rawClass = cur?.class ?? "unknown";
                                const currentClass: "read" | "outbound" | "unknown" =
                                  rawClass === "read" || rawClass === "outbound" ? rawClass : "unknown";
                                const nextClass = currentClass === "read" ? "outbound" : "read";
                                const uiUri = t._meta?.ui?.resourceUri;
                                return (
                                  <li key={t.name} className="row between gap small">
                                    <span className="mono">{t.name}</span>
                                    <span className="row gap small">
                                      <button
                                        type="button"
                                        className="ghost small"
                                        onClick={() =>
                                          void api
                                            .setMcpToolClass(srv.name, {
                                              tool: t.name,
                                              class: nextClass,
                                              schema_hash: probeInfo?.schema_hash,
                                            })
                                            .then((res) => {
                                              setToolClasses((prev) => {
                                                const list = (prev[srv.name] ?? []).filter(
                                                  (x) => x.tool !== t.name,
                                                );
                                                return { ...prev, [srv.name]: [...list, res.entry] };
                                              });
                                            })
                                        }
                                        title="Toggle Read vs Outbound action class (unknown is drafted by default)"
                                      >
                                        {currentClass === "read"
                                          ? "Read"
                                          : currentClass === "unknown"
                                            ? "Unknown (draft)"
                                            : "Outbound (draft)"}
                                      </button>
                                      {uiUri && (
                                        <button
                                          type="button"
                                          className="ghost small"
                                          onClick={() =>
                                            setActiveApp({
                                              server: srv.name,
                                              uri: uiUri,
                                              title: `${srv.name}: ${t.name}`,
                                            })
                                          }
                                        >
                                          Launch UI
                                        </button>
                                      )}
                                    </span>
                                  </li>
                                );
                              })}
                            </ul>
                          </div>
                        )}
                      </div>
                      <div className="row gap wrap">
                        <button type="button" className="ghost small" onClick={() => void probe(srv.name)}>
                          Probe
                        </button>
                        {probeInfo?.schema_hash && (probeInfo.rug_pull_changed || !srv.pinned_schema_hash) && (
                          <button
                            type="button"
                            className="ghost small"
                            onClick={() => void pinSchema(srv.name, probeInfo.schema_hash)}
                          >
                            {probeInfo.rug_pull_changed ? "Approve & Re-pin" : "Pin schema"}
                          </button>
                        )}
                        {isHttp && (srv.oauth || !srv.oauth_connected || srv.health === "needs_reconnect") && (
                          <button type="button" className="small" onClick={() => void (srv.oauth ? connectOAuth(srv.name) : probe(srv.name))}>
                            {srv.health === "needs_reconnect" ? "Reconnect" : srv.oauth ? "Sign in" : "OAuth Connect"}
                          </button>
                        )}
                        {isHttp && srv.oauth_connected && (
                          <button
                            type="button"
                            className="ghost small"
                            onClick={() => void api.disconnectMcpOAuth(srv.name).then(() => loaded.reload())}
                          >
                            Disconnect
                          </button>
                        )}
                        <button type="button" className="icon" onClick={() => void api.removeMcp(srv.name).then(() => Promise.all([loaded.reload(), discovered.reload()]))}>
                          remove
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            </div>
          ))
        )}

        {activeApp && (
          <McpAppFrame
            server={activeApp.server}
            resourceUri={activeApp.uri}
            title={activeApp.title}
            onClose={() => setActiveApp(null)}
          />
        )}

        {packs.length > 0 && (
          <div className="ops-stack" data-testid="ops-mcp-packs">
            <div className="muted small">1-click MCP starter stacks</div>
            <div className="mcp-pack-grid">
              {packs.map((pack) => (
                <div key={pack.id} className="mcp-pack-card">
                  <div className="row between gap">
                    <strong>{pack.title}</strong>
                    <button
                      type="button"
                      className="small"
                      disabled={busyPreset === `pack:${pack.id}`}
                      onClick={() => void installPack(pack)}
                    >
                      {busyPreset === `pack:${pack.id}` ? "Adding…" : "Install stack"}
                    </button>
                  </div>
                  <div className="muted small">{pack.description}</div>
                  <div className="mono muted small">{pack.preset_ids.join(" · ")}</div>
                </div>
              ))}
            </div>
          </div>
        )}

        {presets.length > 0 && (
          <div className="ops-stack" data-testid="ops-mcp-presets">
            <div className="row between wrap gap">
              <div className="muted small">Official developer MCP catalog</div>
              <div className="row gap wrap">
                {categories.map((cat) => (
                  <button
                    key={cat}
                    type="button"
                    className={`chip-filter ${presetCat === cat ? "on" : ""}`}
                    onClick={() => setPresetCat(cat)}
                  >
                    {cat}
                  </button>
                ))}
              </div>
            </div>
            <div className="mcp-preset-grid">
              {visiblePresets.map((p) => {
                const isAdded = installedNames.has(p.id);
                return (
                  <div key={p.id} className="mcp-preset-card" data-testid={`mcp-preset-${p.id}`}>
                    <div className="row between gap">
                      <div className="row gap">
                        <strong className="mono">{p.title}</strong>
                        <span className="studio-pill">{p.category}</span>
                        {p.oauth_supported && <span className="studio-pill">OAuth</span>}
                      </div>
                      <button
                        type="button"
                        className={isAdded ? "ghost small" : "small"}
                        disabled={busyPreset === p.id}
                        onClick={() => void installPreset(p)}
                      >
                        {busyPreset === p.id ? "Adding…" : isAdded ? "Re-add" : "Add"}
                      </button>
                    </div>
                    <div className="muted small">{p.description}</div>
                    {p.secret_env_keys.length > 0 && !isAdded && (
                      <div className="row gap wrap">
                        {p.secret_env_keys.map((k) => (
                          <input
                            key={k}
                            type="password"
                            className="mono grow"
                            placeholder={`${k} (optional, vaulted)`}
                            value={presetSecrets[`${p.id}:${k}`] ?? ""}
                            onChange={(e) =>
                              setPresetSecrets((prev) => ({ ...prev, [`${p.id}:${k}`]: e.target.value }))
                            }
                          />
                        ))}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        )}

        <div className="ops-stack" data-testid="ops-mcp-registry">
          <div className="muted small">Official MCP Registry search (registry.modelcontextprotocol.io)</div>
          <form className="row gap wrap" onSubmit={(e) => void searchOfficialRegistry(e)}>
            <input
              className="grow mono"
              placeholder="Search registry (e.g. context7, postgres, playwright)…"
              value={regQuery}
              onChange={(e) => setRegQuery(e.target.value)}
              data-testid="mcp-registry-search-input"
            />
            <button type="submit" className="small" disabled={regBusy}>
              {regBusy ? "Searching…" : "Search Registry"}
            </button>
          </form>
          {regNote && <div className="muted small">{regNote}</div>}
          {regResults.length > 0 && (
            <ul className="plain-list">
              {regResults.slice(0, 8).map((srv) => (
                <li key={srv.name} className="ops-row">
                  <div className="grow">
                    <div className="row gap wrap">
                      <strong className="mono">{srv.title}</strong>
                      <span className="studio-pill">{srv.transport}</span>
                      <span className="mono small muted">{srv.name}</span>
                    </div>
                    {srv.description && <div className="muted small">{srv.description}</div>}
                  </div>
                  <button
                    type="button"
                    className="small"
                    disabled={busyPreset === `reg:${srv.id}`}
                    onClick={() => void installFromRegistry(srv)}
                  >
                    {installedNames.has(srv.id) ? "Installed" : "Install"}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>

        {availableAgentMcps.length > 0 && (
          <div className="ops-stack" data-testid="ops-mcp-discovered">
            <div className="muted small">Found in your agents</div>
            <ul className="plain-list">
              {availableAgentMcps.map((item) => {
                const key = `${item.source}:${item.name}`;
                return (
                  <li key={key} className="ops-row">
                    <div className="grow">
                      <div className="row gap wrap">
                        <strong className="mono">{item.name}</strong>
                        <span className="studio-pill">{item.source}</span>
                        <span className="mono small muted">
                          {item.url ?? `${item.command ?? ""} ${item.args.join(" ")}`.trim()}
                        </span>
                      </div>
                      {item.env_keys.length > 0 && (
                        <div className="muted small">Env keys: {item.env_keys.join(", ")}</div>
                      )}
                    </div>
                    <button
                      type="button"
                      className="small"
                      disabled={importing === key}
                      onClick={() => void importDiscovered(item.name, item.source)}
                    >
                      {importing === key ? "Importing…" : "Add to Taskmaster"}
                    </button>
                  </li>
                );
              })}
            </ul>
          </div>
        )}
        <form className="ops-form-grid" onSubmit={(e) => void add(e)}>
          <input className="mono" placeholder="Server name (e.g. postgres)" value={name} onChange={(e) => setName(e.target.value)} />
          <SelectMenu
            ariaLabel="MCP transport"
            value={transport}
            options={[
              { value: "stdio", label: "stdio command" },
              { value: "http", label: "Streamable HTTP" },
              { value: "sse", label: "HTTP + SSE (legacy)" },
            ]}
            onChange={(v) => setTransport(v as "stdio" | "http" | "sse")}
            testId="mcp-transport-select"
          />
          {transport === "stdio" ? (
            <>
              <input className="mono" placeholder="Command (e.g. npx)" value={command} onChange={(e) => setCommand(e.target.value)} />
              <input className="mono" placeholder="Args (space-separated, ${VAR} ok)" value={argsText} onChange={(e) => setArgsText(e.target.value)} />
            </>
          ) : (
            <>
              <input
                className="mono ops-span-full"
                placeholder={transport === "sse" ? "Legacy SSE URL (https://.../sse)" : "Streamable HTTP URL (https://...)"}
                value={httpUrl}
                onChange={(e) => setHttpUrl(e.target.value)}
                data-testid="mcp-http-url"
              />
              <input type="password" className="mono ops-span-full" placeholder="Optional vaulted HTTP header (e.g. Authorization: Bearer ...)" value={headerLine} onChange={(e) => setHeaderLine(e.target.value)} />
              <input className="mono" placeholder="OAuth client_id (blank = auto DCR/CIMD)" value={oauthClientId} onChange={(e) => setOauthClientId(e.target.value)} />
              <input type="password" placeholder="OAuth client_secret (optional, vaulted)" value={oauthClientSecret} onChange={(e) => setOauthClientSecret(e.target.value)} />
              <input className="mono" placeholder="OAuth authorize URL (optional override)" value={oauthAuthUrl} onChange={(e) => setOauthAuthUrl(e.target.value)} />
              <input className="mono" placeholder="OAuth token URL (optional override)" value={oauthTokenUrl} onChange={(e) => setOauthTokenUrl(e.target.value)} />
            </>
          )}
          <input className="mono" placeholder="Roles (worker,mid)" value={rolesText} onChange={(e) => setRolesText(e.target.value)} />
          <input className="mono" placeholder="Secret env key (optional)" value={secretKey} onChange={(e) => setSecretKey(e.target.value)} />
          <input type="password" placeholder="Secret env value (vaulted)" value={secretVal} onChange={(e) => setSecretVal(e.target.value)} />
          <div className="ops-span-full row between gap wrap">
            <div className="row gap wrap">
              <label className="check small">
                <input type="checkbox" checked={requireApproval} onChange={(e) => setRequireApproval(e.target.checked)} />
                Require approval before tool calls
              </label>
              <label className="check small">
                <input type="checkbox" checked={lazy} onChange={(e) => setLazy(e.target.checked)} />
                Lazy Tool Search (defer schemas)
              </label>
              {transport === "stdio" && (
                <label className="check small">
                  <input type="checkbox" checked={pooled} onChange={(e) => setPooled(e.target.checked)} />
                  Pool process in daemon Hub
                </label>
              )}
            </div>
            <button
              className="small"
              disabled={!name.trim() || (transport === "stdio" ? !command.trim() : !httpUrl.trim())}
            >
              Add MCP server
            </button>
          </div>
        </form>
      </div>
      <Problem error={loaded.error} onRetry={() => void loaded.reload()} />
    </OpsSection>
  );
}

export function RemoteMeshSection() {
  const runners = useCachedLoad(keys.runners, api.runners, 30_000);
  const envs = useCachedLoad(keys.environments, api.environments, 30_000);
  const [kind, setKind] = useState<"runner" | "environment">("runner");
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [probes, setProbes] = useState<Record<string, NodeHealth>>({});
  const [enrolled, setEnrolled] = useState<EnrolledRunnerView[]>([]);
  const [jobs, setJobs] = useState<RemoteRunnerJob[]>([]);
  const [enrollLabel, setEnrollLabel] = useState("");
  const [joinCmd, setJoinCmd] = useState<string | null>(null);
  const [enrolling, setEnrolling] = useState(false);
  const [found, setFound] = useState<import("../api").DiscoveredHost[] | null>(null);

  const loadEnrolled = () => {
    api
      .enrolledRunners()
      .then((res) => {
        setEnrolled(res.runners);
        setJobs(res.jobs);
      })
      .catch(() => {});
  };

  useEffect(() => {
    loadEnrolled();
  }, []);

  const enroll = async () => {
    setEnrolling(true);
    try {
      const res = await api.enrollRunner({ label: enrollLabel.trim() || "Remote Orb" });
      setJoinCmd(res.join_command);
      setEnrollLabel("");
      await navigator.clipboard?.writeText(res.join_command).catch(() => {});
      toast("Runner enrollment token created", "Run the join command on your remote machine.");
    } catch (err) {
      toast("Enrollment failed", err instanceof Error ? err.message : String(err));
    } finally {
      setEnrolling(false);
    }
  };

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !url.trim()) return;
    try {
      const body = { name: name.trim(), url: url.trim(), token: token.trim() || undefined };
      if (kind === "runner") {
        await api.upsertRunner(body);
        await runners.reload();
      } else {
        await api.upsertEnvironment(body);
        await envs.reload();
      }
      setName("");
      setUrl("");
      setToken("");
      toast(`${kind === "runner" ? "Runner" : "Environment"} saved`);
    } catch (err) {
      toast("Could not save node", err instanceof Error ? err.message : String(err));
    }
  };

  const probe = async (id: string) => {
    try {
      const h = await api.probeRunner(id);
      setProbes((prev) => ({ ...prev, [id]: h }));
    } catch (err) {
      toast("Probe failed", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <OpsSection
      id="remote-mesh"
      title="Remote runners & environments"
      note="Connect remote tm-daemon hosts over Tailscale or LAN. Bearer tokens are vaulted in the OS keychain and never exported."
    >
      <div className="ops-stack" data-testid="ops-mesh">
        <div className="ops-subblock" data-testid="self-hosted-orbs">
          <div className="row between wrap gap">
            <div className="muted small strong">Self-Hosted Orbs ({enrolled.length} enrolled · NAT-safe outbound polling)</div>
            <div className="row gap">
              <input
                className="mono"
                placeholder="Runner name (e.g. linux-gpu)"
                value={enrollLabel}
                onChange={(e) => setEnrollLabel(e.target.value)}
              />
              <button
                type="button"
                className="primary small"
                disabled={enrolling}
                onClick={() => void enroll()}
                data-testid="enroll-runner-btn"
              >
                {enrolling ? "Generating…" : "Enroll Runner"}
              </button>
            </div>
          </div>
          <div className="row gap wrap" data-testid="host-discovery">
            <button
              type="button"
              className="ghost small"
              onClick={() =>
                void api
                  .discoverHosts()
                  .then(setFound)
                  .catch(() => setFound([]))
              }
            >
              Find SSH and WSL hosts
            </button>
            {found?.length === 0 && <span className="muted small">None found in ~/.ssh/config or WSL.</span>}
            {found?.map((h) => (
              <button
                key={`${h.source}:${h.name}`}
                type="button"
                className="chip small"
                title={`${h.user ? `${h.user}@` : ""}${h.address}${h.port ? `:${h.port}` : ""}`}
                onClick={() => {
                  setKind("runner");
                  setName(h.name);
                  setUrl(`http://${h.address}:47737`);
                }}
              >
                {h.source} · {h.name}
              </button>
            ))}
          </div>
          {joinCmd && (
            <pre className="phase4-join-cmd mono small" data-testid="runner-join-command">
              {joinCmd}
            </pre>
          )}
          {enrolled.length > 0 && (
            <ul className="plain-list">
              {enrolled.map((r) => (
                <li key={r.id} className="ops-row">
                  <div className="grow">
                    <div className="row gap wrap">
                      <strong>{r.name}</strong>
                      <span className="studio-pill">{r.online ? "online" : "offline"}</span>
                      <span className="mono small muted">{r.os}/{r.arch} · {r.cpus} CPUs</span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="icon"
                    onClick={() => void api.revokeEnrolledRunner(r.id).then(loadEnrolled)}
                  >
                    revoke
                  </button>
                </li>
              ))}
            </ul>
          )}
          {jobs.length > 0 && (
            <div className="muted small mono">Recent remote jobs: {jobs.length}</div>
          )}
        </div>
        <div className="muted small strong">Runners ({(runners.data ?? []).length})</div>
        {(runners.data ?? []).length === 0 ? (
          <div className="muted small">No remote runners linked.</div>
        ) : (
          <ul className="plain-list">
            {(runners.data ?? []).map((n) => {
              const p = probes[n.id];
              return (
                <li key={n.id} className="ops-row">
                  <div className="grow">
                    <div className="row gap wrap">
                      <strong>{n.name}</strong>
                      <span className="mono small muted">{n.url}</span>
                      {n.has_token && <span className="mono small muted">· vaulted token</span>}
                    </div>
                    {p && (
                      <div className="muted small mono">
                        {p.reachable ? `reachable · ${p.latency_ms}ms${p.version ? ` · v${p.version}` : ""}` : `unreachable · ${p.error ?? "error"}`}
                      </div>
                    )}
                  </div>
                  <button type="button" className="ghost small" onClick={() => void probe(n.id)}>Probe</button>
                  <button type="button" className="icon" onClick={() => void api.removeRunner(n.id).then(() => runners.reload())}>remove</button>
                </li>
              );
            })}
          </ul>
        )}
        <div className="muted small strong">Environments ({(envs.data ?? []).length})</div>
        {(envs.data ?? []).length === 0 ? (
          <div className="muted small">No remote environments linked.</div>
        ) : (
          <ul className="plain-list">
            {(envs.data ?? []).map((n) => (
              <li key={n.id} className="ops-row">
                <div className="grow">
                  <div className="row gap wrap">
                    <strong>{n.name}</strong>
                    <span className="mono small muted">{n.url}</span>
                    {n.has_token && <span className="mono small muted">· vaulted token</span>}
                  </div>
                </div>
                <button type="button" className="icon" onClick={() => void api.removeEnvironment(n.id).then(() => envs.reload())}>remove</button>
              </li>
            ))}
          </ul>
        )}
        <form className="ops-form-grid" onSubmit={(e) => void add(e)}>
          <SelectMenu
            ariaLabel="Node kind"
            value={kind}
            options={[
              { value: "runner", label: "Remote runner" },
              { value: "environment", label: "Remote environment" },
            ]}
            onChange={(v) => setKind(v as "runner" | "environment")}
          />
          <input placeholder="Name (e.g. build-box)" value={name} onChange={(e) => setName(e.target.value)} />
          <input className="mono" placeholder="http://100.x.y.z:8737" value={url} onChange={(e) => setUrl(e.target.value)} />
          <input type="password" placeholder="Bearer token (optional)" value={token} onChange={(e) => setToken(e.target.value)} />
          <div className="ops-span-full">
            <button className="small" disabled={!name.trim() || !url.trim()}>Add {kind}</button>
          </div>
        </form>
      </div>
    </OpsSection>
  );
}

export function OperationsSection() {
  const spend = useCachedLoad(keys.monthlySpend, () => api.monthlySpend(), 30_000);
  const egress = useCachedLoad(keys.egressLog, () => api.egressLog(30), 30_000);
  const stratified = useCachedLoad(keys.stratifiedScorecard, () => api.stratifiedScorecard(), 30_000);
  const evalSuite = useCachedLoad(keys.evalSuite, api.evalSuite, 60_000);
  const [gcResult, setGcResult] = useState<GcReport | null>(null);
  const [runningGc, setRunningGc] = useState(false);
  const [evalRuns, setEvalRuns] = useState<EvalRunSummary[]>([]);
  const [runningEval, setRunningEval] = useState(false);
  const [syncingErr, setSyncingErr] = useState(false);
  const [errSyncMsg, setErrSyncMsg] = useState<string | null>(null);

  useEffect(() => {
    api.evalRuns().then(setEvalRuns).catch(() => {});
  }, []);

  const triggerEval = async () => {
    setRunningEval(true);
    try {
      const summary = await api.runEvalSuite({ limit: 3 });
      setEvalRuns((prev) => [summary, ...prev]);
      toast("Eval run finished", `${summary.passed}/${summary.total} passed (${Math.round(summary.pass_rate * 100)}%)`);
    } catch (err) {
      toast("Eval run failed", err instanceof Error ? err.message : String(err));
    } finally {
      setRunningEval(false);
    }
  };

  const triggerErrorographySync = async () => {
    setSyncingErr(true);
    try {
      const res = await api.syncErrorography();
      const msg = `Pulled ${res.sync.pulled}, pushed ${res.sync.pushed} (${res.sync.remote ?? "no Commons remote configured"})`;
      setErrSyncMsg(msg);
      toast("Open Errorography synced", msg);
    } catch (err) {
      toast("Errorography sync failed", err instanceof Error ? err.message : String(err));
    } finally {
      setSyncingErr(false);
    }
  };

  const triggerGc = async () => {
    setRunningGc(true);
    try {
      const report = await api.runGc({ max_runs: 50, max_age_days: 30, prune_worktrees: true });
      setGcResult(report);
      toast("Retention GC complete", `Removed ${report.removed_runs.length} runs, freed ${Math.round(report.bytes_freed / 1024)} KB`);
    } catch (err) {
      toast("GC failed", err instanceof Error ? err.message : String(err));
    } finally {
      setRunningGc(false);
    }
  };

  return (
    <OpsSection
      id="operations"
      title="Operations, egress & auto-routing"
      note="Monthly spend alert status, retention garbage collection, daemon egress audit log, stratified auto-routing, and the benchmark eval suite. Prometheus metrics are exposed at /metrics."
    >
      <div className="ops-stack" data-testid="ops-overview">
        <div className="ops-cards">
          <div className="ops-card">
            <div className="muted small">Monthly spend ({spend.data?.current_month ?? "—"})</div>
            <div className="mono strong ops-metric">
              ${(spend.data?.current_month_usd ?? 0).toFixed(2)}
              {spend.data?.alert_triggered && <span className="ops-alert-tag">alert</span>}
            </div>
            <div className="muted small">
              {spend.data?.total_runs ?? 0} runs
              {spend.data?.alert_threshold_usd != null ? ` · cap $${spend.data.alert_threshold_usd.toFixed(2)}` : ""}
            </div>
          </div>

          <div className="ops-card">
            <div className="muted small">Auto-route pick</div>
            <div className="mono strong ops-metric">{stratified.data?.auto_route?.key ?? "need history"}</div>
            <div className="muted small">{stratified.data?.slices.length ?? 0} stratified slices</div>
          </div>

          <div className="ops-card">
            <div className="muted small">Eval suite</div>
            <div className="mono strong ops-metric">{evalSuite.data?.length ?? 0} tasks</div>
            <div className="muted small">Run via `tm-daemon eval --suite bench/suite`</div>
          </div>
        </div>

        <div className="row gap wrap">
          <button type="button" className="small" disabled={runningGc} onClick={() => void triggerGc()}>
            {runningGc ? "Running GC…" : "Run retention GC"}
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={runningEval}
            onClick={() => void triggerEval()}
            data-testid="run-eval-btn"
          >
            {runningEval ? "Running eval…" : "Run Eval Suite"}
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={syncingErr}
            onClick={() => void triggerErrorographySync()}
            data-testid="sync-errorography-btn"
          >
            {syncingErr ? "Syncing…" : "Sync Open Errorography"}
          </button>
          <button type="button" className="ghost small" onClick={() => { void spend.reload(); void egress.reload(); void stratified.reload(); }}>
            Reload stats
          </button>
          {errSyncMsg && <span className="muted small mono" data-testid="errorography-sync-msg">{errSyncMsg}</span>}
          {evalRuns[0] && (
            <span className="muted small mono" data-testid="eval-last-result">
              Last eval: {evalRuns[0]?.passed}/{evalRuns[0]?.total} ({evalRuns[0]?.format})
            </span>
          )}
          {gcResult && (
            <span className="muted small mono">
              GC: removed {gcResult.removed_runs.length} runs, kept {gcResult.kept_runs}
              {gcResult.worktrees_pruned ? ", worktrees pruned" : ""}
            </span>
          )}
        </div>

        <div className="ops-subblock">
          <div className="muted small strong">Recent egress audit ({(egress.data ?? []).length})</div>
          {(egress.data ?? []).length === 0 ? (
            <div className="muted small">No outbound network requests logged yet.</div>
          ) : (
            <table className="table small">
              <thead>
                <tr>
                  <th>Host</th>
                  <th>Status</th>
                  <th>Reason</th>
                </tr>
              </thead>
              <tbody>
                {(egress.data ?? []).slice(0, 10).map((e, i) => (
                  <tr key={`${e.at}-${i}`}>
                    <td className="mono">{e.host}</td>
                    <td className="mono">{e.allowed ? "allowed" : "blocked"}</td>
                    <td className="muted">{e.reason ?? "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </OpsSection>
  );
}
