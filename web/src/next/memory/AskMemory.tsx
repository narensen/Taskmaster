import { useEffect, useState } from "react";
import { go } from "../store/router";
import { filesAreHere } from "../ui/filesHere";
import { Drawer } from "./Drawer";
import { longMemory, type MemoryStatus } from "./memoryApi";
import { PlaceChooser } from "./PlaceChooser";

/** The bot's own question, once: where may it keep what you do together? Asked at the computer, never from a phone. */
export function AskMemory() {
  const [status, setStatus] = useState<MemoryStatus | null>(null);
  const [state, setState] = useState<"ask" | "kept" | "gone">("ask");
  useEffect(() => { if (filesAreHere()) void longMemory.status().then(setStatus, () => undefined); }, []);
  if (!status || state === "gone" || (state === "ask" && (status.on || status.declined || !status.places?.length))) return null;
  return (
    <section className="tm-ask-memory" data-testid="ask-memory">
      <Drawer fill={state === "kept" ? 0.8 : 0.12} busy={state === "kept"} />
      {state === "kept" ? (
        <>
          <h2>Got it. I’ll remember.</h2>
          <p>Everything from our chats is going in now. Ask me about something from long ago, or <button type="button" className="tm-btn-text" onClick={() => go("/settings/memory")}>add your documents</button>.</p>
        </>
      ) : (
        <>
          <h2>Where may I keep what we do together?</h2>
          <p>I can remember every chat, job and document, and find the right one years later. It stays on your disk, and my AI only sees the few lines a question needs. Passwords are never kept.</p>
          <PlaceChooser places={status.places!} onDone={(next) => { setStatus(next); setState("kept"); }} />
          <button type="button" className="tm-btn-text" onClick={() => { setState("gone"); void longMemory.change({ declined: true }).catch(() => undefined); }} data-testid="memory-not-now">No, thanks</button>
        </>
      )}
    </section>
  );
}
