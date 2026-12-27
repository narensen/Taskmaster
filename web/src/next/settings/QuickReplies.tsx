import { useEffect, useState } from "react";
import { api, type ComputerSettings, type ModelChoice } from "../../api";
import { SectionError, SettingSubsection, SettingSwitch } from "./sectionShared";

const SUGGESTED = "qwen3.5:4b";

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

  useEffect(() => {
    let live = true;
    api.computerSettings()
      .then((s) => live && setSettings(s))
      .catch(() => live && setError("Couldn’t load quick replies."));
    api.nativeProviders()
      .then((r) => live && setModels(normalizeLocalModels(r.find((p) => p.id === "ollama")?.local_models)))
      .catch(() => live && setModels([]));
    return () => {
      live = false;
    };
  }, []);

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
                No local model found. Install Ollama, then run <code>ollama pull {SUGGESTED}</code>.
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
        {on && options.length > 0 && (
          <div className="tm-setting-row">
            <label className="tm-setting-label" htmlFor="quick-replies-model">Model</label>
            <select
              id="quick-replies-model"
              className="tm-select"
              value={picked}
              disabled={saving}
              onChange={(e) => void save({ fast_chat_model: e.target.value })}
            >
              <option value="">Best installed</option>
              {options.map((m) => (
                <option key={m.id} value={m.id}>{m.name || m.id}</option>
              ))}
            </select>
          </div>
        )}
      </div>
    </SettingSubsection>
  );
}
