import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowDownToLine, Check, ChevronDown, ChevronRight, CircleAlert, GitBranch, GitMerge, GitPullRequestArrow, LoaderCircle, Sparkle, Square } from "lucide-react";
import { MOD } from "../../desktop";
import { store } from "../store/clientStore";
import { BranchMenu } from "./Branches";
import { code, type CodeThread, type GitState, type Ship as What, type Shipping, type ShipStep } from "./codeApi";
import { codeStore, complain, says } from "./codeStore";
import { Menu } from "./Menu";
import { fileName } from "./TurnView";

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
/** How far a press of the button goes. */
type Far = "commit" | "push" | "pull";
const FAR = "taskmaster.code.far.v1";
const readFar = (): Far => { try { return (localStorage.getItem(FAR) as Far | null) ?? "commit"; } catch { return "commit"; } };
const LABEL: Record<Far, string> = { commit: "Commit", push: "Commit and push", pull: "Commit and open a pull request" };
const BARE: Record<Far, string> = { commit: "Commit", push: "Push", pull: "Open a pull request" };
const drafts = new Map<string, string>();

/** Where the work goes next: into a commit, up to the server, into a pull request, or back into its branch. */
export function Ship({ thread, busy, onAsk, onPull }: { thread: CodeThread; busy: boolean; onAsk: (text: string) => void; onPull: () => void }) {
  const id = thread.id;
  const [git, setGit] = useState<GitState | null>(null);
  const [doing, setDoing] = useState<string | null>(null);
  const [note, setNote] = useState<{ text: string; bad?: boolean } | null>(null);
  const [message, setMessage] = useState(() => drafts.get(id) ?? "");
  const [far, setFar] = useState(readFar);
  const [farMenu, setFarMenu] = useState<{ x: number; y: number } | null>(null);
  const [branches, setBranches] = useState<{ x: number; y: number } | null>(null);
  /** The files that go into the commit. Null: those this thread changed. */
  const [picked, setPicked] = useState<Set<string> | null>(null);
  const [picking, setPicking] = useState(false);
  /** The words of the pull request, while they are written. */
  const [pull, setPull] = useState<{ title: string; body: string; draft: boolean } | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const ship = thread.ship;
  const going = ship?.state === "going";
  const settled = busy ? "busy" : `${thread.changed} ${ship?.state ?? ""}`;

  const load = useCallback(() => code.git(id).then(setGit, () => setGit(null)), [id]);
  useEffect(() => {
    void load();
    const back = () => void load();
    window.addEventListener("focus", back);
    return () => window.removeEventListener("focus", back);
  }, [load, settled]);
  useEffect(() => { setNote(null); setPicked(null); setPicking(false); setPull(null); setMessage(drafts.get(id) ?? ""); }, [id]);
  const write = (text: string) => { setMessage(text); if (text) drafts.set(id, text); else drafts.delete(id); };
  // What was typed for a commit is done with once the commit is made.
  const wasDone = useRef<string | null>(null);
  useEffect(() => {
    if (!ship || ship.state === "going") return;
    if (ship.commit && wasDone.current !== ship.since) { wasDone.current = ship.since; write(""); setPicked(null); setPicking(false); }
    if (ship.state === "done") { setPull(null); if (ship.url && ship.steps.includes("pull")) onPull(); }
  }, [ship?.state, ship?.since]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(160, el.scrollHeight + 2)}px`;
  }, [message, git]);

  const loose = useMemo(() => git?.changed ?? [], [git]);
  const own = Boolean(thread.branch && git?.base);
  const farOff = Boolean(git?.remote && git.base?.startsWith(`${git.remote}/`));
  const ahead = git?.ahead ?? 0;
  // A branch that is not on the server yet has everything still to push.
  const unpushed = git?.unpushed ?? (git?.remote && (ahead > 0 || !own) ? Math.max(1, ahead) : 0);
  const canPull = own && Boolean(git?.remote) && !thread.pr;
  const ways: Far[] = git?.remote ? (canPull ? ["commit", "push", "pull"] : ["commit", "push"]) : ["commit"];
  const now: Far = ways.includes(far) ? far : ways.includes("push") && far === "pull" ? "push" : "commit";
  const off = busy || doing !== null || going;

  if (!git?.git) return null;
  const run = async (what: string, act: () => Promise<string>) => {
    setDoing(what);
    setNote(null);
    try { setNote({ text: await act() }); } catch (e) { setNote({ text: says(e, "That did not work."), bad: true }); }
    setDoing(null);
    void load();
  };
  const start = (to: Far, words?: { title: string; body: string; draft: boolean }) => {
    setNote(null);
    const what: What = { commit: loose.length > 0, push: to !== "commit", pull: to === "pull", message, paths: picked ? [...picked] : [], title: words?.title ?? "", body: words?.body ?? "", draft: words?.draft ?? false };
    code.ship(id, what).catch((e) => setNote({ text: says(e, "That did not work."), bad: true }));
  };
  const go = (to: Far) => {
    if (off || (loose.length > 0 && picked?.size === 0)) return;
    if (to !== "pull") return start(to);
    const [first, ...rest] = message.trim().split("\n");
    setPull({ title: first || thread.title, body: rest.join("\n").trim(), draft: false });
  };
  const keep = (to: Far) => { setFar(to); try { localStorage.setItem(FAR, to); } catch { /* A private window forgets. */ } go(to); };
  const words = (what: "commit" | "pull") => void run(`words:${what}`, async () => {
    const said = await code.words(id, what, picked ? [...picked] : []);
    if (what === "commit") write([said.title, said.body].filter(Boolean).join("\n\n"));
    else setPull((was) => was && { ...was, title: said.title, body: said.body });
    if (said.plain) throw new Error("The agent did not write anything usable, so this is the thread’s name.");
    return "Read it once before you send it.";
  });
  const pick = async () => {
    if (picking) return setPicking(false);
    setPicking(true);
    if (picked) return;
    // Ticked at first: what this thread changed.
    const its = await code.diff(id, { of: "thread" }).then((d) => new Set(d.files.map((f) => f.path)), () => new Set<string>());
    setPicked((was) => was ?? new Set(loose.filter((p) => its.has(p))));
  };
  const toggle = (path: string) => setPicked((was) => { const next = new Set(was); if (!next.delete(path)) next.add(path); return next; });

  const toBranch = (name: string, create: boolean) => void run("branch", async () => { const r = await code.branch(id, name, create); return `Now on ${r.branch}.`; });
  const at = (el: HTMLElement) => { const r = el.getBoundingClientRect(); return { x: r.left, y: r.bottom + 6 }; };
  const state = [own && ahead ? `${plural(ahead, "commit")} ahead of ${git.base}` : null, own && git.behind ? `${git.behind} behind` : null, loose.length ? `${plural(loose.length, "file")} not committed` : unpushed && !own ? "Not pushed yet" : "Everything is committed"].filter(Boolean).join(" · ");
  return (
    <footer className="tm-code-git" data-testid="code-git">
      <div className="tm-code-git-line">
        <button type="button" className="tm-code-branch tm-mono" disabled={off} data-tip="Another branch" onClick={(e) => setBranches(at(e.currentTarget))} data-testid="code-branch"><GitBranch size={13} aria-hidden /><span>{git.branch ?? "no branch"}</span><ChevronDown size={12} aria-hidden /></button>
        <small>{state}</small>
      </div>

      {ship && ship.state !== "done" ? <Going ship={ship} onClose={() => void code.unship(id).catch((e) => complain(e, "It could not be stopped."))} onAsk={busy ? undefined : (text) => { void code.unship(id).catch(() => undefined); onAsk(text); }} /> : <>
        {loose.length > 0 && !pull && (
          <form className="tm-code-commit" onSubmit={(e) => { e.preventDefault(); go(now); }}>
            <div className="tm-code-message">
              <textarea ref={box} rows={1} className="tm-textarea" value={message} onChange={(e) => write(e.target.value)} placeholder={thread.title} aria-label="Commit message" spellCheck
                onKeyDown={(e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.nativeEvent.isComposing) { e.preventDefault(); go(now); } }} />
              <button type="button" className="tm-icon-btn" disabled={off} aria-label="Let the agent write it" data-tip="Let the agent write it" onClick={() => words("commit")}>{doing === "words:commit" ? <LoaderCircle size={14} className="tm-code-spins" aria-hidden /> : <Sparkle size={14} aria-hidden />}</button>
            </div>
            <div className="tm-code-commit-do">
              <button type="button" className="tm-btn-text" aria-expanded={picking} onClick={() => void pick()}><ChevronRight size={12} className="tm-code-turnable" aria-hidden /> {picked ? `${picked.size} of ${plural(loose.length, "file")}` : "What this thread changed"}</button>
              <span className="tm-code-gap" />
              <span className="tm-code-both">
                <button type="submit" className="tm-btn-accent" disabled={off || picked?.size === 0} data-tip={busy ? "When the agent is done" : picked?.size === 0 ? "Choose a file" : undefined} data-keys={`${MOD} Enter`}>{LABEL[now]}</button>
                {ways.length > 1 && <button type="button" className="tm-btn-accent" disabled={off} aria-label="How far" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setFarMenu({ x: r.right - 260, y: r.top - 128 }); }}><ChevronDown size={14} aria-hidden /></button>}
              </span>
            </div>
            {picking && <ul className="tm-code-picked" aria-label="Files to commit">{loose.map((p) => <li key={p}><label title={p}><input type="checkbox" checked={picked?.has(p) ?? false} disabled={!picked} onChange={() => toggle(p)} /><span className="tm-mono">{fileName(p)} <small>{p.split("/").slice(0, -1).join("/")}</small></span></label></li>)}</ul>}
          </form>
        )}
        {pull && (
          <form className="tm-code-pullform" aria-label="New pull request" onSubmit={(e) => { e.preventDefault(); start("pull", pull); }} data-testid="code-pullform">
            <div className="tm-code-message"><input className="tm-input" autoFocus value={pull.title} aria-label="Title of the pull request" onChange={(e) => setPull({ ...pull, title: e.target.value })} />
              <button type="button" className="tm-icon-btn" disabled={off} aria-label="Let the agent write it" data-tip="Let the agent write it" onClick={() => words("pull")}>{doing === "words:pull" ? <LoaderCircle size={14} className="tm-code-spins" aria-hidden /> : <Sparkle size={14} aria-hidden />}</button></div>
            <textarea className="tm-textarea" rows={5} value={pull.body} aria-label="What it does" placeholder="What it does, and what to look at" onChange={(e) => setPull({ ...pull, body: e.target.value })} />
            <div className="tm-code-commit-do">
              <label><input type="checkbox" checked={pull.draft} onChange={(e) => setPull({ ...pull, draft: e.target.checked })} /> Draft</label>
              <span className="tm-code-gap" />
              <button type="button" className="tm-btn-subtle" onClick={() => setPull(null)}>Cancel</button>
              <button type="submit" className="tm-btn-accent" disabled={off || !pull.title.trim()}><GitPullRequestArrow size={14} aria-hidden /> Open it</button>
            </div>
          </form>
        )}
        {!pull && <div className="tm-code-git-do">
          {own && (git.behind ?? 0) > 0 && <button type="button" className="tm-btn-subtle" disabled={off || loose.length > 0} data-tip={loose.length ? "Commit first" : undefined} onClick={() => void run("update", async () => {
            if (await code.update(id)) return `It has what is new in ${git.base} now.`;
            onAsk(`Bringing in ${git.base} left conflicts. Resolve them so that both sides keep what they meant, and run the tests.`);
            return "Both sides changed the same lines. The agent is asked to sort it out.";
          })}><ArrowDownToLine size={14} aria-hidden /> Bring in {git.base}</button>}
          {own && !farOff && ahead > 0 && <button type="button" className="tm-btn-subtle" disabled={off || loose.length > 0} onClick={() => void run("merge", async () => { await code.merge(id); return `It is in ${git.base} now.`; })}><GitMerge size={14} aria-hidden /> Merge into {git.base}</button>}
          {!loose.length && git.remote && unpushed > 0 && <button type="button" className="tm-btn-subtle" disabled={off} onClick={() => go("push")}>{BARE.push}</button>}
          {!loose.length && canPull && ahead > 0 && <button type="button" className="tm-btn-accent" disabled={off} onClick={() => go("pull")}><GitPullRequestArrow size={14} aria-hidden /> {BARE.pull}</button>}
        </div>}
      </>}
      {note && <p className="tm-code-note" data-bad={note.bad || undefined} role="status">{!note.bad && <Check size={13} aria-hidden />} {note.text}</p>}
      {farMenu && <Menu at={farMenu} title="How far" onClose={() => setFarMenu(null)} items={ways.map((w) => ({ label: LABEL[w], on: w === now, run: () => keep(w) }))} />}
      {branches && <BranchMenu at={branches} title="Another branch" load={() => code.branches(id)} onClose={() => setBranches(null)}
        onPick={(b) => { if (b.open_in) return store.pushNotice(`${b.name} is open in ${b.open_in}.`, "info"); if (b.name !== git.branch) toBranch(b.name, false); }}
        onCreate={(name) => toBranch(name, true)}
        foot={!thread.branch && thread.turns > 0 ? { label: "Move this thread to a branch of its own", run: () => void run("own", async () => { codeStore.put(await code.ownBranch(id)); return "It works in a folder of its own now. The project is as it was before."; }) } : undefined} />}
    </footer>
  );
}

const DOES: Record<ShipStep, [string, string]> = { commit: ["Commit", "Committing"], push: ["Push", "Pushing"], pull: ["Pull request", "Opening the pull request"] };

/** What git and the project's hooks say while they say it. */
function Going({ ship, onClose, onAsk }: { ship: Shipping; onClose: () => void; onAsk?: (text: string) => void }) {
  const going = ship.state === "going";
  const [open, setOpen] = useState(false);
  const shows = open || !going;
  const end = useRef<HTMLPreElement>(null);
  useEffect(() => { if (end.current) end.current.scrollTop = end.current.scrollHeight; }, [ship.lines, shows]);
  const at = ship.steps.indexOf(ship.step);
  const last = ship.lines.trimEnd().split("\n").at(-1) ?? "";
  const fix = () => onAsk?.(`${DOES[ship.step][1]} did not work. Find out why, fix the cause and not the check, and tell me when I can try again. Do not commit or push yourself.\n\n\`\`\`\n${(ship.lines.trim() || ship.error || "").slice(-6000)}\n\`\`\``);
  return (
    <div className="tm-code-going" data-state={ship.state} data-testid="code-ship" role="status">
      <ol>{ship.steps.map((s, i) => <li key={s} data-is={i < at ? "done" : i > at ? "waits" : ship.state}>{i < at ? <Check size={13} aria-hidden /> : i === at && going ? <LoaderCircle size={13} className="tm-code-spins" aria-hidden /> : i === at ? <CircleAlert size={13} aria-hidden /> : <i aria-hidden />}{DOES[s][i === at && going ? 1 : 0]}</li>)}</ol>
      {!going && <p>{ship.state === "stopped" ? "Stopped." : ship.error}</p>}
      {going && last && !open && <button type="button" className="tm-code-last tm-mono" onClick={() => setOpen(true)} title="Show all of it">{last}</button>}
      {shows && ship.lines.trim() && ship.lines.trim() !== ship.error?.trim() && <pre className="tm-mono" ref={end}>{ship.lines}</pre>}
      <div>
        {going ? <button type="button" className="tm-btn-subtle" onClick={onClose}><Square size={12} aria-hidden /> Stop</button>
          : <><button type="button" className="tm-btn-subtle" onClick={onClose}>Close</button>{ship.state === "failed" && onAsk && <button type="button" className="tm-btn-accent" onClick={fix}>Let the agent fix it</button>}</>}
      </div>
    </div>
  );
}
