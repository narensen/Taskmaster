import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Plus, Search } from "lucide-react";
import { api, type CuratedMcpPreset, type McpStarterPack, type RegistryServerEntry } from "../api";
import { keys, useCachedLoad } from "../query";
import { Link, navigate, useSearch } from "../router";
import { toast } from "../overlay";
import { Problem } from "../ui";
import { CustomConnector } from "../settings/CustomConnector";
import { ConnectorRow } from "../settings/ConnectorRow";
import "./Connectors.css";

export function Connectors() {
  // One cached list per visible page per minute, regardless of connector count.
  // Read the daemon’s expiring observations without contacting remote servers.
  const loaded = useQuery({ queryKey: keys.mcpServers, queryFn: api.mcpServers, staleTime: 30_000, refetchInterval: 60_000 });
  const discovered = useCachedLoad(keys.mcpDiscover, api.discoverMcp, 60_000);
  const custom = new URLSearchParams(useSearch()).get("add") === "custom";
  const [filter, setFilter] = useState("");
  const catalog = useCachedLoad(["connector-catalog"], api.mcpPresets);
  const presets = catalog.data?.presets ?? [];
  const packs = catalog.data?.packs ?? [];
  const bots = useQuery({ queryKey: ["bots", "directory"], queryFn: api.bots, retry: false });
  const refresh = async () => {
    await Promise.all([loaded.refetch(), discovered.reload()]);
  };
  const [importing, setImporting] = useState<string | null>(null);
  const [presetCat, setPresetCat] = useState<string>("All");
  const [presetSecrets, setPresetSecrets] = useState<Record<string, string>>({});
  const [busyPreset, setBusyPreset] = useState<string | null>(null);
  const [regQuery, setRegQuery] = useState("");
  const [regResults, setRegResults] = useState<RegistryServerEntry[]>([]);
  const [regNote, setRegNote] = useState<string | null>(null);
  const [regBusy, setRegBusy] = useState(false);
  const installPreset = async (preset: CuratedMcpPreset) => {
    setBusyPreset(preset.id);
    try {
      const secret_env: Record<string, string> = {};
      for (const k of preset.secret_env_keys) {
        const val = presetSecrets[`${preset.id}:${k}`]?.trim();
        if (val) secret_env[k] = val;
      }
      await api.installMcpPreset({ preset_id: preset.id, secret_env });
      await refresh();
      setPresetSecrets(prev => Object.fromEntries(Object.entries(prev).filter(([key]) => !key.startsWith(preset.id + ":"))));
      toast(`Added ${preset.title}`, preset.oauth_supported ? "Sign in to check available tools." : "Check tools to review access.");
    } catch {
      toast("Couldn’t add this connector. Check the setup details and try again.");
    } finally {
      setBusyPreset(null);
    }
  };

  const installPack = async (pack: McpStarterPack) => {
    setBusyPreset(`pack:${pack.id}`);
    try {
      await api.installMcpPreset({ pack_id: pack.id });
      await refresh();
      toast(`Installed ${pack.title}`, `${pack.preset_ids.length} MCP servers configured.`);
    } catch {
      toast("Couldn’t add this connector. Check the setup details and try again.");
    } finally {
      setBusyPreset(null);
    }
  };

  const searchOfficialRegistry = async (e: React.FormEvent) => {
    e.preventDefault();
    setRegBusy(true);
    setRegNote(null);
    setRegResults([]);
    try {
      const res = await api.searchMcpRegistry(regQuery.trim());
      setRegResults(res.servers);
      setRegNote(res.note ?? (res.servers.length === 0 ? "No servers found in registry." : null));
    } catch {
      setRegNote("Couldn’t reach the registry. Try again.");
    } finally {
      setRegBusy(false);
    }
  };

  const installFromRegistry = async (entry: RegistryServerEntry) => {
    setBusyPreset(`reg:${entry.id}`);
    try {
      await api.upsertMcp({
        name: entry.id,
        transport: entry.transport,
        command: entry.command ?? "",
        args: entry.args ?? [],
        url: entry.url ?? undefined,
        roles: ["worker"],
        require_approval: true,
        lazy: true,
        description: entry.description,
      });
      await refresh();
      toast(`Added ${entry.title}`);
    } catch {
      toast("Couldn’t add this connector. Check the setup details and try again.");
    } finally {
      setBusyPreset(null);
    }
  };

  const importDiscovered = async (srvName: string, source: string) => {
    setImporting(`${source}:${srvName}`);
    try {
      await api.importMcp(srvName, source);
      await refresh();
      toast(`Imported ${srvName}`, `From ${source} into OS keychain & project MCP config.`);
    } catch {
      toast("Couldn’t add this connector. Check the setup details and try again.");
    } finally {
      setImporting(null);
    }
  };

  const servers = loaded.data ?? [];
  const installedNames = new Set(servers.map((s) => s.name));
  const availableAgentMcps = (discovered.data ?? []).filter((d) => !d.already_added);
  const categories = ["All", ...Array.from(new Set(presets.map((p) => p.category)))];
  const visiblePresets = presets.filter(p => (presetCat === "All" || p.category === presetCat)
    && [p.title, p.description, p.id].join(" ").toLowerCase().includes(filter.trim().toLowerCase()));
  const names = useMemo(() => loaded.data?.map(s => s.name) ?? [], [loaded.data]);

  return (
    <div className="page connectors" data-testid="ops-mcp">
      <header className="page-head">
        <div className="grow">
          <h1>Connectors</h1>
          <p className="page-lede">Give bots access to services and choose which tools need review.</p>
        </div>
        {custom ? <Link to="/connectors">Cancel</Link> :
          <Link className="button primary" to="/connectors?add=custom"><Plus size={16} aria-hidden />Custom MCP</Link>}
      </header>

      {loaded.isPending && <p role="status">Loading connectors…</p>}
      <Problem error={loaded.error && "Couldn’t load connectors."} onRetry={() => void loaded.refetch()} />
      {custom && <CustomConnector servers={loaded.data ?? null} onSaved={async () => {
        await refresh();
        navigate("/connectors", true);
      }} />}
      {servers.length > 0 && (
        <section aria-label="Configured connectors">
          <h2>Configured</h2>
          <ul className="plain-list">
            {servers.map(server => <ConnectorRow key={server.name} server={server} names={names} bots={bots} refresh={refresh} />)}
          </ul>
        </section>
      )}
      {!custom && <>
        <section aria-label="Catalog" data-testid="ops-mcp-presets">
          <h2>Catalog</h2>
          <div className="catalog-filter">
            <label><Search aria-hidden size={16} /><input type="search" aria-label="Find a connector" value={filter}
              onChange={event => setFilter(event.target.value)} placeholder="Find a connector" /></label>
            <select aria-label="Category" value={presetCat} onChange={event => setPresetCat(event.target.value)}>
              {categories.map(cat => <option key={cat} value={cat}>{cat === "All" ? "All categories" : cat}</option>)}
            </select>
          </div>
          {catalog.loading && <p role="status">Loading catalog…</p>}
          <Problem error={catalog.error && "Couldn’t load the catalog."} onRetry={() => void catalog.reload()} />
          {catalog.data && !visiblePresets.length && <p role="status">No matches. Try another name or category.</p>}
          {visiblePresets.map(p => {
            const added = installedNames.has(p.id);
            return <article key={p.id} className="catalog-item" data-testid={`mcp-preset-${p.id}`}>
              <div>
                <strong>{p.title}</strong>
                <p>{p.description}</p>
                {!added && p.secret_env_keys.map(k => <label key={k}>{k}
                  <input type="password" autoComplete="new-password" placeholder="Optional · stored in the vault"
                    value={presetSecrets[p.id + ":" + k] ?? ""}
                    onChange={e => setPresetSecrets({ ...presetSecrets, [p.id + ":" + k]: e.target.value })} />
                </label>)}
              </div>
              {added ? <span className="muted">Added</span> : <button type="button" disabled={!!busyPreset || !loaded.data}
                onClick={() => void installPreset(p)}>{busyPreset === p.id ? "Adding…" : "Add"}</button>}
            </article>;
          })}
        </section>

        {packs.length > 0 && (
          <div className="ops-stack" data-testid="ops-mcp-packs">
            <div className="muted small">Starter packs</div>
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

        <div className="ops-stack" data-testid="ops-mcp-registry">
          <div className="muted small">MCP registry</div>
          <form className="row gap wrap" onSubmit={(e) => void searchOfficialRegistry(e)}>
            <input
              className="grow mono"
              aria-label="Search the MCP registry" placeholder="Search the MCP registry"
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
                      <span className="muted">{srv.transport}</span>
                      <span className="mono small muted">{srv.name}</span>
                    </div>
                    {srv.description && <div className="muted small">{srv.description}</div>}
                  </div>
                  <button
                    type="button"
                    className="small"
                    disabled={!!busyPreset || installedNames.has(srv.id)}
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
                        <span className="muted small">{item.source}</span>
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

        <Problem error={discovered.error && "Couldn’t check your other agents."} onRetry={() => void discovered.reload()} />
      </>}
    </div>
  );
}
