import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import { ExternalLink, RefreshCw, Save } from "lucide-react";
import { api, type ComputerSettings } from "../api";
import { toast } from "../overlay";
import { refreshProvider, useProviders } from "../query";
import { Loading, Problem, Switch } from "../ui";

const PPTX_THEME_OPTIONS = [
  { value: "", label: "Ask every deck (unless I specify)" },
  { value: "midnight", label: "Midnight (Dark Slate & Indigo)" },
  { value: "editorial", label: "Editorial (Warm Cream & Terracotta)" },
  { value: "forest", label: "Forest (Deep Emerald & Gold)" },
  { value: "minimal", label: "Minimal (Crisp White & Cobalt)" },
  { value: "lofi", label: "Lofi (Deep Plum & Lilac)" },
  { value: "corporate", label: "Corporate (Navy & Sky)" },
];

interface SettingsProps {
  compact?: boolean;
  onSaved?: (settings: ComputerSettings) => void;
}

export function ComputerSettingsPanel(props: SettingsProps) {
  const [revision, setRevision] = useState(0);
  const settings = useQuery({
    queryKey: ["computer-settings", revision], queryFn: api.computerSettings, retry: false,
    gcTime: 0, networkMode: "always", refetchOnWindowFocus: false,
  });
  if (settings.error) return <Problem error="Couldn’t load Computer settings." onRetry={() => void settings.refetch()} />;
  if (!settings.data) return <Loading label="Loading Computer settings" />;
  return <SettingsForm key={revision} {...props} initial={settings.data} reload={() => setRevision(n => n + 1)} />;
}

