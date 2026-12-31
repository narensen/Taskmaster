import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Bell, CalendarClock, History, Code2, Layers, MessageSquareText, Plus, Search, Send, Settings, SunMoon } from "lucide-react";
import { api, type SaidHit } from "../../api";
import { code as coding } from "../code/codeApi";
import { codeStore, deedsHere, useCode } from "../code/codeStore";
import { isMac } from "../../desktop";
import { Grow } from "../motion/move";
import { store, useStore } from "../store/clientStore";
import { formatPosted } from "../store/humanize";
import { go } from "../store/router";
import { DEFAULT_BOT_ID, selectNeedsCount } from "../store/selectors";
import { getNextThemePref, setNextThemePref } from "../store/appearance";
import { BotMark } from "./BotMark";

interface PaletteItem {
  id: string;
  label: string;
  hint?: string;
  keywords: string;
  icon: React.ReactNode;
  run: () => void;
  /** The first of the places where the words were said. */
  heads?: string;
  said?: boolean;
}

const NO_HITS: SaidHit[] = [];
type CodeHit = Awaited<ReturnType<typeof coding.search>>[number];
const PAUSE_MS = 140;
const SEND = "act:send";

/** The words looked for, marked where they are. */
function Marked({ text, query }: { text: string; query: string }) {
  const words = query.trim().split(/\s+/).filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (words.length === 0) return text;
  return text.split(new RegExp(`(${words.join("|")})`, "gi")).map((part, i) => (i % 2 ? <mark key={i}>{part}</mark> : part));
}

