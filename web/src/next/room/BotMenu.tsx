import { memo, useEffect, useRef, useState, type FormEvent } from "react";
import { MoreHorizontal, X } from "lucide-react";
import { api, type Bot, type BotPage } from "../../api";
import { store } from "../store/clientStore";
import { botPalette, resolveBotShape } from "../store/humanize";
import { go } from "../store/router";
import type { BotShape } from "../store/types";
import { BotMark } from "../ui/BotMark";
import { CHARACTERS } from "../ui/characters";

const SHAPES: BotShape[] = ["chad", "lumi", "pip", "nova", "bolt", "hex", "rex", "orb", "milo", "ink", "cap", "fin", "dune"];
const SWATCHES = ["#E65A24", "#2563EB", "#159957", "#7C4DFF", "#D62E49", "#C99600", "#0F9680", "#4C6A7B"];

type SubPanel = null | "rename" | "look" | "job" | "pages" | "signin" | "clear" | "delete";

export const BotMenu = memo(function BotMenu({
  bot,
  pages,
  onOpenPage,
}: {
  bot: Bot;
  pages: BotPage[];
  onOpenPage: (page: BotPage) => void;
}) {
  const [open, setOpen] = useState(false);
  const [panel, setPanel] = useState<SubPanel>(null);
  const [name, setName] = useState(bot.name);
  const [job, setJob] = useState(bot.instructions || bot.tagline || "");
  const [shape, setShape] = useState<BotShape>(() => resolveBotShape(bot));
  const [color, setColor] = useState(() => botPalette(bot).accent);
  const [saving, setSaving] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    setName(bot.name);
    setJob(bot.instructions || bot.tagline || "");
    setShape(resolveBotShape(bot));
    setColor(botPalette(bot).accent);
  }, [bot]);

  // Never leave a bot's menu open after switching to another room.
  useEffect(() => {
    setOpen(false);
    setPanel(null);
  }, [bot.id]);

  useEffect(() => {
    if (!open) return;
    const onPointer = (e: PointerEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
        setPanel(null);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpen(false);
        setPanel(null);
        requestAnimationFrame(() => triggerRef.current?.focus());
        return;
      }
      if (panel === null && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        const items = Array.from(wrapRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
        if (items.length === 0) return;
        e.preventDefault();
        const cur = items.indexOf(document.activeElement as HTMLButtonElement);
        const next = e.key === "ArrowDown"
          ? (cur + 1 + items.length) % items.length
          : (cur <= 0 ? items.length - 1 : cur - 1);
        items[next]?.focus();
      }
    };
    window.addEventListener("pointerdown", onPointer);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onPointer);
      window.removeEventListener("keydown", onKey);
    };
  }, [open, panel]);

  const close = () => {
    setOpen(false);
    setPanel(null);
  };

  const saveRename = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim() || saving) return;
    setSaving(true);
    await store.updateBot(bot.id, { name: name.trim() });
    setSaving(false);
    close();
  };

  const saveLook = async (e: FormEvent) => {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    await store.updateBot(bot.id, {
      model_3d: shape,
      colors: { ...bot.colors, primary: color, accent: color },
    });
    setSaving(false);
    close();
  };

  const saveJob = async (e: FormEvent) => {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    const trimmed = job.trim();
    await store.updateBot(bot.id, {
      instructions: trimmed,
      tagline: trimmed.split("\n")[0]?.slice(0, 100) || "",
    });
    setSaving(false);
    close();
  };

  const openBrowser = async () => {
    if (saving) return;
    setSaving(true);
    try {
      await api.loginVirtualChrome(undefined, bot.id);
      close();
      store.pushNotice(`${bot.name}’s browser is open on your screen. Close it when you have signed in.`);
    } catch {
      store.pushNotice(`Couldn’t open ${bot.name}’s browser. Check that Chrome is installed.`, "error");
    } finally {
      setSaving(false);
    }
  };

  const confirmDelete = async () => {
    if (saving) return;
    setSaving(true);
    if (bot.builtin) {
      await store.resetBot(bot.id);
      setSaving(false);
      close();
    } else {
      const ok = await store.deleteBot(bot.id);
      setSaving(false);
      if (ok) {
        close();
        go("/");
      }
    }
  };

  return (
    <div className="tm-menu-wrap" ref={wrapRef}>
      <button
        ref={triggerRef}
        type="button"
        className="tm-icon-btn"
        aria-label={`Options for ${bot.name}`}
        aria-expanded={open}
        aria-haspopup="menu"
        onClick={() => {
          setOpen((v) => !v);
          setPanel(null);
        }}
        data-testid="room-menu-btn"
      >
        <MoreHorizontal size={17} strokeWidth={1.7} aria-hidden />
      </button>

      {open && (
        <div className="tm-menu" role={panel ? "dialog" : "menu"} aria-label={`${bot.name} menu`}>
          {panel === null && (
            <>
              <button type="button" role="menuitem" className="tm-menu-item" onClick={() => setPanel("rename")}>
                Rename
              </button>
              <button type="button" role="menuitem" className="tm-menu-item" onClick={() => setPanel("look")}>
                Change look
              </button>
              <button type="button" role="menuitem" className="tm-menu-item" onClick={() => setPanel("job")}>
                Edit job
              </button>
              <button
                type="button"
                role="menuitem"
                className="tm-menu-item"
                data-testid="bot-menu-engine"
                onClick={() => {
                  close();
                  go(`/settings/engines?bot=${encodeURIComponent(bot.id)}`);
                }}
              >
                Engine &amp; model
              </button>
              <button
                type="button"
                role="menuitem"
                className="tm-menu-item"
                data-testid="bot-menu-signin"
                onClick={() => setPanel("signin")}
              >
                Sign in to websites
              </button>
              {pages.length > 0 && (
                <button type="button" role="menuitem" className="tm-menu-item" onClick={() => setPanel("pages")}>
                  Saved pages ({pages.length})
                </button>
              )}
              <div className="tm-menu-rule" role="separator" />
              <button type="button" role="menuitem" className="tm-menu-item" onClick={() => setPanel("clear")}>
                Clear conversation
              </button>
              <button
                type="button"
                role="menuitem"
                className="tm-menu-item is-danger"
                onClick={() => setPanel("delete")}
              >
                {bot.builtin ? "Reset to defaults" : "Delete bot"}
              </button>
            </>
          )}

          {panel === "rename" && (
            <form className="tm-menu-panel" onSubmit={saveRename}>
              <div className="tm-menu-panel-head">
                <span>Rename</span>
                <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => setPanel(null)}>
                  <X size={14} aria-hidden />
                </button>
              </div>
              <input
                className="tm-input"
                value={name}
                maxLength={60}
                autoFocus
                aria-label="Bot name"
                onChange={(e) => setName(e.target.value)}
              />
              <div className="tm-menu-panel-foot">
                <button type="button" className="tm-btn-text" onClick={() => setPanel(null)}>Cancel</button>
                <button type="submit" className="tm-btn-accent" disabled={saving || !name.trim()}>Save</button>
              </div>
            </form>
          )}

          {panel === "look" && (
            <form className="tm-menu-panel" onSubmit={saveLook}>
              <div className="tm-menu-panel-head">
                <span>Look</span>
                <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => setPanel(null)}>
                  <X size={14} aria-hidden />
                </button>
              </div>
              <div className="tm-look-shapes" role="radiogroup" aria-label="Shape">
                {SHAPES.map((s) => (
                  <button
                    key={s}
                    type="button"
                    role="radio"
                    aria-checked={shape === s}
                    aria-label={CHARACTERS[s].name}
                    data-tip={CHARACTERS[s].name}
                    className={`tm-look-choice ${shape === s ? "is-picked" : ""}`}
                    onClick={() => setShape(s)}
                  >
                    <BotMark shape={s} color={s === "chad" ? "#FF692C" : color} size={32} />
                  </button>
                ))}
              </div>
              <div className="tm-look-swatches" role="radiogroup" aria-label="Colour">
                {SWATCHES.map((hex) => (
                  <button
                    key={hex}
                    type="button"
                    role="radio"
                    aria-checked={color.toLowerCase() === hex.toLowerCase()}
                    aria-label={hex}
                    className={`tm-swatch ${color.toLowerCase() === hex.toLowerCase() ? "is-picked" : ""}`}
                    style={{ background: hex }}
                    onClick={() => setColor(hex)}
                  />
                ))}
              </div>
              <div className="tm-menu-panel-foot">
                <button type="button" className="tm-btn-text" onClick={() => setPanel(null)}>Cancel</button>
                <button type="submit" className="tm-btn-accent" disabled={saving}>Save</button>
              </div>
            </form>
          )}

          {panel === "job" && (
            <form className="tm-menu-panel" onSubmit={saveJob}>
              <div className="tm-menu-panel-head">
                <span>Job</span>
                <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => setPanel(null)}>
                  <X size={14} aria-hidden />
                </button>
              </div>
              <textarea
                className="tm-textarea"
                rows={4}
                autoFocus
                aria-label="What this bot does"
                placeholder="What should this bot take care of?"
                value={job}
                onChange={(e) => setJob(e.target.value)}
              />
              <div className="tm-menu-panel-foot">
                <button type="button" className="tm-btn-text" onClick={() => setPanel(null)}>Cancel</button>
                <button type="submit" className="tm-btn-accent" disabled={saving}>Save</button>
              </div>
            </form>
          )}

          {panel === "pages" && (
            <div className="tm-menu-panel">
              <div className="tm-menu-panel-head">
                <span>Saved pages</span>
                <button type="button" className="tm-icon-btn" aria-label="Close" onClick={() => setPanel(null)}>
                  <X size={14} aria-hidden />
                </button>
              </div>
              <div className="tm-menu-pages">
                {pages.map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    className="tm-menu-item"
                    onClick={() => {
                      onOpenPage(p);
                      close();
                    }}
                  >
                    {p.title}
                  </button>
                ))}
              </div>
            </div>
          )}

          {panel === "signin" && (
            <div className="tm-menu-panel">
              <p className="tm-menu-confirm">
                Opens {bot.name}’s own browser on your screen. Sign in to the sites {bot.name} should use, then close it.
                If {bot.name} is browsing now, that window closes first.
              </p>
              <div className="tm-menu-panel-foot">
                <button type="button" className="tm-btn-text" onClick={() => setPanel(null)}>Cancel</button>
                <button type="button" className="tm-btn-accent" disabled={saving} onClick={() => void openBrowser()} data-testid="bot-signin-open">
                  {saving ? "Opening…" : "Open browser"}
                </button>
              </div>
            </div>
          )}

          {panel === "clear" && (
            <div className="tm-menu-panel">
              <p className="tm-menu-confirm">Clear every turn in {bot.name}’s room? Saved memory stays intact.</p>
              <div className="tm-menu-panel-foot">
                <button type="button" className="tm-btn-text" onClick={() => setPanel(null)}>Cancel</button>
                <button
                  type="button"
                  className="tm-btn-subtle"
                  onClick={async () => {
                    await store.clearBotConversation(bot.id);
                    close();
                  }}
                >
                  Clear
                </button>
              </div>
            </div>
          )}

          {panel === "delete" && (
            <div className="tm-menu-panel">
              <p className="tm-menu-confirm">
                {bot.builtin
                  ? "Reset Taskmaster to its default name, look and instructions?"
                  : `Delete ${bot.name}? This cannot be undone.`}
              </p>
              <div className="tm-menu-panel-foot">
                <button type="button" className="tm-btn-text" onClick={() => setPanel(null)}>Cancel</button>
                <button
                  type="button"
                  className="tm-btn-text is-danger"
                  disabled={saving}
                  onClick={() => void confirmDelete()}
                >
                  {bot.builtin ? "Reset" : "Delete"}
                </button>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
});
