import { Check, Cpu, Loader2, Undo2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, followJob, type SetupJob } from "../../api";
import { store } from "../store/clientStore";
import { go } from "../store/router";
import { filesAreHere } from "../ui/filesHere";
import { kindOf, sizeText } from "../ui/files";
import { everyday, problem, type First, type LocalModel } from "./everydayApi";
import "./everyday.css";

const LOCAL = /^(ollama|lm-?studio|vllm|llama)/i;
const KIND: Record<string, string> = { Pictures: "a.png", Documents: "a.pdf", Spreadsheets: "a.xlsx", Slides: "a.pptx", Videos: "a.mp4", Music: "a.mp3", Archives: "a.zip", Installers: "a.deb", Code: "a.ts" };

/** The first minutes: a real job that needs no AI, and then an AI to work with. */
export function FirstRun({ botId, botName, children }: { botId: string; botName: string; children: ReactNode }) {
  const [first, setFirst] = useState<First | null>(null);
  useEffect(() => void everyday.first().then(setFirst, () => undefined), []);
  const box = useRef<HTMLDivElement>(null);
  // A room opens at its end. This one is read from its beginning.
  useEffect(() => { box.current?.closest(".tm-room-scroll")?.scrollTo(0, 0); }, [first]);
  if (!first?.fresh) return children;
  const tidy = first.plan && filesAreHere();
  return (
    <>
      <div className="tm-ed-first" data-testid="first-run" ref={box}>
        {tidy && <Tidy plan={first.plan!} />}
        <Engine botId={botId} botName={botName} />
      </div>
      {!tidy && children}
    </>
  );
}

