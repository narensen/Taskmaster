import { useEffect, useRef, useState } from "react";
import { AudioLines, MessageCircle, PhoneOff, Plus } from "lucide-react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { TaskVoice } from "./TaskVoice";
import { host, native } from "./embedded";
import { useSheetDismiss } from "./sheet";

export function Voice({
  client,
  online,
  created,
}: {
  client: TaskmasterClient;
  online: boolean;
  created(id: string): void;
}) {
  const [voice, setVoice] = useState(false);
  const [more, setMore] = useState(false);
  const [phase, setPhase] = useState("");
  const [error, setError] = useState("");
  const [setup, setSetup] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const stop = useRef<(() => void) | undefined>(undefined);
  const ticket = useRef(0);
  const sheetRef = useRef<HTMLElement>(null);
  const veilRef = useRef<HTMLDivElement>(null);
  function end() {
    ticket.current++;
    stop.current?.();
    stop.current = undefined;
    setPhase("");
  }
  useSheetDismiss(sheetRef, veilRef, end, Boolean(phase));
  useEffect(
    () => () => {
      ticket.current++;
      stop.current?.();
    },
    [],
  );
  async function start() {
    setMore(false);
    if (
      host?.nativeVoice ||
      host?.hosts.find((h) => h.id === host?.active)?.direct
    ) {
      native("persona");
      return;
    }
    const id = ++ticket.current;
    setError("");
    setPhase("Opening PersonaPlex…");
    try {
      const { call } = await import("./voice");
      if (id === ticket.current)
        stop.current = call(client, setPhase, (reason) => {
          end();
          setError(reason);
        });
    } catch {
      end();
      setError("Couldn’t load voice. Refresh and try again.");
    }
  }
  return (
    <>
      <div className="phone-actions">
        <button onClick={() => (host ? native("voice") : setVoice(true))}>
          <AudioLines size={19} />
          Voice mode
        </button>
        <button aria-expanded={more} onClick={() => setMore(!more)}>
          <MessageCircle size={17} />
          More
        </button>
        <button
          aria-label="New bot"
          aria-expanded={setup}
          onClick={() => setSetup(!setup)}
        >
          <Plus size={20} />
          {!host && "New bot"}
        </button>
      </div>
      {voice && <TaskVoice client={client} close={() => setVoice(false)} />}
      {more && (
        <div className="voice-options">
          {host && (
            <button
              onClick={() => {
                setMore(false);
                native("assistant");
              }}
            >
              Type to Assistant
            </button>
          )}
          <button disabled={!online} onClick={() => void start()}>
            PersonaPlex <small>Conversation only</small>
          </button>
        </div>
      )}
      {setup && (
        <form
          className="phone-create"
          onSubmit={async (e) => {
            e.preventDefault();
            if (!prompt.trim() || busy) return;
            setBusy(true);
            setError("");
            try {
              created((await client.converseBot(prompt.trim())).bot.id);
            } catch {
              setError("Couldn’t create the bot. Please try again.");
            } finally {
              setBusy(false);
            }
          }}
        >
          <input
            aria-label="Describe a new bot"
            placeholder="Describe a new bot…"
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
          />
          <button disabled={!online || busy || !prompt.trim()}>Create</button>
        </form>
      )}
      {error && (
        <p role="alert" className="cloud-banner">
          {error}
        </p>
      )}
      {phase && (
        <div className="cloud-veil" ref={veilRef}>
          <section
            className="phone-call"
            role="dialog"
            aria-label="PersonaPlex"
            aria-modal="true"
            ref={sheetRef}
          >
            <div className="sheet-grip" aria-hidden="true" />
            <AudioLines size={60} />
            <h2>PersonaPlex</h2>
            <p aria-live="polite">{phase}</p>
            <small>Voice only · Supabase relay</small>
            <button onClick={end}>
              <PhoneOff size={20} />
              End call
            </button>
          </section>
        </div>
      )}
    </>
  );
}
