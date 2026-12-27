import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { ExternalLink } from "lucide-react";
import {
  api,
  type Bot,
  type CuratedMcpPreset,
  type UserMcpServer,
} from "../../api";
import { store, useStore } from "../store/clientStore";
import {
  InlineConfirm,
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
  listOf,
} from "./sectionShared";

function humanizeConnectionName(slug: string, presetTitle?: string): string {
  if (presetTitle?.trim()) return presetTitle.trim();
  const known: Record<string, string> = {
    gmail: "Gmail",
    github: "GitHub",
    gitlab: "GitLab",
    slack: "Slack",
    notion: "Notion",
    linear: "Linear",
    "google-calendar": "Google Calendar",
    "google-drive": "Google Drive",
    "google-docs": "Google Docs",
  };
  const low = slug.trim().toLowerCase();
  if (known[low]) return known[low]!;
  return slug
    .replace(/[-_]+/g, " ")
    .replace(/\b\w/g, (ch) => ch.toUpperCase());
}

function plainConnectionStatus(server: UserMcpServer): { text: string; tone: "ok" | "warn" | "muted" } {
  if (!server.enabled) return { text: "Turned off", tone: "muted" };
  const h = (server.health ?? "").trim().toLowerCase();
  if (h === "needs sign-in" || h === "auth required" || h === "unauthorized") {
    return { text: "Needs sign-in", tone: "warn" };
  }
  if (server.oauth && !server.oauth_connected) {
    return { text: "Needs sign-in", tone: "warn" };
  }
  if (server.oauth_connected || h === "ok" || h === "connected" || h === "ready" || h === "healthy") {
    return { text: "Connected", tone: "ok" };
  }
  if (h === "error" || h === "offline" || h === "unreachable" || h === "failed") {
    return { text: "Not responding", tone: "warn" };
  }
  if (!h || h === "not checked") {
    return { text: "Not checked yet", tone: "muted" };
  }
  return { text: h.charAt(0).toUpperCase() + h.slice(1), tone: "muted" };
}

function botHasConnection(bot: Bot, connectionName: string): boolean {
  const list = bot.custom_mcps ?? [];
  const target = connectionName.toLowerCase();
  return list.some((id) => id === "*" || id.toLowerCase() === target);
}

