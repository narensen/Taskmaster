// First run: no coding CLI or API endpoint is configured yet.
// Offers both a Zero-CLI path (OpenRouter API key, local Ollama / LM Studio, or custom endpoint)
// and quick CLI installers without forcing terminal setup first.

import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { AlertCircle, Check, Copy, ExternalLink, KeyRound, Loader2, RefreshCw, Server, Sparkles, Square } from "lucide-react";
import { api, followJob, type Provider, type SetupJob } from "../api";
import { toast } from "../overlay";
import { ProviderLogo } from "../providers/logos";
import { keys, queryClient } from "../query";
import { Link } from "../router";

/** Each provider's own install guide. */
const GUIDES: Record<string, string> = {
  claude: "https://code.claude.com/docs/en/setup",
  codex: "https://developers.openai.com/codex/cli",
  grok: "https://x.ai/cli",
  agy: "https://antigravity.google/docs/cli",
  opencode: "https://opencode.ai/docs/",
};

/** True once the list has loaded and nothing usable is installed. */
export function noneInstalled(list: Provider[] | undefined): boolean {
  return !!list && list.every((p) => !p.installed);
}

function copy(text: string) {
  void navigator.clipboard?.writeText(text).then(
    () => toast("Install command copied"),
    () => toast("Could not copy the install command"),
  );
}

