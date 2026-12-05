import { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArrowRight,
  Copy,
  Edit3,
  MessageSquare,
  Pin,
  PinOff,
  Plus,
  Search,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
  type ColorThemePreset,
} from "../api";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "../components/BotAvatar";
import type { BotModel3D } from "../components/BotScene3D";
import { BotEditorModal } from "../components/BotEditorModal";
import { toast } from "../overlay";
import { navigate } from "../router";

type FilterTab = "all" | "pinned";

export function Bots() {
  const [bots, setBots] = useState<Bot[]>([]);
  const [avatars, setAvatars] = useState<AvatarPreset[]>([]);
  const [colorPresets, setColorPresets] = useState<ColorThemePreset[]>([]);
  const [capabilities, setCapabilities] = useState<BotCapabilityMeta[]>([]);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<FilterTab>("all");
  const [editorOpen, setEditorOpen] = useState(false);
  const [editingBot, setEditingBot] = useState<Bot | null>(null);

  const load = useCallback(async () => {
    try {
      const res = await api.bots();
      setBots(res.bots);
      setAvatars(res.avatars);
      setColorPresets(res.color_presets ?? []);
      setCapabilities(res.capabilities);
    } catch (err) {
      toast("Could not load Bots", err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const capLabels = useMemo(() => {
    const m = new Map<string, string>();
    for (const c of capabilities) m.set(c.id, c.label);
    return m;
  }, [capabilities]);

  const chadPa = useMemo(
    () => bots.find((b) => b.id === "taskmaster-pa") ?? bots[0] ?? null,
    [bots],
  );

  const otherBots = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return bots.filter((b) => {
      if (b.id === chadPa?.id && !needle && tab === "all") return false;
      if (tab === "pinned" && (!b.pinned || b.id === chadPa?.id)) return false;
      if (!needle) return true;
      return (
        b.name.toLowerCase().includes(needle) ||
        b.tagline.toLowerCase().includes(needle) ||
        b.description.toLowerCase().includes(needle) ||
        b.capabilities.some((c) => c.toLowerCase().includes(needle))
      );
    });
  }, [bots, chadPa?.id, query, tab]);

  const openChat = (bot: Bot, starterPrompt?: string) => {
    const q = new URLSearchParams({ bot: bot.id });
    if (starterPrompt) q.set("prompt", starterPrompt);
    navigate(`/computer?${q.toString()}`);
  };

  const handlePin = async (bot: Bot) => {
    try {
      const res = await api.pinBot(bot.id);
      setBots((prev) => prev.map((x) => (x.id === bot.id ? res.bot : x)));
      toast(res.bot.pinned ? `Pinned ${bot.name}` : `Unpinned ${bot.name}`);
    } catch (err) {
      toast("Could not update pin", err instanceof Error ? err.message : String(err));
    }
  };

  const handleClone = async (bot: Bot) => {
    try {
      const res = await api.cloneBot(bot.id);
      await load();
      toast(`Cloned ${bot.name}`, `Customize "${res.bot.name}" anytime`);
      setEditingBot(res.bot);
      setEditorOpen(true);
    } catch (err) {
      toast("Could not clone bot", err instanceof Error ? err.message : String(err));
    }
  };

  const handleDelete = async (bot: Bot) => {
    if (bot.builtin) return;
    try {
      await api.deleteBot(bot.id);
      setBots((prev) => prev.filter((x) => x.id !== bot.id));
      toast(`Deleted ${bot.name}`);
    } catch (err) {
      toast("Could not delete bot", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="page bots-page" data-testid="bots-page">
      <div className="bots-header">
        <div>
          <h1 className="bots-title">Taskmaster Bot Store</h1>
          <p className="muted">
            Everyone&apos;s main Personal Assistant is Taskmaster — backed by our full computer, meetings,
            presentations, routines, memory, and code engine. Create your own custom 3D bots below.
          </p>
        </div>
        <div className="row gap">
          <button
            type="button"
            className="primary small"
            onClick={() => {
              setEditingBot(null);
              setEditorOpen(true);
            }}
            data-testid="create-bot-btn"
          >
            <Plus size={14} /> Create bot
          </button>
        </div>
      </div>

      {chadPa && !query.trim() && tab === "all" && (
        <section
          className="bot-hero-card"
          data-testid="chad-pa-hero"
          style={{ "--bot-glow": chadPa.colors?.primary || DEFAULT_MODEL_COLORS.chad.primary } as React.CSSProperties}
        >
          <div className="bot-hero-main">
            <div className="bot-stage-aura is-hero">
              <BotAvatar
                avatar={chadPa.avatar}
                model3d={chadPa.model_3d}
                colors={{ ...(chadPa.colors ?? DEFAULT_MODEL_COLORS.chad), bg: "transparent" }}
                name={chadPa.name}
                size={96}
                isMainPa
              />
            </div>
            <div className="bot-hero-copy">
              <div className="row gap small">
                <h2 className="bot-hero-name">{chadPa.name}</h2>
                <span className="bot-badge-pa">
                  <Sparkles size={11} aria-hidden /> Main Personal Assistant
                </span>
                {chadPa.harness && (
                  <span className="bot-model-chip mono">
                    {chadPa.model || chadPa.harness}
                  </span>
                )}
              </div>
              <div className="bot-hero-tagline">{chadPa.tagline}</div>
              <p className="small muted bot-hero-desc">{chadPa.description}</p>
              <div className="bot-cap-pills">
                {chadPa.capabilities.map((c) => (
                  <span key={c} className="bot-cap-pill">
                    {capLabels.get(c) ?? c}
                  </span>
                ))}
              </div>
            </div>
            <div className="bot-hero-actions">
              <button
                type="button"
                className="primary"
                onClick={() => openChat(chadPa)}
                data-testid="chat-chad-pa-btn"
              >
                <MessageSquare size={14} /> Chat with Taskmaster
              </button>
              <div className="row gap">
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => {
                    setEditingBot(chadPa);
                    setEditorOpen(true);
                  }}
                >
                  <Edit3 size={12} /> Customize
                </button>
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => void handleClone(chadPa)}
                >
                  <Copy size={12} /> Clone
                </button>
              </div>
            </div>
          </div>
          {chadPa.starters.length > 0 && (
            <div className="bot-hero-starters">
              {chadPa.starters.map((s) => (
                <button
                  key={s}
                  type="button"
                  className="bot-starter-chip"
                  onClick={() => openChat(chadPa, s)}
                >
                  <span className="clip">{s}</span>
                  <ArrowRight size={12} aria-hidden />
                </button>
              ))}
            </div>
          )}
        </section>
      )}

      <div className="bots-toolbar">
        <div className="bots-tabs" role="tablist" aria-label="Filter bots">
          {(["all", "pinned"] as const).map((t) => (
            <button
              key={t}
              type="button"
              role="tab"
              aria-selected={tab === t}
              className={`bots-tab ${tab === t ? "is-on" : ""}`}
              onClick={() => setTab(t)}
            >
              {t === "all" ? "All Custom Bots" : "Pinned"}
            </button>
          ))}
        </div>
        <div className="bots-search">
          <Search size={14} aria-hidden />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search bots or capabilities…"
            aria-label="Search bots"
          />
        </div>
      </div>

      {loading ? (
        <div className="small muted">Loading bots…</div>
      ) : otherBots.length === 0 ? (
        <div className="bots-empty">
          <p className="small muted">
            {query.trim() || tab === "pinned"
              ? "No custom bots match your filter."
              : "No custom bots yet. Pick any 3D model, customize every color, and connect your favorite tools."}
          </p>
          <button
            type="button"
            className="primary small"
            onClick={() => {
              setEditingBot(null);
              setEditorOpen(true);
            }}
          >
            <Plus size={13} /> Create custom bot
          </button>
        </div>
      ) : (
        <div className="bots-grid" data-testid="bots-grid">
          {otherBots.map((bot) => {
            const rigKey = (bot.model_3d || "lumi") as BotModel3D;
            const palette = bot.colors ?? DEFAULT_MODEL_COLORS[rigKey] ?? DEFAULT_MODEL_COLORS.lumi;
            return (
            <article
              key={bot.id}
              className="bot-card"
              data-bot-id={bot.id}
              style={{ "--bot-glow": palette.primary } as React.CSSProperties}
            >
              <div className="bot-card-head">
                <div className="bot-stage-aura">
                  <BotAvatar
                    avatar={bot.avatar}
                    model3d={bot.model_3d}
                    colors={{ ...palette, bg: "transparent" }}
                    name={bot.name}
                    size={64}
                    isMainPa={bot.id === "taskmaster-pa"}
                  />
                </div>
                <div className="bot-card-meta grow">
                  <div className="row between gap">
                    <h3 className="bot-card-name clip">{bot.name}</h3>
                    <button
                      type="button"
                      className="icon"
                      title={bot.pinned ? "Unpin from quick switcher" : "Pin to quick switcher"}
                      aria-label={bot.pinned ? "Unpin bot" : "Pin bot"}
                      onClick={() => void handlePin(bot)}
                    >
                      {bot.pinned ? <PinOff size={13} /> : <Pin size={13} />}
                    </button>
                  </div>
                  <div className="small muted clip">{bot.tagline}</div>
                  <div className="row gap wrap" style={{ marginTop: 6 }}>
                    <span className="bot-kind-chip">
                      {bot.id === "taskmaster-pa" ? "Main PA" : "Custom"}
                    </span>
                    <span className="bot-swatch-dots" title={`Finish: ${palette.finish || "clay"}`} aria-hidden>
                      <i style={{ background: palette.primary }} />
                      <i style={{ background: palette.secondary }} />
                      <i style={{ background: palette.accent }} />
                      <i style={{ background: palette.eyes }} />
                    </span>
                    {bot.harness && (
                      <span className="bot-model-chip mono">
                        {bot.model || bot.harness}
                      </span>
                    )}
                  </div>
                </div>
              </div>

              {bot.description && <p className="bot-card-desc small muted">{bot.description}</p>}

              <div className="bot-cap-pills">
                {bot.capabilities.slice(0, 4).map((c) => (
                  <span key={c} className="bot-cap-pill">
                    {capLabels.get(c) ?? c}
                  </span>
                ))}
                {bot.capabilities.length > 4 && (
                  <span className="bot-cap-pill muted">+{bot.capabilities.length - 4}</span>
                )}
              </div>

              <div className="bot-card-foot">
                <button
                  type="button"
                  className="primary small grow"
                  onClick={() => openChat(bot)}
                  data-testid={`chat-bot-${bot.id}`}
                >
                  <MessageSquare size={12} /> Chat
                </button>
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => {
                    setEditingBot(bot);
                    setEditorOpen(true);
                  }}
                  title="Edit bot"
                  aria-label={`Edit ${bot.name}`}
                >
                  <Edit3 size={12} />
                </button>
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => void handleClone(bot)}
                  title="Clone bot"
                  aria-label={`Clone ${bot.name}`}
                >
                  <Copy size={12} />
                </button>
                {!bot.builtin && (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => void handleDelete(bot)}
                    title="Delete custom bot"
                    aria-label={`Delete ${bot.name}`}
                  >
                    <Trash2 size={12} />
                  </button>
                )}
              </div>
            </article>
            );
          })}
        </div>
      )}

      <BotEditorModal
        open={editorOpen}
        bot={editingBot}
        avatars={avatars}
        colorPresets={colorPresets}
        capabilities={capabilities}
        onClose={() => setEditorOpen(false)}
        onSaved={() => void load()}
        onDeleted={(id) => setBots((prev) => prev.filter((x) => x.id !== id))}
      />
    </div>
  );
}
