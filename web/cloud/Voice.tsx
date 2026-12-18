import { useEffect, useRef, useState } from "react";
import { AudioLines, MessageCircle, PhoneOff, Plus } from "lucide-react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { host, native } from "./embedded";

export function Voice({
  client,
  online,
  created,
}: {
  client: TaskmasterClient;
  online: boolean;
  created(id: string): void;
}) {
  const [phase, setPhase] = useState("");
  const [error, setError] = useState("");
  const [setup, setSetup] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const stop = useRef<(() => void) | undefined>(undefined);
  const ticket = useRef(0);
  function end() {
    ticket.current++;
    stop.current?.();
    stop.current = undefined;
    setPhase("");
  }
  useEffect(
    () => () => {
      ticket.current++;
      stop.current?.();
    },
    [],
  );
  async function start() {
    if (host?.nativeVoice || host?.hosts.find((h) => h.id === host?.active)?.direct) {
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
        <button disabled={!online} onClick={() => void start()}>
          <AudioLines size={19} />
          PersonaPlex
        </button>
        {host && (
          <button onClick={() => native("assistant")}>
            <MessageCircle size={17} />
            Assistant
          </button>
        )}
        <button
          aria-label="New bot"
          aria-expanded={setup}
          onClick={() => setSetup(!setup)}
        >
          <Plus size={20} />
          {!host && "New bot"}
        </button>
      </div>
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
        <div className="cloud-veil">
          <section
            className="phone-call"
            role="dialog"
            aria-label="PersonaPlex"
          >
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
