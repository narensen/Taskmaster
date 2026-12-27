import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ChevronDown, ExternalLink, RefreshCw, Square } from "lucide-react";
import {
  api,
  followJob,
  type Bot,
  type ComputerSettings,
  type Provider,
  type ProviderStatus,
  type ProviderUsageEntry,
  type SetupJob,
} from "../../api";
import { ProviderLogo, providerName } from "../../providers/logos";
import { store, useStore } from "../store/clientStore";
import { BotMark } from "../ui/BotMark";
import { QuickReplies } from "./QuickReplies";
import {
  isChatOnlyModel,
  nextModelForEngineChange,
  partitionEngines,
  type EngineEntry,
} from "./enginesLogic";
import {
  CopyAction,
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
  listOf,
} from "./sectionShared";

function formatResetPhrase(raw?: string): string | null {
  if (!raw?.trim()) return null;
  const trimmed = raw.trim();
  const parsed = Date.parse(trimmed);
  if (Number.isNaN(parsed)) return trimmed;
  const diffMs = parsed - Date.now();
  if (diffMs <= 0) return "soon";
  const mins = Math.round(diffMs / 60_000);
  if (mins < 60) return `in ${Math.max(1, mins)} min`;
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hrs < 24) {
    return remMins > 0 ? `in ${hrs} h ${remMins} min` : `in ${hrs} h`;
  }
  const date = new Date(parsed);
  return date.toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

/** Format a provider's usage/limit into one honest plain sentence, or null when nothing is reported. */
function formatLimitSentence(usage?: ProviderUsageEntry): string | null {
  if (!usage) return null;
  const windows: Array<{ label: string; pct: number; remaining: number; resetsAt?: string }> = [];
  if (usage.window_5h) {
    const pct = Math.max(0, Math.min(100, usage.window_5h.pct));
    const remaining = Math.max(0, Math.min(100, Math.round(usage.window_5h.remaining_pct ?? 100 - pct)));
    windows.push({ label: "5-hour", pct, remaining, resetsAt: usage.window_5h.resets_at });
  }
  if (usage.window_7d) {
    const pct = Math.max(0, Math.min(100, usage.window_7d.pct));
    const remaining = Math.max(0, Math.min(100, Math.round(usage.window_7d.remaining_pct ?? 100 - pct)));
    windows.push({ label: "weekly", pct, remaining, resetsAt: usage.window_7d.resets_at });
  }
  windows.sort((a, b) => a.remaining - b.remaining);
  const tightest = windows[0];
  if (tightest) {
    const reset = formatResetPhrase(tightest.resetsAt);
    if (tightest.remaining === 0 || tightest.pct >= 100) {
      return reset ? `Usage limit reached; resets ${reset}.` : "Usage limit reached.";
    }
    if (tightest.pct > 0 || usage.warning) {
      return reset
        ? `${tightest.remaining}% of your ${tightest.label} limit left; resets ${reset}.`
        : `${tightest.remaining}% of your ${tightest.label} limit left.`;
    }
  }
  if (typeof usage.remaining_usd === "number") {
    const rem = usage.remaining_usd < 0.01 && usage.remaining_usd > 0
      ? `$${usage.remaining_usd.toFixed(4)}`
      : `$${usage.remaining_usd.toFixed(2)}`;
    if (typeof usage.limit_usd === "number" && usage.limit_usd > 0) {
      return `${rem} remaining of $${usage.limit_usd.toFixed(2)}.`;
    }
    return `${rem} remaining.`;
  }
  if (usage.remaining_label?.trim()) {
    const txt = usage.remaining_label.trim();
    return txt.endsWith(".") ? txt : `${txt}.`;
  }
  return null;
}

