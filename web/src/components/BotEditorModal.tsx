import { useEffect, useMemo, useState, type FormEvent } from "react";
import { RotateCcw, Save, Trash2, X } from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
  type BotColors,
  type ColorThemePreset,
} from "../api";
import { toast } from "../overlay";
import { refreshProvider, useProviders } from "../query";
import { BotAvatar } from "./BotAvatar";
import type { BotModel3D } from "./BotScene3D";

const ALL_CAPABILITY_IDS = [
  "computer",
  "browser",
  "meet",
  "docs",
  "memory",
  "routines",
  "web",
  "code",
  "team",
];

const DEFAULT_COLORS: BotColors = {
  primary: "#F4F4F6",
  secondary: "#18181E",
  accent: "#FFFFFF",
  eyes: "#111116",
  bg: "transparent",
  finish: "glossy",
};

const DEFAULT_AVATARS: AvatarPreset[] = [
  { id: "meet-bot", model_3d: "milo", label: "Hexagon", path: "/bots/meet-bot.png", style: "Rounded hexagon" },
  { id: "spark-bot", model_3d: "lumi", label: "Pebble", path: "/bots/spark-bot.png", style: "Smooth sphere" },
  { id: "studio-bot", model_3d: "pip", label: "Cushion", path: "/bots/studio-bot.png", style: "Tilted squircle" },
  { id: "scout-bot", model_3d: "nova", label: "Star", path: "/bots/scout-bot.png", style: "4-point star" },
  { id: "routine-bot", model_3d: "bolt", label: "Drop", path: "/bots/routine-bot.png", style: "Sculpted droplet" },
  { id: "coder-bot", model_3d: "hex", label: "Clover", path: "/bots/coder-bot.png", style: "4-lobe clover" },
  { id: "ops-bot", model_3d: "rex", label: "Delta", path: "/bots/ops-bot.png", style: "Rounded triangle" },
  { id: "dots-orb", model_3d: "orb", label: "Cloud", path: "/bots/spark-bot.png", style: "Soft cloud" },
];