function ConnectionItem({
  server,
  displayName,
  description,
  allServerNames,
  bots,
  onReload,
}: {
  server: UserMcpServer;
  displayName: string;
  description?: string | null;
  allServerNames: string[];
  bots: Bot[];
  onReload: () => Promise<void>;
}) {
  const [busy, setBusy] = useState<string | null>(null);
  const [rowError, setRowError] = useState<string | null>(null);
  const [confirmKind, setConfirmKind] = useState<"disconnect" | "remove" | null>(null);
  const [confirmWildcardBot, setConfirmWildcardBot] = useState<Bot | null>(null);
  const [botsOpen, setBotsOpen] = useState(false);
  const [pendingGrants, setPendingGrants] = useState<Record<string, boolean>>({});
  const [signInUrl, setSignInUrl] = useState<string | null>(null);
  const [toolCount, setToolCount] = useState<number | null>(null);

  const status = plainConnectionStatus(server);
  const isRemote = server.transport !== "stdio";
  const canSignIn = isRemote && (!server.oauth_connected || status.text === "Needs sign-in");

  // Frequency x cardinality: O(B) per row on render where B = bots count (typically <= 10).
  const allowedBots = useMemo(
    () => bots.filter((b) => botHasConnection(b, server.name)),
    [bots, server.name],
  );

  const accessSummary = useMemo(() => {
    if (bots.length === 0) return null;
    if (allowedBots.length === 0) return "No bots have access yet";
    if (allowedBots.length === bots.length) return "All bots may use this";
    return `Used by ${allowedBots.map((b) => b.name).join(", ")}`;
  }, [bots.length, allowedBots]);

  const checkStatus = async () => {
    setBusy("check");
    setRowError(null);
    try {
      const res = await api.probeMcp(server.name);
      setToolCount(res.tools.length);
      setSignInUrl(null);
      await onReload();
    } catch {
      setRowError(`Couldn’t reach ${displayName}. Check your connection or sign in again.`);
    } finally {
      setBusy(null);
    }
  };

  const startConnect = async () => {
    setBusy("connect");
    setRowError(null);
    try {
      const { authorize_url } = await api.startMcpOAuth(server.name);
      setSignInUrl(authorize_url);
      window.open(authorize_url, "_blank", "noopener,noreferrer");
    } catch {
      setRowError(`Couldn’t start sign-in for ${displayName}. Try again.`);
    } finally {
      setBusy(null);
    }
  };

  const confirmDisconnect = async () => {
    setBusy("disconnect");
    setRowError(null);
    try {
      await api.disconnectMcpOAuth(server.name);
      setConfirmKind(null);
      setSignInUrl(null);
      setToolCount(null);
      await onReload();
      store.pushNotice(`${displayName} disconnected.`);
    } catch {
      setRowError(`Couldn’t disconnect ${displayName}. Try again.`);
    } finally {
      setBusy(null);
    }
  };

  const confirmRemove = async () => {
    setBusy("remove");
    setRowError(null);
    try {
      await api.removeMcp(server.name);
      setConfirmKind(null);
      await onReload();
      store.pushNotice(`${displayName} removed.`);
    } catch {
      setRowError(`Couldn’t remove ${displayName}. Try again.`);
    } finally {
      setBusy(null);
    }
  };

  const applyBotGrant = async (bot: Bot, enable: boolean) => {
    const previous = bot.custom_mcps ?? [];
    const hasWildcard = previous.includes("*");
    const next = enable
      ? [...previous.filter((id) => id.toLowerCase() !== server.name.toLowerCase()), server.name]
      : (hasWildcard ? allServerNames : previous).filter(
          (id) => id.toLowerCase() !== server.name.toLowerCase(),
        );
    setBusy(`bot:${bot.id}`);
    setRowError(null);
    setPendingGrants((prev) => ({ ...prev, [bot.id]: enable }));
    try {
      await api.updateBot(bot.id, { custom_mcps: next, expected_custom_mcps: previous });
      await store.refreshBots();
      setConfirmWildcardBot(null);
    } catch {
      setRowError(`Couldn’t update access for ${bot.name}. Try again.`);
    } finally {
      setPendingGrants((prev) => {
        const copy = { ...prev };
        delete copy[bot.id];
        return copy;
      });
      setBusy(null);
    }
  };

  const onToggleBot = (bot: Bot, enable: boolean) => {
    const previous = bot.custom_mcps ?? [];
    if (!enable && previous.includes("*")) {
      setConfirmWildcardBot(bot);
      return;
    }
    void applyBotGrant(bot, enable);
  };

  return (
    <div className="tm-setting-row-block" data-testid={`connection-row-${server.name}`}>
      <div className="tm-setting-row-top">
        <div className="tm-setting-copy">
          <div className="tm-setting-label">{displayName}</div>
          {description && <p className="tm-setting-desc">{description}</p>}
          <p className="tm-setting-meta">
            <span
              className={`tm-setting-status ${
                status.tone === "ok" ? "is-ok" : status.tone === "warn" ? "is-warn" : ""
              }`}
              data-testid={`connection-status-${server.name}`}
            >
              {status.text}
            </span>
            {toolCount !== null && ` · ${toolCount} ${toolCount === 1 ? "action" : "actions"} available`}
            {accessSummary && ` · ${accessSummary}`}
          </p>
        </div>

        <div className="tm-setting-actions">
          {canSignIn && (
            <button
              type="button"
              className="tm-btn-accent"
              disabled={busy !== null}
              onClick={() => void startConnect()}
              data-testid={`connection-connect-${server.name}`}
            >
              {busy === "connect" ? "Opening…" : "Connect"}
            </button>
          )}
          {server.oauth_connected ? (
            <button
              type="button"
              className="tm-btn-subtle"
              disabled={busy !== null}
              onClick={() => setConfirmKind("disconnect")}
              data-testid={`connection-disconnect-${server.name}`}
            >
              Disconnect
            </button>
          ) : (
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy !== null}
              onClick={() => setConfirmKind("remove")}
              data-testid={`connection-disconnect-${server.name}`}
            >
              {isRemote ? "Remove" : "Disconnect"}
            </button>
          )}
          <button
            type="button"
            className="tm-btn-text"
            disabled={busy !== null || !server.enabled}
            onClick={() => void checkStatus()}
          >
            {busy === "check" ? "Checking…" : "Check"}
          </button>
          {bots.length > 0 && (
            <button
              type="button"
              className="tm-btn-text"
              aria-expanded={botsOpen}
              onClick={() => setBotsOpen((v) => !v)}
              data-testid={`connection-bots-btn-${server.name}`}
            >
              Bot access
            </button>
          )}
        </div>
      </div>

      {rowError && <SectionError message={rowError} />}

      {signInUrl && (
        <div className="tm-settings-panel">
          <div className="tm-settings-cmd-line">
            <span className="tm-setting-desc">Finish sign-in in your browser, then check the connection.</span>
            <div className="tm-setting-actions">
              <a className="tm-btn-subtle" href={signInUrl} target="_blank" rel="noreferrer noopener">
                <ExternalLink size={13} aria-hidden />
                <span>Open sign-in</span>
              </a>
              <button type="button" className="tm-btn-text" onClick={() => void checkStatus()}>
                Check again
              </button>
            </div>
          </div>
        </div>
      )}

      {confirmKind === "disconnect" && (
        <InlineConfirm
          prompt={`Disconnect ${displayName}? Bots won’t be able to use it until you connect again.`}
          confirmLabel="Confirm disconnect"
          busy={busy === "disconnect"}
          onConfirm={() => void confirmDisconnect()}
          onCancel={() => setConfirmKind(null)}
          testId={`connection-confirm-${server.name}`}
        />
      )}

      {confirmKind === "remove" && (
        <InlineConfirm
          prompt={`Disconnect ${displayName}? Its saved credentials on this computer will be cleared.`}
          confirmLabel="Confirm disconnect"
          busy={busy === "remove"}
          onConfirm={() => void confirmRemove()}
          onCancel={() => setConfirmKind(null)}
          testId={`connection-confirm-${server.name}`}
        />
      )}

      {botsOpen && bots.length > 0 && (
        <div className="tm-settings-panel" data-testid={`connection-bots-${server.name}`}>
          <div className="tm-settings-field-label">Bots allowed to use {displayName}</div>
          <div className="tm-bot-access-list">
            {bots.map((bot) => {
              const checked =
                bot.id in pendingGrants
                  ? pendingGrants[bot.id]!
                  : botHasConnection(bot, server.name);
              return (
                <label key={bot.id} className="tm-check-label">
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={busy !== null || (!checked && !server.enabled)}
                    onChange={(e) => onToggleBot(bot, e.target.checked)}
                    data-testid={`connection-grant-${server.name}-${bot.id}`}
                  />
                  <span>{bot.name}</span>
                </label>
              );
            })}
          </div>
          {confirmWildcardBot && (
            <InlineConfirm
              prompt={`${confirmWildcardBot.name} currently has access to every connection. Switch to choosing them one by one?`}
              confirmLabel="Switch"
              busy={busy === `bot:${confirmWildcardBot.id}`}
              onConfirm={() => void applyBotGrant(confirmWildcardBot, false)}
              onCancel={() => setConfirmWildcardBot(null)}
            />
          )}
        </div>
      )}
    </div>
  );
}

