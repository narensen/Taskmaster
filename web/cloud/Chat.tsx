import { ArrowLeft, ArrowUp, Monitor, Square, SquarePen } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { Avatar, type Portrait } from "./Directory";
import { statusWord, waiting } from "./model";

type Act = (fn: () => Promise<unknown>, success: string) => Promise<boolean>;

const time = (ts: number) =>
  new Date(ts * (ts < 1e12 ? 1000 : 1)).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

function Handoff({ s, act, client, disabled }: { s: ComputerSessionSummary; act: Act; client: TaskmasterClient; disabled: boolean }) {
  const [reply, setReply] = useState("");
  const h = s.handoff!;
  return (
    <div className="cloud-handoff" role="group" aria-label="Needs your help">
      <strong>{h.reason}</strong>
      {h.instructions && <p>{h.instructions}</p>}
      {h.category === "secret" ? (
        <p className="cloud-muted">Enter secrets on your computer. They never pass through the relay.</p>
      ) : h.options?.length ? (
        <div className="cloud-actions">
          {h.options.map((option) => (
            <button
              key={option}
              className="cloud-chip"
              disabled={disabled}
              onClick={() => void act(() => client.resumeComputerSession(s.id, option), "Reply sent")}
            >
              {option}
            </button>
          ))}
        </div>
      ) : (
        <form
          className="cloud-inline-reply"
          onSubmit={(e) => {
            e.preventDefault();
            const text = reply.trim();
            if (text)
              void act(() => client.resumeComputerSession(s.id, text), "Reply sent").then((ok) => ok && setReply(""));
          }}
        >
          <input aria-label="Reply" placeholder="Reply" value={reply} onChange={(e) => setReply(e.target.value)} />
          <button className="cloud-send" disabled={disabled || !reply.trim()} aria-label="Send reply">
            <ArrowUp size={18} />
          </button>
        </form>
      )}
    </div>
  );
}

function Turn({
  s,
  act,
  client,
  disabled,
}: {
  s: ComputerSessionSummary;
  act: Act;
  client: TaskmasterClient;
  disabled: boolean;
}) {
  const steps = s.job?.milestones ?? [];
  const live = s.status === "running";
  return (
    <article className="cloud-turn" data-status={s.status}>
      <p className="cloud-msg-user">{s.task}</p>
      <div className="cloud-msg-bot">
        {live && (
          <div className="cloud-job">
            <div className="cloud-job-head">
              <span className="cloud-job-glyph" aria-hidden />
              <strong>{s.job?.status_line || "Working…"}</strong>
            </div>
            {steps.length > 0 && (
              <ol>
                {steps.slice(-4).map((m) => (
                  <li key={m.seq}>
                    <time>{time(m.ts)}</time>
                    <span>{m.text}</span>
                  </li>
                ))}
              </ol>
            )}
            <div className="cloud-actions">
              <button
                className="cloud-ghost"
                disabled={disabled}
                onClick={() => {
                  if (confirm("Stop this task?")) void act(() => client.cancelComputerSession(s.id), "Stop requested");
                }}
              >
                <Square size={13} /> Stop
              </button>
            </div>
          </div>
        )}
        {waiting(s) && <Handoff s={s} act={act} client={client} disabled={disabled} />}
        {s.final_reply && <div className="cloud-reply">{s.final_reply}</div>}
        {s.error && (
          <p className="cloud-error" role="alert">
            {s.error}
          </p>
        )}
        {!live && !waiting(s) && !s.final_reply && !s.error && <p className="cloud-muted">{statusWord(s)}.</p>}
      </div>
    </article>
  );
}

export function Chat({
  bot,
  thread,
  client,
  act,
  online,
  busy,
  back,
  fresh,
  started,
}: {
  bot: Portrait;
  thread: ComputerSessionSummary[];
  client: TaskmasterClient;
  act: Act;
  online: boolean;
  busy: boolean;
  back: () => void;
  fresh: () => void;
  started: (s: ComputerSessionSummary) => void;
}) {
  const [draft, setDraft] = useState("");
  const [screen, setScreen] = useState("");
  const end = useRef<HTMLDivElement>(null);
  const last = thread[thread.length - 1];
  const running = last?.status === "running";
  const disabled = !online || busy;
  // Follow the conversation only when a turn is added or changes state.
  const tail = last ? last.id + last.status : "";
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [tail]);

  function send() {
    const text = draft.trim();
    if (!text) return;
    void act(async () => {
      if (running) return client.steerComputerSession(last.id, text);
      const s = await client.startComputerSession({
        task: text,
        bot_id: bot.id,
        parent_session_id: last?.id,
      });
      started({
        ...s,
        id: s?.id || "pending-" + Date.now(),
        task: s?.task || text,
        bot_id: bot.id,
        bot_name: bot.name,
        status: s?.status || "running",
        created_at: s?.created_at || Date.now() / 1000,
        parent_session_id: last?.id,
      });
    }, running ? "Guidance sent" : "Task started").then((ok) => ok && setDraft(""));
  }

  return (
    <section className="cloud-chat" aria-label={"Chat with " + bot.name}>
      <header className="cloud-chat-head">
        <button className="cloud-icon" aria-label="All bots" onClick={back}>
          <ArrowLeft size={20} />
        </button>
        <Avatar bot={bot} size={34} live={running} flat />
        <h2>{bot.name}</h2>
        <button className="cloud-icon" aria-label="New chat" onClick={fresh} disabled={!thread.length}>
          <SquarePen size={18} />
        </button>
        <button
          className="cloud-icon"
          aria-label="Capture screen"
          disabled={disabled}
          onClick={() =>
            void act(async () => {
              const shot = await client.captureComputerScreen();
              if (!shot.data || !/^image\/(jpeg|png|webp)$/.test(shot.mime)) throw Error("No screen available.");
              setScreen("data:" + shot.mime + ";base64," + shot.data);
            }, "Screen captured")
          }
        >
          <Monitor size={18} />
        </button>
      </header>
      {screen && (
        <button className="cloud-screen" onClick={() => setScreen("")}>
          <img alt="Computer screen. Tap to close." src={screen} />
        </button>
      )}
      <div className="cloud-thread">
        {thread.length ? (
          thread.map((s) => <Turn key={s.id} s={s} act={act} client={client} disabled={disabled} />)
        ) : (
          <div className="cloud-hero">
            <Avatar bot={bot} size={120} />
            <h3>What should {bot.name} do?</h3>
            {(bot.tagline || bot.description) && <p>{bot.tagline || bot.description}</p>}
          </div>
        )}
        <div ref={end} />
      </div>
      <form
        className="cloud-composer"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <textarea
          rows={1}
          aria-label={running ? "Guidance" : "Task"}
          placeholder={running ? "Steer " + bot.name + "…" : "Ask " + bot.name}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && matchMedia("(pointer: fine)").matches) {
              e.preventDefault();
              send();
            }
          }}
        />
        <button className="cloud-send" disabled={disabled || !draft.trim()} aria-label={running ? "Send guidance" : "Send task"}>
          <ArrowUp size={20} />
        </button>
      </form>
    </section>
  );
}