function SignInJobPanel({
  engineName,
  initialJob,
  onDone,
  onClose,
}: {
  engineName: string;
  initialJob: SetupJob;
  onDone: () => void;
  onClose: () => void;
}) {
  const [job, setJob] = useState<SetupJob>(initialJob);
  const [reply, setReply] = useState("");
  const [sending, setSending] = useState(false);
  const settledRef = useRef(false);
  const onDoneRef = useRef(onDone);
  onDoneRef.current = onDone;

  useEffect(() => {
    setJob(initialJob);
    settledRef.current = initialJob.state !== "running";
  }, [initialJob]);

  const jobId = job.id;
  const isRunning = job.state === "running";

  useEffect(() => {
    if (!isRunning) return;
    return followJob(
      jobId,
      (next) => {
        setJob(next);
        if (next.state !== "running" && !settledRef.current) {
          settledRef.current = true;
          onDoneRef.current();
        }
      },
      () => {
        void api.job(jobId).then(setJob).catch(() => undefined);
      },
    );
  }, [jobId, isRunning]);

  const sendInput = async (e: FormEvent) => {
    e.preventDefault();
    if (sending) return;
    setSending(true);
    try {
      await api.jobInput(job.id, reply ? { text: reply, key: "enter" } : { key: "enter" });
      setReply("");
    } catch {
      store.pushNotice("Couldn’t send input to sign-in.", "error");
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="tm-settings-panel" data-testid={`engine-job-${job.target}`}>
      <div className="tm-setting-row-top">
        <div className="tm-setting-copy">
          <div className="tm-setting-label">
            {job.state === "running"
              ? `Signing in to ${engineName}…`
              : job.state === "done"
                ? `Signed in to ${engineName}.`
                : job.state === "cancelled"
                  ? "Sign-in stopped."
                  : "Sign-in did not finish."}
          </div>
        </div>
        <div className="tm-setting-actions">
          {job.state === "running" ? (
            <>
              <button type="button" className="tm-btn-text" onClick={onDone}>
                Check sign-in
              </button>
              <button
                type="button"
                className="tm-btn-text"
                onClick={() => void api.cancelJob(job.id).catch(() => undefined)}
              >
                <Square size={12} aria-hidden />
                <span>Stop</span>
              </button>
            </>
          ) : (
            <button type="button" className="tm-btn-text" onClick={onClose}>
              Hide
            </button>
          )}
        </div>
      </div>

      {job.state === "running" && (job.prompt.code || job.prompt.url) && (
        <div className="tm-settings-sub">
          {job.prompt.code && (
            <div className="tm-settings-cmd-line">
              <code className="tm-settings-code">{job.prompt.code}</code>
              <CopyAction
                text={job.prompt.code}
                label="Copy code"
                onCopied={() => store.pushNotice("Code copied.")}
              />
            </div>
          )}
          {job.prompt.url && (
            <div className="tm-settings-cmd-line">
              <a
                className="tm-btn-accent"
                href={job.prompt.url}
                target="_blank"
                rel="noreferrer noopener"
              >
                <ExternalLink size={13} aria-hidden />
                <span>Open sign-in page</span>
              </a>
              <CopyAction
                text={job.prompt.url}
                label="Copy link"
                onCopied={() => store.pushNotice("Sign-in link copied.")}
              />
            </div>
          )}
        </div>
      )}

      {job.output && <pre className="tm-settings-pre">{job.output}</pre>}

      {job.state === "running" && job.accepts_input && (
        <form className="tm-settings-form-row" onSubmit={(e) => void sendInput(e)}>
          <label className="tm-settings-field" htmlFor={`engine-job-in-${job.id}`}>
            <span>Reply to sign-in prompt</span>
            <input
              id={`engine-job-in-${job.id}`}
              className="tm-input"
              value={reply}
              onChange={(e) => setReply(e.target.value)}
              placeholder="Paste a code or press Enter"
              autoComplete="off"
              spellCheck={false}
            />
          </label>
          <button type="submit" className="tm-btn-subtle" disabled={sending}>
            Send
          </button>
        </form>
      )}
    </div>
  );
}

function InstalledEngineRow({
  entry,
  computerSettings,
  onSavedSettings,
  onReload,
}: {
  entry: EngineEntry;
  computerSettings: ComputerSettings | null;
  onSavedSettings: (next: ComputerSettings) => void;
  onReload: () => void;
}) {
  const isApiKeyEngine = entry.id === "openrouter";
  const signedIn = entry.status?.signed_in;
  const models = entry.catalog?.models ?? [];
  const catalogDefault = models.find((m) => m.default);
  const isBotDefault = computerSettings?.default_harness === entry.id;
  const savedModelId = isBotDefault ? computerSettings?.default_model ?? "" : "";
  const savedModelName = savedModelId
    ? models.find((m) => m.id === savedModelId)?.name || savedModelId
    : null;
  const defaultModelLabel = savedModelName || catalogDefault?.name || catalogDefault?.id || null;

  const [panel, setPanel] = useState<"none" | "model" | "key" | "login">("none");
  const [selectedModel, setSelectedModel] = useState(savedModelId || catalogDefault?.id || "");
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [job, setJob] = useState<SetupJob | null>(entry.activeJob ?? null);
  const [busy, setBusy] = useState(false);
  const [rowError, setRowError] = useState<string | null>(null);

  useEffect(() => {
    setSelectedModel(savedModelId || catalogDefault?.id || "");
  }, [savedModelId, catalogDefault?.id]);

  useEffect(() => {
    if (entry.activeJob) {
      setJob(entry.activeJob);
      if (entry.activeJob.state === "running") setPanel("login");
    }
  }, [entry.activeJob]);

  const limitSentence = formatLimitSentence(entry.usage);
  const needsSignIn = !entry.local && (signedIn === false || (isApiKeyEngine && signedIn !== true));
  const chosenModelObj = models.find((m) => m.id === selectedModel);
  const chosenChatOnly = isChatOnlyModel(chosenModelObj);

  const startSignIn = async () => {
    if (isApiKeyEngine) {
      setRowError(null);
      setPanel((prev) => (prev === "key" ? "none" : "key"));
      return;
    }
    setBusy(true);
    setRowError(null);
    try {
      const started = await api.startProviderJob(entry.id, "login");
      setJob(started);
      setPanel("login");
    } catch {
      setRowError(`Couldn’t start sign-in for ${entry.name}. Check your connection and try again.`);
    } finally {
      setBusy(false);
    }
  };

  const saveApiKey = async (e: FormEvent) => {
    e.preventDefault();
    const val = apiKeyDraft.trim();
    if (!val) return;
    setBusy(true);
    setRowError(null);
    try {
      await api.setProviderKey(entry.id, val);
      setApiKeyDraft("");
      setPanel("none");
      store.pushNotice(`${entry.name} key saved.`);
      onReload();
    } catch {
      setRowError(`Couldn’t save the key for ${entry.name}. Try again.`);
    } finally {
      setBusy(false);
    }
  };

  const saveModelChoice = async (e: FormEvent) => {
    e.preventDefault();
    if (!computerSettings) {
      setRowError("Bot defaults aren’t available right now. Retry loading this section.");
      return;
    }
    setBusy(true);
    setRowError(null);
    try {
      const saved = await api.updateComputerSettings({
        // Quick replies saves the same settings, so start from what is stored now.
        ...(await api.computerSettings()),
        default_harness: entry.id,
        default_model: selectedModel,
      });
      onSavedSettings(saved);
      setPanel("none");
      store.pushNotice(`Default engine updated to ${entry.name}.`);
    } catch {
      setRowError("Couldn’t save your model choice. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const signInText = entry.local
    ? entry.status?.account || "Running locally"
    : signedIn === true
      ? entry.status?.account
        ? `Signed in as ${entry.status.account}`
        : "Signed in"
      : signedIn === false
        ? "Not signed in"
        : "Sign-in status not known";

  return (
    <div className="tm-setting-row-block" data-testid={`engine-row-${entry.id}`}>
      <div className="tm-setting-row-top">
        <div className="tm-setting-copy">
          <div className="tm-setting-label">
            <ProviderLogo id={entry.id} size={15} />
            <span>{entry.name}</span>
          </div>
          <p className="tm-setting-desc">
            <span className={`tm-setting-status ${signedIn === true ? "is-ok" : signedIn === false ? "is-warn" : ""}`}>
              {signInText}
            </span>
            {isBotDefault && " · Default for bots"}
            {defaultModelLabel ? ` · Default model: ${defaultModelLabel}` : ""}
          </p>
          {limitSentence && (
            <p className="tm-setting-meta" data-testid={`engine-limit-${entry.id}`}>
              {limitSentence}
            </p>
          )}
          {entry.catalog?.error && !models.length && (
            <p className="tm-setting-desc">Couldn’t read the model list for this engine.</p>
          )}
        </div>

        <div className="tm-setting-actions">
          {needsSignIn ? (
            <button
              type="button"
              className="tm-btn-accent"
              disabled={busy}
              onClick={() => void startSignIn()}
              data-testid={`engine-action-${entry.id}`}
            >
              {busy ? "Starting…" : "Sign in"}
            </button>
          ) : (
            <button
              type="button"
              className="tm-btn-subtle"
              disabled={busy}
              aria-expanded={panel === "model"}
              onClick={() => {
                setRowError(null);
                setPanel((prev) => (prev === "model" ? "none" : "model"));
              }}
              data-testid={`engine-action-${entry.id}`}
            >
              Choose model
            </button>
          )}
        </div>
      </div>

      {rowError && <SectionError message={rowError} />}

      {panel === "key" && (
        <form className="tm-settings-panel" onSubmit={(e) => void saveApiKey(e)} data-testid={`engine-key-form-${entry.id}`}>
          <div className="tm-settings-form-row">
            <label className="tm-settings-field" htmlFor={`engine-key-${entry.id}`}>
              <span>{entry.name} API key</span>
              <input
                id={`engine-key-${entry.id}`}
                type="password"
                className="tm-input"
                autoComplete="new-password"
                placeholder="Paste your key"
                value={apiKeyDraft}
                onChange={(e) => setApiKeyDraft(e.target.value)}
              />
            </label>
            <button type="submit" className="tm-btn-accent" disabled={busy || !apiKeyDraft.trim()}>
              {busy ? "Saving…" : "Save key"}
            </button>
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy}
              onClick={() => {
                setApiKeyDraft("");
                setPanel("none");
              }}
            >
              Cancel
            </button>
          </div>
          <p className="tm-setting-desc">Stored in this computer’s keychain and never shown again.</p>
        </form>
      )}

      {panel === "model" && (
        <form className="tm-settings-panel" onSubmit={(e) => void saveModelChoice(e)} data-testid={`engine-model-form-${entry.id}`}>
          <div className="tm-settings-form-row">
            <label className="tm-settings-field" htmlFor={`engine-model-${entry.id}`}>
              <span>Default model for bots</span>
              <select
                id={`engine-model-${entry.id}`}
                className="tm-select"
                value={selectedModel}
                onChange={(e) => setSelectedModel(e.target.value)}
                disabled={busy}
              >
                <option value="">
                  {catalogDefault ? `Engine default (${catalogDefault.name || catalogDefault.id})` : "Engine default"}
                </option>
                {selectedModel &&
                  !models.some((m) => m.id === selectedModel) && (
                    <option value={selectedModel}>{selectedModel}</option>
                  )}
                {models.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name || m.id}
                    {isChatOnlyModel(m) ? " (chat only)" : ""}
                  </option>
                ))}
              </select>
            </label>
            <button type="submit" className="tm-btn-accent" disabled={busy || !computerSettings}>
              {busy ? "Saving…" : "Save"}
            </button>
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy}
              onClick={() => setPanel("none")}
            >
              Cancel
            </button>
          </div>
          {chosenChatOnly && (
            <p className="tm-bot-engine-note" data-testid={`engine-chat-only-${entry.id}`}>
              Chat only, cannot use the computer
            </p>
          )}
          {isApiKeyEngine && (
            <div className="tm-setting-actions">
              <button
                type="button"
                className="tm-btn-text"
                onClick={() => setPanel("key")}
              >
                Update API key
              </button>
            </div>
          )}
        </form>
      )}

      {panel === "login" && job && (
        <SignInJobPanel
          engineName={entry.name}
          initialJob={job}
          onDone={onReload}
          onClose={() => setPanel("none")}
        />
      )}
    </div>
  );
}

