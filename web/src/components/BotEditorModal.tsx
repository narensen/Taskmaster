import { useEffect, useMemo, useState, type FormEvent } from "react";
import { RotateCcw, Save, Trash2, X } from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
} from "../api";
import { toast } from "../overlay";
import { useProviders } from "../query";
import { BotAvatar } from "./BotAvatar";

const DEFAULT_AVATARS: AvatarPreset[] = [
  { id: "chad-pa", label: "Taskmaster (Chad)", path: "/icon.png", style: "Hero PA bust" },
  { id: "spark-bot", label: "Lumi", path: "/bots/spark-bot.png", style: "Star & gold" },
  { id: "meet-bot", label: "Milo", path: "/bots/meet-bot.png", style: "Headphones" },
  { id: "studio-bot", label: "Pip", path: "/bots/studio-bot.png", style: "Stylus & slides" },
  { id: "routine-bot", label: "Bolt", path: "/bots/routine-bot.png", style: "Clock & spark" },
  { id: "scout-bot", label: "Nova", path: "/bots/scout-bot.png", style: "Compass" },
  { id: "coder-bot", label: "Hex", path: "/bots/coder-bot.png", style: "Glasses" },
  { id: "ops-bot", label: "Rex", path: "/bots/ops-bot.png", style: "Desktop cursor" },
];

export function BotEditorModal({
  open,
  bot,
  avatars,
  capabilities,
  onClose,
  onSaved,
  onDeleted,
}: {
  open: boolean;
  bot: Bot | null;
  avatars: AvatarPreset[];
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

  const [name, setName] = useState("");
  const [tagline, setTagline] = useState("");
  const [description, setDescription] = useState("");
  const [avatar, setAvatar] = useState("/bots/spark-bot.png");
  const [greeting, setGreeting] = useState("How can I help?");
  const [instructions, setInstructions] = useState("");
  const [harness, setHarness] = useState("");
  const [model, setModel] = useState("");
  const [desktopMode, setDesktopMode] = useState("");
  const [pinned, setPinned] = useState(true);
  const [caps, setCaps] = useState<string[]>(["web", "memory", "docs"]);
  const [startersText, setStartersText] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    if (bot) {
      setName(bot.name);
      setTagline(bot.tagline);
      setDescription(bot.description);
      setAvatar(bot.avatar || "/bots/spark-bot.png");
      setGreeting(bot.greeting || "How can I help?");
      setInstructions(bot.instructions || "");
      setHarness(bot.harness || "");
      setModel(bot.model || "");
      setDesktopMode(bot.desktop_mode || "");
      setPinned(bot.pinned);
      setCaps(bot.capabilities ?? []);
      setStartersText((bot.starters ?? []).join("\n"));
    } else {
      setName("");
      setTagline("");
      setDescription("");
      setAvatar("/bots/spark-bot.png");
      setGreeting("How can I help?");
      setInstructions("");
      setHarness("");
      setModel("");
      setDesktopMode("");
      setPinned(true);
      setCaps(["web", "memory", "docs", "computer"]);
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

  if (!open) return null;

  const selectedProviderObj = installedProviders.find((p) => p.id === harness) ?? null;

  const toggleCap = (id: string) => {
    setCaps((prev) => (prev.includes(id) ? prev.filter((c) => c !== id) : [...prev, id]));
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
        greeting: greeting.trim(),
        instructions: instructions.trim(),
        harness,
        model: harness ? model : "",
        desktop_mode: desktopMode,
        pinned,
        capabilities: caps,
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
            <BotAvatar
              avatar={avatar}
              name={name || "New Bot"}
              size={38}
              isMainPa={bot?.id === "taskmaster-pa"}
            />
            <div>
              <div className="strong">{bot ? `Configure ${bot.name}` : "Create a Custom Bot"}</div>
              <div className="small muted">
                {bot?.id === "taskmaster-pa"
                  ? "Everyone's Personal Assistant · Backed by full Taskmaster execution engine"
                  : "Powered by Taskmaster's computer, meetings, docs, routines & code backend"}
              </div>
            </div>
          </div>
          <button type="button" className="icon" onClick={onClose} aria-label="Close">
            <X size={16} />
          </button>
        </div>

        <form className="bot-modal-body" onSubmit={(e) => void submit(e)}>
          <div className="bot-field">
            <span className="small strong">Choose cute bot logo (or Taskmaster bust)</span>
            <div className="bot-avatar-picker" role="radiogroup" aria-label="Bot avatar presets">
              {presetList.map((preset) => {
                const active = avatar === preset.path;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className={`bot-avatar-opt ${active ? "is-picked" : ""}`}
                    onClick={() => setAvatar(preset.path)}
                    title={`${preset.label} · ${preset.style}`}
                    aria-checked={active}
                    role="radio"
                  >
                    <BotAvatar
                      avatar={preset.path}
                      name={preset.label}
                      size={44}
                      isMainPa={preset.id === "chad-pa"}
                    />
                    <span className="bot-avatar-opt-lbl clip">{preset.label.split(" ")[0]}</span>
                  </button>
                );
              })}
            </div>
            <input
              type="text"
              value={avatar}
              onChange={(e) => setAvatar(e.target.value)}
              placeholder="/bots/spark-bot.png or https://..."
              aria-label="Custom avatar path or URL"
            />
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