function SettingsForm({ compact, onSaved, initial, reload }: SettingsProps & { initial: ComputerSettings; reload: () => void }) {
  const providers = useProviders();
  const ollama = useQuery({
    queryKey: ["computer-ollama-models"],
    queryFn: async () =>
      ((await api.nativeProviders(true)).find(p => p.id === "ollama")?.local_models ?? [])
        .map(m => (typeof m === "string" ? m : m?.id ?? m?.name ?? ""))
        .filter(name => Boolean(name) && !name.toLowerCase().includes("cloud")),
    staleTime: 60_000, retry: false, refetchOnWindowFocus: false,
  });
  const installed = useMemo(
    () => (providers.data ?? []).filter((p) => p.installed),
    [providers.data],
  );
  const [form, setForm] = useState(initial);
  const [saving, setSaving] = useState(false);
  const [openingLogin, setOpeningLogin] = useState(false);
  const voice = useQuery({
    queryKey: ["computer-voice-status"], queryFn: api.voiceStatus, retry: false, networkMode: "always",
  });
  const voiceInfo = voice.data;

  const mainProvider = installed.find((p) => p.id === form.default_harness) ?? null;
  const specProvider = installed.find((p) => p.id === form.specialist_harness) ?? null;
  const refreshed = useRef(new Set<string>());

  useEffect(() => {
    const pairs: [string, string][] = [];
    if (form.default_harness && form.default_model) pairs.push([form.default_harness, form.default_model]);
    if (form.specialist_harness && form.specialist_model) pairs.push([form.specialist_harness, form.specialist_model]);
    for (const [harness, model] of pairs) {
      const key = `${harness}:${model}`;
      if (refreshed.current.has(key)) continue;
      refreshed.current.add(key);
      void refreshProvider(harness).catch(() => undefined);
    }
  }, [form.default_harness, form.default_model, form.specialist_harness, form.specialist_model]);

  const save = async () => {
    setSaving(true);
    try {
      const saved = await api.updateComputerSettings(form);
      setForm(current => current === form ? saved : current);
      toast("Computer settings saved");
      onSaved?.(saved);
    } catch {
      toast("Couldn’t save Computer settings", "Your changes are still here. Try again.");
    } finally {
      setSaving(false);
    }
  };

  const openVirtualLogin = async () => {
    setOpeningLogin(true);
    try {
      const res = await api.loginVirtualChrome("https://accounts.google.com");
      toast("Virtual Chrome opened on your screen", res.message);
    } catch (err) {
      toast("Could not open Virtual Chrome", err instanceof Error ? err.message : String(err));
    } finally {
      setOpeningLogin(false);
    }
  };

  return (
    <div
      className={`comp-settings-panel ${compact ? "is-compact" : ""}`}
      data-testid="computer-settings-panel"
    >
      <div className="comp-logs-bar">
        <span className="small muted">Defaults for Computer and routines.</span>
        <div className="row gap small">
          <button type="button" className="ghost small" disabled={saving} onClick={reload}>
            <RefreshCw size={12} /> Reload
          </button>
          <button
            type="button"
            className="primary small"
            disabled={saving}
            onClick={() => void save()}
            data-testid="computer-settings-save"
          >
            <Save size={12} /> {saving ? "Saving…" : "Save"}
          </button>
        </div>
      </div>

      <div className="comp-settings-group">
        <div className="comp-settings-title">Bot conversations</div>
        <div className="comp-settings-grid">
          <label className="comp-settings-field">
            <span className="small muted">Chat routing</span>
            <select value={form.fast_chat_enabled === false ? "provider" : form.fast_chat_fallback === false ? "local" : "auto"}
              onChange={e => {
                const mode = e.target.value;
                setForm(f => ({ ...f, fast_chat_enabled: mode !== "provider", fast_chat_fallback: mode === "auto" }));
              }}>
              <option value="local">Local chat only</option>
              <option value="auto">Local first, allow provider fallback</option>
              <option value="provider">Always use provider</option>
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Ollama model</span>
            <select disabled={form.fast_chat_enabled === false} value={form.fast_chat_model ?? ""}
              onChange={e => setForm({ ...form, fast_chat_model: e.target.value })}>
              <option value="">Auto · prefer Llama 3.2 3B</option>
              {form.fast_chat_model && !ollama.data?.includes(form.fast_chat_model) &&
                <option value={form.fast_chat_model}>{form.fast_chat_model} (saved)</option>}
              {ollama.data?.map(name => <option key={name} value={name}>{name}</option>)}
            </select>
          </label>
        </div>
        <p className="small muted">Applies to everyday conversation. Coding, attachments and tool requests still use your task provider or T3 MCP. Paired phones receive replies through the configured relay.</p>
        {form.fast_chat_enabled !== false && !ollama.isPending && !ollama.data?.length &&
          <p className="small muted" role="status">No local models detected. Start Ollama on this computer. <button type="button" className="ghost small" onClick={() => void ollama.refetch()}>Check again</button></p>}
      </div>

      <div className="comp-settings-group">
        <div className="comp-settings-title">Computer Models</div>
        <div className="comp-settings-grid">
          <label className="comp-settings-field">
            <span className="small muted">Main Computer provider</span>
            <select
              value={form.default_harness}
              onChange={(e) => setForm((f) => ({ ...f, default_harness: e.target.value, default_model: "" }))}
            >
              <option value="">Auto (fallback to coding worker)</option>
              {form.default_harness && !mainProvider && <option value={form.default_harness}>{form.default_harness} (saved)</option>}
              {installed.map((p) => (
                <option key={p.id} value={p.id}>{p.name}</option>
              ))}
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Main Computer model</span>
            <select
              value={form.default_model}
              onChange={(e) => setForm((f) => ({ ...f, default_model: e.target.value }))}
              disabled={!mainProvider}
            >
              <option value="">Provider default</option>
              {form.default_model && !mainProvider?.models.some(m => m.id === form.default_model) &&
                <option value={form.default_model}>{form.default_model} (saved)</option>}
              {(mainProvider?.models ?? []).map((m) => (
                <option key={m.id} value={m.id}>{m.name || m.id}</option>
              ))}
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Specialist subagent provider</span>
            <select
              value={form.specialist_harness}
              onChange={(e) => setForm((f) => ({ ...f, specialist_harness: e.target.value, specialist_model: "" }))}
            >
              <option value="">Same as Main Agent</option>
              {form.specialist_harness && !specProvider && <option value={form.specialist_harness}>{form.specialist_harness} (saved)</option>}
              {installed.map((p) => (
                <option key={p.id} value={p.id}>{p.name}</option>
              ))}
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Specialist subagent model</span>
            <select
              value={form.specialist_model}
              onChange={(e) => setForm((f) => ({ ...f, specialist_model: e.target.value }))}
              disabled={!specProvider}
            >
              <option value="">Same / Provider default</option>
              {form.specialist_model && !specProvider?.models.some(m => m.id === form.specialist_model) &&
                <option value={form.specialist_model}>{form.specialist_model} (saved)</option>}
              {(specProvider?.models ?? []).map((m) => (
                <option key={m.id} value={m.id}>{m.name || m.id}</option>
              ))}
            </select>
          </label>
        </div>
      </div>

      <div className="comp-settings-group">
        <div className="comp-settings-title">Desktop, Presentations &amp; Safety</div>
        <div className="comp-settings-grid">
          <label className="comp-settings-field">
            <span className="small muted">Preferred desktop mode</span>
            <select
              value={form.default_mode}
              onChange={(e) => setForm((f) => ({ ...f, default_mode: e.target.value }))}
            >
              <option value="virtual">Virtual Desktop (:99)</option>
              <option value="host">My Screen (Host)</option>
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Default routine execution mode</span>
            <select
              value={form.default_routine_mode}
              onChange={(e) => setForm((f) => ({ ...f, default_routine_mode: e.target.value }))}
            >
              <option value="virtual">Virtual Desktop (:99)</option>
              <option value="host">My Screen (Host)</option>
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">External action confirmation</span>
            <select
              value={form.approval_mode}
              onChange={(e) => setForm((f) => ({ ...f, approval_mode: e.target.value }))}
            >
              <option value="confirm_sensitive">Confirm sensitive actions</option>
              <option value="confirm_all_external">Confirm every send / post / upload</option>
              <option value="autonomous">Autonomous (ask only if ambiguous)</option>
            </select>
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Default PowerPoint theme</span>
            <select
              value={form.default_pptx_theme}
              onChange={(e) => setForm((f) => ({ ...f, default_pptx_theme: e.target.value }))}
            >
              {PPTX_THEME_OPTIONS.map((t) => (
                <option key={t.value} value={t.value}>{t.label}</option>
              ))}
            </select>
          </label>
        </div>
      </div>

      <div className="comp-settings-group">
        <div className="comp-settings-title">Rigour, Self-Scheduling &amp; Limits</div>
        <div className="comp-settings-toggles">
          <div className="row between gap small">
            <div>
              <div className="small strong">Allow direct terminal (<span className="mono">use_terminal</span>)</div>
              <div className="small muted">Run CLI commands, package installs, and scripts directly instead of typing in GUI terminals (sensitive commands still ask confirmation)</div>
            </div>
            <Switch
              on={form.allow_terminal !== false}
              label="Allow direct terminal"
              testId="computer-allow-terminal-switch"
              onChange={(v) => setForm((f) => ({ ...f, allow_terminal: v }))}
            />
          </div>
          <div className="row between gap small">
            <div>
              <div className="small strong">Strict completion verification</div>
              <div className="small muted">Check action results, retry unfinished work and ask for help before marking a goal complete.</div>
            </div>
            <Switch
              on={form.strict_verification}
              label="Strict completion verification"
              onChange={(v) => setForm((f) => ({ ...f, strict_verification: v }))}
            />
          </div>
          <div className="row between gap small">
            <div>
              <div className="small strong">Allow agent self-scheduling</div>
              <div className="small muted">Let Computer schedule future follow-ups and recurring routines via `computer_schedule`</div>
            </div>
            <Switch
              on={form.allow_self_scheduling}
              label="Allow agent self-scheduling"
              onChange={(v) => setForm((f) => ({ ...f, allow_self_scheduling: v }))}
            />
          </div>
          <div className="row between gap small">
            <div>
              <div className="small strong">Desktop routine notifications</div>
              <div className="small muted">Alert via desktop notification when scheduled tasks finish or need input</div>
            </div>
            <Switch
              on={form.routine_notifications}
              label="Desktop routine notifications"
              onChange={(v) => setForm((f) => ({ ...f, routine_notifications: v }))}
            />
          </div>
        </div>
        <div className="comp-settings-grid">
          <label className="comp-settings-field">
            <span className="small muted">Max self-schedule hops (1–8)</span>
            <input
              type="number"
              min={1}
              max={8}
              className="mono"
              value={form.max_chain_depth}
              onChange={(e) => setForm((f) => ({ ...f, max_chain_depth: Number(e.target.value) || 4 }))}
            />
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Max specialists per run (1–6)</span>
            <input
              type="number"
              min={1}
              max={6}
              className="mono"
              value={form.max_specialists}
              onChange={(e) => setForm((f) => ({ ...f, max_specialists: Number(e.target.value) || 4 }))}
            />
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Turn timeout (secs, 60–1800)</span>
            <input
              type="number"
              min={60}
              max={1800}
              className="mono"
              value={form.timeout_secs}
              onChange={(e) => setForm((f) => ({ ...f, timeout_secs: Number(e.target.value) || 600 }))}
            />
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Stall watchdog (secs, 20–300)</span>
            <input
              type="number"
              min={20}
              max={300}
              className="mono"
              value={form.stall_secs}
              onChange={(e) => setForm((f) => ({ ...f, stall_secs: Number(e.target.value) || 75 }))}
            />
          </label>
        </div>
      </div>

      <div className="comp-settings-group">
        <div className="comp-settings-title">Local Voice &amp; Speech Latency</div>
        <div className="comp-settings-toggles">
          <div className="row between gap small">
            <div>
              <div className="small strong">Sending by voice</div>
              <div className="small muted">
                Default is tap-to-send. When enabled, sending requires push-to-talk, a read-back, and saying &ldquo;send it now&rdquo; within 15s.
              </div>
            </div>
            <Switch
              on={Boolean(form.voice_send_enabled)}
              label="Sending by voice"
              testId="voice-send-enabled-switch"
              onChange={(v) => setForm((f) => ({ ...f, voice_send_enabled: v }))}
            />
          </div>
          <div className="row between gap small">
            <div>
              <div className="small strong">Speak milestones while working</div>
              <div className="small muted">Narrate major checkpoints aloud during background jobs (rate-limited; off by default).</div>
            </div>
            <Switch
              on={Boolean(form.voice_milestone_narration)}
              label="Speak milestones while working"
              testId="voice-milestone-narration-switch"
              onChange={(v) => setForm((f) => ({ ...f, voice_milestone_narration: v }))}
            />
          </div>
          <div className="row between gap small">
            <div>
              <div className="small strong">Cloud provider voice fallback</div>
              <div className="small muted">Fall back to configured provider STT/TTS only when local speech engines cannot run.</div>
            </div>
            <Switch
              on={form.voice_cloud_fallback !== false}
              label="Cloud provider voice fallback"
              testId="voice-cloud-fallback-switch"
              onChange={(v) => setForm((f) => ({ ...f, voice_cloud_fallback: v }))}
            />
          </div>
        </div>
        <div className="comp-settings-grid">
          <label className="comp-settings-field">
            <span className="small muted">VAD silence endpoint (ms, 180–1500)</span>
            <input
              type="number"
              min={180}
              max={1500}
              className="mono"
              value={form.voice_endpoint_ms ?? 320}
              onChange={(e) =>
                setForm((f) => ({ ...f, voice_endpoint_ms: Number(e.target.value) || 320 }))
              }
            />
          </label>
          <label className="comp-settings-field">
            <span className="small muted">Optional wake word (hands-free)</span>
            <input
              type="text"
              className="mono"
              placeholder="e.g. hey taskmaster (blank = off)"
              value={form.voice_wake_word ?? ""}
              onChange={(e) => setForm((f) => ({ ...f, voice_wake_word: e.target.value }))}
              data-testid="voice-wake-word-input"
            />
          </label>
          <div className="comp-settings-field">
            <span className="small muted">Local speech engines</span>
            <div className="small mono" data-testid="voice-engine-summary">
              {voiceInfo
                ? `STT: ${voiceInfo.stt_engine ?? "none"}${voiceInfo.stt_model ? ` (${voiceInfo.stt_model})` : ""} · TTS: ${voiceInfo.tts_engine ?? "none"} · VAD: ${voiceInfo.vad_engine ?? "energy"}${voiceInfo.cuda ? " · CUDA" : ""}`
                : voice.error ? <Problem error="Speech engine status unavailable." onRetry={() => void voice.refetch()} />
                : "Checking local engines…"}
            </div>
          </div>
        </div>
        {voiceInfo?.latency && (
          <div className="voice-latency-grid small mono" data-testid="voice-latency-summary">
            <span>Turns: {voiceInfo.latency.count}</span>
            <span>p50 total: {voiceInfo.latency.p50_total_ms} ms</span>
            <span>p50 STT: {voiceInfo.latency.p50_stt_ms} ms</span>
            <span>p50 TTS: {voiceInfo.latency.p50_tts_ms} ms</span>
            <span>p50 ground: {voiceInfo.latency.p50_grounding_ms} ms</span>
          </div>
        )}
      </div>

      <div className="comp-settings-group">
        <div className="comp-settings-title">Meetings &amp; Virtual Browser</div>
        <div className="comp-settings-rows">
          <div className="row between gap small">
            <div>
              <div className="small strong">Meeting links (Jitsi vs. Google Meet)</div>
              <div className="small muted">
                Jitsi (<span className="mono">meet.ffmuc.net</span>) is most preferred — free and requires zero login.
                For private Google Meet calls, sign into Virtual Chrome once on your screen.
              </div>
            </div>
            <button
              type="button"
              className="ghost small"
              disabled={openingLogin}
              onClick={() => void openVirtualLogin()}
              data-testid="settings-virtual-chrome-signin-btn"
            >
              <ExternalLink size={12} /> {openingLogin ? "Opening…" : "Virtual Chrome Sign-In"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
