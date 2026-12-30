import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { Bot } from "../../api";
import { indexSessionsByBot, selectBotRailStatus } from "../store/selectors";
import { useAppearance } from "../store/appearance";
import { store, useStore } from "../store/clientStore";
import { botPalette } from "../store/humanize";
import type { BotMoodState, DayMark } from "../store/types";
import { BotMark } from "../ui/BotMark";
import { botMenuFrom, openBotMenu } from "../ui/botMenuAt";
import { Cloud, useMusing } from "../room/ThoughtCloud";
import { humanizeStep } from "../store/humanize";
import { stepWord } from "../store/thoughtLine";
import type { Label, World, WorldMode } from "./engine";
import { kickPortraits } from "./portraits";
import { subscribeWorld, worldFailed, worldRuns } from "./support";
import "./world.css";

const NO_MARKS: DayMark[] = [];

/** Set once the 3D code is here, so the next stage has the world in its first frame. */
let loaded: typeof import("./engine") | null = null;

/** Tells the world what one bot is doing. Renders nothing, and wakes only when that bot changes. */
const Pulse = memo(function Pulse({ id, world }: { id: string; world: World }) {
  const status = useStore(useCallback((s) => selectBotRailStatus(s, id), [id]));
  const running = useRef<string | null>(null);
  useEffect(() => {
    world.setState(id, status.state);
    const { sessions, sessionDetails } = store.getState();
    const list = indexSessionsByBot(sessions).get(id) ?? [];
    const statusOf = (s: (typeof list)[number]) => sessionDetails[s.id]?.status ?? s.status;
    if (status.state === "working") {
      let found: string | null = null;
      for (let i = list.length - 1; i >= 0; i--) {
        const s = list[i]!;
        if (s.origin !== "checkin" && statusOf(s) === "running") {
          found = s.id;
          break;
        }
      }
      running.current = found;
      return;
    }
    // Paper flies only for a job that this page saw running and that is now done.
    const prevId = running.current;
    running.current = null;
    if (!prevId) return;
    const last = list.find((s) => s.id === prevId && s.origin !== "checkin");
    if (last && statusOf(last) === "done") world.celebrate(id);
  }, [world, id, status.state]);
  return null;
});

const IslandLabel = memo(function IslandLabel({ bot, onPick, place }: { bot: Bot; onPick: (id: string) => void; place: (id: string, el: HTMLElement | null) => void }) {
  const status = useStore(useCallback((s) => selectBotRailStatus(s, bot.id), [bot.id]));
  return (
    <button type="button" className="tm-island-label" ref={useCallback((el: HTMLElement | null) => place(bot.id, el), [place, bot.id])} onClick={() => onPick(bot.id)} onContextMenu={(e) => botMenuFrom(bot.id, e)}>
      <span className="tm-island-name">{bot.name}</span>
      <span className="tm-island-state">{status.runningStartedAt !== null ? "Working" : status.line}</span>
    </button>
  );
});

