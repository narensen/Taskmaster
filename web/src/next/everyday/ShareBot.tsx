import { Check, Copy } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import type { Bot } from "../../api";
import { store } from "../store/clientStore";
import { go } from "../store/router";
import type { BotShape } from "../store/types";
import { BotMark } from "../ui/BotMark";
import { CHARACTERS } from "../ui/characters";
import { Sheet } from "../ui/Sheet";
import { everyday, problem, type SharedBot } from "./everydayApi";
import "./everyday.css";

function Card({ bot }: { bot: SharedBot }) {
  const shape = (bot.shape in CHARACTERS ? bot.shape : "lumi") as BotShape;
  return (
    <div className="tm-ed-card">
      <BotMark shape={shape} color={bot.color} size={72} />
      <div><strong>{bot.name}</strong>{bot.tagline && <p>{bot.tagline}</p>}</div>
    </div>
  );
}

/** One link with the whole bot in it. */
export function ShareBot({ bot, onClose }: { bot: Bot; onClose: () => void }) {
  const [shared, setShared] = useState<{ link: string; bot: SharedBot; personal: string[] } | null>(null);
  const [bare, setBare] = useState(false);
  const [had, setHad] = useState(0);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setCopied(false);
    void everyday.shareBot(bot.id, bare).then((s) => { setShared(s); setError(null); if (!bare) setHad(s.bot.shown.length); }, (e) => setError(problem(e, "The link could not be made.")));
  }, [bot.id, bare]);
  const copy = async () => {
    if (!shared) return;
    try {
      await navigator.clipboard.writeText(shared.link);
      setCopied(true);
    } catch {
      setError("The link could not be copied. Select it below and copy it yourself.");
    }
  };
  return (
    <Sheet
      title={`Give ${bot.name} to a friend`}
      lead="The link holds its look, its job and what you showed it. Your chats, files, memory, accounts and AI stay here."
      onClose={onClose}
      testId="share-bot"
      foot={<button type="button" className="tm-btn-accent" disabled={!shared} onClick={() => void copy()} data-testid="share-copy">{copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}<span>{copied ? "Copied" : "Copy the link"}</span></button>}
    >
      {shared && <Card bot={shared.bot} />}
      {had > 0 && <label className="tm-ed-check"><input type="checkbox" checked={!bare} onChange={(e) => setBare(!e.target.checked)} />With what you showed it ({had})</label>}
      {shared && shared.personal.length > 0 && (
        <div className="tm-ed-mind" role="note">
          <strong>Look at this first. It reads like personal details:</strong>
          <ul>{shared.personal.map((line, i) => <li key={i}>{line}</li>)}</ul>
          <p>Your friend will see it. You can change it under Edit job, or in what the bot learned from you.</p>
        </div>
      )}
      {shared && <input className="tm-input" readOnly value={shared.link} aria-label="The link" onFocus={(e) => e.target.select()} />}
      <p className="tm-sheet-lead">Your friend opens Taskmaster, presses + and pastes the link.</p>
      {error && <p className="tm-problem" role="alert">{error}</p>}
    </Sheet>
  );
}

/** A friend's bot, shown whole before it is added. */
export function AddBot({ onClose }: { onClose: () => void }) {
  const [link, setLink] = useState("");
  const [bot, setBot] = useState<SharedBot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const read = async (text: string) => {
    setLink(text);
    setBot(null);
    setError(null);
    if (!text.trim()) return;
    try {
      setBot((await everyday.lookAtBot(text)).bot);
    } catch (e) {
      setError(problem(e, "This link could not be read."));
    }
  };
  const add = async (e: FormEvent) => {
    e.preventDefault();
    if (!bot || busy) return;
    setBusy(true);
    try {
      const { bot: made } = await everyday.addBot(link);
      await store.refreshBots();
      onClose();
      go(`/bot/${encodeURIComponent(made.id)}`);
    } catch (err) {
      setError(problem(err, "The bot could not be added."));
      setBusy(false);
    }
  };
  return (
    <Sheet
      title="Add a friend’s bot"
      onClose={onClose}
      testId="add-bot"
      foot={bot && <button type="submit" form="tm-add-bot" className="tm-btn-accent" disabled={busy} data-testid="add-bot-go">{busy ? "Adding…" : `Add ${bot.name}`}</button>}
    >
      <form id="tm-add-bot" onSubmit={add} className="tm-ed-form">
        <label className="tm-field">The link<input className="tm-input" autoFocus value={link} onChange={(e) => void read(e.target.value)} placeholder="Paste it here" /></label>
      </form>
      {error && <p className="tm-problem" role="alert">{error}</p>}
      {bot && (
        <>
          <Card bot={bot} />
          <p className="tm-sheet-lead">Somebody else wrote this. Read what it is told to do. It gets no account of yours, and it still asks before it pays, deletes or sends.</p>
          {bot.instructions && <div className="tm-ed-told"><strong>Its job</strong><p>{bot.instructions}</p></div>}
          {bot.shown.map((s, i) => <details key={i} className="tm-ed-told"><summary>{s.name}</summary><ol>{s.steps.map((t, j) => <li key={j}>{t}</li>)}</ol></details>)}
        </>
      )}
    </Sheet>
  );
}
