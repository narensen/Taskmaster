import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { X } from "lucide-react";
import { api, type Bot } from "../../api";
import { VoiceController, type VoicePhase } from "../../voice";
import { store, useStore } from "../store/clientStore";
import { catchUpText, formatPosted, humanizeFailure, humanizeStep, isBotFirst, isNonUserSession, nonUserSessionLabel } from "../store/humanize";
import { indexSessionsByBot } from "../store/selectors";
import type { BotMoodState } from "../store/types";
import { HandoffAsk } from "../ui/AskView";
import { BotMark } from "../ui/BotMark";
import { NextMarkdown } from "../ui/NextMarkdown";
import { WindowButtons } from "../ui/WindowBar";
import "./talk.css";

/** Said when the answer is taking a while, once for each thing asked. */
const ACK_AFTER_MS = 2200;
const SPOKEN_LIMIT = 420;
const POINTS = 160;
const LEVEL_EPSILON = 0.002;

function buildWavePath(phaseOffset: number): string {
  let d = "";
  for (let i = 0; i <= POINTS; i++) {
    const x = i / POINTS;
    const away = Math.abs(x - 0.5) * 2;
    // Flat under the bot's feet, strongest beside it, calm at the edges.
    const reach = Math.sin(Math.PI * Math.min(1, Math.max(0, (away - 0.1) / 0.8)));
    const y = 40 + Math.sin(away * 26 + phaseOffset) * reach * 34;
    d += `${i ? "L" : "M"}${(x * 1000).toFixed(1)} ${y.toFixed(2)}`;
  }
  return d;
}