const roomOf = (botId: string) => (botId === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(botId)}`);

export function Palette({
  open,
  botId,
  onClose,
  onNewBot,
}: {
  open: boolean;
  /** The bot whose room is open, or was last. It gets what is typed when nothing else is meant. */
  botId: string;
  onClose: () => void;
  onNewBot: () => void;
}) {
  if (!open) return null;
  return <PaletteDialog botId={botId} onClose={onClose} onNewBot={onNewBot} />;
}

function PaletteDialog({
  botId,
  onClose,
  onNewBot,
}: {
  botId: string;
  onClose: () => void;
  onNewBot: () => void;
}) {
  const bots = useStore((s) => s.bots);
  const needsCount = useStore(selectNeedsCount);
  const [query, setQuery] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  // Before the first paint, so not one letter typed after the shortcut is lost.
  useLayoutEffect(() => inputRef.current?.focus(), []);

  // One request per pause in typing, for one open palette. A late answer to older words is dropped.
  const [found, setFound] = useState<{ q: string; hits: SaidHit[] }>({ q: "", hits: NO_HITS });
  const threads = useCode((s) => s.threads);
  const [inCode, setInCode] = useState<CodeHit[]>([]);
  useEffect(() => { if (!codeStore.get().ready) void codeStore.load(); }, []);
  const asked = query.trim();
  useEffect(() => {
    if (asked.length < 2) { setInCode([]); return setFound({ q: "", hits: NO_HITS }); }
    let live = true;
    const timer = window.setTimeout(() => {
      api.searchSaid(asked).then((hits) => live && setFound({ q: asked, hits }), () => live && setFound({ q: asked, hits: NO_HITS }));
      coding.search(asked).then((hits) => live && setInCode(hits), () => live && setInCode([]));
    }, PAUSE_MS);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [asked]);

  const items = useMemo<PaletteItem[]>(() => {
    const botItems: PaletteItem[] = bots.map((b) => ({
      id: `bot:${b.id}`,
      label: b.name,
      hint: b.tagline || "Room",
      keywords: `${b.name} ${b.tagline} ${b.description}`.toLowerCase(),
      icon: <BotMark bot={b} size={18} />,
      run: () => {
        onClose();
        go(roomOf(b.id));
      },
    }));

    const navItems: PaletteItem[] = [
      {
        id: "nav:needs",
        label: "Needs you",
        hint: needsCount > 0 ? `${needsCount} waiting` : "Open asks",
        keywords: "needs inbox asks waiting handoffs approvals",
        icon: <Bell size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/needs"); },
      },
      {
        id: "nav:promises",
        label: "Promises",
        hint: "Follow-ups, routines and watches",
        keywords: "promises routines schedules watches follow-ups",
        icon: <CalendarClock size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/promises"); },
      },
      {
        id: "nav:history",
        label: "History",
        hint: "What your bots did, and undo",
        keywords: "history activity undo files changed trust log timeline",
        icon: <History size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/history"); },
      },
      {
        id: "nav:settings",
        label: "Settings",
        hint: "Appearance, engines, connections, devices",
        keywords: "settings preferences appearance theme voice memory engines",
        icon: <Settings size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/settings"); },
      },
      {
        id: "nav:code",
        label: "Code",
        hint: "Coding threads in your projects",
        keywords: "code coding threads projects git diff terminal commit branch",
        icon: <Code2 size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/code"); },
      },
      {
        id: "nav:code-new",
        label: "New coding thread",
        hint: "One agent, one project",
        keywords: "new coding thread code fix bug build",
        icon: <Plus size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/code/new"); },
      },
      {
        id: "nav:studio",
        label: "Studio",
        hint: "Big jobs with many agents, reviews and files",
        keywords: "studio coding runs reviews files swarm knowledge",
        icon: <Layers size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/runs"); },
      },
      {
        id: "act:new-bot",
        label: "New bot",
        hint: "Create a teammate in the rail",
        keywords: "new create add bot teammate",
        icon: <Plus size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); onNewBot(); },
      },
      {
        id: "act:theme",
        label: "Cycle appearance",
        hint: "System, light or dark",
        keywords: "theme dark light system appearance mode",
        icon: <SunMoon size={15} strokeWidth={1.7} aria-hidden />,
        run: () => {
          const cur = getNextThemePref();
          setNextThemePref(cur === "system" ? "light" : cur === "light" ? "dark" : "system");
          onClose();
        },
      },
    ];

    const deeds = deedsHere().map<PaletteItem>((d, i) => ({ id: `deed:${d.id}`, label: d.label, hint: d.hint, keywords: `${d.label} thread`.toLowerCase(), heads: i === 0 ? "In this thread" : undefined, icon: <Code2 size={15} strokeWidth={1.7} aria-hidden />,
      // After the palette is gone, so that what opens can take the focus.
      run: () => { onClose(); requestAnimationFrame(d.run); } }));
    const all = [...botItems, ...navItems, ...deeds];
    const q = query.trim().toLowerCase();
    if (!q) return all;
    const places = all.filter((item) => item.label.toLowerCase().includes(q) || item.keywords.includes(q));
    const deed = places.find((i) => i.id.startsWith("deed:"));
    if (deed) places[places.indexOf(deed)] = { ...deed, heads: "In this thread" };

    const toThread = (id: string) => () => { onClose(); go(`/code/${encodeURIComponent(id)}`); };
    const named = threads.filter((t) => t.title.toLowerCase().includes(q)).slice(0, 6);
    const codeItems = [
      ...named.map((t) => ({ id: t.id, label: t.title, hint: t.project.split("/").pop() })),
      ...inCode.filter((h) => !named.some((t) => t.id === h.id)).slice(0, 6).map((h) => ({ id: h.id, label: h.near || h.title, hint: h.title })),
    ].map<PaletteItem>((t, i) => ({ id: `thread:${t.id}`, label: t.label, hint: t.hint, keywords: "", icon: <Code2 size={15} strokeWidth={1.7} aria-hidden />, heads: i === 0 ? "Coding threads" : undefined, said: true, run: toThread(t.id) }));

    const said = found.hits.map<PaletteItem>((hit, i) => {
      const bot = bots.find((b) => b.id === hit.bot_id);
      return {
        id: `said:${hit.session_id}`,
        label: hit.snippet,
        hint: `${hit.by === "you" ? "You to " : ""}${bot?.name ?? "A bot that is gone"}, ${formatPosted(hit.at * 1000)}`,
        keywords: "",
        icon: bot ? <BotMark bot={bot} size={18} /> : <MessageSquareText size={15} strokeWidth={1.7} aria-hidden />,
        heads: i === 0 ? "Said in your chats" : undefined,
        said: true,
        run: () => { onClose(); go(`${roomOf(hit.bot_id)}?turn=${encodeURIComponent(hit.session_id)}`); },
      };
    });

    const to = bots.find((b) => b.id === botId) ?? bots[0];
    const ask: PaletteItem[] = to
      ? [{
          id: SEND,
          hint: isMac ? "⌘ Enter" : "Ctrl Enter",
          label: `Send this to ${to.name}`,
          keywords: "",
          icon: <Send size={14} strokeWidth={1.7} aria-hidden />,
          run: () => { onClose(); go(roomOf(to.id)); void store.sendMessage(to.id, query); },
        }]
      : [];
    return [...places, ...codeItems, ...said, ...ask];
  }, [bots, botId, found, inCode, threads, needsCount, query, onClose, onNewBot]);

  // Sending is never the first choice: a quick Enter must not send half a search to a bot.
  const pickedAt = items.findIndex((i) => i.id === picked);
  const active = pickedAt >= 0 ? pickedAt : items[0]?.id === SEND ? -1 : 0;
  const move = (by: number) => {
    if (items.length) setPicked(items[(Math.max(active, by > 0 ? -1 : 0) + by + items.length) % items.length]!.id);
  };

  // Arrow keys can go past the edge of the list.
  const activeId = items[active]?.id;
  useEffect(() => {
    if (activeId) document.getElementById(`tm-palette-opt-${activeId}`)?.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  const card = useRef<HTMLDivElement>(null);
  return (
    <div
      className="tm-palette-backdrop"
      role="presentation"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div ref={card} className="tm-palette" role="dialog" aria-modal="true" aria-label="Find">
        <Grow of={card} by={0.2} small={0.8} dim={() => getComputedStyle(card.current!.parentElement!).backgroundColor} />
        <div className="tm-palette-head">
          <Search size={15} strokeWidth={1.7} aria-hidden />
          <input
            ref={inputRef}
            role="combobox"
            aria-expanded="true"
            aria-controls="tm-palette-list"
            aria-activedescendant={items[active] ? `tm-palette-opt-${items[active]!.id}` : undefined}
            aria-label="Find a bot, a page or something said"
            placeholder="Find a bot, a page, or anything said in a chat"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setPicked(null);
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                onClose();
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                move(1);
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                move(-1);
              } else if (e.key === "Enter") {
                e.preventDefault();
                (e.ctrlKey || e.metaKey ? items.find((i) => i.id === SEND) : items[active])?.run();
              }
            }}
          />
          <kbd className="tm-kbd">Esc</kbd>
        </div>
        <div className="tm-palette-list" id="tm-palette-list" role="listbox">
          {items.length === 0 ? (
            <div className="tm-palette-empty">Nothing matches “{query}”.</div>
          ) : (
            items.map((item, idx) => (
              <Fragment key={item.id}>
              {item.heads && <div className="tm-palette-heads" role="presentation">{item.heads}</div>}
              <button
                id={`tm-palette-opt-${item.id}`}
                type="button"
                role="option"
                aria-selected={idx === active}
                className={`tm-palette-item ${item.said ? "is-said" : ""} ${idx === active ? "is-active" : ""}`}
                onMouseMove={() => setPicked(item.id)}
                onClick={item.run}
              >
                <span className="tm-palette-ico">{item.icon}</span>
                <span className="tm-palette-label">{item.said ? <Marked text={item.label} query={found.q} /> : item.label}</span>
                {item.hint && <span className="tm-palette-hint">{item.hint}</span>}
              </button>
              </Fragment>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