function BotEngineRow({
  bot,
  installed,
  catalogById,
  defaultHarness,
  open,
  onToggle,
}: {
  bot: Bot;
  installed: EngineEntry[];
  catalogById: Map<string, Provider>;
  defaultHarness: string;
  open: boolean;
  onToggle: (botId: string) => void;
}) {
  const rowRef = useRef<HTMLDivElement>(null);
  const [saving, setSaving] = useState(false);
  const [rowError, setRowError] = useState<string | null>(null);

  // Opened from a bot's own menu, the page starts at that bot.
  const cameOpen = useRef(open);
  useEffect(() => {
    if (cameOpen.current) rowRef.current?.scrollIntoView({ block: "center" });
  }, []);

  const botHarness = bot.harness || "";
  const effectiveEngine = botHarness || defaultHarness;
  const effectiveCatalog = catalogById.get(effectiveEngine);
  const models = effectiveCatalog?.models ?? [];
  const catalogDefault = models.find((m) => m.default);
  const botModel = bot.model || "";
  const botBackup = bot.backup_harness || "";

  const selectedModelObj = models.find((m) => m.id === botModel) ?? (botModel ? undefined : catalogDefault);
  const showChatOnly = isChatOnlyModel(selectedModelObj);

  const defaultLabel = defaultHarness
    ? `Default (${providerName(defaultHarness)})`
    : "Default";

  const engineLabel = effectiveEngine ? providerName(effectiveEngine) : "Default engine";
  const summary = [
    botHarness ? engineLabel : effectiveEngine ? `${engineLabel}, the default` : engineLabel,
    botModel ? models.find((m) => m.id === botModel)?.name || botModel : null,
    botBackup ? `${providerName(botBackup)} as backup` : null,
  ].filter(Boolean).join(" · ");

  const savePatch = async (patch: { harness?: string; model?: string; backup_harness?: string }) => {
    setSaving(true);
    setRowError(null);
    const updated = await store.updateBot(bot.id, patch);
    setSaving(false);
    if (!updated) {
      setRowError(`Couldn’t save engine settings for ${bot.name}. Try again.`);
    }
  };

  const handleEngineChange = (nextEngine: string) => {
    const nextModel = nextModelForEngineChange(botModel, botHarness, nextEngine, catalogById);
    const nextBackup = botBackup && botBackup === nextEngine ? "" : botBackup;
    void savePatch({
      harness: nextEngine,
      model: nextModel,
      ...(nextBackup !== botBackup ? { backup_harness: nextBackup } : {}),
    });
  };

  return (
    <div
      ref={rowRef}
      className={`tm-bot-engine-row ${open ? "is-open" : ""}`}
      data-testid={`bot-engine-row-${bot.id}`}
    >
      <button
        type="button"
        className="tm-bot-engine-head"
        aria-expanded={open}
        aria-controls={open ? `bot-engine-panel-${bot.id}` : undefined}
        onClick={() => onToggle(bot.id)}
        data-testid={`bot-engine-toggle-${bot.id}`}
      >
        <BotMark bot={bot} size={30} />
        <span className="tm-bot-engine-copy">
          <span className="tm-bot-engine-name">{bot.name}</span>
          <span className="tm-bot-engine-now">{summary}</span>
        </span>
        <ChevronDown size={16} strokeWidth={1.8} className="tm-bot-engine-chevron" aria-hidden />
      </button>

      {open && (
      <div className="tm-bot-engine-grid" id={`bot-engine-panel-${bot.id}`}>
        <label className="tm-settings-field" htmlFor={`bot-engine-${bot.id}`}>
          <span>Engine</span>
          <select
            id={`bot-engine-${bot.id}`}
            className="tm-select"
            value={botHarness}
            disabled={saving}
            onChange={(e) => handleEngineChange(e.target.value)}
            data-testid={`bot-engine-select-${bot.id}`}
          >
            <option value="">{defaultLabel}</option>
            {botHarness && !installed.some((e) => e.id === botHarness) && (
              <option value={botHarness}>{providerName(botHarness)}</option>
            )}
            {installed.map((entry) => (
              <option key={entry.id} value={entry.id}>
                {entry.name}
              </option>
            ))}
          </select>
        </label>

        <label className="tm-settings-field" htmlFor={`bot-model-${bot.id}`}>
          <span>Model</span>
          <select
            id={`bot-model-${bot.id}`}
            className="tm-select"
            value={botModel}
            disabled={saving}
            onChange={(e) => void savePatch({ model: e.target.value })}
            data-testid={`bot-model-select-${bot.id}`}
          >
            <option value="">
              {catalogDefault
                ? `Default (${catalogDefault.name || catalogDefault.id})`
                : "Engine default"}
            </option>
            {botModel && !models.some((m) => m.id === botModel) && (
              <option value={botModel}>{botModel}</option>
            )}
            {models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.name || m.id}
                {isChatOnlyModel(m) ? " (chat only)" : ""}
              </option>
            ))}
          </select>
        </label>

        <label className="tm-settings-field" htmlFor={`bot-backup-${bot.id}`}>
          <span>If it fails, use</span>
          <select
            id={`bot-backup-${bot.id}`}
            className="tm-select"
            value={botBackup}
            disabled={saving}
            onChange={(e) => void savePatch({ backup_harness: e.target.value })}
            data-testid={`bot-backup-select-${bot.id}`}
          >
            <option value="">None</option>
            {botBackup && !installed.some((e) => e.id === botBackup) && (
              <option value={botBackup}>{providerName(botBackup)}</option>
            )}
            {installed
              .filter((entry) => entry.id !== effectiveEngine)
              .map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {entry.name}
                </option>
              ))}
          </select>
        </label>
      </div>
      )}

      {showChatOnly && (
        <p className="tm-bot-engine-note" data-testid={`bot-model-chat-only-${bot.id}`}>
          Chat only, cannot use the computer
        </p>
      )}
      {rowError && <SectionError message={rowError} />}
    </div>
  );
}