function Tidy({ plan }: { plan: NonNullable<First["plan"]> }) {
  const [off, setOff] = useState<ReadonlySet<string>>(new Set());
  const [state, setState] = useState<"ask" | "busy" | "done" | "back">("ask");
  const [done, setDone] = useState<{ id: string; moved: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const chosen = plan.groups.filter((g) => !off.has(g.name));
  const count = chosen.reduce((n, g) => n + g.count, 0);
  const act = async (next: "done" | "back", what: () => Promise<void>) => {
    setState("busy");
    setError(null);
    try {
      await what();
      setState(next);
    } catch (e) {
      setError(problem(e, "It could not be done."));
      setState(next === "done" ? "ask" : "done");
    }
  };
  return (
    <section className="tm-ed-tidy" data-state={state}>
      <h2>{state === "done" ? `${done?.moved} files sorted` : state === "back" ? "Everything is back where it was" : `Your ${plan.folder} folder has ${plan.count} loose files. Shall I sort them?`}</h2>
      <p>{state === "done" ? `They are in folders inside ${plan.folder}. Changed your mind? One press puts every file back.` : state === "back" ? "That is how it always works: what a bot does to your files is in History, with an Undo." : "They go into folders by kind. Nothing is deleted or written over, and you can undo it."}</p>
      <ul>
        {plan.groups.map((g) => (
          <li key={g.name}>
            <button type="button" aria-pressed={!off.has(g.name)} disabled={state !== "ask"} data-kind={kindOf(KIND[g.name] ?? "a")} data-tip={g.samples.join(", ")} onClick={() => setOff((was) => { const next = new Set(was); if (!next.delete(g.name)) next.add(g.name); return next; })}>
              <span className="tm-ed-folder" aria-hidden><i /><i /><i /><b /></span>
              <strong>{g.name}</strong>
              <small>{g.count} · {sizeText(g.bytes)}</small>
            </button>
          </li>
        ))}
      </ul>
      {error && <p className="tm-problem" role="alert">{error}</p>}
      {(state === "ask" || (state === "busy" && !done)) && <button type="button" className="tm-btn-accent" disabled={!count || state === "busy"} onClick={() => void act("done", async () => setDone(await everyday.sort(plan.folder, chosen.map((g) => g.name))))} data-testid="first-sort">{state === "busy" ? "Sorting…" : `Sort ${count} files`}</button>}
      {done && state !== "back" && state !== "ask" && <button type="button" className="tm-btn-subtle" disabled={state === "busy"} onClick={() => void act("back", async () => { const told = await everyday.undo(done.id); if (told.left.length) throw new Error(told.left[0]); })} data-testid="first-undo"><Undo2 size={13} aria-hidden /><span>Put everything back</span></button>}
    </section>
  );
}

function Engine({ botId, botName }: { botId: string; botName: string }) {
  const [ready, setReady] = useState<string[] | null>(null);
  // Installed, but its program does not say whether somebody is signed in.
  const [found, setFound] = useState<string[]>([]);
  const [local, setLocal] = useState<LocalModel | null>(null);
  const [installJob, setInstallJob] = useState<SetupJob | null>(null);
  const [startingInstall, setStartingInstall] = useState(false);
  const [installError, setInstallError] = useState<string | null>(null);
  const handledInstallIdRef = useRef<string | null>(null);
  const look = useCallback(() => {
    void api.setup().then(({ providers }) => {
      const here = providers.filter((p) => p.installed && !LOCAL.test(p.id));
      setFound(here.filter((p) => p.signed_in === null).map((p) => p.name));
      setReady(here.filter((p) => p.signed_in).map((p) => p.name));
    }, () => setReady([]));
    void everyday.localModel().then(setLocal, () => undefined);
  }, []);
  useEffect(() => look(), [look]);
  const installJobId = installJob?.id ?? null;
  const installJobRunning = installJob?.state === "running";
  useEffect(() => {
    if (!installJobId || !installJobRunning) return;
    const onUpdate = (next: SetupJob) => {
      setInstallJob(next);
      if (next.state === "running") return;
      if (handledInstallIdRef.current === next.id) return;
      handledInstallIdRef.current = next.id;
      if (next.state === "done") {
        void everyday.fetchLocalModel().then(look, look);
      } else if (next.state === "cancelled") {
        setInstallError("Ollama install stopped.");
      } else {
        setInstallError(next.error || "Couldn’t install Ollama on this computer.");
      }
    };
    return followJob(installJobId, onUpdate, () => {
      void api.job(installJobId).then(onUpdate).catch(() => undefined);
    });
  }, [installJobId, installJobRunning, look]);
  const startOllamaInstall = async () => {
    if (startingInstall || installJobRunning) return;
    setStartingInstall(true);
    setInstallError(null);
    try {
      const started = await api.startProviderJob("ollama", "install");
      setInstallJob(started);
      if (started.state === "done") {
        handledInstallIdRef.current = started.id;
        await everyday.fetchLocalModel().then(look, look);
      } else if (started.state !== "running") {
        setInstallError(started.error || "Couldn’t install Ollama on this computer.");
      }
    } catch (e) {
      setInstallError(problem(e, "Couldn’t start installing Ollama."));
    } finally {
      setStartingInstall(false);
    }
  };
  const fetching = local?.fetching.state === "fetching";
  useEffect(() => {
    if (!fetching) return;
    let timer: number | null = null;
    const poll = () => {
      void everyday.localModel().then(setLocal, () => undefined);
    };
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      if (timer === null) timer = window.setInterval(poll, 1000);
    };
    const onVis = () => {
      sync();
      if (!document.hidden) poll();
    };
    sync();
    document.addEventListener("visibilitychange", onVis);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [fetching]);
  const use = async (model: string) => {
    if (await store.updateBot(botId, { harness: "ollama", model })) {
      store.pushNotice(`${botName} works with ${model} now, on this computer only.`);
      setReady([model]);
    }
  };
  if (!ready || !local) return null;
  if (ready.length) return <p className="tm-ed-ready"><Check size={14} strokeWidth={3} aria-hidden /><span>{ready.slice(0, 3).join(", ")} {ready.length === 1 ? "is" : "are"} ready. Ask {botName} anything below.</span></p>;
  if (found.length) return <p className="tm-ed-ready"><Check size={14} strokeWidth={3} aria-hidden /><span>{found.slice(0, 3).join(", ")} {found.length === 1 ? "is" : "are"} installed. Ask {botName} anything below. If it has to sign in first, it says so.</span></p>;
  const { fetching: f } = local;
  const part = f.total ? Math.round((f.done / f.total) * 100) : 0;
  return (
    <section className="tm-ed-engine">
      <h2>{botName} needs an AI to think with</h2>
      <div>
        <button type="button" className="tm-ed-choice" onClick={() => go("/settings/engines")}>
          <strong>Use one you have</strong><small>Claude, Codex, Grok, Antigravity or an API key</small>
        </button>
        {local.models.length > 0 ? (
          <button type="button" className="tm-ed-choice" onClick={() => void use(local.models[0]!)}><strong>Use {local.models[0]}</strong><small>Already on this computer, free and private</small></button>
        ) : local.running ? (
          <button type="button" className="tm-ed-choice" disabled={fetching} onClick={() => void everyday.fetchLocalModel().then(look)}>
            <strong>{fetching ? `Downloading, ${part}%` : "Get a free one"}</strong>
            <small>{fetching ? `${sizeText(f.done)} of ${sizeText(f.total)}` : `${local.suggested} runs on this computer. Nothing leaves it.`}</small>
            {fetching && <progress value={part} max={100} aria-label="Download" />}
          </button>
        ) : (
          <button
            type="button"
            className="tm-ed-choice"
            data-testid="first-install-ollama"
            disabled={startingInstall || installJobRunning}
            onClick={() => void startOllamaInstall()}
          >
            {startingInstall || installJobRunning ? (
              <>
                <strong><Loader2 size={14} className="tm-spin" aria-hidden /> Installing Ollama…</strong>
                <small>{installJob?.steps.find((s) => s.state === "running")?.label ?? "Setting up Ollama on this computer…"}</small>
              </>
            ) : (
              <>
                <strong><Cpu size={14} aria-hidden /> Get a free one</strong>
                <small>Installs Ollama and {local.suggested} on this computer. Nothing leaves it.</small>
              </>
            )}
          </button>
        )}
      </div>
      {f.state === "failed" && <p className="tm-problem" role="alert">{f.error}</p>}
      {installError && (
        <>
          <p className="tm-problem" role="alert">{installError}</p>
          <span style={{ display: "inline-flex", gap: 12, alignItems: "center", flexWrap: "wrap" }}>
            <button type="button" className="tm-btn-text" onClick={() => void startOllamaInstall()}>
              Try again
            </button>
            <a className="tm-btn-text" href="https://ollama.com/download" target="_blank" rel="noreferrer">
              Download Ollama manually
            </a>
          </span>
        </>
      )}
      {!local.running && !installError && !installJobRunning && (
        <button type="button" className="tm-btn-text" onClick={look}>Look again</button>
      )}
    </section>
  );
}
