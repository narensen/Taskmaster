import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { ProviderLogo } from "../providers/logos";
import { ArrowUp, ArrowDown, Check, CircleAlert, CircleCheck, CircleDashed, CircleArrowUp, Copy, ExternalLink, Maximize2, Minimize2, RefreshCw, Square } from "lucide-react";
import {
  api,
  followJob,
  type Provider,
  type ProviderStatus,
  type RuntimeStatus,
  type SetupAction,
  type SetupJob,
  type TerminalKey,
} from "../api";
import { toast } from "../overlay";
import { keys, queryClient } from "../query";
import { Loading, Problem } from "../ui";
import { useQuery } from "@tanstack/react-query";
import "./Providers.css";

const ACTION_DONE: Record<SetupAction, string> = { install: "Installed", update: "Updated", login: "Signed in" };

function copy(text: string, what: string) {
  void navigator.clipboard?.writeText(text).then(
    () => toast(`${what} copied`),
    () => toast(`Could not copy the ${what.toLowerCase()}`),
  );
}

/** Follow a job's stream while it runs. Calls `settled` once when it stops. */
function useJob(initial: SetupJob | undefined, settled: (job: SetupJob) => void) {
  const [job, setJob] = useState<SetupJob | undefined>(initial);
  const told = useRef<string | null>(null);
  const onSettled = useRef(settled);
  onSettled.current = settled;
  useEffect(() => setJob(initial), [initial?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const id = job?.id;
  const running = job?.state === "running";
  useEffect(() => {
    if (!id || !running) return;
    return followJob(
      id,
      (next) => {
        setJob(next);
        if (next.state !== "running" && told.current !== next.id) {
          told.current = next.id;
          onSettled.current(next);
        }
      },
      () => void api.job(id).then(setJob, () => undefined),
    );
  }, [id, running]);
  return [job, setJob] as const;
}

function StateLine({ job }: { job: SetupJob }) {
  const current = job.steps.find((s) => s.state === "running") ?? job.steps.find((s) => s.state === "failed");
  if (job.state === "running")
    return (
      <span className="job-state">
        <span className="spin" aria-hidden /> {current?.label ?? "Starting"}
      </span>
    );
  if (job.state === "done") return <span className="job-state good">{ACTION_DONE[job.action]}</span>;
  if (job.state === "cancelled") return <span className="job-state">Stopped</span>;
  return <span className="job-state bad">Setup stopped. Check the output and try again.</span>;
}

function JobPanel({ job, onClose, onCheckAuth }: { job: SetupJob; onClose: () => void; onCheckAuth?: () => void }) {
  const out = useRef<HTMLPreElement>(null);
  const [typed, setTyped] = useState("");
  const [sending, setSending] = useState(false);
  const login = job.action === "login";
  const [fullscreen, setFullscreen] = useState(login && job.state === "running");

  useEffect(() => {
    const el = out.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [job.output, fullscreen]);

  useEffect(() => {
    if (job.state === "done" && fullscreen) {
      setFullscreen(false);
    }
  }, [job.state, fullscreen]);

  const send = async (body: { text?: string; key?: TerminalKey }) => {
    setSending(true);
    try {
      await api.jobInput(job.id, body);
    } catch {
      toast("Couldn’t send input. Check the connection and try again.");
    } finally {
      setSending(false);
    }
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const text = typed;
    setTyped("");
    void send(text ? { text, key: "enter" } : { key: "enter" });
  };
  const onTerminalKeyDown = (e: KeyboardEvent<HTMLPreElement>) => {
    if (!login || !job.accepts_input) return;
    if (e.ctrlKey && e.key.toLowerCase() === "c") {
      e.preventDefault();
      void send({ key: "interrupt" });
      return;
    }
    const map: Record<string, TerminalKey> = {
      Enter: "enter",
      ArrowUp: "up",
      ArrowDown: "down",
      ArrowLeft: "left",
      ArrowRight: "right",
      Tab: "tab",
      Escape: "escape",
      Backspace: "backspace",
    };
    const mapped = map[e.key];
    if (mapped) {
      e.preventDefault();
      void send({ key: mapped });
      return;
    }
    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      void send({ text: e.key });
    }
  };

  const panel = (
    <div className={`job ${fullscreen ? "job-fullscreen" : ""}`} data-testid="job" aria-label={`${job.action} ${job.target}`}>
      <div className="job-head">
        <StateLine job={job} />
        <span className="muted small mono">{job.target}</span>
        <span className="grow" />
        {login && onCheckAuth && (
          <button type="button" className="ghost small" onClick={onCheckAuth} title="Re-check whether sign-in completed">
            <RefreshCw size={12} aria-hidden /> Check sign-in
          </button>
        )}
        <button
          type="button"
          className="ghost small"
          onClick={() => setFullscreen((v) => !v)}
          aria-label={fullscreen ? "Exit full screen" : "Full screen terminal"}
          title={fullscreen ? "Exit full screen" : "Full screen terminal"}
        >
          {fullscreen ? <Minimize2 size={12} aria-hidden /> : <Maximize2 size={12} aria-hidden />}
          <span>{fullscreen ? "Minimize" : "Full screen"}</span>
        </button>
        {job.state === "running" ? (
          <button type="button" className="ghost small" onClick={() => void api.cancelJob(job.id)}>
            <Square size={12} aria-hidden /> Stop
          </button>
        ) : (
          <button
            type="button"
            className="ghost small"
            onClick={() => {
              setFullscreen(false);
              onClose();
            }}
          >
            Hide
          </button>
        )}
      </div>

      {(job.prompt.url || job.prompt.code) && job.state === "running" && (
        <div className="sign-in-prompt" role="group" aria-label="Sign-in details">
          {job.prompt.code && (
            <div className="device-code">
              <span className="muted small">Code</span>
              <code className="device-code-value" data-testid="device-code">
                {job.prompt.code}
              </code>
              <button className="icon" aria-label="Copy the code" title="Copy the code" onClick={() => copy(job.prompt.code!, "Code")}>
                <Copy size={14} aria-hidden />
              </button>
            </div>
          )}
          {job.prompt.url && (
            <div className="sign-in-url">
              <a className="button small" href={job.prompt.url} target="_blank" rel="noreferrer noopener">
                <ExternalLink size={13} aria-hidden /> Open the sign-in page
              </a>
              <code className="sign-in-url-text" title={job.prompt.url}>
                {job.prompt.url}
              </code>
              <button className="icon" aria-label="Copy the address" title="Copy the address" onClick={() => copy(job.prompt.url!, "Address")}>
                <Copy size={14} aria-hidden />
              </button>
            </div>
          )}
        </div>
      )}

      {!fullscreen && (
        <ol className="job-steps">
          {job.steps.map((s, i) => (
            <li key={i} className={`job-step ${s.state}`}>
              <span className="job-step-mark" aria-hidden>
                {s.state === "done" ? <Check size={12} /> : s.state === "failed" ? <CircleAlert size={12} /> : s.state === "running" ? <span className="spin" /> : <CircleDashed size={12} />}
              </span>
              <span>{s.label}</span>
              <code className="muted job-step-cmd" title={s.command}>
                {s.command.split("\n")[0]}
              </code>
              <span className="sr-only">{s.state}</span>
            </li>
          ))}
        </ol>
      )}

      <pre
        ref={out}
        className="job-output"
        tabIndex={0}
        aria-label="Output"
        onKeyDown={onTerminalKeyDown}
        title={login && job.accepts_input ? "Click here and type directly, or use arrow keys / Enter / Tab / Esc" : undefined}
      >
        {job.output || "Waiting for output"}
      </pre>

      {login && job.accepts_input && (
        <form className="job-input" onSubmit={submit}>
          <label className="sr-only" htmlFor={`type-${job.id}`}>
            Type into the sign-in screen
          </label>
          <input
            id={`type-${job.id}`}
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            placeholder="Paste a code or answer the prompt (or click terminal above to type directly)"
            autoComplete="off"
            spellCheck={false}
            maxLength={512}
          />
          <button type="submit" className="small" disabled={sending}>
            Enter
          </button>
          <span className="job-keys" role="group" aria-label="Keys">
            <button type="button" className="icon" aria-label="Up" title="Up" onClick={() => void send({ key: "up" })}>
              <ArrowUp size={14} aria-hidden />
            </button>
            <button type="button" className="icon" aria-label="Down" title="Down" onClick={() => void send({ key: "down" })}>
              <ArrowDown size={14} aria-hidden />
            </button>
            <button type="button" className="ghost small" onClick={() => void send({ key: "tab" })}>
              Tab
            </button>
            <button type="button" className="ghost small" onClick={() => void send({ key: "escape" })}>
              Esc
            </button>
            <button type="button" className="ghost small" onClick={() => void send({ key: "interrupt" })}>
              Ctrl+C
            </button>
          </span>
        </form>
      )}
    </div>
  );

  if (fullscreen) {
    return <div className="job-fullscreen-backdrop">{panel}</div>;
  }
  return panel;
}

function StatusRow({ status, checking }: { status: ProviderStatus | undefined; checking: boolean }) {
  if (!status) return <div className="provider-status muted small">{checking ? "Checking…" : "Status unavailable."}</div>;
  const signIn =
    status.signed_in === true ? (
      <span className="good">
        <CircleCheck size={13} aria-hidden /> Signed in{status.account ? ` as ${status.account}` : ""}
      </span>
    ) : status.signed_in === false ? (
      <span className="ask">
        <CircleDashed size={13} aria-hidden /> Not signed in
      </span>
    ) : (
      <span className="muted">
        <CircleDashed size={13} aria-hidden /> Sign-in not reported
      </span>
    );
  const update =
    status.update_available === true ? (
      <span className="ask">
        <CircleArrowUp size={13} aria-hidden /> {status.latest} available
      </span>
    ) : status.update_available === false ? (
      <span className="muted">Up to date</span>
    ) : (
      <span className="muted">Newest version not published</span>
    );
  return (
    <ul className="provider-status small" aria-label={`${status.name} status`}>
      <li>
        {status.installed ? (
          <span className="good">
            <CircleCheck size={13} aria-hidden /> Installed{status.version ? ` ${status.version}` : ""}
          </span>
        ) : (
          <span className="muted">
            <CircleDashed size={13} aria-hidden /> Not installed
          </span>
        )}
      </li>
      {status.installed && <li>{signIn}</li>}
      {status.installed && <li>{update}</li>}
    </ul>
  );
}

function ProviderCard({
  id,
  name,
  status,
  checking,
  models,
  job: latest,
  onChanged,
}: {
  id: string;
  name: string;
  status: ProviderStatus | undefined;
  checking: boolean;
  models: Provider | undefined;
  job: SetupJob | undefined;
  onChanged: () => void;
}) {
  const [hidden, setHidden] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [apiKeyOpen, setApiKeyOpen] = useState(false);
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [endpointOpen, setEndpointOpen] = useState(false);
  const [endpointDraft, setEndpointDraft] = useState("");
  const [savingKey, setSavingKey] = useState(false);
  const isApiKeyProvider = id === "openrouter";
  const isLocalProvider = id === "ollama" || id === "lmstudio" || id === "vllm";
  const canInstallLocal = status?.can_install ?? id === "ollama";
  const saveEndpoint = async (baseUrl: string) => {
    setSavingKey(true);
    try {
      const res = await api.setProviderEndpoint(id, { base_url: baseUrl.trim() });
      setEndpointOpen(false);
      setEndpointDraft("");
      toast(`${name}: endpoint set to ${res.base_url}`);
      onChanged();
    } catch {
      toast("Couldn’t save the endpoint. Check the address and try again.");
    } finally {
      setSavingKey(false);
    }
  };
  const saveKey = async (value: string) => {
    setSavingKey(true);
    try {
      const res = await api.setProviderKey(id, value);
      setApiKeyDraft("");
      setApiKeyOpen(false);
      toast(res.configured ? `${name}: API key saved` : `${name}: API key cleared`);
      onChanged();
    } catch {
      toast("Couldn’t save the API key. Check the key and try again.");
    } finally {
      setSavingKey(false);
    }
  };
  const [job, setJob] = useJob(latest, (done) => {
    if (done.state === "done") toast(`${name}: ${ACTION_DONE[done.action].toLowerCase()}`);
    onChanged();
  });
  const [starting, setStarting] = useState(false);
  const busy = starting || job?.state === "running";
  const start = async (action: SetupAction) => {
    if (busy) return;
    setStarting(true);
    try {
      const started = await api.startProviderJob(id, action);
      setHidden(null);
      setJob(started);
    } catch {
      toast(`Couldn’t start ${action === "login" ? "sign-in" : action}. Check the provider and try again.`);
    } finally {
      setStarting(false);
    }
  };
  const installed = status?.installed ?? models?.installed ?? false;
  const def = models?.models.find((m) => m.default);
  return (
    <section className={`card provider ${installed ? "" : "missing"}`} data-testid="provider" aria-labelledby={`p-${id}`}>
      <header className="provider-head">
        <span className="grow provider-title">
          <ProviderLogo id={id} size={16} />
          <span className="strong" id={`p-${id}`}>
            {name}
          </span>
        </span>
        <span className="provider-actions">
          {isApiKeyProvider ? (
            <>
              <button
                className={status?.signed_in ? "small" : "primary small"}
                disabled={savingKey}
                onClick={() => setApiKeyOpen((v) => !v)}
              >
                {status?.signed_in ? "Update API key" : "Set API key"}
              </button>
              <button
                className="ghost small"
                disabled={savingKey}
                onClick={() => setEndpointOpen((v) => !v)}
                title="Use OpenRouter Cloud, local Ollama, LM Studio, or another OpenAI-compatible URL"
              >
                Endpoint
              </button>
              {status?.signed_in && (
                <button className="ghost small" disabled={savingKey} onClick={() => void saveKey("")}>
                  Clear key
                </button>
              )}
            </>
          ) : isLocalProvider ? (
            !installed && status && canInstallLocal ? (
              <button className="primary small" disabled={busy} onClick={() => void start("install")}>
                Install
              </button>
            ) : null
          ) : status && (
            <>
              {!installed && (
                <button className="primary small" disabled={busy || !status} onClick={() => void start("install")}>
                  Install
                </button>
              )}
              {installed && status && status.update_available !== false && (
                <button className="small" disabled={busy} onClick={() => void start("update")} title={status.update_available ? `Update to ${status.latest}` : "Run the CLI's own update"}>
                  Update
                </button>
              )}
              {installed && (
                <button
                  className={status?.signed_in === false ? "primary small" : "small"}
                  disabled={busy || confirming}
                  onClick={() => (status?.signed_in ? setConfirming(true) : void start("login"))}
                >
                  {status?.signed_in ? "Sign in again" : "Sign in"}
                </button>
              )}
            </>
          )}
        </span>
      </header>
      <StatusRow status={status} checking={checking} />
      {isApiKeyProvider && apiKeyOpen && (
        <form
          className="confirm-line small"
          onSubmit={(e) => {
            e.preventDefault();
            if (apiKeyDraft.trim()) void saveKey(apiKeyDraft.trim());
          }}
        >
          <input
            type="password"
            className="grow"
            placeholder="sk-or-v1-…"
            value={apiKeyDraft}
            onChange={(e) => setApiKeyDraft(e.target.value)}
            autoFocus
            aria-label={`${name} API key`}
          />
          <button type="submit" className="small primary" disabled={savingKey || !apiKeyDraft.trim()}>
            Save
          </button>
          <button type="button" className="small ghost" onClick={() => (setApiKeyOpen(false), setApiKeyDraft(""))}>
            Cancel
          </button>
        </form>
      )}
      {isApiKeyProvider && endpointOpen && (
        <form
          className="confirm-line small"
          onSubmit={(e) => {
            e.preventDefault();
            void saveEndpoint(endpointDraft);
          }}
        >
          <input
            type="url"
            className="grow"
            placeholder="https://openrouter.ai/api/v1 or http://127.0.0.1:11434/v1"
            value={endpointDraft}
            onChange={(e) => setEndpointDraft(e.target.value)}
            aria-label="OpenAI-compatible base URL"
          />
          <button type="button" className="small ghost" disabled={savingKey} onClick={() => void saveEndpoint("http://127.0.0.1:11434/v1")}>
            Ollama
          </button>
          <button type="button" className="small ghost" disabled={savingKey} onClick={() => void saveEndpoint("")}>
            OpenRouter Cloud
          </button>
          <button type="submit" className="small primary" disabled={savingKey}>
            Save URL
          </button>
        </form>
      )}
      {confirming && (
        <div className="confirm-line small" role="alert">
          <span className="grow">
            Some CLIs drop the current sign-in the moment a new one starts, so stopping half way can leave {name} signed out until you finish.
          </span>
          <button className="small primary" onClick={() => (setConfirming(false), void start("login"))}>
            Sign in again
          </button>
          <button className="small ghost" onClick={() => setConfirming(false)} autoFocus>
            Keep this sign-in
          </button>
        </div>
      )}
      {job && hidden !== job.id && <JobPanel job={job} onClose={() => setHidden(job.id)} onCheckAuth={onChanged} />}
      {status?.notes.length ? (
        <ul className="provider-notes small muted">
          {status.notes.map((n) => (
            <li key={n}>{n.startsWith("sign-in:") ? "Couldn’t confirm sign-in."
              : n.startsWith("version:") ? "Couldn’t read the installed version."
              : n.startsWith("latest version:") ? "Couldn’t check for updates."
              : "Some provider details are unavailable."}</li>
          ))}
        </ul>
      ) : null}
      {models?.error && <p className="muted small">{/timed? out|timeout/i.test(models.error)
        ? "The model list took too long to load." : "Couldn’t read the model list. Check the provider and try again."}</p>}
      {(status?.path || models?.models.length || models?.install || models?.login) ? <details className="provider-more">
        <summary>
          {models?.models.length ? `${models.models.length} models${def ? `, ${def.name} by default` : ""}` : "Provider details"}
        </summary>
        <dl className="facts small">
          {models?.install && <><dt>Install</dt><dd><code>{models.install}</code></dd></>}
          {models?.login && <><dt>Sign in</dt><dd><code>{models.login}</code></dd></>}
          {status?.path && (
            <>
              <dt>path</dt>
              <dd>
                <code>{status.path}</code>
              </dd>
            </>
          )}
        </dl>
        {models && models.models.length > 0 && (
          <ul className="model-list small">
            {models.models.map((m) => (
              <li key={m.id} className={m.default ? "strong" : ""}>
                {m.name} <span className="muted">{m.id}</span>
                {m.default && " · default"}
              </li>
            ))}
          </ul>
        )}
      </details> : null}
    </section>
  );
}

function RuntimeRow({ rt, job: latest, onChanged }: { rt: RuntimeStatus; job: SetupJob | undefined; onChanged: () => void }) {
  const [hidden, setHidden] = useState<string | null>(null);
  const [job, setJob] = useJob(latest, (done) => {
    if (done.state === "done") toast(`${rt.name} installed`);
    onChanged();
  });
  const install = async () => {
    try {
      setJob(await api.installRuntime(rt.id));
      setHidden(null);
    } catch {
      toast(`Couldn’t install ${rt.name}. Check the connection and try again.`);
    }
  };
  return (
    <li className="runtime" data-testid="runtime">
      <div className="runtime-row">
        <span className="strong">{rt.name}</span>
        {rt.installed ? (
          <span className="good small">
            <CircleCheck size={13} aria-hidden /> {rt.version ?? "installed"}
          </span>
        ) : (
          <span className="muted small">
            <CircleDashed size={13} aria-hidden /> Not installed
          </span>
        )}
        <span className="muted small grow">{rt.used_for}</span>
        {!rt.installed && (
          <button className="small" disabled={job?.state === "running"} onClick={() => void install()}>
            Install
          </button>
        )}
      </div>
      {job && hidden !== job.id && <JobPanel job={job} onClose={() => setHidden(job.id)} />}
    </li>
  );
}

const ORDER = ["claude", "grok", "agy", "codex", "opencode", "openrouter"];

export function Providers() {
  const setup = useQuery({ queryKey: ["provider-setup"], queryFn: api.setup, retry: false, gcTime: 0 });
  const fresh = useRef(false);
  const models = useQuery({
    queryKey: ["provider-catalog"], retry: false, gcTime: 0,
    queryFn: async () => {
      const bypassCache = fresh.current;
      fresh.current = false;
      const result = await api.providers(undefined, bypassCache);
      queryClient.setQueryData(keys.providers, result);
      return result;
    },
  });
  const reload = () => {
    fresh.current = true;
    void setup.refetch();
    void models.refetch();
  };
  const ids = useMemo(() => {
    const known = new Set([...(setup.data?.providers ?? []).map((p) => p.id), ...(models.data ?? []).map((p) => p.id)]);
    return [...ORDER.filter(id => known.has(id)), ...[...known].filter(id => !ORDER.includes(id))];
  }, [setup.data, models.data]);
  const jobFor = (kind: string, target: string) => setup.data?.jobs.find((j) => j.kind === kind && j.target === target);
  const loading = setup.isPending && models.isPending;
  return (
    <div className="page models-page">
      <header className="page-head">
        <div className="grow">
          <h1>Models</h1>
          <p className="page-lede">
            Connect a provider to see its models. Choose a model when you start a run.
          </p>
        </div>
        <button onClick={reload} disabled={setup.isFetching || models.isFetching}>
          <RefreshCw size={14} aria-hidden /> Check again
        </button>
      </header>

      <Problem error={setup.isError && models.isError ? "Couldn’t load providers or models."
        : setup.isError ? "Couldn’t check provider status. Model lists are still available."
        : models.isError ? "Couldn’t load model lists. You can still manage providers." : null} />
      {!ids.length && setup.isSuccess && models.isSuccess && <p>No providers found. Add a profile below.</p>}
      {loading ? (
        <div className="providers">
          <Loading rows={1} tall label="Checking each provider" />
          <Loading rows={1} tall label="Checking each provider" />
        </div>
      ) : (
        <div className="providers">
          {ids.map((id) => {
            const status = setup.data?.providers.find((p) => p.id === id);
            const listed = models.data?.find((p) => p.id === id);
            return (
              <ProviderCard
                key={id}
                id={id}
                name={status?.name ?? listed?.name ?? id}
                status={status}
                checking={setup.isPending}
                models={listed}
                job={jobFor("provider", id)}
                onChanged={reload}
              />
            );
          })}
        </div>
      )}

      <section className="runtimes-section" aria-labelledby="runtimes-h">
        <h2 id="runtimes-h">Runtimes</h2>
        <p className="muted small">Install the tools your project uses for builds, checks and connectors.</p>
        {setup.data ? setup.data.runtimes.length ? (
          <ul className="runtimes card">
            {setup.data.runtimes.map((rt) => (
              <RuntimeRow key={rt.id} rt={rt} job={jobFor("runtime", rt.id)} onChanged={() => void setup.refetch()} />
            ))}
          </ul>
        ) : <p>No runtimes reported.</p> : setup.isPending
          ? <Loading rows={3} label="Checking runtimes" />
          : <p>Runtime status unavailable.</p>}
      </section>

      <NativeProfilesSection />
    </div>
  );
}

function NativeProfilesSection() {
  const profileCheck = useQuery({ queryKey: ["model-profiles"], queryFn: () => api.nativeProviders(true), retry: false, gcTime: 0 });
  const profiles = profileCheck.data ?? [];
  const [filter, setFilter] = useState("");
  const [adding, setAdding] = useState(false);
  const [id, setId] = useState("");
  const [name, setName] = useState("");
  const [kind, setKind] = useState<"open_ai_compat" | "anthropic" | "gemini">("open_ai_compat");
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [saving, setSaving] = useState(false);

  const load = () => void profileCheck.refetch();
  const q = filter.trim().toLowerCase();
  const visibleProfiles = q
    ? profiles.filter((p) => `${p.name} ${p.id} ${p.base_url} ${p.default_model} ${p.kind}`.toLowerCase().includes(q))
    : profiles;

  const addProfile = async (e: FormEvent) => {
    e.preventDefault();
    if (!id.trim() || !baseUrl.trim() || !model.trim()) return;
    setSaving(true);
    try {
      await api.upsertNativeProvider({
        id: id.trim().toLowerCase(),
        name: name.trim() || id.trim(),
        kind,
        base_url: baseUrl.trim(),
        default_model: model.trim(),
        api_key: apiKey.trim() || undefined,
        local: /^https?:\/\/(127\.0\.0\.1|localhost)/i.test(baseUrl.trim()),
        enabled: true,
      });
      setId("");
      setName("");
      setBaseUrl("");
      setModel("");
      setApiKey("");
      setAdding(false);
      toast("Saved provider profile");
      load();
    } catch {
      toast("Couldn’t save this profile. Check the endpoint and model name.");
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="runtimes-section" aria-labelledby="native-profiles-h" data-testid="native-provider-profiles">
      <div className="row between gap wrap">
        <div>
          <h2 id="native-profiles-h">Provider profiles</h2>
          <p className="muted small">Use a local model server or add a compatible endpoint.</p>
        </div>
        <div className="row gap small wrap">
          <button type="button" className="small" onClick={() => setAdding((v) => !v)}>
            {adding ? "Cancel" : "Add profile"}
          </button>
          <button type="button" className="ghost small" disabled={profileCheck.isFetching} onClick={load}>
            <RefreshCw size={12} aria-hidden /> Check profiles
          </button>
        </div>
      </div>
      <div className="stack" style={{ gap: 12 }}>
        {adding && (
          <form className="profile-form" onSubmit={(e) => void addProfile(e)}>
            <label>
              <span>Profile ID</span>
              <input aria-label="Profile ID" placeholder="e.g. ollama-coder" value={id} onChange={(e) => setId(e.target.value)} />
            </label>
            <label>
              <span>Display name</span>
              <input aria-label="Display name" placeholder="Ollama Coder" value={name} onChange={(e) => setName(e.target.value)} />
            </label>
            <label>
              <span>Protocol</span>
              <select aria-label="Protocol" value={kind} onChange={(e) => setKind(e.target.value as "open_ai_compat" | "anthropic" | "gemini")}>
                <option value="open_ai_compat">OpenAI-compatible</option>
                <option value="anthropic">Anthropic</option>
                <option value="gemini">Gemini</option>
              </select>
            </label>
            <label>
              <span>Default model</span>
              <input aria-label="Default model" placeholder="e.g. qwen2.5-coder:14b" value={model} onChange={(e) => setModel(e.target.value)} />
            </label>
            <label className="profile-form-wide">
              <span>Base URL</span>
              <input className="mono" aria-label="Base URL" placeholder="https://… or http://127.0.0.1:11434/v1" value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} />
            </label>
            <label className="profile-form-wide">
              <span>API key (optional, stored in keychain)</span>
              <input type="password" aria-label="API key" placeholder="Stored in keychain" value={apiKey} onChange={(e) => setApiKey(e.target.value)} />
            </label>
            <div className="row between gap wrap profile-form-wide">
              <span className="small muted">Keys stay in this computer’s keychain.</span>
              <button type="submit" className="primary small" disabled={saving || !id.trim() || !baseUrl.trim() || !model.trim()}>
                {saving ? "Saving…" : "Save profile"}
              </button>
            </div>
          </form>
        )}
        {profileCheck.isPending && <p role="status">Checking profiles…</p>}
        {profileCheck.isError && <p role="alert">Couldn’t load profiles. Check the connection and try again.</p>}
        {profileCheck.isSuccess && !profiles.length && <p className="muted">No profiles saved.</p>}
        {profiles.length > 4 && (
          <div className="row between gap wrap">
            <input
              type="search"
              className="profile-filter"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={`Filter ${profiles.length} profiles by name, endpoint, or model…`}
              aria-label="Filter provider profiles"
            />
            <span className="small muted">
              {visibleProfiles.length} of {profiles.length}
            </span>
          </div>
        )}
        {profiles.length > 0 && visibleProfiles.length === 0 && (
          <p className="muted small">No profiles match “{filter}”.</p>
        )}
        {visibleProfiles.length > 0 && (
          <ul className="profile-list">
            {visibleProfiles.map((p) => (
              <li key={p.id} className="profile-row">
                <div className="profile-main">
                  <div className="row gap wrap">
                    <span className="strong">{p.name}</span>
                    <span className="small muted">{p.kind === "open_ai_compat" ? "OpenAI compatible" : p.kind}</span>
                    {p.has_key && <span className="small muted">· key saved</span>}
                    {p.local_models && p.local_models.length > 0 && (
                      <span className="small muted">· {p.local_models.length} local</span>
                    )}
                  </div>
                  <div className="profile-meta mono small muted">
                    <span>{p.default_model}</span>
                    <span>·</span>
                    <span>{p.base_url}</span>
                  </div>
                </div>
                {!p.preset && (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() =>
                      void api
                        .deleteNativeProvider(p.id)
                        .then(() => {
                          toast("Removed profile", p.name);
                          load();
                        })
                        .catch(() => toast("Couldn’t remove the profile. Try again."))
                    }
                  >
                    Remove
                  </button>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}