export function EnginesSection() {
  const bots = useStore((s) => s.bots);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [partialError, setPartialError] = useState<string | null>(null);
  const [statuses, setStatuses] = useState<ProviderStatus[]>([]);
  const [catalog, setCatalog] = useState<Provider[]>([]);
  const [jobs, setJobs] = useState<SetupJob[]>([]);
  const [usageList, setUsageList] = useState<ProviderUsageEntry[]>([]);
  const [computerSettings, setComputerSettings] = useState<ComputerSettings | null>(null);
  const loadGenRef = useRef(0);

  const highlightedBotId = useMemo(() => {
    if (typeof window === "undefined") return null;
    return new URLSearchParams(window.location.search).get("bot");
  }, []);
  const [openBotId, setOpenBotId] = useState<string | null>(highlightedBotId);
  const toggleBot = useCallback((id: string) => setOpenBotId((cur) => (cur === id ? null : id)), []);

  const load = useCallback((fresh = false) => {
    const gen = ++loadGenRef.current;
    if (fresh) setRefreshing(true);
    else setLoading(true);
    setError(null);
    setPartialError(null);

    // Progressive loading: render as soon as either /api/setup or /api/providers answers,
    // and fill in the rest in place without waiting for all four calls.
    let setupState: "pending" | "ok" | "err" = "pending";
    let catalogState: "pending" | "ok" | "err" = "pending";
    let settled = 0;

    const onOneDone = () => {
      if (loadGenRef.current !== gen) return;
      settled += 1;
      if (settled >= 4) {
        setRefreshing(false);
      }
      if (setupState === "ok" || catalogState === "ok") {
        setLoading(false);
      } else if (setupState === "err" && catalogState === "err") {
        setError("Couldn’t load AI engines on this computer.");
        setLoading(false);
      }
    };

    (fresh ? api.setupFresh() : api.setup())
      .then((res) => {
        if (loadGenRef.current !== gen) return;
        setupState = "ok";
        setStatuses(listOf(res?.providers));
        setJobs(listOf(res?.jobs));
        onOneDone();
      })
      .catch(() => {
        if (loadGenRef.current !== gen) return;
        setupState = "err";
        if (catalogState === "ok") {
          setPartialError("Couldn’t check sign-in status for every engine.");
        }
        onOneDone();
      });

    api
      .providers(undefined, fresh)
      .then((list) => {
        if (loadGenRef.current !== gen) return;
        catalogState = "ok";
        setCatalog(listOf(list));
        if (setupState === "err") {
          setPartialError("Couldn’t check sign-in status for every engine.");
        }
        onOneDone();
      })
      .catch(() => {
        if (loadGenRef.current !== gen) return;
        catalogState = "err";
        if (setupState === "ok") {
          setPartialError("Couldn’t load the model list for every engine.");
        }
        onOneDone();
      });

    api
      .providerUsage()
      .then((res) => {
        if (loadGenRef.current !== gen) return;
        setUsageList(listOf(res?.usage));
        onOneDone();
      })
      .catch(() => {
        onOneDone();
      });

    api
      .computerSettings()
      .then((res) => {
        if (loadGenRef.current !== gen) return;
        setComputerSettings(res);
        onOneDone();
      })
      .catch(() => {
        onOneDone();
      });
  }, []);

  useEffect(() => {
    load(false);
  }, [load]);

  // Frequency x cardinality: 1 section load x N engines (N <= ~10), O(1) Map lookups per row.
  const { installed, notInstalled } = useMemo(
    () => partitionEngines(statuses, catalog, usageList, jobs, (id) => providerName(id, id)),
    [statuses, catalog, usageList, jobs],
  );

  const catalogById = useMemo(() => new Map(catalog.map((p) => [p.id, p])), [catalog]);

  if (loading) {
    return <SectionLoading label="Checking installed engines…" />;
  }

  if (error) {
    return <SectionError message={error} onRetry={() => load(false)} />;
  }

  if (installed.length === 0 && notInstalled.length === 0) {
    return (
      <SectionEmpty
        title="No AI engines reported."
        detail="Install a supported engine on this computer, then refresh."
      />
    );
  }

  return (
    <div className="tm-settings-section-body" data-testid="settings-engines">
      {partialError && <SectionError message={partialError} onRetry={() => load(true)} />}

      <SettingSubsection
        title="Installed"
        description="Sign in or pick which model your bots use by default."
        actions={
          <button
            type="button"
            className="tm-btn-text"
            disabled={refreshing}
            onClick={() => load(true)}
            data-testid="engines-refresh"
          >
            <RefreshCw size={13} strokeWidth={1.7} aria-hidden />
            <span>{refreshing ? "Checking…" : "Check again"}</span>
          </button>
        }
      >
        {installed.length === 0 ? (
          <SectionEmpty
            title="No AI engines are installed yet."
            detail="Copy an install command below to add one to this computer."
            testId="engines-none-installed"
          />
        ) : (
          <div className="tm-setting-group" data-testid="engines-installed-list">
            {installed.map((entry) => (
              <InstalledEngineRow
                key={entry.id}
                entry={entry}
                computerSettings={computerSettings}
                onSavedSettings={setComputerSettings}
                onReload={() => load(true)}
              />
            ))}
          </div>
        )}
      </SettingSubsection>

      {bots.length > 0 && (
        <SettingSubsection
          title="Bots"
          description="Each bot can have its own engine, model and backup."
          testId="engines-bots"
        >
          <div className="tm-bot-engine-list">
            {/* Frequency x cardinality: rendered once for B bots (typically <= 10). */}
            {bots.map((bot) => (
              <BotEngineRow
                key={bot.id}
                bot={bot}
                installed={installed}
                catalogById={catalogById}
                defaultHarness={computerSettings?.default_harness ?? ""}
                open={openBotId === bot.id}
                onToggle={toggleBot}
              />
            ))}
          </div>
        </SettingSubsection>
      )}

      <QuickReplies />

      {notInstalled.length > 0 && (
        <SettingSubsection
          title="Not installed"
          description="Run an engine’s install or start command in a terminal, then check again."
          testId="engines-not-installed"
        >
          <div className="tm-setting-group">
            {notInstalled.map((entry) => {
              const cmd = entry.catalog?.install?.trim() || "";
              const isPlainHint = entry.local && cmd.includes("Start ");
              return (
                <div key={entry.id} className="tm-setting-row-block" data-testid={`engine-missing-${entry.id}`}>
                  <div className="tm-setting-label">
                    <ProviderLogo id={entry.id} size={15} />
                    <span>{entry.name}</span>
                  </div>
                  {cmd ? (
                    isPlainHint ? (
                      <p className="tm-setting-desc">{cmd}</p>
                    ) : (
                      <div className="tm-settings-cmd-line">
                        <code className="tm-settings-code">{cmd}</code>
                        <CopyAction
                          text={cmd}
                          label="Copy command"
                          ariaLabel={`Copy command for ${entry.name}`}
                          onCopied={() => store.pushNotice(`${entry.name} command copied.`)}
                          testId={`engine-copy-${entry.id}`}
                        />
                      </div>
                    )
                  ) : (
                    <p className="tm-setting-desc">
                      {entry.local
                        ? "Start this local server on this computer, then check again."
                        : "No install command reported for this engine."}
                    </p>
                  )}
                </div>
              );
            })}
          </div>
        </SettingSubsection>
      )}
    </div>
  );
}
