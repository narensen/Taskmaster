import { useEffect, useState, useRef } from "react";
import { createRoot } from "react-dom/client";
import {
  ArrowUp,
  Bot,
  ChevronRight,
  Clock3,
  Inbox,
  ListChecks,
  LogOut,
  Monitor,
  RefreshCw,
} from "lucide-react";
import type {
  ApprovalItem,
  BotSummary,
  ComputerSessionSummary,
  MachineProfile,
  MobileRoutineSummary,
  RunSummary,
} from "../../mobile/src/types";
import { clientFor, forget, heartbeat, parseLink, restore } from "./session";
import "@fontsource-variable/geist";
import "./style.css";

const tabs = { Bots: Bot, Runs: ListChecks, Inbox, Routines: Clock3 };
type Tab = keyof typeof tabs;
const message = (e: unknown) => (e instanceof Error ? e.message : "Connection failed.");
const brand = (
  <div className="brand">
    <img src="/icon.png" alt="" />
    Taskmaster
  </div>
);

function Pair({ initial }: { initial: string }) {
  const [link, setLink] = useState(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pair = link && parseLink(link);
  async function connect() {
    if (!pair || busy) return;
    setBusy(true);
    try {
      await clientFor(pair.profile).pairSupabasePhone(pair.credentials);
      location.replace("/");
    } catch {
      setError("Pairing failed. Check your connection or create a fresh QR in Devices.");
      setBusy(false);
    }
  }
  return (
    <main className="pair">
      {brand}
      <section>
        <h1>{pair ? "Connect to " + pair.profile.name + "?" : "Bring your bots with you"}</h1>
        {pair ? (
          <p>
            Only connect to a computer you trust. This browser will stay signed in to{" "}
            {new URL(pair.profile.supabaseUrl!).hostname}.
          </p>
        ) : (
          <>
            <p>
              On your computer, open <b>Devices → Cloud relay</b>. Create a pairing QR and scan it with your
              phone camera, or paste the private link here.
            </p>
            <label>
              Pairing link
              <input
                type="password"
                autoComplete="off"
                placeholder="Paste your link"
                value={link}
                onChange={(e) => {
                  setLink(e.target.value.trim());
                  setError("");
                }}
              />
            </label>
            {link && <p role="alert">Use a Supabase cloud pairing link from Devices.</p>}
          </>
        )}
        {error && <p role="alert">{error}</p>}
        <button className="primary" disabled={!pair || busy} onClick={connect}>
          {busy ? "Connecting…" : "Connect this phone"} <ChevronRight size={18} />
        </button>
        {pair && (
          <button
            disabled={busy}
            onClick={() => {
              setLink("");
              setError("");
            }}
          >
            Use another link
          </button>
        )}
      </section>
      <small>Keep your computer awake and Taskmaster running.</small>
    </main>
  );
}

function Workspace({ profile }: { profile: MachineProfile }) {
  const [client] = useState(() => clientFor(profile));
  const [tab, setTab] = useState<Tab>("Bots");
  const [bots, setBots] = useState<BotSummary[]>([]);
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [runs, setRuns] = useState<RunSummary[]>([]);
  const [inbox, setInbox] = useState<ApprovalItem[]>([]);
  const [routines, setRoutines] = useState<MobileRoutineSummary[]>([]);
  const [bot, select] = useState("");
  const [task, setTask] = useState("");
  const [screen, setScreen] = useState("");
  const [online, setOnline] = useState<boolean>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [revision, refresh] = useState(0);
  const pending = useRef(false);
  useEffect(() => {
    let live = true;
    let loading = false;
    // One visible tab × one bounded snapshot per refresh, never a request per row.
    async function load() {
      if (loading || document.hidden) return;
      loading = true;
      try {
        const rows = await client.listComputerSessions();
        const awake = await heartbeat(client);
        if (!live) return;
        setOnline(awake);
        setSessions(rows);
        if (tab === "Bots") {
          const list = await client.listBots();
          if (live) setBots(list);
        }
        if (tab === "Runs") {
          const list = await client.listRuns();
          if (live) setRuns(list);
        }
        if (tab === "Inbox") {
          const list = await client.listApprovals();
          if (live) setInbox(list);
        }
        if (tab === "Routines") {
          const list = await client.listRoutines();
          if (live) setRoutines(list);
        }
        if (live) setError("");
      } catch (e) {
        if (live) {
          setError(message(e));
          setOnline(undefined);
          setScreen("");
          setSessions([]);
          setBots([]);
          setRuns([]);
          setInbox([]);
          setRoutines([]);
        }
      } finally {
        loading = false;
      }
    }
    void load();
    const timer = setInterval(load, 12000);
    document.addEventListener("visibilitychange", load);
    return () => {
      live = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", load);
    };
  }, [client, tab, revision]);
  async function act(fn: () => Promise<unknown>, success: string) {
    if (pending.current || !online) return;
    pending.current = true;
    setBusy(true);
    setNotice("");
    try {
      await fn();
      setNotice(success);
      refresh((n) => n + 1);
    } catch (e) {
      setNotice(message(e) + " Check activity before retrying.");
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }
  const disabled = !online || busy;
  const active = bots.find((b) => b.id === bot);
  const waiting = sessions.filter((s) => s.handoff);
  const visible = tab === "Inbox" ? waiting : sessions.filter((s) => !bot || s.bot_id === bot);
  function showTask(s: ComputerSessionSummary) {
    return (
      <article key={s.id}>
        <small>
          {s.bot_name} · {s.status.replaceAll("_", " ")} · {new Date(s.created_at * 1000).toLocaleString()}
        </small>
        <h3>{s.task}</h3>
        {s.job?.status_line && <p>{s.job.status_line}</p>}
        {s.final_reply && <p>{s.final_reply}</p>}
        {s.error && <p role="alert">{s.error}</p>}
        {s.handoff && (
          <>
            <b>{s.handoff.reason}</b>
            <p>{s.handoff.instructions}</p>
            {s.handoff.category === "secret" ? (
              <p>Enter secrets on your computer.</p>
            ) : (
              <div className="actions">
                {s.handoff.options?.length ? (
                  s.handoff.options.map((option) => (
                    <button
                      disabled={disabled}
                      key={option}
                      onClick={() => act(() => client.resumeComputerSession(s.id, option), "Reply sent")}
                    >
                      {option}
                    </button>
                  ))
                ) : (
                  <button
                    disabled={disabled}
                    onClick={() => {
                      const reply = prompt(s.handoff!.reason);
                      if (reply?.trim())
                        void act(() => client.resumeComputerSession(s.id, reply), "Reply sent");
                    }}
                  >
                    Reply
                  </button>
                )}
              </div>
            )}
          </>
        )}
        {s.status === "running" && (
          <div className="actions">
            <button
              disabled={disabled}
              onClick={() => {
                const text = prompt("What should change?");
                if (text?.trim()) void act(() => client.steerComputerSession(s.id, text), "Guidance sent");
              }}
            >
              Steer
            </button>
            <button
              disabled={disabled}
              onClick={() => {
                if (confirm("Stop this bot task?"))
                  void act(() => client.cancelComputerSession(s.id), "Stop requested");
              }}
            >
              Stop
            </button>
          </div>
        )}
      </article>
    );
  }
  return (
    <main>
      <header>
        {brand}
        <button aria-label="Refresh" onClick={() => refresh((n) => n + 1)}>
          <RefreshCw size={17} />
        </button>
        <button
          aria-label="Forget computer"
          onClick={() => {
            if (confirm("Remove this computer from this browser? To revoke access, use Devices on your PC."))
              forget();
          }}
        >
          <LogOut size={17} />
        </button>
      </header>
      <div className="status">
        <i className={online ? "online" : ""} />
        {profile.name} ·{" "}
        {error
          ? "Disconnected"
          : online === undefined
            ? "Connecting…"
            : online
              ? "Cloud relay"
              : "Computer offline"}
      </div>
      {online === false && <p>Showing the last sync. Wake your computer to send commands.</p>}
      {error && <p role="alert">{error}</p>}
      <h1>{active?.name || tab}</h1>
      {notice && (
        <button className="notice" role="status" onClick={() => setNotice("")}>
          {notice}
        </button>
      )}
      {busy && <p role="status">Waiting for your computer…</p>}
      {tab === "Bots" && (
        <>
          {active ? (
            <>
              <button
                onClick={() => {
                  select("");
                  setTask("");
                }}
              >
                ← All bots
              </button>
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  if (task.trim())
                    void act(async () => {
                      await client.startComputerSession({ task: task.trim(), bot_id: bot });
                      setTask("");
                    }, "Task started");
                }}
              >
                <textarea
                  placeholder={"Ask " + active.name}
                  aria-label="Task"
                  value={task}
                  disabled={busy}
                  onChange={(e) => setTask(e.target.value)}
                />
                <button className="primary" disabled={disabled || !task.trim()} aria-label="Send task">
                  <ArrowUp />
                </button>
              </form>
            </>
          ) : (
            bots.map((b) => (
              <button className="row" key={b.id} onClick={() => select(b.id)}>
                {b.avatar && /^\/(bots\/[\w-]+|icon)\.png$/.test(b.avatar) ? (
                  <img src={b.avatar} alt="" />
                ) : (
                  <span className="avatar">{b.name.slice(0, 1)}</span>
                )}
                <span>
                  <b>{b.name}</b>
                  <small>{b.tagline}</small>
                </span>
                <ChevronRight size={18} />
              </button>
            ))
          )}
          <h2>Recent activity</h2>
          {online !== undefined && !visible.length && <p>No recent tasks.</p>}
          {visible.map(showTask)}
        </>
      )}
      {tab === "Inbox" && (
        <>
          {waiting.map(showTask)}
          {!waiting.length && !inbox.length && online !== undefined && <p>Nothing needs your approval.</p>}
          {inbox.map((a) => (
            <article key={a.id}>
              <h3>{a.tool}</h3>
              <p>{a.reason}</p>
              <pre>{a.command || a.paths?.join("\n")}</pre>
              <div className="actions">
                {(["allow", "deny"] as const).map((d) => (
                  <button
                    disabled={disabled}
                    key={d}
                    onClick={() => act(() => client.decideApproval(a.id, d), "Decision sent")}
                  >
                    {d === "allow" ? "Allow" : "Deny"}
                  </button>
                ))}
              </div>
            </article>
          ))}
        </>
      )}
      {tab === "Runs" && (
        <>
          <button
            disabled={disabled}
            onClick={() =>
              act(async () => {
                const shot = await client.captureComputerScreen();
                if (!shot.data || !/^image\/(jpeg|png|webp)$/.test(shot.mime))
                  throw Error("No screen available.");
                setScreen("data:" + shot.mime + ";base64," + shot.data);
              }, "Screen captured")
            }
          >
            <Monitor size={16} /> Capture screen
          </button>
          {screen && (
            <button className="screen" onClick={() => setScreen("")}>
              <img alt="Computer screen, tap to dismiss" src={screen} />
            </button>
          )}
          {sessions.map(showTask)}
          <h2>Project runs</h2>
          {!runs.length && online !== undefined && <p>No project runs.</p>}
          {runs.map((r) => (
            <article key={r.id}>
              <small>
                {r.phase} · {r.state}
              </small>
              <h3>{r.prompt_head || r.id}</h3>
              <p>{r.state_reason}</p>
              {r.active && (
                <button
                  disabled={disabled}
                  onClick={() => {
                    if (confirm("Cancel this run?"))
                      void act(() => client.cancelRun(r.id), "Cancellation requested");
                  }}
                >
                  Cancel run
                </button>
              )}
            </article>
          ))}
        </>
      )}
      {tab === "Routines" && (
        <>
          {!routines.length && online !== undefined && <p>No routines yet.</p>}
          {routines.map((r) => (
            <article key={r.id}>
              <h3>{r.name}</h3>
              <p>
                {r.enabled ? r.schedule || r.kind : "Paused"} · {r.run_count} runs
              </p>
              <button
                disabled={disabled}
                onClick={() => act(() => client.runRoutine(r.id), "Routine started")}
              >
                Run now
              </button>
            </article>
          ))}
        </>
      )}
      <nav>
        {(Object.keys(tabs) as Tab[]).map((t) => {
          const Icon = tabs[t];
          return (
            <button
              key={t}
              aria-current={t === tab ? "page" : undefined}
              onClick={() => {
                setTab(t);
                select("");
                setTask("");
                setScreen("");
                setNotice("");
                window.scrollTo(0, 0);
              }}
            >
              <Icon size={20} />
              {t}
            </button>
          );
        })}
      </nav>
    </main>
  );
}

let initial = location.hash.startsWith("#pair=") ? location.href : "";
if (location.hash) history.replaceState(null, "", location.pathname);
const saved = restore();
createRoot(document.getElementById("root")!).render(
  saved && !initial ? <Workspace profile={saved} /> : <Pair initial={initial} />,
);
initial = "";
