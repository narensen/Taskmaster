import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ExternalLink, RefreshCw, Square } from "lucide-react";
import {
  api,
  followJob,
  type ComputerSettings,
  type Provider,
  type ProviderStatus,
  type ProviderUsageEntry,
  type SetupJob,
} from "../../api";
import { ProviderLogo, providerName } from "../../providers/logos";
import { store } from "../store/clientStore";
import { QuickReplies } from "./QuickReplies";
import {
  CopyAction,
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
} from "./sectionShared";

const ENGINE_ORDER = ["claude", "grok", "agy", "codex", "opencode", "openrouter"];

interface EngineEntry {
  id: string;
  name: string;
  installed: boolean;
  status?: ProviderStatus;
  catalog?: Provider;
  usage?: ProviderUsageEntry;
  activeJob?: SetupJob;
}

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
  const needsSignIn = signedIn === false || (isApiKeyEngine && signedIn !== true);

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
        ...computerSettings,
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

  const signInText =
    signedIn === true
      ? entry.status?.account
        ? `Signed in as ${entry.status.account}`
        : "Signed in"
      : signedIn === false
        ? "Not signed in"
        : "Sign-in status not reported";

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
            {isBotDefault && " · Active for bots"}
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

export function EnginesSection() {
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [partialError, setPartialError] = useState<string | null>(null);
  const [statuses, setStatuses] = useState<ProviderStatus[]>([]);
  const [catalog, setCatalog] = useState<Provider[]>([]);
  const [jobs, setJobs] = useState<SetupJob[]>([]);
  const [usageList, setUsageList] = useState<ProviderUsageEntry[]>([]);
  const [computerSettings, setComputerSettings] = useState<ComputerSettings | null>(null);

  const load = useCallback(async (fresh = false) => {
    if (fresh) setRefreshing(true);
    else setLoading(true);
    setError(null);
    setPartialError(null);

    // One batch of requests per open section (no background polling).
    const [setupRes, catalogRes, usageRes, compRes] = await Promise.allSettled([
      api.setup(),
      api.providers(undefined, fresh),
      api.providerUsage(),
      api.computerSettings(),
    ]);

    const setupOk = setupRes.status === "fulfilled";
    const catalogOk = catalogRes.status === "fulfilled";

    if (!setupOk && !catalogOk) {
      setError("Couldn’t load AI engines on this computer.");
      setLoading(false);
      setRefreshing(false);
      return;
    }

    if (setupOk) {
      setStatuses(setupRes.value.providers);
      setJobs(setupRes.value.jobs);
    } else {
      setPartialError("Couldn’t check sign-in status for every engine.");
    }

    if (catalogOk) {
      setCatalog(catalogRes.value);
    } else {
      setPartialError("Couldn’t load the model list for every engine.");
    }

    if (usageRes.status === "fulfilled") {
      setUsageList(usageRes.value.usage ?? []);
    }
    if (compRes.status === "fulfilled") {
      setComputerSettings(compRes.value);
    }

    setLoading(false);
    setRefreshing(false);
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  // Frequency x cardinality: 1 section load x N engines (N <= ~10), O(1) Map lookups per row.
  const { installed, notInstalled } = useMemo(() => {
    const statusById = new Map(statuses.map((s) => [s.id, s]));
    const catalogById = new Map(catalog.map((p) => [p.id, p]));
    const usageById = new Map(usageList.map((u) => [u.provider, u]));
    const jobById = new Map(
      jobs.filter((j) => j.kind === "provider").map((j) => [j.target, j]),
    );

    const allIds = new Set([...statusById.keys(), ...catalogById.keys()]);
    const orderedIds = [
      ...ENGINE_ORDER.filter((id) => allIds.has(id)),
      ...[...allIds].filter((id) => !ENGINE_ORDER.includes(id)),
    ];

    const inst: EngineEntry[] = [];
    const missing: EngineEntry[] = [];

    for (const id of orderedIds) {
      const status = statusById.get(id);
      const cat = catalogById.get(id);
      const isInstalled = status?.installed ?? cat?.installed ?? false;
      const entry: EngineEntry = {
        id,
        name: status?.name || cat?.name || providerName(id, id),
        installed: isInstalled,
        status,
        catalog: cat,
        usage: usageById.get(id),
        activeJob: jobById.get(id),
      };
      if (isInstalled) inst.push(entry);
      else missing.push(entry);
    }
    return { installed: inst, notInstalled: missing };
  }, [statuses, catalog, usageList, jobs]);

  if (loading) {
    return <SectionLoading label="Checking installed engines…" />;
  }

  if (error) {
    return <SectionError message={error} onRetry={() => void load(false)} />;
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
      {partialError && <SectionError message={partialError} onRetry={() => void load(true)} />}

      <SettingSubsection
        title="Installed"
        description="Sign in or pick which model your bots use by default."
        actions={
          <button
            type="button"
            className="tm-btn-text"
            disabled={refreshing}
            onClick={() => void load(true)}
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
                onReload={() => void load(true)}
              />
            ))}
          </div>
        )}
      </SettingSubsection>

      <QuickReplies />

      {notInstalled.length > 0 && (
        <SettingSubsection
          title="Not installed"
          description="Run an engine’s install command in a terminal, then check again."
          testId="engines-not-installed"
        >
          <div className="tm-setting-group">
            {notInstalled.map((entry) => {
              const cmd = entry.catalog?.install?.trim() || "";
              return (
                <div key={entry.id} className="tm-setting-row-block" data-testid={`engine-missing-${entry.id}`}>
                  <div className="tm-setting-label">
                    <ProviderLogo id={entry.id} size={15} />
                    <span>{entry.name}</span>
                  </div>
                  {cmd ? (
                    <div className="tm-settings-cmd-line">
                      <code className="tm-settings-code">{cmd}</code>
                      <CopyAction
                        text={cmd}
                        label="Copy command"
                        ariaLabel={`Copy install command for ${entry.name}`}
                        onCopied={() => store.pushNotice(`${entry.name} install command copied.`)}
                        testId={`engine-copy-${entry.id}`}
                      />
                    </div>
                  ) : (
                    <p className="tm-setting-desc">No install command reported for this engine.</p>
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
