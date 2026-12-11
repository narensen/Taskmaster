import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Edit3,
  MessageSquare,
  Plus,
  Search,
  Trash2,
} from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type ColorThemePreset,
} from "../api";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "../components/BotAvatar";
import type { BotModel3D } from "../components/BotScene3D";
import { BotEditorModal } from "../components/BotEditorModal";
import { toast } from "../overlay";
import { navigate, useSearch } from "../router";
import { AssistantWorkspace } from "../components/AssistantWorkspace";

export function Bots() {
  const search = useSearch();
  const params = useMemo(() => new URLSearchParams(search), [search]);
  const botParam = params.get("bot");
  const pageParam = params.get("page");
  const openNew = params.get("new") === "1";
  if (botParam) {
    return (
      <div className="bots-chat-shell" data-testid="bots-page">
        <AssistantWorkspace
          mode="bots"
          initialBotId={botParam}
          initialPageId={pageParam || undefined}
          onBackToBots={() => navigate("/bots")}
        />
      </div>
    );
  }
  return <BotsDirectory openNewInitially={openNew} />;
}

function BotsDirectory({ openNewInitially = false }: { openNewInitially?: boolean }) {
  const [bots, setBots] = useState<Bot[]>([]);
  const [avatars, setAvatars] = useState<AvatarPreset[]>([]);
  const [colorPresets, setColorPresets] = useState<ColorThemePreset[]>([]);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState("");
  const [editorOpen, setEditorOpen] = useState(openNewInitially);
  const [editingBot, setEditingBot] = useState<Bot | null>(null);
  const [conversePrompt, setConversePrompt] = useState("");
  const [creatingFromPrompt, setCreatingFromPrompt] = useState(false);

  useEffect(() => {
    if (openNewInitially) {
      setEditingBot(null);
      setEditorOpen(true);
    }
  }, [openNewInitially]);

  const load = useCallback(async () => {
    try {
      const res = await api.bots();
      setBots(res.bots);
      setAvatars(res.avatars);
      setColorPresets(res.color_presets ?? []);
    } catch (err) {
      toast("Could not load bots", err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    const onChanged = () => void load();
    window.addEventListener("taskmaster-bots-changed", onChanged);
    return () => window.removeEventListener("taskmaster-bots-changed", onChanged);
  }, [load]);

  const chadPa = useMemo(
    () => bots.find((b) => b.id === "taskmaster-pa") ?? bots[0] ?? null,
    [bots],
  );

  const otherBots = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return bots.filter((b) => {
      if (chadPa && b.id === chadPa.id) return false;
      if (!needle) return true;
      return b.name.toLowerCase().includes(needle);
    });
  }, [bots, chadPa?.id, query]);

  const openChat = (bot: Bot, starterPrompt?: string) => {
    const q = new URLSearchParams({ bot: bot.id });
    if (starterPrompt) q.set("prompt", starterPrompt);
    navigate(`/bots?${q.toString()}`);
  };

  const handleDelete = async (bot: Bot) => {
    if (bot.builtin) return;
    try {
      await api.deleteBot(bot.id);
      setBots((prev) => prev.filter((x) => x.id !== bot.id));
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
      toast(`Deleted ${bot.name}`);
    } catch (err) {
      toast("Could not delete bot", err instanceof Error ? err.message : String(err));
    }
  };

  const createFromConversation = async (e: React.FormEvent) => {
    e.preventDefault();
    const clean = conversePrompt.trim();
    if (!clean || creatingFromPrompt) return;
    setCreatingFromPrompt(true);
    try {
      const res = await api.converseBot({ prompt: clean });
      setConversePrompt("");
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
      navigate(`/bots?bot=${encodeURIComponent(res.bot.id)}`);
    } catch (err) {
      toast("Could not create bot", err instanceof Error ? err.message : String(err));
    } finally {
      setCreatingFromPrompt(false);
    }
  };

  return (
    <div className="page bots-page" data-testid="bots-page">
      <div className="bots-header">
        <div>
          <h1 className="bots-title">Bots</h1>
        </div>
        <div className="row gap">
          {otherBots.length > 0 && (
            <div className="bots-search">
              <Search size={14} aria-hidden />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Search bots…"
                aria-label="Search bots"
              />
            </div>
          )}
          <button
            type="button"
            className="primary small"
            onClick={() => {
              setEditingBot(null);
              setEditorOpen(true);
            }}
            data-testid="create-bot-btn"
          >
            <Plus size={14} /> Form setup
          </button>
        </div>
      </div>

      <form
        className="bot-converse-bar row gap"
        onSubmit={(e) => void createFromConversation(e)}
        data-testid="bot-converse-form"
      >
        <input
          className="grow"
          value={conversePrompt}
          onChange={(e) => setConversePrompt(e.target.value)}
          placeholder="Describe a new bot (e.g. Watch Hacker News & Anthropic for AI coding updates)…"
          disabled={creatingFromPrompt}
        />
        <button type="submit" className="primary small" disabled={creatingFromPrompt || !conversePrompt.trim()}>
          {creatingFromPrompt ? "Setting up…" : "New bot"}
        </button>
      </form>

      {chadPa && !query.trim() && (
        <section
          className="bot-hero-card bot-hero-clean"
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
              <h2 className="bot-hero-name">{chadPa.name}</h2>
              <p className="small muted bot-hero-desc">
                Desktop, browser, meetings, files, routines, memory, and code — connected with every bot.
              </p>
            </div>
            <div className="bot-hero-actions">
              <button
                type="button"
                className="primary"
                onClick={() => openChat(chadPa)}
                data-testid="chat-chad-pa-btn"
              >
                <MessageSquare size={14} /> Chat
              </button>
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
            </div>
          </div>
        </section>
      )}

      {loading ? (
        <div className="small muted">Loading bots…</div>
      ) : otherBots.length === 0 ? (
        <div className="bots-empty">
          <p className="small muted">
            {query.trim()
              ? "No bots match your search."
              : "Create another bot — every bot has full computer, browser, memory, and tool access."}
          </p>
          <button
            type="button"
            className="primary small"
            onClick={() => {
              setEditingBot(null);
              setEditorOpen(true);
            }}
          >
            <Plus size={13} /> New bot
          </button>
        </div>
      ) : (
        <div className="bots-grid bots-grid-clean" data-testid="bots-grid">
          {otherBots.map((bot) => {
            const rigKey = (bot.model_3d || "milo") as BotModel3D;
            const palette = bot.colors ?? DEFAULT_MODEL_COLORS[rigKey] ?? DEFAULT_MODEL_COLORS.milo;
            return (
              <article
                key={bot.id}
                className="bot-card bot-card-clean"
                data-bot-id={bot.id}
                style={{ "--bot-glow": palette.primary } as React.CSSProperties}
              >
                <button
                  type="button"
                  className="bot-card-surface"
                  onClick={() => openChat(bot)}
                  data-testid={`chat-bot-${bot.id}`}
                >
                  <div className="bot-stage-aura">
                    <BotAvatar
                      avatar={bot.avatar}
                      model3d={bot.model_3d}
                      colors={{ ...palette, bg: "transparent" }}
                      name={bot.name}
                      size={74}
                      isMainPa={bot.id === "taskmaster-pa"}
                    />
                  </div>
                  <h3 className="bot-card-name clip">{bot.name}</h3>
                </button>
                <div className="bot-card-foot">
                  <button
                    type="button"
                    className="primary small grow"
                    onClick={() => openChat(bot)}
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
                    title="Customize bot"
                    aria-label={`Edit ${bot.name}`}
                  >
                    <Edit3 size={12} />
                  </button>
                  {!bot.builtin && (
                    <button
                      type="button"
                      className="ghost small"
                      onClick={() => void handleDelete(bot)}
                      title="Delete bot"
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
        onClose={() => {
          setEditorOpen(false);
          if (openNewInitially) navigate("/bots", true);
        }}
        onSaved={() => void load()}
        onDeleted={(id) => setBots((prev) => prev.filter((x) => x.id !== id))}
      />
    </div>
  );
}
