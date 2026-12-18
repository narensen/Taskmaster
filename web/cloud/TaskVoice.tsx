import { useEffect, useRef, useState } from "react";
import { AudioLines } from "lucide-react";
import { VoiceTasks, taskReport } from "../../mobile/src/voice/tasks";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { useSheetDismiss } from "./sheet";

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

export function TaskVoice({
  client,
  close,
}: {
  client: TaskmasterClient;
  close(): void;
}) {
  const [work] = useState(() => new VoiceTasks());
  const [draft, setDraft] = useState("");
  const [lines, setLines] = useState<string[]>([]);
  const [phase, setPhase] = useState("Ready");
  const [audio, setAudio] = useState(false);
  const mic = useRef<Recognition | null>(null);
  const bottom = useRef<HTMLDivElement>(null);
  const version = useRef(0);
  const sheetRef = useRef<HTMLElement>(null);
  const veilRef = useRef<HTMLDivElement>(null);
  useSheetDismiss(sheetRef, veilRef, close);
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
    window.speechSynthesis?.cancel();
    setPhase("Ready");
  }
  function reply(text: string, speak: boolean) {
    append(text);
    setPhase("Ready");
    if (!speak || !window.speechSynthesis) return;
    const id = version.current;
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
      if (version.current === id) reply(answer, speak);
    } catch {
      if (version.current === id)
        reply(
          "I couldn't reach your computer. Check History before retrying.",
          speak,
        );
    }
  }
  function listen() {
    if (!Recognizer) return;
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
        if (!document.hidden && state.current.phase === "Ready")
          reply(result, state.current.audio);
        else append(result);
      }
    }, 2000);
    return () => {
      alive = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", hide);
      work.discard();
      interrupt();
    };
  }, [client, work]);
  useEffect(() => {
    bottom.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);
  return (
    <div className="cloud-veil" ref={veilRef}>
      <section
        className="cloud-sheet task-voice"
        role="dialog"
        aria-label="Voice mode"
        aria-modal="true"
        ref={sheetRef}
      >
        <div className="sheet-grip" aria-hidden="true" />
        <header>
          <h2>Voice mode</h2>
          <button onClick={close}>Close</button>
        </header>
        <div className="task-log" aria-live="polite">
          {!lines.length && (
            <>
              <h3>What should we work on?</h3>
              <p>
                Try “Review my latest changes for bugs” or “Ask Scout to
                research train routes.” Review the task before saying “confirm”.
              </p>
            </>
          )}
          {lines.map((line, i) => (
            <p key={i}>{line}</p>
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
          className="phone-create"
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
        <small>
          {Recognizer
            ? "Your browser may send speech to its recognition provider."
            : "Speech recognition is unavailable in this browser. You can type tasks."}
        </small>
        <div className="phone-actions">
          {phase !== "Ready" ? (
            <button onClick={interrupt}>{phase} · Interrupt</button>
          ) : (
            Recognizer && (
              <button onClick={listen}>
                <AudioLines size={19} />
                Tap to speak
              </button>
            )
          )}
          {work.session && (
            <button onClick={() => void submit("task status")}>
              Task status
            </button>
          )}
        </div>
      </section>
    </div>
  );
}
