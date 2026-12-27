import { useEffect, useRef, useState } from "react";
import { AudioLines } from "lucide-react";
import { VoiceTasks, taskReport } from "../../mobile/src/voice/tasks";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { base64Of, openEars, type Ears } from "./listen";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import { Face, type Portrait } from "./Face";
import { Sheet } from "./Sheet";
import { speakable, speechPieces } from "../src/voiceRouting";

type Recognition = {
  start(): void;
  abort(): void;
  onresult(event: { results: { transcript: string }[][] }): void;
  onerror(): void;
  onend(): void;
};
type SpeechWindow = Window & {
  SpeechRecognition?: new () => Recognition;
  webkitSpeechRecognition?: new () => Recognition;
};

/** A computer that has not sent its voice by now is not going to: the phone speaks instead. */
const VOICE_WAIT_MS = 7000;

export function TaskVoice({
  client,
  bot,
  busyWith,
  close,
}: {
  client: TaskmasterClient;
  bot: Portrait;
  /** What this bot works on now, so the talk can be about that. */
  busyWith?: ComputerSessionSummary;
  close(): void;
}) {
  const [work] = useState(() => new VoiceTasks(bot, busyWith));
  const [draft, setDraft] = useState("");
  const [lines, setLines] = useState<string[]>([]);
  const [phase, setPhase] = useState("Ready");
  const [audio, setAudio] = useState(false);
  const mic = useRef<Recognition | null>(null);
  const bottom = useRef<HTMLDivElement>(null);
  const version = useRef(0);
  const ears = useRef<Ears | null>(null);
  const sound = useRef<AudioContext | null>(null);
  const playing = useRef<(() => void) | null>(null);
  const meter = useRef<HTMLSpanElement>(null);
  /** The computer could not listen, or not speak, so the browser does it from here on. */
  const browser = useRef({ ears: false, voice: false });
  const Recognizer =
    (window as SpeechWindow).SpeechRecognition ??
    (window as SpeechWindow).webkitSpeechRecognition;
  function append(text: string) {
    setLines((prev) => [...prev.slice(-23), text]);
  }
  function interrupt() {
    version.current++;
    const capture = mic.current;
    mic.current = null;
    capture?.abort();
    ears.current?.cancel();
    ears.current = null;
    playing.current?.();
    window.speechSynthesis?.cancel();
    setPhase("Ready");
  }
  /** The bot's own voice from the computer, one piece ahead of the one that plays. */
  async function sayFromComputer(text: string, id: number) {
    const ctx = sound.current;
    if (!ctx || browser.current.voice) return false;
    const pieces = speechPieces(speakable(text));
    const fetch = async (piece: string) => {
      const { wavBase64 } = await client.synthesizeSpeech(piece);
      return ctx.decodeAudioData(Uint8Array.from(atob(wavBase64), (c) => c.charCodeAt(0)).buffer);
    };
    let next = pieces.length ? fetch(pieces[0]!) : null;
    next?.catch(() => {});
    for (let i = 0; next; i++) {
      let buffer: AudioBuffer;
      try {
        let late = 0;
        buffer = await Promise.race([
          next,
          new Promise<never>((_, no) => (late = window.setTimeout(() => no(new Error("The voice took too long.")), VOICE_WAIT_MS))),
        ]).finally(() => clearTimeout(late));
      } catch {
        browser.current.voice = i === 0;
        return i > 0;
      }
      if (version.current !== id) return true;
      next = i + 1 < pieces.length ? fetch(pieces[i + 1]!) : null;
      next?.catch(() => {});
      setPhase("Speaking");
      await new Promise<void>((resolve) => {
        const node = ctx.createBufferSource();
        node.buffer = buffer;
        node.connect(ctx.destination);
        node.onended = () => resolve();
        playing.current = () => {
          node.onended = null;
          node.stop();
          resolve();
        };
        node.start();
      });
      playing.current = null;
      if (version.current !== id) return true;
    }
    return true;
  }
  async function reply(text: string, speak: boolean) {
    append(text);
    setPhase("Ready");
    if (!speak) return;
    const id = version.current;
    if (sound.current && !browser.current.voice) setPhase("Preparing the reply");
    if (await sayFromComputer(text, id)) {
      // A conversation goes on by itself. It waits for a tap only when the microphone is not ours to open.
      if (version.current === id) {
        setPhase("Ready");
        if (!browser.current.ears) void listen();
      }
      return;
    }
    if (version.current !== id) return;
    setPhase("Ready");
    if (!window.speechSynthesis) return;
    const utterance = new SpeechSynthesisUtterance(text.slice(0, 1800));
    utterance.onend = utterance.onerror = () => {
      if (version.current === id) setPhase("Ready");
    };
    setPhase("Speaking");
    window.speechSynthesis.speak(utterance);
  }
  async function submit(text: string, speak = audio) {
    if (!text.trim()) return;
    interrupt();
    const id = version.current;
    setDraft("");
    append("You · " + text);
    setPhase("Thinking");
    try {
      const task = await work.turn(client, text);
      if (version.current !== id) return;
      const answer =
        task ??
        (
          await client.conversation(
            text,
            [
              "Answer conversationally. Never claim to have executed actions. Suggest saying start a task for computer work.",
              work.session ? taskReport(work.session) : "",
              ...lines.slice(-6),
            ]
              .join("\n")
              .slice(0, 3000),
          )
        ).answer;
      if (version.current === id) void reply(answer, speak);
    } catch {
      if (version.current === id)
        void reply(
          "I couldn't reach your computer. Check History before retrying.",
          speak,
        );
    }
  }
  async function listen() {
    interrupt();
    setAudio(true);
    if (browser.current.ears) return listenInBrowser();
    const id = version.current;
    setPhase("Opening the microphone");
    try {
      // Made inside the tap, or a phone keeps it silent.
      const ctx = (sound.current ??= new AudioContext());
      void ctx.resume();
      const open = await openEars(ctx, (level) => {
        if (meter.current) meter.current.style.transform = `scaleX(${Math.min(1, level).toFixed(3)})`;
      });
      if (version.current !== id) return open.cancel();
      ears.current = open;
    } catch {
      if (version.current !== id) return;
      browser.current.ears = true;
      return listenInBrowser();
    }
    setPhase("Listening");
    const said = await ears.current.done;
    if (version.current !== id) return;
    ears.current = null;
    if (!said) return setPhase("Ready");
    setPhase("Understanding");
    try {
      const text = await client.transcribeAudio(await base64Of(said), "audio/wav", "voice.wav");
      if (version.current !== id) return;
      if (text) void submit(text, true);
      else void listen();
    } catch {
      if (version.current !== id) return;
      setPhase("Ready");
      append("Your computer couldn’t be reached to understand that. Try again, or type below.");
    }
  }
  function listenInBrowser() {
    if (!Recognizer) {
      setPhase("Ready");
      append("Speech unavailable. Check microphone access or type below.");
      return;
    }
    interrupt();
    const rec = new Recognizer();
    mic.current = rec;
    setAudio(true);
    setPhase("Listening");
    rec.onresult = (event) => {
      if (mic.current !== rec) return;
      const text = event.results[0]?.[0]?.transcript;
      if (text) void submit(text, true);
    };
    rec.onerror = () => {
      if (mic.current === rec) {
        interrupt();
        append("Speech unavailable. Check microphone access or type below.");
      }
    };
    rec.onend = () => {
      if (mic.current === rec) {
        mic.current = null;
        setPhase("Ready");
      }
    };
    try {
      rec.start();
    } catch {
      rec.onerror();
    }
  }
  const state = useRef({ phase, audio });
  state.current = { phase, audio };
  useEffect(() => {
    let alive = true;
    const hide = () => {
      if (document.hidden) interrupt();
    };
    document.addEventListener("visibilitychange", hide);
    const timer = setInterval(async () => {
      if (document.hidden || !work.session) return;
      const result = await work.poll(client);
      if (alive && result) {
        const free = state.current.phase === "Ready" || (state.current.phase === "Listening" && ears.current?.heard() === false);
        if (!document.hidden && free) {
          interrupt();
          void reply(result, state.current.audio);
        }
        else append(result);
      }
    }, 2000);
    return () => {
      alive = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", hide);
      work.discard();
      interrupt();
      void sound.current?.close();
      sound.current = null;
    };
  }, [client, work]);
  useEffect(() => {
    bottom.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);
  const mood = phase === "Listening" ? "listening" : phase === "Speaking" ? "speaking" : phase === "Ready" ? "rest" : "working";
  return (
    <Sheet title="Voice mode" className="task-voice" close={close}>
        <div className="task-face"><Face bot={bot} size={104} state={mood} /></div>
        <div className="task-log" aria-live="polite">
          {!lines.length && (
            <p>
              {work.session ? bot.name + " is working. Ask how it goes, change something, or talk about anything else."
                : "Say what you want " + bot.name + " to do, or just talk. You confirm a task before it starts."}
            </p>
          )}
          {lines.map((line, i) => (
            <p key={i} className={line.startsWith("You · ") ? "is-you" : undefined}>{line}</p>
          ))}
          <div ref={bottom} />
        </div>
        {work.pending && (
          <div className="phone-actions">
            <button onClick={() => void submit("confirm")}>Confirm</button>
            <button onClick={() => void submit("discard")}>Discard</button>
          </div>
        )}
        <form
          className="task-type"
          onSubmit={(e) => {
            e.preventDefault();
            void submit(draft);
          }}
        >
          <input
            aria-label="Voice task"
            placeholder="Type a request"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
          />
          <button disabled={!draft.trim()}>Send</button>
        </form>
        <small className="task-note">
          {browser.current.ears && Recognizer
            ? "Your browser may send speech to its recognition provider."
            : "Your computer turns your speech into text."}
        </small>
        <div className="phone-actions">
          {phase === "Listening" && ears.current ? (
            <button className="task-hearing" onClick={() => ears.current?.finish()}>
              <span className="task-level" ref={meter} aria-hidden="true" />
              <AudioLines size={19} />
              Listening · Tap when done
            </button>
          ) : phase !== "Ready" ? (
            <button onClick={interrupt}>{phase} · Interrupt</button>
          ) : (
            <button onClick={() => void listen()}>
              <AudioLines size={19} />
              Tap to speak
            </button>
          )}
          {work.session && (
            <button onClick={() => void submit("task status")}>
              Task status
            </button>
          )}
        </div>
    </Sheet>
  );
}
