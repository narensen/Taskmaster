import { useEffect, useRef, useState, type FormEvent } from "react";
import { ExternalLink, KeyRound, ShieldAlert, UserRound } from "lucide-react";
import { call } from "../../api";
import { store } from "../store/clientStore";
import "./admin.css";

/** A command as administrator, or a secret, that somebody waits for. A password is never part of it. */
export interface AdminAsk {
  id: string;
  kind: "admin" | "secret" | "secret_use" | "outside";
  command: string;
  cwd: string;
  reason: string;
  asked_by: string;
  needs_password: boolean;
  tries_left: number;
  warning: string | null;
  secret_name?: string;
  secret_label?: string;
  secret_url?: string;
  env_name?: string;
}

const FULL = 3;
const says = (e: unknown) => (e instanceof Error && e.message ? e.message : "The answer did not arrive.");

/** For places that know only the number of the question, as a bot's room does. */
/** `onEnded` lets the bot go on when Taskmaster was closed while the card stood, and nothing can answer it any more. */
export function AdminAskById({ id, busy, onEnded }: { id: string; busy?: boolean; onEnded?: () => void }) {
  const [ask, setAsk] = useState<AdminAsk | null>(null);
  // How many looks in a row found nothing. After an answer the question goes away by itself, well before the third.
  const [gone, setGone] = useState(0);
  useEffect(() => {
    let live = true;
    const look = () => call<{ asks: AdminAsk[] }>("GET", "/api/admin").then(({ asks }) => {
      if (!live) return;
      const mine = asks.find((a) => a.id === id);
      setAsk(mine ?? null);
      setGone((n) => (mine ? 0 : Math.min(n + 1, 3)));
    }, () => undefined);
    void look();
    // Only while the question stands: a wrong password makes it anew. One small answer from memory every two seconds.
    const timer = window.setInterval(() => { if (!document.hidden) void look(); }, 2000);
    return () => { live = false; window.clearInterval(timer); };
  }, [id]);
  if (ask) return <AdminCard ask={ask} />;
  if (gone < 3) return null;
  return (
    <div className="tm-admin-gone">
      <p>Taskmaster was closed before this was answered, so the command did not run.</p>
      {onEnded && <button type="button" className="tm-btn-accent" disabled={busy} onClick={onEnded}>Go on</button>}
    </div>
  );
}

export function AdminCard({ ask }: { ask: AdminAsk }) {
  const [busy, setBusy] = useState(false);
  const [keep, setKeep] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  // Not in the state of the page: what is typed is read once, sent, and wiped.
  const field = useRef<HTMLInputElement>(null);
  const secret = ask.kind === "secret";
  const outside = ask.kind === "outside";
  const typed = secret || ask.needs_password;
  const wrong = ask.kind === "admin" && ask.tries_left < FULL;
  useEffect(() => { if (wrong) { setBusy(false); field.current?.focus(); } }, [wrong, ask.tries_left]);

  const answer = async (yes: boolean, always = false) => {
    const value = field.current?.value ?? "";
    if (yes && typed && !value) return field.current?.focus();
    if (field.current) field.current.value = "";
    setBusy(true);
    setProblem(null);
    try {
      await call("POST", `/api/admin/${encodeURIComponent(ask.id)}`, secret ? { yes, value: yes ? value : undefined } : { yes, password: yes && ask.needs_password ? value : undefined, keep_minutes: yes && keep && ask.needs_password ? 10 : 0, always });
    } catch (e) {
      setProblem(says(e));
      setBusy(false);
      store.pushNotice(says(e), "error");
    }
  };
  return (
    <form className="tm-admin" aria-label={secret ? "A secret is needed" : outside ? "Your sign-ins are needed" : "Administrator rights are needed"} onSubmit={(e: FormEvent) => { e.preventDefault(); void answer(true); }} data-testid="admin-card">
      <header>
        <span className="tm-admin-mark" aria-hidden>{secret ? <KeyRound size={17} /> : outside ? <UserRound size={17} /> : <ShieldAlert size={17} />}</span>
        <div>
          <h4>{secret ? ask.secret_label : ask.kind === "secret_use" ? `Run this with your ${ask.env_name}?` : outside ? "Run this as you?" : "Run this as administrator?"}</h4>
          {(ask.asked_by || ask.reason) && <p>{[ask.asked_by, ask.reason].filter(Boolean).join(": ")}</p>}
        </div>
      </header>
      {ask.command && <pre className="tm-mono" tabIndex={0}>{ask.command}</pre>}
      {ask.command && <p className="tm-admin-where">In <span className="tm-mono">{ask.cwd}</span></p>}
      {ask.warning && <p className="tm-admin-warn">{ask.warning}</p>}
      {ask.secret_url && <a className="tm-btn-subtle" href={ask.secret_url} target="_blank" rel="noreferrer">Get it at {new URL(ask.secret_url).host} <ExternalLink size={12} aria-hidden /></a>}
      {typed && (
        <label className="tm-admin-field">
          <span>{secret ? "Goes to the command that needs it, and nowhere else" : "Password of this computer"}</span>
          <input ref={field} className="tm-input" type="password" autoComplete="off" spellCheck={false} autoFocus={wrong} aria-invalid={wrong || undefined} aria-describedby={wrong || problem ? `admin-${ask.id}` : undefined} disabled={busy} data-testid="admin-password" />
        </label>
      )}
      {(wrong || problem) && <p className="tm-admin-bad" id={`admin-${ask.id}`} role="alert">{problem ?? `That password was not right. ${ask.tries_left === 1 ? "One try is" : `${ask.tries_left} tries are`} left.`}</p>}
      {!secret && ask.kind === "admin" && ask.needs_password && <label className="tm-admin-keep"><input type="checkbox" checked={keep} disabled={busy} onChange={(e) => setKeep(e.target.checked)} /> Keep the password for 10 minutes. Each command still asks.</label>}
      <footer>
        <button type="submit" className="tm-btn-accent" disabled={busy}>{busy ? "Working…" : secret ? "Hand it over" : "Run it once"}</button>
        {outside && !ask.warning && <button type="button" className="tm-btn-subtle" disabled={busy} data-tip="This exact command, in this project, from now on" onClick={() => void answer(true, true)}>Always here</button>}
        <button type="button" className="tm-btn-subtle" disabled={busy} onClick={() => void answer(false)}>No</button>
        <small>{secret ? "The agent never sees it." : typed ? "The agent never sees the password." : outside ? "Outside the sandbox, with your sign-ins and keys." : ""}</small>
      </footer>
    </form>
  );
}
