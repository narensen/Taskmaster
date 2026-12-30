import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { api, type Bot } from "../../api";
import { VoiceController, type VoicePhase } from "../../voice";
import { getBotSessions, useRoomStore } from "../room/roomSelectors";
import { everywhere, lastPress, leaveColour, still, timing } from "../motion/move";
import { SOFT } from "../motion/spring";
import { store } from "../store/clientStore";
import { catchUpText, formatPosted, humanizeFailure, humanizeStep, isBotFirst, isNonUserSession, nonUserSessionLabel } from "../store/humanize";
import type { BotMoodState } from "../store/types";
import { HandoffAsk } from "../ui/AskView";
import { BotMark } from "../ui/BotMark";
import { NextMarkdown } from "../ui/NextMarkdown";
import { WindowButtons } from "../ui/WindowBar";
import type { World } from "../world/engine";
import { WorldStage } from "../world/WorldStage";
import "./talk.css";

/** Said when the answer is taking a while, once for each thing asked. */
const ACK_AFTER_MS = 2200;
const SPOKEN_LIMIT = 420;
const POINTS = 160;
const LEVEL_EPSILON = 0.002;

const FLAT = "M0 40L1000 40";

/** 160 points, once a frame, only while there is sound. */
function wavePath(t: number, level: number): string {
  let d = "";
  for (let i = 0; i <= POINTS; i++) {
    const x = i / POINTS;
    const away = Math.abs(x - 0.5) * 2;
    // Flat under the bot's feet, strongest beside it, calm at the edges.
    const reach = Math.sin(Math.PI * Math.min(1, Math.max(0, (away - 0.1) / 0.8)));
    const y = 40 + Math.sin(away * 26 - t / 130) * reach * level * 34;
    d += `${i ? "L" : "M"}${(x * 1000).toFixed(1)} ${y.toFixed(2)}`;
  }
  return d;
}

