import { useCallback, useState } from "react";
import { AudioLines, ChevronRight, Plus, Search, X } from "lucide-react";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { Face, moodOf, type Portrait } from "./Face";
import { touch } from "./feel";
import { MapPic } from "./Icons";
import { useBack } from "./layers";
import { Sheet } from "./Sheet";
import { Stage } from "./Stage";
import { botOf, lineOf, shortAgo, waiting } from "./model";

/** Newest first. Bots × the turns the phone keeps, once per snapshot. */
export function latestOf(sessions: ComputerSessionSummary[]) {
  const map = new Map<string, ComputerSessionSummary>();
  for (const s of sessions) {
    const had = map.get(botOf(s));
    // Work going on, or a question, matters more than something newer that has ended.
    if (!had || (had.status !== "running" && !waiting(had) && (s.status === "running" || waiting(s)))) map.set(botOf(s), s);
  }
  return map;
}

export function Home({ bots, latest, unread, queued, front, dark, loading, pick, open, talk, create }: {
  bots: Portrait[];
  latest: Map<string, ComputerSessionSummary>;
  /** Bots with an answer nobody has looked at yet, and bots with words waiting for the computer. */
  unread: Set<string>;
  queued: Set<string>;
  front: string;
  dark: boolean;
  loading: boolean;
  pick: (id: string) => void;
  open: (id: string) => void;
  talk: () => void;
  create: () => void;
}) {
  const [query, setQuery] = useState<string | null>(null);
  const [map, setMap] = useState(false);
  useBack(map, () => setMap(false));
  const choose = useCallback((id: string) => { pick(id); setMap(false); }, [pick]);
  const bot = bots.find((b) => b.id === front);
  const needle = query?.trim().toLowerCase();
  const shown = needle ? bots.filter((b) => b.name.toLowerCase().includes(needle)) : bots;
  return (
    <>
      <section className="ph-front" aria-label={map ? "All islands" : "The bot in front"} data-map={map || undefined}>
        <Stage bots={bots} botId={front} latest={latest} dark={dark} map={map} pick={choose} open={open} />
        {bots.length > 1 && (
          <button type="button" className="ph-map-key" aria-pressed={map} onClick={() => { touch("tick"); setMap(!map); }}>
            {map ? <X size={17} aria-hidden /> : <MapPic size={24} />}{map ? "Close" : "All islands"}
          </button>
        )}
        {map && <p className="ph-map-title"><strong>All islands</strong><span>{bots.length} bots. Tap one to go there.</span></p>}
        {bot && !map && (
          <div className="ph-front-foot">
            <button type="button" className="ph-front-name" key={bot.id} onClick={() => open(bot.id)}>
              <strong>{bot.name}</strong>
              <span>{lineOf(latest.get(bot.id)) || bot.tagline || bot.description || "Ready when you are"}</span>
            </button>
            <button type="button" className="ph-key" onClick={talk}>
              <AudioLines size={19} aria-hidden />
              Talk
            </button>
          </div>
        )}
      </section>
      <section className="ph-paper ph-list" aria-label="Your bots" data-away={map || undefined} inert={map}>
        <header className="ph-list-head">
          {query === null ? <h1>Bots</h1> : (
            <input type="search" autoFocus aria-label="Search bots" placeholder="Search bots" value={query} onChange={(e) => setQuery(e.target.value)} />
          )}
          {bots.length > 5 && (
            <button type="button" className="ph-round" aria-label={query === null ? "Find a bot" : "Stop searching"} onClick={() => setQuery(query === null ? "" : null)}>
              {query === null ? <Search size={18} /> : <X size={18} />}
            </button>
          )}
          <button type="button" className="ph-round" aria-label="New bot" onClick={create}><Plus size={20} /></button>
        </header>
        {!bots.length && <p className="cloud-empty">{loading ? "Meeting your bots…" : "No bots here yet. Make one with the plus."}</p>}
        {needle && !shown.length && <p className="cloud-empty">No bots match “{query!.trim()}”.</p>}
        <ul>
          {shown.map((b) => {
            const s = latest.get(b.id);
            const mood = moodOf(s);
            return (
              <li key={b.id} data-front={b.id === front || undefined}>
                <button type="button" className="ph-row" data-mood={mood} data-new={unread.has(b.id) || undefined} onClick={() => open(b.id)} aria-label={"Chat with " + b.name + (s ? ". " + lineOf(s) : "") + (unread.has(b.id) ? ". New answer" : "")}>
                  <Face bot={b} size={46} state={mood} travels />
                  <span className="ph-row-copy">
                    <strong>{b.name}</strong>
                    <small>{queued.has(b.id) ? "Goes out when your computer is back" : lineOf(s) || b.tagline || b.description || "Nothing asked yet"}</small>
                  </span>
                  {s && (mood === "waiting" ? <b className="ph-asks">Asks you</b> : mood === "working" ? <i className="ph-busy" aria-hidden /> : <time>{unread.has(b.id) && <i aria-hidden />}{shortAgo((s.finished_at ?? s.created_at) * 1000)}</time>)}
                </button>
              </li>
            );
          })}
        </ul>
      </section>
    </>
  );
}

export function NewBot({ client, online, close, created }: { client: TaskmasterClient; online: boolean; close: () => void; created: (id: string) => void }) {
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <Sheet title="New bot" close={close}>
      <form
        className="ph-new"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!prompt.trim() || busy) return;
          setBusy(true);
          setError("");
          try {
            created((await client.converseBot(prompt.trim())).bot.id);
          } catch {
            setError("Couldn’t create the bot. Check your computer, then try again.");
            setBusy(false);
          }
        }}
      >
        <label htmlFor="ph-new-bot">What should it be good at?</label>
        <textarea id="ph-new-bot" rows={3} autoFocus placeholder="Finds cheap flights and tells me when to book" value={prompt} onChange={(e) => setPrompt(e.target.value)} />
        {error && <p role="alert" className="cloud-error">{error}</p>}
        <button className="cloud-primary" disabled={!online || busy || !prompt.trim()}>{busy ? "Making it…" : "Make this bot"} <ChevronRight size={17} aria-hidden /></button>
      </form>
    </Sheet>
  );
}
