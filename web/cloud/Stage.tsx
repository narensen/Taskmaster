import { memo, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";
import type { World } from "../src/next/world/engine";
import { kickPortraits } from "../src/next/world/portraits";
import { subscribeWorld, worldFailed, worldRuns } from "../src/next/world/support";
import "../src/next/world/world.css";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import { preferLiteAvatars } from "../src/liteDevice";
import { Face, lookOf, moodOf, type Portrait } from "./Face";
import { calm, touch } from "./feel";
import { lineOf } from "./model";

/** How far, or how fast in px a ms, a swipe goes before it means the next bot. */
const FAR = 56;
const FAST = 0.35;

/** The bots' islands, one in front. A swipe goes to the next one, a tap on a neighbour goes there, and a tap on the one in front opens it. From above, all of them. */
export const Stage = memo(function Stage({ bots, botId, latest, dark, map, pick, open }: {
  bots: Portrait[];
  botId: string;
  latest: Map<string, ComputerSessionSummary>;
  dark: boolean;
  /** All islands at once. */
  map: boolean;
  pick: (id: string) => void;
  open: (id: string) => void;
}) {
  const runs = useSyncExternalStore(subscribeWorld, worldRuns) && !preferLiteAvatars();
  const host = useRef<HTMLDivElement>(null);
  const [world, setWorld] = useState<World | null>(null);

  useEffect(() => {
    const el = host.current;
    if (!runs || !el) return;
    let live = true;
    let mine: World | null = null;
    // The names are drawn first. Building an island takes a phone's processor for a moment.
    void new Promise<void>((go) => requestAnimationFrame(() => setTimeout(go, 0)))
      .then(() => import("../src/next/world/engine"))
      .then(({ theWorld }) => {
        if (!live) return;
        mine = theWorld();
        mine.attach(el);
        setWorld(mine);
        kickPortraits();
      })
      .catch(worldFailed);
    return () => {
      live = false;
      mine?.detach(el);
      setWorld(null);
    };
  }, [runs]);

  // The bots and the light come before the camera.
  useEffect(() => world?.setStill(calm()), [world]);
  useEffect(() => {
    world?.setBots(bots.map((b) => {
      const look = lookOf(b);
      return { id: b.id, shape: look.shape, body: look.body, accent: look.accent };
    }));
  }, [world, bots]);
  useEffect(() => world?.focus(botId), [world, botId]);
  useEffect(() => world?.setTheme(dark ? "dark" : "light"), [world, dark]);
  useEffect(() => world?.setMode(map ? "overview" : "room"), [world, map]);
  useEffect(() => () => world?.setMode("room"), [world]);
  const labels = useRef(new Map<string, HTMLElement>());
  useEffect(() => {
    if (!world || !map) return;
    world.setLabels((list) => {
      for (const l of list) {
        const el = labels.current.get(l.id);
        if (el) el.style.transform = `translate(${l.x.toFixed(1)}px, ${l.y.toFixed(1)}px) translateX(-50%)`;
      }
    });
    return () => world.setLabels(null);
  }, [world, map]);
  const worked = useRef(new Set<string>());
  useEffect(() => {
    if (!world) return;
    // Bots once per change of the list, not per poll.
    for (const b of bots) {
      const s = latest.get(b.id);
      const mood = moodOf(s);
      world.setState(b.id, mood);
      if (mood === "working") worked.current.add(b.id);
      else if (worked.current.delete(b.id) && s?.status === "done") world.celebrate(b.id);
    }
  }, [world, bots, latest]);

  const drag = useRef<{ id: number; x: number; y: number; t: number; way?: "x" | "y" } | null>(null);
  const step = (by: number) => {
    const at = bots.findIndex((b) => b.id === botId);
    const next = bots[at + by];
    if (!next) return;
    touch("tick");
    pick(next.id);
  };
  const go = (id: string) => { touch("tick"); pick(id); };
  const at = bots.findIndex((b) => b.id === botId);
  const bot = bots[at];
  return (
    <div
      ref={host}
      className="ph-stage tm-world"
      data-live={world ? "" : undefined}
      onPointerDown={(e) => {
        if ((e.target as Element).closest("button")) return;
        drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY, t: e.timeStamp };
      }}
      onPointerMove={(e) => {
        const from = drag.current;
        if (!from || from.id !== e.pointerId) return;
        const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
        if (!from.way && Math.hypot(dx, dy) > 8) from.way = Math.abs(dx) > Math.abs(dy) ? "x" : "y";
        // The island turns under the finger, and less the further it goes.
        if (from.way === "x") world?.sway(-0.5 * Math.tanh(dx / 190));
      }}
      onPointerCancel={() => { drag.current = null; world?.sway(null); }}
      onPointerUp={(e) => {
        const from = drag.current;
        drag.current = null;
        if (!from || from.id !== e.pointerId) return;
        if (map) {
          world?.sway(null);
          const id = from.way ? null : world?.at(e.nativeEvent);
          if (id) go(id);
          return;
        }
        const dx = e.clientX - from.x;
        const speed = Math.abs(dx) / Math.max(1, e.timeStamp - from.t);
        if (Math.abs(dx) > Math.abs(e.clientY - from.y) && (Math.abs(dx) > FAR || (Math.abs(dx) > 18 && speed > FAST))) {
          const by = dx < 0 ? 1 : -1;
          if (bots[at + by]) step(by);
          else world?.sway(null);
        } else if (!from.way) {
          const id = world?.at(e.nativeEvent) ?? botId;
          if (id === botId) open(botId);
          else go(id);
        } else world?.sway(null);
      }}
    >
      {map && (runs ? (
        <div className="ph-map-names">
          {bots.map((b) => (
            <button
              type="button" key={b.id} aria-label={"Go to " + b.name} aria-current={b.id === botId || undefined}
              ref={(el) => { if (el) labels.current.set(b.id, el); else labels.current.delete(b.id); }} onClick={() => go(b.id)}
            >
              <b>{b.name}</b><small data-mood={moodOf(latest.get(b.id))}>{lineOf(latest.get(b.id)) || "Ready"}</small>
            </button>
          ))}
        </div>
      ) : (
        <div className="ph-map-flat">
          {bots.map((b) => <button type="button" key={b.id} aria-label={"Go to " + b.name} onClick={() => go(b.id)}><Face bot={b} size={84} state={moodOf(latest.get(b.id))} /><b>{b.name}</b></button>)}
        </div>
      ))}
      {!map && bots.length > 1 && (
        <>
          <button type="button" className="ph-turn" data-way="back" aria-label="The island before" disabled={at <= 0} onClick={() => step(-1)}><ChevronLeft size={22} aria-hidden /></button>
          <button type="button" className="ph-turn" data-way="on" aria-label="The next island" disabled={at >= bots.length - 1} onClick={() => step(1)}><ChevronRight size={22} aria-hidden /></button>
        </>
      )}
      {!runs && !map && bot && <span className="ph-flat" key={bot.id}><Face bot={bot} size={172} state={moodOf(latest.get(bot.id))} /></span>}
    </div>
  );
});
