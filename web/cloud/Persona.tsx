import { useEffect, useRef, useState } from "react";
import { AudioLines, PhoneOff } from "lucide-react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { useSheetDismiss } from "./sheet";
import { useBack } from "./layers";

/** A PersonaPlex call through the relay. It starts when this appears and ends when it goes. */
export function PersonaCall({ client, end }: { client: TaskmasterClient; end: (reason?: string) => void }) {
  const [phase, setPhase] = useState("Opening PersonaPlex…");
  const sheet = useRef<HTMLElement>(null);
  const veil = useRef<HTMLDivElement>(null);
  const done = useRef(end);
  done.current = end;
  useSheetDismiss(sheet, veil, () => end());
  useBack(true, () => end());
  useEffect(() => {
    let alive = true;
    let stop: (() => void) | undefined;
    void import("./voice").then(
      ({ call }) => { if (alive) stop = call(client, setPhase, (reason) => done.current(reason)); },
      () => alive && done.current("Couldn’t load voice. Refresh and try again."),
    );
    return () => { alive = false; stop?.(); };
  }, [client]);
  return (
    <div className="cloud-veil" ref={veil}>
      <section className="phone-call" role="dialog" aria-label="PersonaPlex" aria-modal="true" ref={sheet}>
        <div className="sheet-grip" aria-hidden="true" />
        <AudioLines size={60} />
        <h2>PersonaPlex</h2>
        <p aria-live="polite">{phase}</p>
        <small>Voice only · Supabase relay</small>
        <button type="button" onClick={() => end()}><PhoneOff size={20} /> End call</button>
      </section>
    </div>
  );
}
