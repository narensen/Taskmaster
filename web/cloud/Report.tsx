import { useState } from "react";
import { rpc } from "./embedded";
import { touch } from "./feel";
import { Sheet } from "./Sheet";

const REASONS = ["Harmful or dangerous", "Hateful or abusive", "Sexual content", "False or misleading", "Something else"];

/** Tells the makers of the app about a reply that should not have been written. */
export function Report({ text, close }: { text: string; close: () => void }) {
  const [reason, setReason] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<"sent" | "mail">();
  const [error, setError] = useState("");
  async function send() {
    setBusy(true);
    setError("");
    try {
      setDone(await rpc<"sent" | "mail">("report", { reason, note, text }));
      touch("good");
    } catch (e) {
      setError(e instanceof Error ? e.message : "The report didn’t go through. Try again.");
    } finally {
      setBusy(false);
    }
  }
  return (
    <Sheet title="Report this reply" close={close}>
      {done ? <p className="ph-note" role="status">{done === "sent" ? "Thank you. The report was sent." : "Your report is ready in your mail app. Press send there."}</p> : (
        <form className="ph-new" onSubmit={(e) => { e.preventDefault(); void send(); }}>
          <fieldset className="ph-reasons">
            <legend>What is wrong with it?</legend>
            {REASONS.map((r) => <label key={r}><input type="radio" name="reason" checked={reason === r} onChange={() => setReason(r)} />{r}</label>)}
          </fieldset>
          <label htmlFor="ph-report-note">Anything to add?</label>
          <textarea id="ph-report-note" rows={2} maxLength={1000} value={note} onChange={(e) => setNote(e.target.value)} />
          <p className="ph-note">The report includes this reply. Nothing else from your chats goes with it.</p>
          {error && <p role="alert" className="cloud-error">{error}</p>}
          <button className="cloud-primary" disabled={busy || !reason}>{busy ? "Sending…" : "Send report"}</button>
        </form>
      )}
    </Sheet>
  );
}