export function ProviderSetup({
  providers,
  checking,
  onConfigured,
}: {
  providers: Provider[];
  checking?: boolean;
  onConfigured?: (freshProviders: Provider[]) => void;
}) {
  const [apiKey, setApiKey] = useState("");
  const [customUrl, setCustomUrl] = useState("");
  const [showCustomUrl, setShowCustomUrl] = useState(false);
  const [saving, setSaving] = useState(false);
  const [localLlms, setLocalLlms] = useState<{ id: string; name: string; base_url: string }[]>([]);
  const [jobs, setJobs] = useState<Record<string, SetupJob>>({});
  const [startingId, setStartingId] = useState<string | null>(null);
  const settledJobsRef = useRef<Set<string>>(new Set());
  const activeStreamsRef = useRef<Map<string, () => void>>(new Map());

  useEffect(() => {
    let alive = true;
    api
      .localLlms()
      .then((res) => {
        if (!alive) return;
        setLocalLlms(res.endpoints ?? []);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, []);

  const refreshProvidersAndAutoSeed = useCallback(async () => {
    const fresh = await queryClient.fetchQuery({
      queryKey: keys.providers,
      queryFn: () => api.providers(undefined, true),
      staleTime: 0,
    });
    if (noneInstalled(fresh)) {
      toast("No model found", "Check the address or finish installing a provider, then try again.");
      return false;
    }
    onConfigured?.(fresh);
    return true;
  }, [onConfigured]);

  const refreshRef = useRef(refreshProvidersAndAutoSeed);
  refreshRef.current = refreshProvidersAndAutoSeed;

  useEffect(() => {
    const streams = activeStreamsRef.current;
    return () => {
      for (const close of streams.values()) close();
      streams.clear();
    };
  }, []);

  const attachJobStream = useCallback((providerId: string, providerName: string, job: SetupJob) => {
    if (job.state !== "running") return;
    if (activeStreamsRef.current.has(job.id)) return;
    const handleUpdate = (next: SetupJob) => {
      setJobs((prev) => ({ ...prev, [providerId]: next }));
      if (next.state !== "running") {
        activeStreamsRef.current.get(job.id)?.();
        activeStreamsRef.current.delete(job.id);
        if (next.state === "done" && !settledJobsRef.current.has(next.id)) {
          settledJobsRef.current.add(next.id);
          toast(`${providerName} installed`);
          void refreshRef.current();
        }
      }
    };
    const close = followJob(job.id, handleUpdate, () => {
      void api.job(job.id).then(handleUpdate).catch(() => undefined);
    });
    activeStreamsRef.current.set(job.id, close);
  }, []);

  const startInstall = async (provider: Provider) => {
    const existing = jobs[provider.id];
    if (startingId === provider.id || existing?.state === "running") return;
    setStartingId(provider.id);
    try {
      const started = await api.startProviderJob(provider.id, "install");
      setJobs((prev) => ({ ...prev, [provider.id]: started }));
      if (started.state === "done") {
        settledJobsRef.current.add(started.id);
        toast(`${provider.name} installed`);
        await refreshProvidersAndAutoSeed();
      } else if (started.state === "running") {
        attachJobStream(provider.id, provider.name, started);
      }
    } catch {
      toast(`Couldn’t start installing ${provider.name}`, "Check your connection and try again.");
    } finally {
      setStartingId(null);
    }
  };

  const saveApiKey = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = apiKey.trim();
    if (!trimmed) return;
    setSaving(true);
    try {
      await api.setProviderKey("openrouter", trimmed);
      setApiKey("");
      if (await refreshProvidersAndAutoSeed()) toast("OpenRouter configured");
    } catch {
      toast("Couldn’t finish setup", "Check the key and try again.");
    } finally {
      setSaving(false);
    }
  };

  const connectEndpoint = async (baseUrl: string, label: string) => {
    setSaving(true);
    try {
      await api.setProviderEndpoint("openrouter", { base_url: baseUrl.trim() });
      if (await refreshProvidersAndAutoSeed()) toast(`${label} configured`);
    } catch {
      toast("Couldn’t connect to the model", "Check the address and make sure the server is running.");
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="setup-first" aria-labelledby="setup-first-title" data-testid="provider-setup">
      <div className="setup-quick-card" data-testid="quick-key-setup">
        <div className="setup-quick-head">
          <Sparkles size={14} aria-hidden />
          <strong>Connect a model</strong>
        </div>
        <p className="muted small">
          Use an OpenRouter key or connect a local model with Ollama or LM Studio.
        </p>
        <form className="setup-quick-form" onSubmit={(e) => void saveApiKey(e)}>
          <KeyRound size={13} className="muted" aria-hidden />
          <input
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            placeholder="OpenRouter key (sk-or-v1-…)"
            aria-label="OpenRouter API key"
            data-testid="setup-openrouter-key"
          />
          <button type="submit" className="primary small" disabled={saving || !apiKey.trim()} data-testid="setup-save-key">
            {saving ? "Connecting…" : "Connect"}
          </button>
          <a
            className="ghost small"
            href="https://openrouter.ai/keys"
            target="_blank"
            rel="noreferrer"
            title="Get an OpenRouter API key"
          >
            Get key
          </a>
        </form>
        <div className="setup-local-row">
          {localLlms.map((ep) => (
            <button
              key={ep.id}
              type="button"
              className="ghost small"
              disabled={saving}
              data-testid={`connect-local-${ep.id}`}
              onClick={() => void connectEndpoint(ep.base_url, ep.name)}
            >
              <Server size={12} aria-hidden /> Connect {ep.name}
            </button>
          ))}
          <button
            type="button"
            className="ghost small"
            onClick={() => setShowCustomUrl((v) => !v)}
            data-testid="toggle-custom-endpoint"
          >
            {showCustomUrl ? "Hide local / custom URL" : "Enter a server address"}
          </button>
        </div>
        {showCustomUrl && (
          <form
            className="setup-quick-form"
            onSubmit={(e) => {
              e.preventDefault();
              if (customUrl.trim()) void connectEndpoint(customUrl, "Custom endpoint");
            }}
          >
            <Server size={13} className="muted" aria-hidden />
            <input
              type="url"
              value={customUrl}
              onChange={(e) => setCustomUrl(e.target.value)}
              placeholder="http://127.0.0.1:11434/v1 (Ollama or LM Studio)"
              aria-label="Custom OpenAI-compatible URL"
              data-testid="setup-custom-url"
            />
            <button type="submit" className="small" disabled={saving || !customUrl.trim()} data-testid="setup-save-url">
              Connect URL
            </button>
          </form>
        )}
      </div>

      <h2 id="setup-first-title">Use a coding CLI</h2>
      <p className="muted">
        Install a provider on this machine and sign in. Then check again.
      </p>
      <ul className="setup-first-list">
        {providers.filter((p) => p.id !== "openrouter" && p.install).map((p) => {
          const job = jobs[p.id];
          const isRunning = job?.state === "running";
          const isStarting = startingId === p.id;
          return (
            <li key={p.id}>
              <span className="setup-first-name">
                <ProviderLogo id={p.id} size={15} />
                {p.name}
              </span>
              <code className="setup-first-cmd clip" title={p.install}>
                {p.install}
              </code>
              <span className="setup-first-acts">
                {isRunning ? (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => void api.cancelJob(job.id).catch(() => undefined)}
                  >
                    <Square size={12} aria-hidden /> Stop
                  </button>
                ) : (
                  <button
                    type="button"
                    className="primary small"
                    disabled={isStarting}
                    data-testid={`setup-install-${p.id}`}
                    onClick={() => void startInstall(p)}
                  >
                    {isStarting ? "Starting…" : job?.state === "failed" || job?.state === "cancelled" ? "Retry" : "Install"}
                  </button>
                )}
                <button type="button" className="icon" aria-label={`Copy the ${p.name} install command`} onClick={() => copy(p.install)}>
                  <Copy size={13} />
                </button>
                {GUIDES[p.id] && (
                  <a className="icon" href={GUIDES[p.id]} target="_blank" rel="noreferrer" aria-label={`${p.name} install guide`}>
                    <ExternalLink size={13} />
                  </a>
                )}
              </span>
              {job && (
                <div className="setup-first-job" style={{ gridColumn: "1 / -1", width: "100%", marginTop: 8 }} data-testid={`setup-job-${p.id}`}>
                  {job.steps.length > 0 && (
                    <ol className="job-steps">
                      {job.steps.map((s, idx) => (
                        <li key={`${idx}-${s.label}`} className={`job-step ${s.state}`}>
                          <span className="job-step-mark" aria-hidden>
                            {s.state === "done" ? (
                              <Check size={12} />
                            ) : s.state === "failed" ? (
                              <AlertCircle size={12} />
                            ) : s.state === "running" ? (
                              <Loader2 size={12} className="spin-icon" />
                            ) : null}
                          </span>
                          <span>{s.label}</span>
                        </li>
                      ))}
                    </ol>
                  )}
                  {job.state === "failed" && job.error && <p className="small muted">{job.error}</p>}
                  {job.output && <pre className="job-output">{job.output}</pre>}
                </div>
              )}
            </li>
          );
        })}
      </ul>
      <div className="setup-first-foot">
        <Link to="/providers" className="button small">
          Open Models
        </Link>
        <button
          type="button"
          className="ghost small"
          disabled={checking}
          onClick={() => void refreshProvidersAndAutoSeed().catch(() => toast("Couldn’t check models", "Try again when the host is online."))}
        >
          <RefreshCw size={13} aria-hidden className={checking ? "spin-icon" : ""} /> {checking ? "Checking…" : "Check again"}
        </button>
      </div>
    </section>
  );
}
