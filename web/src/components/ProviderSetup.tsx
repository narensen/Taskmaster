// First run: no coding CLI or API endpoint is configured yet.
// Offers both a Zero-CLI path (OpenRouter API key, local Ollama / LM Studio, or custom endpoint)
// and quick CLI installers without forcing terminal setup first.

import { useEffect, useState, type FormEvent } from "react";
import { Copy, ExternalLink, KeyRound, RefreshCw, Server, Sparkles } from "lucide-react";
import { api, type Provider } from "../api";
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
  return !!list && list.length > 0 && list.every((p) => !p.installed);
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

  const refreshProvidersAndAutoSeed = async () => {
    const fresh = await queryClient.fetchQuery({
      queryKey: keys.providers,
      queryFn: () => api.providers(undefined, true),
      staleTime: 0,
    });
    onConfigured?.(fresh);
  };

  const saveApiKey = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = apiKey.trim();
    if (!trimmed) return;
    setSaving(true);
    try {
      await api.setProviderKey("openrouter", trimmed);
      setApiKey("");
      await refreshProvidersAndAutoSeed();
      toast("OpenRouter connected", "Models loaded and ready to run.", 2800);
    } catch (err) {
      toast("Could not save OpenRouter key", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const connectEndpoint = async (baseUrl: string, label: string) => {
    setSaving(true);
    try {
      await api.setProviderEndpoint("openrouter", { base_url: baseUrl.trim() });
      await refreshProvidersAndAutoSeed();
      toast(`${label} connected`, "Ready for runs without a cloud CLI.", 2800);
    } catch (err) {
      toast("Could not connect endpoint", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="setup-first" aria-labelledby="setup-first-title" data-testid="provider-setup">
      <div className="setup-quick-card" data-testid="quick-key-setup">
        <div className="setup-quick-head">
          <Sparkles size={14} aria-hidden />
          <strong>Start in 15 seconds without installing a CLI</strong>
        </div>
        <p className="muted small">
          Paste an OpenRouter key (access Claude, GPT, Gemini, DeepSeek) or connect a local Ollama / LM Studio server.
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
            {saving ? "Connecting…" : "Connect & Ready"}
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
            {showCustomUrl ? "Hide local / custom URL" : "Use Ollama / local OpenAI URL"}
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

      <h2 id="setup-first-title">Install a coding CLI to start</h2>
      <p className="muted">
        Or drive the coding CLIs already on this machine. Install at least one, sign in to it, then check again. Any of
        them can play any role.
      </p>
      <ul className="setup-first-list">
        {providers.map((p) => (
          <li key={p.id}>
            <span className="setup-first-name">
              <ProviderLogo id={p.id} size={15} />
              {p.name}
            </span>
            <code className="setup-first-cmd clip" title={p.install}>
              {p.install}
            </code>
            <span className="setup-first-acts">
              <button type="button" className="icon" aria-label={`Copy the ${p.name} install command`} onClick={() => copy(p.install)}>
                <Copy size={13} />
              </button>
              {GUIDES[p.id] && (
                <a className="icon" href={GUIDES[p.id]} target="_blank" rel="noreferrer" aria-label={`${p.name} install guide`}>
                  <ExternalLink size={13} />
                </a>
              )}
            </span>
          </li>
        ))}
      </ul>
      <div className="setup-first-foot">
        <Link to="/providers" className="button small">
          Install from Providers
        </Link>
        <button
          type="button"
          className="ghost small"
          disabled={checking}
          onClick={() => void queryClient.fetchQuery({ queryKey: keys.providers, queryFn: () => api.providers(undefined, true), staleTime: 0 })}
        >
          <RefreshCw size={13} aria-hidden className={checking ? "spin-icon" : ""} /> {checking ? "Checking…" : "Check again"}
        </button>
      </div>
    </section>
  );
}