function AvailablePresetRow({
  preset,
  onConnected,
}: {
  preset: CuratedMcpPreset;
  onConnected: () => Promise<void>;
}) {
  const [openSecrets, setOpenSecrets] = useState(false);
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [rowError, setRowError] = useState<string | null>(null);

  const install = async (e?: FormEvent) => {
    e?.preventDefault();
    setBusy(true);
    setRowError(null);
    try {
      const secret_env: Record<string, string> = {};
      for (const k of preset.secret_env_keys) {
        const val = secrets[k]?.trim();
        if (val) secret_env[k] = val;
      }
      await api.installMcpPreset({
        preset_id: preset.id,
        secret_env: Object.keys(secret_env).length > 0 ? secret_env : undefined,
      });
      setSecrets({});
      setOpenSecrets(false);
      await onConnected();
      store.pushNotice(`${preset.title} added.`);
    } catch {
      setRowError(`Couldn’t add ${preset.title}. Check the details and try again.`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="tm-setting-row-block" data-testid={`connection-preset-${preset.id}`}>
      <div className="tm-setting-row-top">
        <div className="tm-setting-copy">
          <div className="tm-setting-label">{preset.title}</div>
          <p className="tm-setting-desc">{preset.description}</p>
        </div>
        <div className="tm-setting-actions">
          <button
            type="button"
            className="tm-btn-subtle"
            disabled={busy}
            onClick={() => {
              if (preset.secret_env_keys.length > 0) setOpenSecrets((v) => !v);
              else void install();
            }}
            data-testid={`connection-add-${preset.id}`}
          >
            {busy ? "Adding…" : "Connect"}
          </button>
        </div>
      </div>

      {rowError && <SectionError message={rowError} />}

      {openSecrets && (
        <form className="tm-settings-panel" onSubmit={(e) => void install(e)}>
          {preset.secret_env_keys.map((key) => (
            <label key={key} className="tm-settings-field" htmlFor={`preset-key-${preset.id}-${key}`}>
              <span>{key.replace(/_/g, " ").toLowerCase().replace(/^\w/, (c) => c.toUpperCase())}</span>
              <input
                id={`preset-key-${preset.id}-${key}`}
                type="password"
                className="tm-input"
                autoComplete="new-password"
                placeholder="Optional · kept on this computer"
                value={secrets[key] ?? ""}
                onChange={(e) => setSecrets((prev) => ({ ...prev, [key]: e.target.value }))}
              />
            </label>
          ))}
          <div className="tm-setting-actions">
            <button type="submit" className="tm-btn-accent" disabled={busy}>
              {busy ? "Adding…" : "Save and connect"}
            </button>
            <button type="button" className="tm-btn-text" disabled={busy} onClick={() => setOpenSecrets(false)}>
              Cancel
            </button>
          </div>
        </form>
      )}
    </div>
  );
}

export function ConnectionsSection() {
  const bots = useStore((s) => s.bots);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [servers, setServers] = useState<UserMcpServer[]>([]);
  const [presets, setPresets] = useState<CuratedMcpPreset[]>([]);
  const [filter, setFilter] = useState("");

  const load = useCallback(async () => {
    setError(null);
    // One batch of requests per open section (no background polling).
    const [srvRes, presetRes] = await Promise.allSettled([
      api.mcpServers(),
      api.mcpPresets(),
    ]);
    if (srvRes.status === "rejected") {
      setError("Couldn’t load your connections.");
      setLoading(false);
      return;
    }
    setServers(listOf(srvRes.value));
    if (presetRes.status === "fulfilled") {
      setPresets(presetRes.value.presets ?? []);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const presetById = useMemo(
    () => new Map(presets.map((p) => [p.id.toLowerCase(), p])),
    [presets],
  );
  const configuredNames = useMemo(() => servers.map((s) => s.name), [servers]);
  const configuredSet = useMemo(
    () => new Set(servers.map((s) => s.name.toLowerCase())),
    [servers],
  );

  // Frequency x cardinality: keystrokes x available presets (N <= ~40), simple client filter.
  const availablePresets = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return presets.filter((p) => {
      if (configuredSet.has(p.id.toLowerCase())) return false;
      if (!q) return true;
      return `${p.title} ${p.description} ${p.category}`.toLowerCase().includes(q);
    });
  }, [presets, configuredSet, filter]);

  if (loading) {
    return <SectionLoading label="Loading connections…" />;
  }

  if (error) {
    return <SectionError message={error} onRetry={() => { setLoading(true); void load(); }} />;
  }

  return (
    <div className="tm-settings-section-body" data-testid="settings-connections">
      <SettingSubsection
        title="Connected"
        description="Accounts and tools your bots can reach."
      >
        {servers.length === 0 ? (
          <SectionEmpty
            title="Nothing connected yet."
            detail={
              presets.length > 0
                ? "Connect an account or tool below so your bots can help with it."
                : "Your connected accounts and tools will appear here."
            }
          />
        ) : (
          <div className="tm-setting-group" data-testid="connections-list">
            {servers.map((srv) => {
              const preset = presetById.get(srv.name.toLowerCase());
              return (
                <ConnectionItem
                  key={srv.name}
                  server={srv}
                  displayName={humanizeConnectionName(srv.name, preset?.title)}
                  description={srv.description || preset?.description}
                  allServerNames={configuredNames}
                  bots={bots}
                  onReload={load}
                />
              );
            })}
          </div>
        )}
      </SettingSubsection>

      {presets.some((p) => !configuredSet.has(p.id.toLowerCase())) && (
        <SettingSubsection
          title="Add a connection"
          description="Give your bots access to mail, calendars, documents, or other tools."
          testId="connections-available"
        >
          {presets.length > 4 && (
            <label className="tm-settings-field" htmlFor="tm-conn-filter">
              <span className="sr-only">Filter available connections</span>
              <input
                id="tm-conn-filter"
                type="search"
                className="tm-input"
                placeholder="Find an account or tool…"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
              />
            </label>
          )}
          {availablePresets.length === 0 ? (
            <p className="tm-setting-desc">Nothing matches “{filter}”.</p>
          ) : (
            <div className="tm-setting-group">
              {availablePresets.map((preset) => (
                <AvailablePresetRow key={preset.id} preset={preset} onConnected={load} />
              ))}
            </div>
          )}
        </SettingSubsection>
      )}
    </div>
  );
}