function isMotionReduced(): boolean {
  if (typeof window === "undefined") return false;
  return (
    document.documentElement.dataset.motion === "reduced" ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

/** The spoken part of a reply: whole sentences up to a limit. The rest is in the chat. */
export function spokenPart(reply: string): string {
  const text = reply.trim();
  if (text.length <= SPOKEN_LIMIT) return text;
  const cut = text.slice(0, SPOKEN_LIMIT);
  const end = Math.max(cut.lastIndexOf(". "), cut.lastIndexOf("! "), cut.lastIndexOf("? "), cut.lastIndexOf("\n"));
  return `${cut.slice(0, end > 80 ? end + 1 : SPOKEN_LIMIT).trim()} The rest is in the chat.`;
}

export default function TalkView({ bot, botId, botName, onClose }: { bot: Bot | null; botId: string; botName: string; onClose: () => void }) {
  const [phase, setPhase] = useState<VoicePhase>("idle");
  const [heard, setHeard] = useState("");
  const [interim, setInterim] = useState("");
  const [saying, setSaying] = useState("");
  const [problem, setProblem] = useState("");
  const [asked, setAsked] = useState(false);
  const [slowEars, setSlowEars] = useState(false);
  const voice = useRef<VoiceController | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const pause = useRef<number | undefined>(undefined);
  const markRef = useRef<HTMLSpanElement>(null);
  const mouthRef = useRef<HTMLSpanElement>(null);
  const world = useRef<World | null>(null);
  const [live, setLive] = useState(false);
  const liveRef = useRef(false);
  const onWorld = useCallback((w: World | null) => {
    world.current = w;
    const isLive = w !== null;
    liveRef.current = isLive;
    setLive(isLive);
  }, []);
  const wave = useRef<SVGPathElement>(null);
  const level = useRef(0);
  const wakeAnim = useRef<(() => void) | null>(null);
  /** What the person waits for: a turn that has just been asked for, or one that runs. */
  const awaiting = useRef<{ before?: string | null; id?: string } | null>(null);
  const alive = useRef(true);
  /** What the bot still has to say. It never talks over the person. */
  const toSay = useRef<string[]>([]);
  const talking = useRef(false);
  const cutInAt = useRef(-Infinity);
  const stopped = useRef<string | null>(null);

  const { running, lastAsked, session, news, status } = useRoomStore(
    useCallback(
      (s) => {
        const list = getBotSessions(s.sessions, botId);
        const curRunning = list.findLast((x) => (s.sessionDetails[x.id]?.status ?? x.status) === "running");
        const curLastAsked = list.findLast((x) => !isNonUserSession(x));
        // What the bot starts by itself while someone waits is never taken for their answer.
        const own = curRunning && !isBotFirst(curRunning) ? curRunning : undefined;
        const awaitedId = awaiting.current?.id ?? (own && own.id !== stopped.current && !awaiting.current ? own.id : undefined);
        const latest = awaitedId
          ? list.find((x) => x.id === awaitedId)
          : asked
            ? curLastAsked
            : curRunning ?? list.findLast((x) => !isBotFirst(x));
        const curSession = latest ? s.sessionDetails[latest.id] : undefined;
        const curStatus = curSession?.status ?? latest?.status;
        const last = list[list.length - 1];
        const curNews = last && isBotFirst(last) ? s.sessionDetails[last.id] : undefined;
        return { running: curRunning, lastAsked: curLastAsked, session: curSession, news: curNews, status: curStatus };
      },
      [botId, asked],
    ),
    (a, b) =>
      a.running === b.running &&
      a.lastAsked === b.lastAsked &&
      a.session === b.session &&
      a.news === b.news &&
      a.status === b.status,
  );
  const own = running && !isBotFirst(running) ? running : undefined;
  if (own && own.id !== stopped.current && !awaiting.current) awaiting.current = { id: own.id };
  const runningId = useRef<string | null>(null);
  runningId.current = running?.id ?? null;
  const lastAskedId = useRef<string | null>(null);
  lastAskedId.current = lastAsked?.id ?? null;
  const needs = session?.status === "needs_human" && session.handoff ? session.handoff : null;
  const needsRef = useRef(false);
  needsRef.current = !!needs;

  const listen = useCallback(async () => {
    if (!alive.current || !voice.current) return;
    setInterim("");
    await voice.current.startListening({ autoVad: true, vadEndpointMs: pause.current });
  }, []);

  /** Says what is waiting, one after the other, each once the person has finished. Then it listens. */
  const say = useCallback(async (text: string) => {
    toSay.current.push(text);
    if (talking.current) return;
    talking.current = true;
    while (alive.current && voice.current && toSay.current.length) {
      if (voice.current.hearing) {
        await new Promise((r) => window.setTimeout(r, 120));
        continue;
      }
      const next = toSay.current.shift()!;
      setSaying(next);
      await voice.current.speak(next, { botId, bargeInMonitor: !needsRef.current });
      // Whoever cuts in has the microphone already.
      if (voice.current && voice.current.getPhase() !== "idle") cutInAt.current = performance.now();
    }
    talking.current = false;
    if (alive.current && !needsRef.current && voice.current?.getPhase() === "idle") await listen();
  }, [botId, listen]);

  const onHeard = useCallback(async (raw: string) => {
    if (!alive.current) return;
    const text = raw.trim();
    setInterim("");
    // The microphone opens again at once. The bot answers when it can, and the person may go on.
    void listen();
    if (!text) return;
    setProblem("");
    setHeard(text);
    setSaying("");
    const busy = runningId.current;
    // Said over the bot's voice, "stop" is for the voice. The work goes on.
    if (/^(okay |ok )?(stop|wait|quiet|be quiet|hold on|shush)[.!]?$/i.test(text) && performance.now() - cutInAt.current < 6000) return;
    if (/^(stop|cancel)( it| that| working| the work| everything)?[.!]?$/i.test(text) && busy) {
      stopped.current = busy;
      awaiting.current = null;
      setAsked(false);
      await store.stopSession(busy);
      return void say("Stopped.");
    }
    try {
      const answer = busy ? await store.talkTo(busy, text) : null;
      if (answer !== null) return void say(answer);
      awaiting.current = { before: lastAskedId.current };
      setAsked(true);
      if (await store.sendMessage(botId, text)) return;
    } catch {
      // Told below.
    }
    if (!busy) awaiting.current = null;
    setAsked(false);
    setProblem("That didn’t reach your computer. Say it again.");
  }, [botId, listen, say]);

  const heardRef = useRef(onHeard);
  heardRef.current = onHeard;

  useLayoutEffect(() => {
    alive.current = true;
    // The room is let go once the colour has covered it.
    const covered = window.setTimeout(() => { document.documentElement.dataset.talkOpen = "true"; }, still() || !lastPress() ? 0 : timing(SOFT).duration);
    const vc = new VoiceController({
      onPhase: setPhase,
      onInterim: setInterim,
      onLevel: (n) => {
        level.current = n;
        world.current?.setLevel(n > LEVEL_EPSILON ? Math.min(1, n) : 0);
        if (!liveRef.current && n > LEVEL_EPSILON) wakeAnim.current?.();
      },
      onTranscript: (text) => void heardRef.current(text),
      onError: (message) => setProblem(message),
    });
    vc.converse();
    voice.current = vc;
    const opener = document.activeElement as HTMLElement | null;
    const el = dialog.current;
    if (el && !el.open) {
      el.showModal();
      // Otherwise the first button has the focus, and that one hides the window.
      el.focus();
    }
    void api.voiceWarm().catch(() => {});
    void api.computerSettings()
      .then((s) => {
        pause.current = s.voice_endpoint_ms;
        if (pause.current) vc.setVadEndpointMs(pause.current);
      })
      .catch(() => {});
    void vc.startListening({ autoVad: true });
    return () => {
      alive.current = false;
      window.clearTimeout(covered);
      delete document.documentElement.dataset.talkOpen;
      vc.dispose();
      voice.current = null;
      window.setTimeout(() => {
        el?.close();
        opener?.focus?.();
      });
    };
  }, []);

  // The bot's colour fills the window from the button that was pressed, and goes back into it.
  useLayoutEffect(() => {
    const el = dialog.current;
    const from = lastPress();
    if (!el || !from) return;
    let colour = "";
    const at = `at ${from.x}px ${from.y}px`;
    const far = Math.hypot(Math.max(from.x, window.innerWidth - from.x), Math.max(from.y, window.innerHeight - from.y));
    const open = { clipPath: `circle(${far}px ${at})` };
    const shut = { clipPath: `circle(18px ${at})` };
    // The dialog opens in the effect above, in this same commit.
    queueMicrotask(() => {
      colour = getComputedStyle(el).background;
      if (!still()) el.animate([shut, open], timing(SOFT));
    });
    return () => {
      if (el.isConnected && colour && !still()) leaveColour(colour, everywhere(), [open, { ...shut, opacity: 1, offset: 0.92 }, { ...shut, opacity: 0 }], 340);
    };
  }, []);

  // The turn that was asked for has ended, or needs the person.
  useEffect(() => {
    const waiting = awaiting.current;
    if (!waiting || !session || (!waiting.id && session.id === waiting.before)) return;
    if (session.status === "running") {
      waiting.id = session.id;
      return;
    }
    if (session.status === "needs_human") {
      waiting.id = session.id;
      setAsked(false);
      if (session.handoff && saying !== session.handoff.reason) {
        void voice.current?.abortListening();
        void say(session.handoff.reason);
      }
      return;
    }
    awaiting.current = null;
    setAsked(false);
    const reply = session.final_reply?.trim();
    // A note can turn the work into a new turn. That one has the answer.
    if (reply?.startsWith("Redirected: ")) return;
    void say(reply ? spokenPart(reply) : humanizeFailure(session));
  }, [session, saying, say]);

  // Answered with a tap: the conversation goes on.
  const hadNeeds = useRef(false);
  useEffect(() => {
    if (hadNeeds.current && !needs && voice.current?.getPhase() === "idle") void listen();
    hadNeeds.current = !!needs;
  }, [needs, listen]);

  // One short word while the work goes on, so silence never feels like a dropped call.
  useEffect(() => {
    if (!asked) return;
    const t = window.setTimeout(() => {
      if (awaiting.current && !voice.current?.hearing && voice.current?.getPhase() !== "speaking") void say("On it.");
    }, ACK_AFTER_MS);
    return () => window.clearTimeout(t);
  }, [asked, say]);

  // Speech answers in a fraction of a second once loaded, so a long wait is the model arriving.
  useEffect(() => {
    setSlowEars(false);
    if (phase !== "processing") return;
    const t = window.setTimeout(() => setSlowEars(true), 3000);
    return () => window.clearTimeout(t);
  }, [phase]);

  const working = status === "running" || asked;
  const mood: BotMoodState =
    phase === "speaking" ? "speaking" : phase === "listening" && (interim || !working) ? "listening" : needs ? "waiting" : working || phase === "processing" ? "working" : "rest";
  const moodRef = useRef<BotMoodState>(mood);
  moodRef.current = mood;

  // Clear any inline level transforms when switching away from listening/speaking.
  useEffect(() => {
    if (mood !== "listening" && mood !== "speaking" && markRef.current) {
      markRef.current.style.transform = "";
    }
    if (mood !== "speaking" && mouthRef.current) {
      mouthRef.current.style.transform = "";
    }
  }, [mood]);

  // The wave, the bounce and the mouth follow the voice in 2D mode. When 3D is live, the 2D mark and wave are hidden.
  useEffect(() => {
    if (live) {
      wakeAnim.current = null;
      return;
    }
    let frame = 0;
    let eased = 0;
    let reduced = isMotionReduced();

    const resetVisuals = () => {
      wave.current?.setAttribute("d", FLAT);
      if (markRef.current) markRef.current.style.transform = "";
      if (mouthRef.current) mouthRef.current.style.transform = "";
    };

    const stop = () => {
      if (frame) {
        cancelAnimationFrame(frame);
        frame = 0;
      }
    };

    const tick = (t: number) => {
      frame = 0;
      if (document.hidden || liveRef.current) {
        eased = 0;
        resetVisuals();
        return;
      }
      eased += (level.current - eased) * 0.22;
      if (level.current <= LEVEL_EPSILON && eased < LEVEL_EPSILON) {
        eased = 0;
        resetVisuals();
        return;
      }
      if (!reduced) wave.current?.setAttribute("d", wavePath(t, eased));
      const curMood = moodRef.current;
      if (markRef.current) {
        if (curMood === "listening") {
          markRef.current.style.transform = `rotate(-3deg) scale(${(1 + eased * 0.05).toFixed(4)})`;
        } else if (curMood === "speaking") {
          markRef.current.style.transform = `translateY(${(eased * -9).toFixed(2)}px)`;
        } else {
          markRef.current.style.transform = "";
        }
      }
      if (mouthRef.current && curMood === "speaking") {
        mouthRef.current.style.transform = `scaleY(${(0.2 + eased * 1.6).toFixed(4)})`;
      }
      frame = requestAnimationFrame(tick);
    };

    const start = () => {
      if (frame || document.hidden || liveRef.current) return;
      reduced = isMotionReduced();
      frame = requestAnimationFrame(tick);
    };

    wakeAnim.current = start;
    const onVisibility = () => {
      if (document.hidden) {
        stop();
      } else if (level.current > LEVEL_EPSILON || eased > LEVEL_EPSILON) {
        start();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      wakeAnim.current = null;
      document.removeEventListener("visibilitychange", onVisibility);
      stop();
    };
  }, [live]);
  const step = status === "running" ? session?.steps[session.steps.length - 1] : undefined;
  const doing = step ? humanizeStep(step.tool, step.summary) : "Thinking";
  const line = needs
    ? "Needs your answer"
    : phase === "listening"
      ? "Listening"
      : phase === "speaking"
        ? "Just talk to cut in"
        : phase === "processing"
          ? slowEars ? "Loading speech. The first time can take a minute" : "Got it"
          : working
            ? doing
            : problem ? "Tap to try again" : "Tap to talk";

  const tap = () => {
    // Approvals are tapped below. Speaking never answers one.
    if (needs) return;
    setProblem("");
    if (phase === "listening") void voice.current?.stopListening();
    else {
      cutInAt.current = performance.now();
      void listen();
    }
  };

  return (
    <dialog
      className={`tm-talk ${live ? "is-live" : ""}`}
      aria-label={`Talk to ${botName}`}
      ref={dialog}
      tabIndex={-1}
      data-testid="talk-view"
      data-mood={mood}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
    >
      <WindowButtons />
      <button type="button" className="tm-icon-btn tm-talk-close" aria-label="End conversation" data-tip="End conversation" onClick={onClose}>
        <X size={20} strokeWidth={1.7} aria-hidden />
      </button>

      <div className="tm-talk-heard">{interim || heard}</div>

      <div className="tm-talk-ground">
        <WorldStage botId={botId} mode="talk" mood={mood} onWorld={onWorld} />
        <button type="button" className="tm-talk-bot" onClick={tap} aria-label={line}>
          {!live && <BotMark bot={bot} state={mood} size={220} markRef={markRef} mouthRef={mouthRef} />}
        </button>
        {!live && <svg className="tm-talk-line" viewBox="0 0 1000 80" preserveAspectRatio="none" aria-hidden>
          <path ref={wave} d={FLAT} vectorEffect="non-scaling-stroke" />
        </svg>}
      </div>

      <div className="tm-talk-foot">
        <p className="tm-talk-state" role="status">{line}</p>
        {working && !needs && line !== doing && (
          <p className="tm-talk-work" data-testid="talk-work"><span className="tm-talk-pulse" aria-hidden />{doing}</p>
        )}
        {needs ? (
          <div className="tm-talk-ask">
            <HandoffAsk sessionId={session!.id} handoff={needs} onResolved={() => undefined} />
          </div>
        ) : (
          <>
            <p className="tm-talk-saying" aria-live="polite">{problem || saying}</p>
            {news?.final_reply && !problem && !saying && !heard && !interim && (
              <section className="tm-talk-news" aria-label={nonUserSessionLabel(news)} data-testid="talk-news">
                <p className="tm-talk-news-title">
                  <strong>{nonUserSessionLabel(news)}</strong>{" "}
                  <span className="tm-tabular">{formatPosted(news.created_at * 1000)}</span>
                </p>
                <NextMarkdown text={catchUpText(news.final_reply)} />
              </section>
            )}
          </>
        )}
      </div>
    </dialog>
  );
}