const WAVE_A_D = buildWavePath(0);
const WAVE_B_D = buildWavePath(Math.PI / 2);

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
  const sessions = useStore((s) => s.sessions);
  const details = useStore((s) => s.sessionDetails);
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
  const baseLine = useRef<HTMLSpanElement>(null);
  const waveA = useRef<SVGSVGElement>(null);
  const waveB = useRef<SVGSVGElement>(null);
  const level = useRef(0);
  const wakeAnim = useRef<(() => void) | null>(null);
  const awaiting = useRef<{ before: string | null } | null>(null);
  const alive = useRef(true);

  /** The running job a spoken note was added to. Its end is the answer. */
  const [steered, setSteered] = useState<string | null>(null);
  const list = useMemo(() => indexSessionsByBot(sessions).get(botId) ?? [], [sessions, botId]);
  const running = list.findLast((s) => (details[s.id]?.status ?? s.status) === "running");
  const lastAsked = list.findLast((s) => !isNonUserSession(s));
  // What the bot starts by itself while someone waits is never taken for their answer.
  const latest = steered
    ? list.find((s) => s.id === steered)
    : asked
      ? lastAsked
      : running ?? list.findLast((s) => !isBotFirst(s));
  const session = latest ? details[latest.id] : undefined;
  const status = session?.status ?? latest?.status;
  const runningId = useRef<string | null>(null);
  runningId.current = running?.id ?? null;
  const lastAskedId = useRef<string | null>(null);
  lastAskedId.current = lastAsked?.id ?? null;
  const last = list[list.length - 1];
  const news = last && isBotFirst(last) ? details[last.id] : undefined;

  const listen = useCallback(async () => {
    if (!alive.current || !voice.current) return;
    setInterim("");
    await voice.current.startListening({ autoVad: true, vadEndpointMs: pause.current });
  }, []);

  const say = useCallback(async (text: string, then: "listen" | "wait") => {
    if (!alive.current || !voice.current) return;
    setSaying(text);
    await voice.current.speak(text, { botId, bargeInMonitor: then === "listen" });
    // Talking over the bot starts the microphone by itself. Only an undisturbed ending needs it.
    if (alive.current && then === "listen" && voice.current.getPhase() === "idle") await listen();
  }, [botId, listen]);

  const onHeard = useCallback(async (raw: string) => {
    if (!alive.current) return;
    const text = raw.trim();
    setInterim("");
    if (!text) return void listen();
    setProblem("");
    setHeard(text);
    setSaying("");
    if (/^(stop|cancel)( it| that)?[.!]?$/i.test(text) && runningId.current) {
      awaiting.current = null;
      setAsked(false);
      setSteered(null);
      await store.stopSession(runningId.current);
      return void say("Stopped.", "listen");
    }
    awaiting.current = { before: runningId.current ? null : lastAskedId.current };
    setSteered(runningId.current);
    setAsked(true);
    if (!(await store.sendMessage(botId, text))) {
      awaiting.current = null;
      setAsked(false);
      setSteered(null);
      setProblem("That didn’t reach your computer. Tap to try again.");
    }
  }, [botId, listen, say]);

  const heardRef = useRef(onHeard);
  heardRef.current = onHeard;

  useEffect(() => {
    alive.current = true;
    document.documentElement.dataset.talkOpen = "true";
    const vc = new VoiceController({
      onPhase: setPhase,
      onInterim: setInterim,
      onLevel: (n) => {
        level.current = n;
        if (n > LEVEL_EPSILON) wakeAnim.current?.();
      },
      onTranscript: (text) => void heardRef.current(text),
      onError: (message) => setProblem(message),
    });
    voice.current = vc;
    const opener = document.activeElement as HTMLElement | null;
    const el = dialog.current;
    if (el && !el.open) el.showModal();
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
      delete document.documentElement.dataset.talkOpen;
      vc.dispose();
      voice.current = null;
      el?.close();
      opener?.focus?.();
    };
  }, []);

  // The turn that was asked for has ended, or needs the person.
  useEffect(() => {
    const waiting = awaiting.current;
    if (!waiting || !session || session.id === waiting.before) return;
    if (session.status === "running") return;
    if (session.status === "needs_human") {
      setAsked(false);
      if (session.handoff && saying !== session.handoff.reason) void say(session.handoff.reason, "wait");
      return;
    }
    awaiting.current = null;
    setAsked(false);
    setSteered(null);
    const reply = session.final_reply?.trim();
    void say(reply ? spokenPart(reply) : humanizeFailure(session), "listen");
  }, [session, saying, say]);

  // One short word while the work goes on, so silence never feels like a dropped call.
  useEffect(() => {
    if (!asked) return;
    const t = window.setTimeout(() => {
      if (awaiting.current && voice.current?.getPhase() === "idle") void say("On it.", "wait");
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

  const working = asked && status === "running";
  const needs = session?.status === "needs_human" && session.handoff ? session.handoff : null;
  const mood: BotMoodState =
    phase === "speaking" ? "speaking" : phase === "listening" ? "listening" : needs ? "waiting" : working || phase === "processing" ? "working" : "rest";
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

  // Demand-driven transform/opacity wave & voice bounce: runs only while audio level > 0 and page is visible.
  useEffect(() => {
    let frame = 0;
    let eased = 0;

    const resetVisuals = () => {
      if (baseLine.current) baseLine.current.style.opacity = "1";
      if (waveA.current) {
        waveA.current.style.visibility = "hidden";
        waveA.current.style.opacity = "0";
        waveA.current.style.transform = "scaleY(0)";
      }
      if (waveB.current) {
        waveB.current.style.visibility = "hidden";
        waveB.current.style.opacity = "0";
        waveB.current.style.transform = "scaleY(0)";
      }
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
      if (document.hidden || isMotionReduced()) {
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
      const vis = Math.min(1, eased * 5);
      if (baseLine.current) baseLine.current.style.opacity = (1 - vis * 0.85).toFixed(3);
      if (waveA.current) {
        waveA.current.style.visibility = "visible";
        waveA.current.style.opacity = vis.toFixed(3);
        waveA.current.style.transform = `scaleY(${(Math.cos(t / 130) * eased).toFixed(4)})`;
      }
      if (waveB.current) {
        waveB.current.style.visibility = "visible";
        waveB.current.style.opacity = (vis * 0.45).toFixed(3);
        waveB.current.style.transform = `scaleY(${(Math.sin(t / 130) * eased).toFixed(4)})`;
      }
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
      if (frame || document.hidden || isMotionReduced()) return;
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
  }, []);
  const step = working ? session?.steps[session.steps.length - 1] : undefined;
  const line = needs
    ? "Needs your answer"
    : phase === "listening"
      ? "Listening"
      : phase === "speaking"
        ? "Tap to interrupt"
        : phase === "processing"
          ? slowEars ? "Loading speech. The first time can take a minute" : "Got it"
          : working
            ? step ? humanizeStep(step.tool, step.summary) : "Thinking"
            : problem ? "Tap to try again" : "Tap to talk";

  const tap = () => {
    // Approvals are tapped below. Speaking never answers one.
    if (needs) return;
    setProblem("");
    if (phase === "listening") void voice.current?.stopListening();
    else void listen();
  };

  return (
    <dialog
      className="tm-talk"
      aria-label={`Talk to ${botName}`}
      ref={dialog}
      data-testid="talk-view"
      data-mood={mood}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
    >
      <WindowButtons />
      <button type="button" className="tm-icon-btn tm-talk-close" aria-label="End conversation" title="End conversation" onClick={onClose}>
        <X size={20} strokeWidth={1.7} aria-hidden />
      </button>

      <div className="tm-talk-heard">{interim || heard}</div>

      <div className="tm-talk-ground">
        <button type="button" className="tm-talk-bot" onClick={tap} aria-label={line}>
          <BotMark bot={bot} state={mood} size={220} markRef={markRef} mouthRef={mouthRef} />
        </button>
        <div className="tm-talk-line" aria-hidden>
          <span className="tm-talk-line-base" ref={baseLine} />
          <svg className="tm-talk-wave" ref={waveA} viewBox="0 0 1000 80" preserveAspectRatio="none">
            <path d={WAVE_A_D} vectorEffect="non-scaling-stroke" />
          </svg>
          <svg className="tm-talk-wave tm-talk-wave-echo" ref={waveB} viewBox="0 0 1000 80" preserveAspectRatio="none">
            <path d={WAVE_B_D} vectorEffect="non-scaling-stroke" />
          </svg>
        </div>
      </div>

      <div className="tm-talk-foot">
        <p className="tm-talk-state" role="status">{line}</p>
        {needs ? (
          <div className="tm-talk-ask">
            <HandoffAsk sessionId={session!.id} handoff={needs} onResolved={() => setAsked(true)} />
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
