import { ArrowUpRight, Search, ChevronLeft, ChevronRight } from "lucide-react";
import { useMemo, useState, useRef, useEffect } from "react";
import { BotAvatar, preferLiteAvatars } from "../src/components/BotAvatar";
import type { BotColors } from "../src/api";
import type { BotSummary, ComputerSessionSummary } from "../../mobile/src/types";
import { MAIN_BOT, botOf, sessionLabel, waiting } from "./model";
import "../src/pages/Bots.css";

export type Portrait = BotSummary & { model_3d?: string; colors?: BotColors; description?: string };

/** The main app's portrait. Phones scroll over it, so it never captures drags. */
export function Avatar({
  bot,
  size,
  live = false,
  flat = false,
}: {
  bot: Portrait;
  size: number;
  live?: boolean;
  flat?: boolean;
}) {
  const [lite] = useState(preferLiteAvatars);
  return (
    <BotAvatar
      name={bot.name}
      avatar={bot.avatar}
      model3d={bot.model_3d}
      colors={bot.colors}
      size={size}
      flat={flat || lite}
      interactive={false}
      isMainPa={bot.id === MAIN_BOT}
      mood={live ? "thinking" : "idle"}
    />
  );
}

export function Directory({
  bots,
  sessions,
  open,
}: {
  bots: Portrait[];
  sessions: ComputerSessionSummary[];
  open: (id: string) => void;
}) {
  const [query, setQuery] = useState("");
  const rail = useRef<HTMLUListElement>(null);
  const [index, setIndex] = useState(0);
  // One rail × one scroll stream. Read the uniform stride without scanning cards.
  function sync() {
    const el = rail.current;
    if (el?.firstElementChild) setIndex(Math.round(el.scrollLeft / ((el.firstElementChild as HTMLElement).offsetWidth + 12)));
  }
  function move(i: number) {
    const el = rail.current;
    if (el?.firstElementChild) el.scrollTo({left: i * ((el.firstElementChild as HTMLElement).offsetWidth + 12)});
  }
  useEffect(() => {
    const observer = new ResizeObserver(sync);
    if (rail.current) observer.observe(rail.current);
    return () => observer.disconnect();
  }, []);
  // Bots × retained sessions (≤ 10) once per snapshot. Sessions arrive newest first.
  const latest = useMemo(() => {
    const map = new Map<string, ComputerSessionSummary>();
    for (const s of sessions) if (!map.has(botOf(s))) map.set(botOf(s), s);
    return map;
  }, [sessions]);
  const needle = query.trim().toLowerCase();
  const matches = needle ? bots.filter((b) => b.name.toLowerCase().includes(needle)) : bots;
  return (
    <section className="page bot-directory cloud-directory" aria-label="Your bots">
      {bots.length > 3 && (
        <label className="bot-directory-search">
          <Search size={16} aria-hidden />
          <input
            type="search"
            placeholder="Search bots"
            aria-label="Search bots"
            value={query}
            onChange={(e) => { setQuery(e.target.value); move(0); setIndex(0); }}
          />
        </label>
      )}
      {needle && !matches.length && <p className="cloud-empty">No bots match “{query.trim()}”.</p>}
      <ul className="bot-directory-list phone-rail" ref={rail} onScroll={sync} aria-label="Bot carousel">

        {matches.map((b) => {
          const recent = latest.get(b.id);
          const live = recent?.status === "running";
          const main = b.id === MAIN_BOT;
          return (
            <li className="bot-directory-row" data-bot-id={b.id} data-bot-hover-box key={b.id}>
              <button className="bot-directory-chat" onClick={() => open(b.id)} aria-label={"Chat with " + b.name}>
                <div className="bot-card-avatar-stage">
                  <Avatar bot={b} size={main ? 132 : 96} live={live} />
                </div>
                <div className="bot-directory-copy">
                  <div className="bot-card-title-row">
                    <strong>{b.name}</strong>
                  </div>
                  <span className="bot-directory-activity" data-live={live} data-waiting={Boolean(recent && waiting(recent))}>
                    {recent ? sessionLabel(recent) : "No runs yet"}
                  </span>
                  {(b.tagline || b.description) && <p className="bot-card-detail">{b.tagline || b.description}</p>}
                  <span className="bot-open-chat">
                    Open chat <ArrowUpRight size={15} aria-hidden />
                  </span>
                </div>
              </button>
            </li>
          );
        })}
      </ul>
      {matches.length > 1 && <div className="rail-controls">
        <button aria-label="Previous bot" disabled={!index} onClick={() => move(index-1)}><ChevronLeft size={18}/></button>
        <span aria-live="polite">{index+1} / {matches.length}</span>
        <button aria-label="Next bot" disabled={index >= matches.length-1} onClick={() => move(index+1)}><ChevronRight size={18}/></button>
      </div>}
    </section>
  );
}
