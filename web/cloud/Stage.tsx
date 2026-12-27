import { memo, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { World } from "../src/next/world/engine";
import { subscribeWorld, worldFailed, worldRuns } from "../src/next/world/support";
import "../src/next/world/world.css";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import { preferLiteAvatars } from "../src/liteDevice";
import { Face, lookOf, moodOf, type Portrait } from "./Face";
import { calm, touch } from "./feel";

/** How far, or how fast in px a ms, a swipe goes before it means the next bot. */
const FAR = 56;
const FAST = 0.35;

/** The bots' islands, one in front. A swipe goes to the next one and a tap opens it. */
export const Stage = memo(function Stage({ bots, botId, latest, dark, pick, open }: {
  bots: Portrait[];
  botId: string;
  latest: Map<string, ComputerSessionSummary>;
  dark: boolean;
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

  const drag = useRef<{ id: number; x: number; y: number; t: number } | null>(null);
  const step = (by: number) => {
    const at = bots.findIndex((b) => b.id === botId);
    const next = bots[at + by];
    if (!next) return;
    touch("tick");
    pick(next.id);
  };
  const bot = bots.find((b) => b.id === botId);
  return (
    <div
      ref={host}
      className="ph-stage tm-world"
      data-live={world ? "" : undefined}
      onPointerDown={(e) => { drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY, t: e.timeStamp }; }}
      onPointerCancel={() => { drag.current = null; }}
      onPointerUp={(e) => {
        const from = drag.current;
        drag.current = null;
        if (!from || from.id !== e.pointerId) return;
        const dx = e.clientX - from.x;
        const speed = Math.abs(dx) / Math.max(1, e.timeStamp - from.t);
        if (Math.abs(dx) > Math.abs(e.clientY - from.y) && (Math.abs(dx) > FAR || (Math.abs(dx) > 18 && speed > FAST))) step(dx < 0 ? 1 : -1);
        else if (Math.hypot(dx, e.clientY - from.y) < 10) open(botId);
      }}
    >
      {!runs && bot && <span className="ph-flat" key={bot.id}><Face bot={bot} size={172} state={moodOf(latest.get(bot.id))} /></span>}
    </div>
  );
});