const FALLBACK_COLOR_PRESETS: ColorThemePreset[] = [
  { id: "white", label: "Pure White", colors: { primary: "#F4F4F6", secondary: "#18181E", accent: "#FFFFFF", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "bronze", label: "Warm Bronze", colors: { primary: "#9A6338", secondary: "#2B1A0D", accent: "#C48A5A", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "crimson", label: "Crimson", colors: { primary: "#EF2E48", secondary: "#3B0E16", accent: "#FDA4AF", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "tangerine", label: "Tangerine", colors: { primary: "#F25C19", secondary: "#3B1808", accent: "#FB923C", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "amber", label: "Amber", colors: { primary: "#F59B0B", secondary: "#3A2404", accent: "#FCD34D", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "gold", label: "Sun Gold", colors: { primary: "#F7CE00", secondary: "#3D3204", accent: "#FEF08A", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "emerald", label: "Emerald", colors: { primary: "#1CC86E", secondary: "#0D3520", accent: "#6EE7B7", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "teal", label: "Lagoon Teal", colors: { primary: "#12B59A", secondary: "#0B332C", accent: "#5EEAD4", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "blue", label: "Electric Blue", colors: { primary: "#1A84FF", secondary: "#0F2744", accent: "#60A5FA", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "violet", label: "Vivid Violet", colors: { primary: "#9364FF", secondary: "#241744", accent: "#C4B5FD", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "pink", label: "Neon Pink", colors: { primary: "#FF2E88", secondary: "#3D0C24", accent: "#F9A8D4", eyes: "#111116", bg: "transparent", finish: "glossy" } },
  { id: "slate", label: "Titanium", colors: { primary: "#7E808A", secondary: "#1E1E24", accent: "#CBD5E1", eyes: "#111116", bg: "transparent", finish: "metallic" } },
];

export function BotEditorModal({
  open,
  bot,
  avatars,
  colorPresets = [],
  onClose,
  onSaved,
  onDeleted,
}: {
  open: boolean;
  bot: Bot | null;
  avatars: AvatarPreset[];
  colorPresets?: ColorThemePreset[];
  capabilities?: BotCapabilityMeta[];
  onClose: () => void;
  onSaved: (bot: Bot) => void;
  onDeleted?: (id: string) => void;
}) {
  const providers = useProviders();
  const installedProviders = useMemo(
    () => (providers.data ?? []).filter((p) => p.installed),
    [providers.data],
  );

  const presetList = useMemo(() => {
    const raw = avatars.length > 0 ? avatars : DEFAULT_AVATARS;
    if (bot?.id === "taskmaster-pa") return raw;
    return raw.filter((p) => p.model_3d !== "chad");
  }, [avatars, bot?.id]);

  const paletteList = colorPresets.length >= 12 ? colorPresets : FALLBACK_COLOR_PRESETS;

  const [name, setName] = useState("");
  const [avatar, setAvatar] = useState("/bots/meet-bot.png");
  const [model3d, setModel3d] = useState("milo");
  const [colors, setColors] = useState<BotColors>(DEFAULT_COLORS);
  const [instructions, setInstructions] = useState("");
  const [harness, setHarness] = useState("");
  const [model, setModel] = useState("");
  const [voice, setVoice] = useState("");
  const [autoSpeak, setAutoSpeak] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    if (bot) {
      setName(bot.name);
      setAvatar(bot.avatar || "/bots/meet-bot.png");
      setModel3d(bot.model_3d || (bot.id === "taskmaster-pa" ? "chad" : "milo"));
      setColors(bot.colors ? { ...bot.colors, bg: "transparent" } : DEFAULT_COLORS);
      setInstructions(bot.instructions || "");
      setHarness(bot.harness || "");
      setModel(bot.model || "");
      setVoice(bot.voice || "");
      setAutoSpeak(Boolean(bot.auto_speak));
    } else {
      setName("");
      setAvatar("/bots/meet-bot.png");
      setModel3d("milo");
      setColors(DEFAULT_COLORS);
      setInstructions("");
      setHarness("");
      setModel("");
      setVoice("");
      setAutoSpeak(false);
    }
  }, [open, bot]);

  const activeProvider = useMemo(
    () => installedProviders.find((p) => p.id === harness),
    [installedProviders, harness],
  );

  useEffect(() => {
    if (open && harness) {
      void refreshProvider(harness).catch(() => undefined);
    }
  }, [open, harness]);

  if (!open) return null;

  const pickPreset = (preset: AvatarPreset) => {
    setAvatar(preset.path);
    setModel3d(preset.model_3d || "milo");
  };

  const applyColor = (preset: ColorThemePreset) => {
    setColors({ ...preset.colors, bg: "transparent" });
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) {
      toast("Bot name is required");
      return;
    }
    setSaving(true);
    try {
      const payload = {
        name: name.trim(),
        tagline: "",
        description: "",
        avatar: avatar.trim(),
        model_3d: model3d,
        colors: { ...colors, bg: "transparent" },
        greeting: "How can I help?",
        instructions: instructions.trim(),
        harness,
        model: harness ? model : "",
        desktop_mode: "",
        pinned: true,
        capabilities: ALL_CAPABILITY_IDS,
        skills: [],
        custom_mcps: ["*"],
        voice,
        auto_speak: autoSpeak,
        starters: [],
      };
      const res = bot ? await api.updateBot(bot.id, payload) : await api.saveBot(payload);
      toast(bot ? `Updated ${res.bot.name}` : `Created ${res.bot.name}`);
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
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
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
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
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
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
        className="bot-modal bot-modal-minimal"
        role="dialog"
        aria-modal="true"
        aria-label={bot ? `Customize ${bot.name}` : "Create Bot"}
        data-testid="bot-editor-modal"
      >
        <div className="bot-modal-head">
          <span className="small muted strong">{bot ? "Customize Bot" : "New Bot"}</span>
          <button type="button" className="icon" onClick={onClose} aria-label="Close">
            <X size={16} />
          </button>
        </div>

        <form className="bot-modal-body bot-creator-flow" onSubmit={(e) => void handleSubmit(e)}>
          {/* Hero Live Cursor-Reactive Preview */}
          <div className="bot-creator-stage">
            <BotAvatar
              avatar={avatar}
              model3d={model3d as BotModel3D}
              colors={{ ...colors, bg: "transparent" }}
              name={name || "Bot preview"}
              size={116}
              isMainPa={model3d === "chad"}
            />
          </div>

          {/* Centered Name Input */}
          <div className="bot-creator-name-wrap">
            <input
              type="text"
              className="bot-creator-name-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="Name your Bot"
              maxLength={60}
              required
              autoFocus
              aria-label="Name your Bot"
              data-testid="bot-name-input"
            />
          </div>

          {/* Shape Picker Grid */}
          <div className="bot-shape-grid" role="radiogroup" aria-label="Bot icon shape">
            {presetList.map((preset) => {
              const active = model3d === preset.model_3d;
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  aria-label={preset.label}
                  title={preset.label}
                  className={`bot-shape-tile ${active ? "is-picked" : ""}`}
                  onClick={() => pickPreset(preset)}
                >
                  <BotAvatar
                    avatar={preset.path}
                    model3d={preset.model_3d as BotModel3D}
                    colors={{ ...colors, bg: "transparent" }}
                    name={preset.label}
                    size={48}
                    interactive={false}
                    isMainPa={preset.model_3d === "chad"}
                  />
                </button>
              );
            })}
          </div>

          {/* 12 Clean Color Iteration Dots */}
          <div className="bot-color-dots" role="radiogroup" aria-label="Bot color">
            {paletteList.map((preset) => {
              const active = colors.primary.toLowerCase() === preset.colors.primary.toLowerCase();
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  aria-label={preset.label}
                  title={preset.label}
                  className={`bot-color-dot ${active ? "is-picked" : ""}`}
                  onClick={() => applyColor(preset)}
                >
                  <span style={{ background: preset.colors.primary }} />
                </button>
              );
            })}
          </div>

          {/* Collapsible Optional Instructions, Finish & Model Override */}
          <details className="bot-creator-advanced">
            <summary className="small muted">Instructions, finish &amp; model (optional)</summary>
            <div className="bot-creator-advanced-body">
              <div className="bot-form-grid">
                <label className="bot-field">
                  <span className="small muted">Material finish</span>
                  <select
                    value={colors.finish || "glossy"}
                    onChange={(e) => setColors((c) => ({ ...c, finish: e.target.value }))}
                  >
                    <option value="glossy">Glossy ceramic</option>
                    <option value="metallic">Anodized metallic</option>
                    <option value="marble">Matte stone</option>
                    <option value="clay">Soft matte</option>
                  </select>
                </label>
                <label className="bot-field">
                  <span className="small muted">Custom primary color</span>
                  <input
                    type="color"
                    value={colors.primary}
                    onChange={(e) => setColors((c) => ({ ...c, primary: e.target.value }))}
                    data-testid="bot-color-primary"
                  />
                </label>
              </div>

              <div className="bot-form-grid">
                <label className="bot-field">
                  <span className="small muted">Provider override</span>
                  <select
                    value={harness}
                    onChange={(e) => {
                      setHarness(e.target.value);
                      setModel("");
                    }}
                  >
                    <option value="">Use default</option>
                    {installedProviders.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="bot-field">
                  <span className="small muted">Model override</span>
                  <select
                    value={model}
                    disabled={!harness}
                    onChange={(e) => setModel(e.target.value)}
                  >
                    <option value="">Provider default</option>
                    {(activeProvider?.models ?? []).map((m) => (
                      <option key={m.id} value={m.id}>
                        {m.name || m.id}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <label className="bot-field">
                <span className="small muted">Custom instructions</span>
                <textarea
                  rows={3}
                  value={instructions}
                  onChange={(e) => setInstructions(e.target.value)}
                  placeholder="Optional tone, preferences, or standing instructions…"
                  data-testid="bot-instructions-input"
                />
              </label>

              <div className="bot-form-grid">
                <label className="bot-field">
                  <span className="small muted">Voice preset</span>
                  <select value={voice} onChange={(e) => setVoice(e.target.value)}>
                    <option value="">Default browser voice</option>
                    <option value="alloy">Alloy</option>
                    <option value="nova">Nova</option>
                    <option value="echo">Echo</option>
                    <option value="onyx">Onyx</option>
                  </select>
                </label>
                <label className="bot-field" style={{ justifyContent: "flex-end" }}>
                  <span className="row gap small" style={{ cursor: "pointer", paddingBottom: 6 }}>
                    <input
                      type="checkbox"
                      checked={autoSpeak}
                      onChange={(e) => setAutoSpeak(e.target.checked)}
                    />
                    <span>Auto-speak replies</span>
                  </span>
                </label>
              </div>
            </div>
          </details>

          <div className="bot-modal-foot">
            <div className="row gap">
              {bot?.builtin && (
                <button
                  type="button"
                  className="ghost small"
                  disabled={saving}
                  onClick={() => void handleReset()}
                >
                  <RotateCcw size={12} /> Reset
                </button>
              )}
              {bot && !bot.builtin && (
                <button
                  type="button"
                  className="ghost small danger"
                  disabled={saving}
                  onClick={() => void handleDelete()}
                >
                  <Trash2 size={12} /> Delete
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
                disabled={saving || !name.trim()}
                data-testid="bot-save-btn"
              >
                <Save size={12} /> {saving ? "Saving…" : bot ? "Save" : "Create Bot"}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
