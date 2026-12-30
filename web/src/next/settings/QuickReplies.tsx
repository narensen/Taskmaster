import { Select } from "../ui/Select";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, followJob, type ComputerSettings, type ModelChoice, type SetupJob } from "../../api";
import { everyday } from "../everyday/everydayApi";
import { SectionError, SettingSubsection, SettingSwitch } from "./sectionShared";

function normalizeLocalModels(raw: Array<ModelChoice | string> | undefined): ModelChoice[] {
  const seen = new Set<string>();
  const out: ModelChoice[] = [];
  for (const item of raw ?? []) {
    const id = (typeof item === "string" ? item : item?.id ?? item?.name ?? "").trim();
    if (!id || id.toLowerCase().includes("cloud") || seen.has(id)) continue;
    seen.add(id);
    const name = typeof item === "string" ? id : (item?.name || id).trim();
    out.push({ id, name, default: typeof item === "string" ? false : Boolean(item?.default) });
  }
  return out;
}

/** Small talk answered by a model on this computer, with the bot's own engine for everything else. */
export function QuickReplies() {
  const [settings, setSettings] = useState<ComputerSettings | null>(null);
  const [models, setModels] = useState<ModelChoice[] | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [setupPhase, setSetupPhase] = useState<"idle" | "installing" | "downloading">("idle");
  const [setupNote, setSetupNote] = useState("");
  const [installJob, setInstallJob] = useState<SetupJob | null>(null);
  const mountedRef = useRef(true);
  const handledJobIdRef = useRef<string | null>(null);

  const refreshModels = useCallback(async () => {
    try {
      const list = await api.nativeProviders();
      if (mountedRef.current) {
        setModels(normalizeLocalModels(list.find((p) => p.id === "ollama")?.local_models));
      }
    } catch {
      if (mountedRef.current) setModels([]);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    api.computerSettings()
      .then((s) => mountedRef.current && setSettings(s))
      .catch(() => mountedRef.current && setError("Couldn’t load quick replies."));
    void refreshModels();
    return () => {
      mountedRef.current = false;
    };
  }, [refreshModels]);

  const startModelDownload = useCallback(async () => {
    if (!mountedRef.current) return;
    setSetupPhase("downloading");
    setSetupNote("Starting download…");
    setError(null);
    try {
      await everyday.fetchLocalModel();
    } catch {
      if (mountedRef.current) {
        setSetupPhase("idle");
        setSetupNote("");
        setError("Couldn’t start downloading the local model. Try again.");
      }
    }
  }, []);

  const installJobId = installJob?.id ?? null;
  const installJobRunning = installJob?.state === "running";

  useEffect(() => {
    if (!installJobId || !installJobRunning) return;
    const handleUpdate = (next: SetupJob) => {
      if (!mountedRef.current) return;
      setInstallJob(next);
      const step = next.steps.find((s) => s.state === "running");
      if (next.state === "running") {
        setSetupNote(step?.label || "Installing Ollama…");
        return;
      }
      if (handledJobIdRef.current === next.id) return;
      handledJobIdRef.current = next.id;
      if (next.state === "done") {
        void startModelDownload();
      } else {
        setSetupPhase("idle");
        setSetupNote("");
        setError(next.error || "Couldn’t finish installing Ollama.");
      }
    };
    return followJob(installJobId, handleUpdate, () => {
      void api.job(installJobId).then(handleUpdate).catch(() => undefined);
    });
  }, [installJobId, installJobRunning, startModelDownload]);

  useEffect(() => {
    if (setupPhase !== "downloading") return;
    let timer: number | null = null;
    const poll = () => {
      void everyday.localModel().then((lm) => {
        if (!mountedRef.current) return;
        const { fetching } = lm;
        if (lm.models.length > 0 || fetching.state === "ready") {
          setSetupPhase("idle");
          setSetupNote("");
          void refreshModels();
          return;
        }
        if (fetching.state === "failed") {
          setSetupPhase("idle");
          setSetupNote("");
          setError(fetching.error || "Couldn’t download the local model.");
          return;
        }
        if (fetching.total > 0) {
          const pct = Math.min(100, Math.round((fetching.done / fetching.total) * 100));
          setSetupNote(`Downloading, ${pct}%`);
        } else {
          setSetupNote(`Downloading ${lm.suggested || "local model"}…`);
        }
      }, () => undefined);
    };
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      if (timer === null) timer = window.setInterval(poll, 1000);
    };
    const onVis = () => {
      sync();
      if (!document.hidden) poll();
    };
    poll();
    sync();
    document.addEventListener("visibilitychange", onVis);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [setupPhase, refreshModels]);

  const installFreeLocalModel = async () => {
    if (setupPhase !== "idle") return;
    setError(null);
    setSetupPhase("installing");
    setSetupNote("Checking Ollama…");
    try {
      const lm = await everyday.localModel();
      if (!mountedRef.current) return;
      if (lm.running) {
        if (lm.models.length > 0) {
          setSetupPhase("idle");
          setSetupNote("");
          await refreshModels();
          return;
        }
        await startModelDownload();
        return;
      }
      setSetupNote("Installing Ollama…");
      const started = await api.startProviderJob("ollama", "install");
      if (!mountedRef.current) return;
      setInstallJob(started);
      if (started.state === "done") {
        handledJobIdRef.current = started.id;
        await startModelDownload();
      } else if (started.state !== "running") {
        setSetupPhase("idle");
        setSetupNote("");
        setError(started.error || "Couldn’t finish installing Ollama.");
      }
    } catch {
      if (mountedRef.current) {
        setSetupPhase("idle");
        setSetupNote("");
        setError("Couldn’t start installing the local model. Try again.");
      }
    }
  };

  const save = async (patch: Partial<ComputerSettings>) => {
    if (!settings) return;
    const previous = settings;
    setSettings({ ...settings, ...patch });
    setSaving(true);
    setError(null);
    try {
      setSettings(await api.updateComputerSettings({ ...(await api.computerSettings()), ...patch }));
    } catch {
      setSettings(previous);
      setError("Couldn’t save that. Try again.");
    } finally {
      setSaving(false);
    }
  };

  if (!settings || !models) return error ? <SectionError message={error} /> : null;
  const on = Boolean(settings.fast_chat_enabled);
  const picked = settings.fast_chat_model ?? "";
  const options = picked && !models.some((m) => m.id === picked)
    ? [{ id: picked, name: picked, default: false }, ...models]
    : models;

  return (
    <SettingSubsection
      title="Quick replies"
      description="Greetings and small talk are answered by a model on this computer. Real work always goes to the bot’s engine."
      testId="quick-replies"
    >
      {error && <SectionError message={error} />}
      <div className="tm-setting-group">
        <div className="tm-setting-row is-switch-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Answer small talk on this computer</div>
            {models.length === 0 && (
              <p className="tm-setting-desc">
                {setupPhase === "idle"
                  ? "No local model installed yet. Set up a free local model on this computer."
                  : setupNote || "Setting up local model…"}
              </p>
            )}
          </div>
          <SettingSwitch
            checked={on}
            disabled={saving || (!on && models.length === 0)}
            label="Answer small talk on this computer"
            onChange={(next) => void save(next ? { fast_chat_enabled: true, fast_chat_fallback: true } : { fast_chat_enabled: false })}
            testId="quick-replies-switch"
          />
        </div>
        {models.length === 0 && (
          <div className="tm-setting-row">
            <button
              type="button"
              className="tm-btn-accent"
              disabled={setupPhase !== "idle"}
              onClick={() => void installFreeLocalModel()}
              data-testid="quick-replies-install"
            >
              {setupPhase === "installing"
                ? "Installing Ollama…"
                : setupPhase === "downloading"
                  ? setupNote || "Downloading…"
                  : "Install free local model"}
            </button>
          </div>
        )}
        {on && options.length > 0 && (
          <div className="tm-setting-row">
            <label className="tm-setting-label" htmlFor="quick-replies-model">Model</label>
            <Select
              id="quick-replies-model"
              className="tm-select"
              value={picked}
              disabled={saving}
              onChange={(v) => void save({ fast_chat_model: v })}
              options={[{ value: "", label: "Best installed" }, ...options.map((m) => ({ value: m.id, label: m.name || m.id }))]}
            />
          </div>
        )}
      </div>
    </SettingSubsection>
  );
}
