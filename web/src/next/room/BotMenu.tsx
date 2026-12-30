import { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode, type RefObject } from "react";
import { MoreHorizontal, X } from "lucide-react";
import { api, type Bot, type BotPage } from "../../api";
import { store, useStore } from "../store/clientStore";
import { botPalette, resolveBotShape } from "../store/humanize";
import { go } from "../store/router";
import { selectBotMap } from "../store/selectors";
import { Grow } from "../motion/move";
import { onBotMenu, type MenuAt } from "../ui/botMenuAt";
import type { BotShape } from "../store/types";
import { BotMark } from "../ui/BotMark";
import { CHARACTERS } from "../ui/characters";

const SHAPES: BotShape[] = ["chad", "lumi", "pip", "nova", "bolt", "hex", "rex", "orb", "milo", "ink", "cap", "fin", "dune"];
const SWATCHES = ["#E65A24", "#2563EB", "#159957", "#7C4DFF", "#D62E49", "#C99600", "#0F9680", "#4C6A7B"];

const ShareBot = lazy(() => import("../everyday/ShareBot").then((m) => ({ default: m.ShareBot })));

type SubPanel = null | "share" | "rename" | "look" | "job" | "pages" | "signin" | "clear" | "delete";

const NO_PAGES: BotPage[] = [];

/** Closes on Escape and on a press outside, and moves through the items with the arrow keys. */
function useMenuKeys(box: RefObject<HTMLElement | null>, open: boolean, listed: () => boolean, close: (byKey: boolean) => void) {
  const now = useRef({ listed, close });
  now.current = { listed, close };
  useEffect(() => {
    if (!open) return;
    const onPointer = (e: PointerEvent) => {
      if (!box.current?.contains(e.target as Node)) now.current.close(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        now.current.close(true);
        return;
      }
      if (!now.current.listed() || (e.key !== "ArrowDown" && e.key !== "ArrowUp")) return;
      const items = Array.from(box.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
      if (items.length === 0) return;
      e.preventDefault();
      const cur = items.indexOf(document.activeElement as HTMLButtonElement);
      const next = e.key === "ArrowDown" ? (cur + 1) % items.length : cur <= 0 ? items.length - 1 : cur - 1;
      items[next]?.focus();
    };
    window.addEventListener("pointerdown", onPointer, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [box, open]);
}

/** The three dots in a bot's room. */
export const BotMenu = memo(function BotMenu({ bot, pages, onOpenPage }: { bot: Bot; pages: BotPage[]; onOpenPage: (page: BotPage) => void }) {
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panel = useRef<SubPanel>(null);

  // Never leave a bot's menu open after switching to another room.
  useEffect(() => setOpen(false), [bot.id]);
  useMenuKeys(wrapRef, open, () => panel.current === null, (byKey) => {
    setOpen(false);
    if (byKey) requestAnimationFrame(() => triggerRef.current?.focus());
  });

  return (
    <div className="tm-menu-wrap" ref={wrapRef}>
      <button
        ref={triggerRef}
        type="button"
        className="tm-icon-btn"
        aria-label={`Options for ${bot.name}`}
        aria-expanded={open}
        aria-haspopup="menu"
        onClick={() => setOpen((v) => !v)}
        data-testid="room-menu-btn"
      >
        <MoreHorizontal size={17} strokeWidth={1.7} aria-hidden />
      </button>
      {open && (
        <BotMenuBody bot={bot} pages={pages} onOpenPage={onOpenPage} panelRef={panel} close={() => setOpen(false)}>
          <Grow of={() => wrapRef.current?.querySelector<HTMLElement>(".tm-menu") ?? null} by={0.5} small={0.5} />
        </BotMenuBody>
      )}
    </div>
  );
});

const EDGE = 10;

/** The same menu where a bot was right-clicked: in the list, on its island or on its name. */
export const BotMenuHost = memo(function BotMenuHost() {
  const [at, setAt] = useState<MenuAt | null>(null);
  const bot = useStore(useCallback((s) => (at ? selectBotMap(s.bots).get(at.id) ?? null : null), [at]));
  const box = useRef<HTMLDivElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const panel = useRef<SubPanel>(null);
  useEffect(() => onBotMenu((next) => {
    opener.current = document.activeElement as HTMLElement | null;
    setAt(next);
  }), []);
  const open = Boolean(at && bot);
  useMenuKeys(box, open, () => panel.current === null, (byKey) => {
    setAt(null);
    if (byKey) opener.current?.focus();
  });

  // Each part of the menu has its own height, and all of them have to fit in the window.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el || !at || !open) return;
    if (!el.matches(":popover-open")) el.showPopover();
    const fit = () => {
      el.style.left = `${Math.max(EDGE, Math.min(at.x, window.innerWidth - el.offsetWidth - EDGE))}px`;
      el.style.top = `${Math.max(EDGE, Math.min(at.y, window.innerHeight - el.offsetHeight - EDGE))}px`;
    };
    fit();
    el.querySelector<HTMLElement>('[role="menuitem"]')?.focus({ preventScroll: true });
    const size = new ResizeObserver(fit);
    size.observe(el);
    const away = () => setAt(null);
    window.addEventListener("resize", away);
    return () => {
      size.disconnect();
      window.removeEventListener("resize", away);
    };
  }, [at, open]);

  if (!at || !bot) return null;
  return (
    <div ref={box} popover="manual" className="tm-menu-at" onContextMenu={(e) => e.preventDefault()} data-testid="bot-menu-at">
      <Grow of={box} by={0.5} small={0.5} />
      <div className="tm-menu-who">
        <BotMark bot={bot} size={26} />
        <span>{bot.name}</span>
      </div>
      <BotMenuBody key={`${at.id}|${at.x}|${at.y}`} bot={bot} pages={NO_PAGES} onOpenPage={() => undefined} panelRef={panel} close={() => setAt(null)} />
    </div>
  );
});

function BotMenuBody({
  bot,
  pages,
  onOpenPage,
  panelRef,
  close,
  children,
}: {
  bot: Bot;
  pages: BotPage[];
  onOpenPage: (page: BotPage) => void;
  panelRef: RefObject<SubPanel>;
  close: () => void;
  children?: ReactNode;
}) {
  const [panel, setPanel] = useState<SubPanel>(null);
  panelRef.current = panel;
  const [name, setName] = useState(bot.name);
  const [job, setJob] = useState(bot.instructions || bot.tagline || "");
  const [shape, setShape] = useState<BotShape>(() => resolveBotShape(bot));
  const [color, setColor] = useState(() => botPalette(bot).accent);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setName(bot.name);
    setJob(bot.instructions || bot.tagline || "");
    setShape(resolveBotShape(bot));
    setColor(botPalette(bot).accent);
  }, [bot]);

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
        if (window.location.pathname === `/bot/${encodeURIComponent(bot.id)}`) go("/");
      }
    }
  };

  if (panel === "share") return <Suspense fallback={null}><ShareBot bot={bot} onClose={close} /></Suspense>;

  return (
        <div className="tm-menu" role={panel ? "dialog" : "menu"} aria-label={`${bot.name} menu`}>
          {children}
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
              <button type="button" role="menuitem" className="tm-menu-item" onClick={() => setPanel("share")} data-testid="bot-menu-share">
                Give to a friend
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
                    <BotMark shape={s} color={s === "chad" ? "#FF692C" : color} size={32} flat />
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
              <p className="tm-menu-confirm">Clear every turn in {bot.name}’s room? They leave the long memory too. What you taught {bot.name} stays.</p>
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
  );
}