/** One word over the bot's head: what its last step was, or that it is thinking. The sentence itself is in the conversation. */
const Mull = memo(function Mull({ id, world }: { id: string; world: World }) {
  const spot = useRef<HTMLDivElement>(null);
  const word = useStore(useCallback((s) => {
    const list = indexSessionsByBot(s.sessions).get(id);
    if (!list) return "";
    for (let i = list.length - 1; i >= 0; i--) {
      const x = list[i]!;
      if ((s.sessionDetails[x.id]?.status ?? x.status) === "running") {
        const step = s.sessionDetails[x.id]?.steps?.at(-1);
        return step ? stepWord(humanizeStep(step.tool, step.summary)) : "";
      }
    }
    return "";
  }, [id]));
  const musing = useMusing(!word);
  useEffect(() => {
    let lastX = Number.NaN;
    let lastY = Number.NaN;
    world.setHead((x, y) => {
      if (!spot.current) return;
      if (Math.abs(x - lastX) < 0.5 && Math.abs(y - lastY) < 0.5) return;
      lastX = x;
      lastY = y;
      spot.current.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`;
    });
    return () => world.setHead(null);
  }, [world]);
  const text = `${word || musing}…`;
  return (
    <div ref={spot} className="tm-mull" aria-hidden data-testid="mull">
      <Cloud><span key={text} className="tm-cloud-line">{text}</span></Cloud>
    </div>
  );
});

/** Only while it works. */
const MullWhenBusy = memo(function MullWhenBusy({ id, world }: { id: string; world: World }) {
  const busy = useStore(useCallback((s) => selectBotRailStatus(s, id).state === "working", [id]));
  return busy ? <Mull id={id} world={world} /> : null;
});

export const WorldStage = memo(function WorldStage({
  botId,
  mode,
  mood,
  marks = NO_MARKS,
  onMark,
  onPick,
  onWorld,
}: {
  botId: string;
  mode: WorldMode;
  /** Set while talking, when the voice decides how the bot stands. */
  mood?: BotMoodState;
  marks?: DayMark[];
  onMark?: (mark: DayMark) => void;
  onPick?: (id: string) => void;
  onWorld?: (world: World | null) => void;
}) {
  const storeReady = useStore((s) => s.ready);
  const roomPainted = useStore(
    useCallback(
      (s) => {
        if (!s.ready) return false;
        const list = indexSessionsByBot(s.sessions).get(botId);
        if (!list || list.length === 0) return true;
        const latest = list[list.length - 1];
        return Boolean(latest && s.sessionDetails[latest.id]);
      },
      [botId],
    ),
  );
  const [stageReady, setStageReady] = useState(() => loaded !== null);
  useEffect(() => {
    if (stageReady || !storeReady) return;
    // Let the initial room's first turns paint before WebGL2 + PMREM init runs (capped at 150 ms for slow remotes).
    if (roomPainted) {
      const raf = requestAnimationFrame(() => setStageReady(true));
      return () => cancelAnimationFrame(raf);
    }
    const timer = window.setTimeout(() => setStageReady(true), 150);
    return () => window.clearTimeout(timer);
  }, [stageReady, storeReady, roomPainted]);

  const getRuns = useCallback(() => (stageReady ? worldRuns() : false), [stageReady]);
  const runs = useSyncExternalStore(subscribeWorld, getRuns);
  const { resolvedTheme, reducedMotion } = useAppearance();
  const bots = useStore((s) => s.bots);
  const host = useRef<HTMLDivElement>(null);
  const [world, setWorld] = useState<World | null>(null);
  const labels = useRef(new Map<string, HTMLElement>());
  const firstBot = useRef(botId);

  useLayoutEffect(() => {
    if (!runs) return;
    let live = true;
    let mine: World | null = null;
    const el = host.current;
    const take = (engine: typeof import("./engine")) => {
      loaded = engine;
      if (!live || !el) return;
      mine = engine.theWorld();
      mine.attach(el);
      setWorld(mine);
      onWorld?.(mine);
      kickPortraits();
    };
    if (loaded) take(loaded);
    else {
      // The graphics card, the light and the first island get ready side by side.
      const first = store.getState().bots.find((b) => b.id === firstBot.current);
      const look = first && botPalette(first);
      if (look) void import("./meshPool").then((m) => m.begin(look.shape, look.accent, first.id));
      void Promise.all([import("./engine"), import("./roomLight").then((m) => m.fetchRoomLight())]).then(([engine]) => take(engine)).catch(worldFailed);
    }
    return () => {
      live = false;
      if (el) mine?.detach(el);
      setWorld(null);
      onWorld?.(null);
    };
  }, [runs, onWorld]);

  const worldBots = useMemo(
    () =>
      bots.map((b) => {
        const p = botPalette(b);
        return { id: b.id, shape: p.shape, body: p.body, accent: p.accent };
      }),
    [bots],
  );

  // Order matters here: the bots and the light come before the camera.
  useEffect(() => world?.setStill(reducedMotion), [world, reducedMotion]);
  useEffect(() => world?.setBots(worldBots), [world, worldBots]);
  useEffect(() => world?.focus(botId), [world, botId]);
  useEffect(() => world?.setTheme(resolvedTheme), [world, resolvedTheme]);
  useEffect(() => world?.setMode(mode), [world, mode]);
  useEffect(() => {
    if (mode !== "talk") world?.setMarks(marks, onMark ?? (() => undefined));
  }, [world, marks, onMark, mode]);
  useEffect(() => {
    if (mode !== "talk") world?.setPick(onPick ?? null, onPick ? openBotMenu : null);
  }, [world, onPick, mode]);
  useEffect(() => {
    if (!world || !mood) return;
    world.setMood(mood);
  }, [world, mood]);
  useEffect(() => {
    if (!world || mode !== "talk") return;
    return () => {
      world.setMood(null);
      world.setLevel(0);
      world.setMode("room");
    };
  }, [world, mode]);

  const place = useCallback((id: string, el: HTMLElement | null) => {
    if (el) labels.current.set(id, el);
    else labels.current.delete(id);
  }, []);
  useEffect(() => {
    if (!world || mode !== "overview") return;
    const prevPos = new Map<string, { x: number; y: number }>();
    world.setLabels((list: Label[]) => {
      for (const l of list) {
        const el = labels.current.get(l.id);
        if (!el) continue;
        const prev = prevPos.get(l.id);
        if (prev && Math.abs(l.x - prev.x) < 0.5 && Math.abs(l.y - prev.y) < 0.5) continue;
        if (prev) {
          prev.x = l.x;
          prev.y = l.y;
        } else {
          prevPos.set(l.id, { x: l.x, y: l.y });
        }
        el.style.transform = `translate(${l.x.toFixed(1)}px, ${l.y.toFixed(1)}px) translateX(-50%)`;
      }
    });
    return () => world.setLabels(null);
  }, [world, mode]);

  const bot = bots.find((b) => b.id === botId) ?? null;
  return (
    <div ref={host} className={`tm-world ${world ? "is-live" : ""}`} data-mode={mode} data-testid="world">
      {!runs && <span className="tm-world-flat"><BotMark bot={bot} size={168} state={mood ?? "rest"} /></span>}
      {world && mode !== "talk" && bots.map((b) => <Pulse key={b.id} id={b.id} world={world} />)}
      {world && mode === "room" && <MullWhenBusy key={botId} id={botId} world={world} />}
      {world && mode === "overview" && onPick && (
        <div className="tm-island-labels">
          {bots.map((b) => <IslandLabel key={b.id} bot={b} onPick={onPick} place={place} />)}
        </div>
      )}
    </div>
  );
});
