import { useEffect, useMemo, useState, type FormEvent } from "react";
import { RotateCcw, Save, Trash2, X } from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
  type BotColors,
  type ColorThemePreset,
  type Skill,
  type UserMcpServer,
} from "../api";
import { toast } from "../overlay";
import { refreshProvider, useProviders } from "../query";
import { BotAvatar } from "./BotAvatar";

const DEFAULT_COLORS: BotColors = {
  primary: "#F9A8D4",
  secondary: "#FDE68A",
  accent: "#FACC15",
  eyes: "#FFFBEB",
  bg: "#161016",
  finish: "glossy",
};

const DEFAULT_AVATARS: AvatarPreset[] = [
  { id: "chad-pa", model_3d: "chad", label: "Taskmaster Bust", path: "/icon.png", style: "3D hero bust" },
  { id: "meet-bot", model_3d: "milo", label: "Milo", path: "/bots/meet-bot.png", style: "Headphones" },
  { id: "studio-bot", model_3d: "pip", label: "Pip", path: "/bots/studio-bot.png", style: "Stylus & slides" },
  { id: "routine-bot", model_3d: "bolt", label: "Bolt", path: "/bots/routine-bot.png", style: "Clock & spark" },
  { id: "scout-bot", model_3d: "nova", label: "Nova", path: "/bots/scout-bot.png", style: "Goggles" },
  { id: "coder-bot", model_3d: "hex", label: "Hex", path: "/bots/coder-bot.png", style: "Glasses" },
  { id: "ops-bot", model_3d: "rex", label: "Rex", path: "/bots/ops-bot.png", style: "Cursor" },
  { id: "spark-bot", model_3d: "lumi", label: "Lumi", path: "/bots/spark-bot.png", style: "Star halo" },
  { id: "dots-orb", model_3d: "orb", label: "Dots Orb", path: "/bots/spark-bot.png", style: "Voice orb" },
];

const FALLBACK_COLOR_PRESETS: ColorThemePreset[] = [
  { id: "chad-marble", label: "Marble & Gold", colors: { primary: "#E5E7EB", secondary: "#C4B5A0", accent: "#F59E0B", eyes: "#FFFFFF", bg: "#0A0A0D", finish: "marble" } },
  { id: "chad-obsidian", label: "Obsidian Gold", colors: { primary: "#27272A", secondary: "#18181B", accent: "#FACC15", eyes: "#67E8F9", bg: "#09090C", finish: "metallic" } },
  { id: "teal-mint", label: "Teal Mint", colors: { primary: "#2A9D8F", secondary: "#F1E3D3", accent: "#7AE582", eyes: "#A5F3FC", bg: "#0F1517", finish: "clay" } },
  { id: "coral-amber", label: "Coral Studio", colors: { primary: "#F27A66", secondary: "#F6B96D", accent: "#9D4E7B", eyes: "#FDE68A", bg: "#151014", finish: "clay" } },
  { id: "electric-sky", label: "Electric Sky", colors: { primary: "#60C5F1", secondary: "#7C3AED", accent: "#38BDF8", eyes: "#67E8F9", bg: "#0E121B", finish: "glossy" } },
  { id: "orb-cyan", label: "Orb Cyan", colors: { primary: "#38BDF8", secondary: "#818CF8", accent: "#22D3EE", eyes: "#F0F9FF", bg: "#090D16", finish: "glossy" } },
  { id: "rose-spark", label: "Rose Gold", colors: { primary: "#F9A8D4", secondary: "#FDE68A", accent: "#FACC15", eyes: "#FFFBEB", bg: "#161016", finish: "glossy" } },
];

export function BotEditorModal({
  open,
  bot,
  avatars,
  colorPresets = [],
  capabilities,
  onClose,
  onSaved,
  onDeleted,
}: {
  open: boolean;
  bot: Bot | null;
  avatars: AvatarPreset[];
  colorPresets?: ColorThemePreset[];
  capabilities: BotCapabilityMeta[];
  onClose: () => void;
  onSaved: (bot: Bot) => void;
  onDeleted?: (id: string) => void;
}) {
  const providers = useProviders();
  const installedProviders = useMemo(
    () => (providers.data ?? []).filter((p) => p.installed),
    [providers.data],
  );

  const presetList = avatars.length > 0 ? avatars : DEFAULT_AVATARS;
  const paletteList = colorPresets.length > 0 ? colorPresets : FALLBACK_COLOR_PRESETS;

  const [name, setName] = useState("");
  const [tagline, setTagline] = useState("");
  const [description, setDescription] = useState("");
  const [avatar, setAvatar] = useState("/bots/spark-bot.png");
  const [model3d, setModel3d] = useState("lumi");
  const [colors, setColors] = useState<BotColors>(DEFAULT_COLORS);
  const [greeting, setGreeting] = useState("How can I help?");
  const [instructions, setInstructions] = useState("");
  const [harness, setHarness] = useState("");
  const [model, setModel] = useState("");
  const [desktopMode, setDesktopMode] = useState("");
  const [pinned, setPinned] = useState(true);
  const [caps, setCaps] = useState<string[]>(["web", "memory", "docs"]);
  const [skills, setSkills] = useState<string[]>([]);
  const [customMcps, setCustomMcps] = useState<string[]>([]);
  const [voice, setVoice] = useState("");
  const [autoSpeak, setAutoSpeak] = useState(false);
  const [availableSkills, setAvailableSkills] = useState<Skill[]>([]);
  const [availableMcps, setAvailableMcps] = useState<UserMcpServer[]>([]);
  const [startersText, setStartersText] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    api.skills().then(setAvailableSkills).catch(() => {});
    api.mcpServers().then(setAvailableMcps).catch(() => {});
    if (bot) {
      setName(bot.name);
      setTagline(bot.tagline);
      setDescription(bot.description);
      setAvatar(bot.avatar || "/bots/spark-bot.png");
      setModel3d(bot.model_3d || (bot.id === "taskmaster-pa" ? "chad" : "lumi"));
      setColors(bot.colors ?? DEFAULT_COLORS);
      setGreeting(bot.greeting || "How can I help?");
      setInstructions(bot.instructions || "");
      setHarness(bot.harness || "");
      setModel(bot.model || "");
      setDesktopMode(bot.desktop_mode || "");
      setPinned(bot.pinned);
      setCaps(bot.capabilities ?? []);
      setSkills(bot.skills ?? []);
      setCustomMcps(bot.custom_mcps ?? []);
      setVoice(bot.voice ?? "");
      setAutoSpeak(Boolean(bot.auto_speak));
      setStartersText((bot.starters ?? []).join("\n"));
    } else {
      const lumi = presetList.find((p) => p.model_3d === "lumi");
      setName("");
      setTagline("");
      setDescription("");
      setAvatar(lumi?.path || "/bots/spark-bot.png");
      setModel3d("lumi");
      setColors(lumi?.default_colors ?? DEFAULT_COLORS);
      setGreeting("How can I help?");
      setInstructions("");
      setHarness("");
      setModel("");
      setDesktopMode("");
      setPinned(true);
      setCaps(["web", "memory", "docs", "computer"]);
      setSkills([]);
      setCustomMcps([]);
      setVoice("");
      setAutoSpeak(false);
      setStartersText("");
    }
  }, [open, bot]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  useEffect(() => {
    if (!open || !bot?.harness || !bot.model) return;
    void refreshProvider(bot.harness).catch(() => undefined);
  }, [open, bot?.id, bot?.harness, bot?.model]);

  useEffect(() => {
    if (!harness || !model) return;
    const provider = installedProviders.find((item) => item.id === harness);
    if (!provider || provider.models.length === 0) return;
    if (!provider.models.some((item) => item.id === model)) setModel("");
  }, [installedProviders, harness, model]);

  if (!open) return null;

  const selectedProviderObj = installedProviders.find((p) => p.id === harness) ?? null;

  const toggleCap = (id: string) => {
    setCaps((prev) => (prev.includes(id) ? prev.filter((c) => c !== id) : [...prev, id]));
  };

  const pickModelPreset = (preset: AvatarPreset) => {
    const m = preset.model_3d || "lumi";
    setModel3d(m);
    setAvatar(preset.path);
  };

  const setChannel = (key: keyof BotColors, value: string) => {
    setColors((prev) => ({ ...prev, [key]: value }));
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) {
      toast("Bot name required");
      return;
    }
    setSaving(true);
    try {
      const starters = startersText
        .split("\n")
        .map((s) => s.trim())
        .filter(Boolean);
      const payload = {
        name: name.trim(),
        tagline: tagline.trim(),
        description: description.trim(),
        avatar: avatar.trim(),
        model_3d: model3d,
        colors,
        greeting: greeting.trim(),
        instructions: instructions.trim(),
        harness,
        model: harness ? model : "",
        desktop_mode: desktopMode,
        pinned,
        capabilities: caps,
        skills,
        custom_mcps: customMcps,
        voice,
        auto_speak: autoSpeak,
        starters,
      };
      const res = bot ? await api.updateBot(bot.id, payload) : await api.saveBot(payload);
      toast(bot ? `Updated ${res.bot.name}` : `Created ${res.bot.name}`);
      onSaved(res.bot);
      onClose();
    } catch (err) {
      toast("Could not save bot", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleReset = async () => {
    if (!bot?.builtin) return;
    setSaving(true);
    try {
      const res = await api.resetBot(bot.id);
      toast(`Restored ${res.bot.name} defaults`);
      onSaved(res.bot);
      onClose();
    } catch (err) {
      toast("Could not reset bot", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (!bot || bot.builtin) return;
    setSaving(true);
    try {
      await api.deleteBot(bot.id);
      toast(`Deleted ${bot.name}`);
      onDeleted?.(bot.id);
      onClose();
    } catch (err) {
      toast("Could not delete bot", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      className="bot-modal-backdrop"
      role="presentation"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className="bot-modal"
        role="dialog"
        aria-modal="true"
        aria-label={bot ? `Edit ${bot.name}` : "Create custom bot"}
        data-testid="bot-editor-modal"
      >
        <div className="bot-modal-head">
          <div className="row gap">
            <div
              className="bot-stage-aura"
              style={{ "--bot-glow": colors.primary } as React.CSSProperties}
            >
              <BotAvatar
                avatar={avatar}
                model3d={model3d}
                colors={{ ...colors, bg: "transparent" }}
                name={name || "New Bot"}
                size={68}
                isMainPa={bot?.id === "taskmaster-pa" || model3d === "chad"}
              />
            </div>
            <div>
              <div className="strong">{bot ? `Configure ${bot.name}` : "Create a Custom 3D Bot"}</div>
              <div className="small muted">
                Move cursor to preview 3D tracking · click mascot to poke
              </div>
            </div>
          </div>
          <button type="button" className="icon" onClick={onClose} aria-label="Close">
            <X size={16} />
          </button>
        </div>

        <form className="bot-modal-body" onSubmit={(e) => void submit(e)}>
          <div className="bot-field">
            <span className="small strong">1. Pick 3D Character Model</span>
            <div className="bot-avatar-picker" role="radiogroup" aria-label="3D bot character models">
              {presetList.map((preset) => {
                const m = preset.model_3d || "lumi";
                const active = model3d === m;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className={`bot-avatar-opt ${active ? "is-picked" : ""}`}
                    onClick={() => pickModelPreset(preset)}
                    title={`${preset.label} · ${preset.style}`}
                    aria-checked={active}
                    role="radio"
                  >
                    <BotAvatar
                      avatar={preset.path}
                      model3d={m}
                      colors={active ? colors : preset.default_colors}
                      name={preset.label}
                      size={48}
                      isMainPa={m === "chad"}
                    />
                    <span className="bot-avatar-opt-lbl clip">{preset.label.split(" ")[0]}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="bot-field">
            <div className="row between gap">
              <span className="small strong">2. Customize 3D Colors &amp; Material Finish</span>
              <select
                value={colors.finish}
                onChange={(e) => setChannel("finish", e.target.value)}
                aria-label="Material finish"
                style={{ maxWidth: 160 }}
              >
                <option value="clay">Matte Clay</option>
                <option value="glossy">Glossy Toy</option>
                <option value="metallic">Anodized Metal</option>
                <option value="marble">Sculpted Marble</option>
              </select>
            </div>

            <div className="bot-palette-strip" aria-label="Color presets">
              {paletteList.map((p) => (
                <button
                  key={p.id}
                  type="button"
                  className="bot-swatch-pill"
                  onClick={() => setColors(p.colors)}
                  title={p.label}
                >
                  <span className="bot-swatch-dots" aria-hidden>
                    <i style={{ background: p.colors.primary }} />
                    <i style={{ background: p.colors.secondary }} />
                    <i style={{ background: p.colors.accent }} />
                  </span>
                  <span>{p.label}</span>
                </button>
              ))}
            </div>

            <div className="bot-color-pickers">
              {(
                [
                  ["primary", "Body"],
                  ["secondary", "Trim"],
                  ["accent", "Accent"],
                  ["eyes", "Eyes Glow"],
                  ["bg", "Backdrop"],
                ] as const
              ).map(([channel, label]) => (
                <label key={channel} className="bot-color-cell">
                  <input
                    type="color"
                    value={colors[channel]}
                    onChange={(e) => setChannel(channel, e.target.value.toUpperCase())}
                    aria-label={`${label} color`}
                    data-testid={`bot-color-${channel}`}
                  />
                  <span className="small">{label}</span>
                </label>
              ))}
            </div>
          </div>

          <div className="bot-form-grid">
            <label className="bot-field">
              <span className="small strong">Bot Name</span>
              <input
                type="text"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="e.g. Executive Ops Bot"
                required
                data-testid="bot-name-input"
              />
            </label>
            <label className="bot-field">
              <span className="small strong">Tagline</span>
              <input
                type="text"
                value={tagline}
                onChange={(e) => setTagline(e.target.value)}
                placeholder="e.g. Weekly deck maker & inbox triage"
                data-testid="bot-tagline-input"
              />
            </label>
          </div>

          <label className="bot-field">
            <span className="small strong">Description</span>
            <input
              type="text"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder="What this bot is built for..."
            />
          </label>

          <div className="bot-form-grid">
            <label className="bot-field">
              <span className="small strong">Preferred AI Provider</span>
              <select
                value={harness}
                onChange={(e) => {
                  setHarness(e.target.value);
                  setModel("");
                }}
              >
                <option value="">Auto (use active chat model)</option>
                {installedProviders.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="bot-field">
              <span className="small strong">Preferred Model</span>
              <select
                value={model}
                onChange={(e) => setModel(e.target.value)}
                disabled={!harness || !selectedProviderObj?.models.length}
              >
                <option value="">Provider default</option>
                {selectedProviderObj?.models.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name || m.id}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="bot-form-grid">
            <label className="bot-field">
              <span className="small strong">Desktop Preference</span>
              <select value={desktopMode} onChange={(e) => setDesktopMode(e.target.value)}>
                <option value="">Follow current Computer mode</option>
                <option value="virtual">Prefer isolated Virtual Computer</option>
                <option value="host">Prefer My Screen (Host)</option>
              </select>
            </label>
            <label className="bot-field">
              <span className="small strong">Empty Chat Greeting</span>
              <input
                type="text"
                value={greeting}
                onChange={(e) => setGreeting(e.target.value)}
                placeholder="How can I help?"
              />
            </label>
          </div>

          <div className="bot-field">
            <span className="small strong">Backend Powers Enabled</span>
            <div className="bot-cap-grid">
              {capabilities.map((cap) => {
                const checked = caps.includes(cap.id);
                return (
                  <label key={cap.id} className={`bot-cap-item ${checked ? "is-on" : ""}`}>
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => toggleCap(cap.id)}
                    />
                    <span>
                      <span className="small strong">{cap.label}</span>
                      <span className="bot-cap-desc small muted">{cap.desc}</span>
                    </span>
                  </label>
                );
              })}
            </div>
          </div>

          <div className="bot-form-grid">
            <label className="bot-field">
              <span className="small strong">Voice Persona</span>
              <select
                value={voice}
                onChange={(e) => setVoice(e.target.value)}
                aria-label="Voice Persona"
              >
                <option value="">Default (Alloy / System)</option>
                <option value="alloy">Alloy (Balanced)</option>
                <option value="nova">Nova (Bright)</option>
                <option value="shimmer">Shimmer (Warm)</option>
                <option value="onyx">Onyx (Deep)</option>
                <option value="echo">Echo (Crisp)</option>
                <option value="fable">Fable (Expressive)</option>
              </select>
            </label>
            <div className="bot-field" style={{ justifyContent: "flex-end" }}>
              <label className="row gap small" style={{ cursor: "pointer", padding: "8px 0" }}>
                <input
                  type="checkbox"
                  checked={autoSpeak}
                  onChange={(e) => setAutoSpeak(e.target.checked)}
                />
                <span className="small">Auto-speak replies (Voice Mode)</span>
              </label>
            </div>
          </div>

          {availableSkills.length > 0 && (
            <div className="bot-field">
              <span className="small strong">Pinned Skills</span>
              <div className="row gap wrap">
                {availableSkills.map((sk) => {
                  const on = skills.includes(sk.name);
                  return (
                    <button
                      key={sk.name}
                      type="button"
                      className={`comp-pill-toggle small ${on ? "is-on" : ""}`}
                      onClick={() =>
                        setSkills((prev) =>
                          prev.includes(sk.name) ? prev.filter((x) => x !== sk.name) : [...prev, sk.name],
                        )
                      }
                      title={sk.description}
                    >
                      ${sk.name}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {availableMcps.length > 0 && (
            <div className="bot-field">
              <span className="small strong">Custom MCP Servers</span>
              <div className="row gap wrap">
                {availableMcps.map((srv) => {
                  const on = customMcps.includes(srv.name);
                  return (
                    <button
                      key={srv.name}
                      type="button"
                      className={`comp-pill-toggle small ${on ? "is-on" : ""}`}
                      onClick={() =>
                        setCustomMcps((prev) =>
                          prev.includes(srv.name)
                            ? prev.filter((x) => x !== srv.name)
                            : [...prev, srv.name],
                        )
                      }
                      title={srv.command}
                    >
                      {srv.name}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          <label className="bot-field">
            <span className="small strong">System Persona &amp; Custom Instructions</span>
            <textarea
              rows={4}
              value={instructions}
              onChange={(e) => setInstructions(e.target.value)}
              placeholder="How this bot should behave, think, respond, and which tools it should prioritize..."
              data-testid="bot-instructions-input"
            />
          </label>

          <label className="bot-field">
            <span className="small strong">Starter Prompts (one per line)</span>
            <textarea
              rows={3}
              value={startersText}
              onChange={(e) => setStartersText(e.target.value)}
              placeholder="Prepare my weekly deck&#10;Join free Jitsi room silently"
            />
          </label>

          <label className="row gap small" style={{ cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={pinned}
              onChange={(e) => setPinned(e.target.checked)}
            />
            <span className="small">Pin in quick Bot Switcher bar</span>
          </label>

          <div className="bot-modal-foot">
            <div className="row gap">
              {bot?.builtin && (
                <button
                  type="button"
                  className="ghost small"
                  disabled={saving}
                  onClick={() => void handleReset()}
                >
                  <RotateCcw size={12} /> Reset defaults
                </button>
              )}
              {bot && !bot.builtin && (
                <button
                  type="button"
                  className="ghost small"
                  disabled={saving}
                  onClick={() => void handleDelete()}
                  data-testid="bot-delete-btn"
                >
                  <Trash2 size={12} /> Delete bot
                </button>
              )}
            </div>
            <div className="row gap">
              <button type="button" className="ghost small" onClick={onClose}>
                Cancel
              </button>
              <button
                type="submit"
                className="primary small"
                disabled={saving}
                data-testid="bot-save-btn"
              >
                <Save size={12} /> {saving ? "Saving…" : bot ? "Save changes" : "Create bot"}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
