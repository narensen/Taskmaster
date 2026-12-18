import { useT3 } from "./useT3";
import { host, native, embeddedClient } from "./embedded";
import { Connections } from "./Connections";
import { Voice } from "./Voice";
import { togglePush } from "./push";
import { readLogin, startLogin } from "./t3";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { Bell, ChevronRight, Clock3, History as HistoryIcon, Inbox, LogOut, RefreshCw, Search } from "lucide-react";
import type { ApprovalItem, ComputerSessionSummary, MachineProfile, MobileRoutineSummary, RunSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { TaskmasterMark } from "../src/components/BotAvatar";
import { clientFor, forget, parseLink, restore } from "./session";
import { Avatar, Directory, type Portrait } from "./Directory";
import { Chat } from "./Chat";
import { MAIN_BOT, ago, botOf, sessionLabel, statusWord, threadOf, waiting } from "./model";
import "@fontsource-variable/geist";
import "./style.css";

const tabs = { Bots: TaskmasterMark, Inbox, History: HistoryIcon, Routines: Clock3 };
type Tab = keyof typeof tabs;
type Snapshot = Awaited<ReturnType<TaskmasterClient["cloudWorkspace"]>>;
const message = (e: unknown) => (e instanceof Error ? e.message : "Connection failed.");
const Mark = ({ size = 28 }: { size?: number }) => <TaskmasterMark size={size} />;

/** Follow the phone's light or dark setting, like the main app's two themes. */
function useScheme() {
  const query = "(prefers-color-scheme: dark)";
  const [dark, setDark] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const m = matchMedia(query);
    const on = () => setDark(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  useEffect(() => {
    document.querySelector('meta[name="theme-color"]')?.setAttribute("content", dark ? "#121212" : "#ffffff");
  }, [dark]);
  return dark ? "theme-dark" : "theme-light";
}

function Shell({ children }: { children: ReactNode }) {
  return <div className={"shell cloud " + useScheme()}>{children}</div>;
}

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
    <main className="cloud-pair">
      <div className="cloud-brand">
        <Mark size={32} />
        Taskmaster
      </div>
      <section>
        <h1>{pair ? "Connect to " + pair.profile.name + "?" : "Your bots, on your phone"}</h1>
        {pair ? (
          <p>
            Only connect to a computer you trust. This browser stays signed in to{" "}
            <b>{new URL(pair.profile.supabaseUrl!).hostname}</b>.
          </p>
        ) : (
          <>
            <p>
              On your computer, open <b>Devices → Cloud relay</b> and create a pairing QR. Scan it with your phone camera,
              or paste the private link here.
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
            {link && !pair && <p role="alert">Use a Supabase cloud pairing link from Devices.</p>}
          </>
        )}
        {error && <p role="alert">{error}</p>}
        <button className="cloud-primary" disabled={!pair || busy} onClick={connect}>
          {busy ? "Connecting…" : "Connect this phone"} <ChevronRight size={18} />
        </button>
        {pair && (
          <button
            className="cloud-ghost"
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
      <small>Keep your computer awake with Taskmaster running.</small>
    </main>
  );
}

function SessionRow({ s, bot, open }: { s: ComputerSessionSummary; bot: Portrait; open: () => void }) {
  return (
    <li>
      <button className="cloud-row" onClick={open}>
        <Avatar bot={bot} size={36} flat />
        <span className="cloud-row-copy">
          <strong>{s.task}</strong>
          <small>
            {bot.name} · <span data-status={waiting(s) ? "waiting" : s.status}>{sessionLabel(s)}</span>
          </small>
        </span>
        <ChevronRight size={17} aria-hidden />
      </button>
    </li>
  );
}

const filters = ["All", "Working", "Waiting", "Done", "Failed"] as const;
function History({
  sessions,
  runs,
  portrait,
  open,
  cancel,
  disabled,
}: {
  sessions: ComputerSessionSummary[];
  runs: RunSummary[];
  portrait: (id: string) => Portrait;
  open: (s: ComputerSessionSummary) => void;
  cancel: (r: RunSummary) => void;
  disabled: boolean;
}) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<(typeof filters)[number]>("All");
  const needle = query.trim().toLowerCase();
  const shown = sessions.filter((s) => {
    const word = statusWord(s);
    if (filter === "Working" && word !== "Working") return false;
    if (filter === "Waiting" && !waiting(s)) return false;
    if (filter === "Done" && s.status !== "done") return false;
    if (filter === "Failed" && s.status !== "failed") return false;
    if (!needle) return true;
    return [s.task, s.bot_name, portrait(botOf(s)).name, s.final_reply, s.error]
      .some((t) => t?.toLowerCase().includes(needle));
  });
  return (
    <>
      <label className="cloud-search">
        <Search size={16} aria-hidden />
        <input type="search" aria-label="Search history" placeholder="Search tasks and replies" value={query} onChange={(e) => setQuery(e.target.value)} />
      </label>
      <div className="cloud-filters" role="group" aria-label="Filter history">
        {filters.map((f) => (
          <button key={f} className="cloud-chip" aria-pressed={f === filter} onClick={() => setFilter(f)}>
            {f}
          </button>
        ))}
      </div>
      {shown.length ? (
        <ul className="cloud-list">
          {shown.map((s) => (
            <SessionRow key={s.id} s={s} bot={portrait(botOf(s))} open={() => open(s)} />
          ))}
        </ul>
      ) : (
        <p className="cloud-empty">{sessions.length ? "No tasks match." : "No bot tasks yet."}</p>
      )}
      {runs.length > 0 && (
        <>
          <h2 className="cloud-section">Project runs</h2>
          <ul className="cloud-list">
            {runs.map((r) => (
              <li key={r.id} className="cloud-card">
                <small>
                  {r.phase} · {r.state}
                </small>
                <strong>{r.prompt_head || r.id}</strong>
                {r.state_reason && <p>{r.state_reason}</p>}
                {r.active && (
                  <button className="cloud-ghost" disabled={disabled} onClick={() => cancel(r)}>
                    Cancel run
                  </button>
                )}
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

function Workspace({ profile }: { profile: MachineProfile }) {
  const [client] = useState(() => host ? embeddedClient() : clientFor(profile));
  const bootOpen = host?.open && typeof host.open.bot === "string" && host.open.bot ? host.open : undefined;
  const [tab, setTab] = useState<Tab>(() => bootOpen ? "Bots" : callback ? "Inbox" : "Bots");

  const [loginMessage, setLoginMessage] = useState(callback?.error || "");
  const [signingIn, setSigningIn] = useState(Boolean(callback?.reply));
  useEffect(() => {
    const reply = callback?.reply;
    callback = undefined;
    if (!reply) return;
    void client.finishT3Login(reply).then((result) => {

      setLoginMessage(result.connected ? "T3 Code connected and tools verified." : "Could not verify T3 Code.");
    }).catch((e) => setLoginMessage(message(e))).finally(() => setSigningIn(false));
  }, [client]);

  async function connectT3() {
    setSigningIn(true);
    setLoginMessage("");
    try {
      if (host) { native("devices"); return; }
      await startLogin(client, profile.supabaseMachineId!);
    } catch (e) {
      setLoginMessage(message(e));
    } finally {
      setSigningIn(false);
    }
  }
  const [snap, setSnap] = useState<Snapshot>();
  const [runs, setRuns] = useState<RunSummary[]>([]);
  const [approvals, setApprovals] = useState<ApprovalItem[]>([]);
  const [routines, setRoutines] = useState<MobileRoutineSummary[]>([]);
  // Chat: the open bot and which conversation. null = its latest, "" = a new one.
  const [chat, setChat] = useState<{ bot: string; focus: string } | undefined>(() =>
    bootOpen ? { bot: bootOpen.bot, focus: typeof bootOpen.session === "string" ? bootOpen.session : "" } : undefined
  );
  const [started, setStarted] = useState<ComputerSessionSummary[]>([]);
  const [error, setError] = useState("");
  const [revoked, setRevoked] = useState(false);
  const [notice, setNotice] = useState("");
  const [noticeError, setNoticeError] = useState(false);
  useEffect(() => {
    if (!notice || noticeError) return;
    const timer = window.setTimeout(() => setNotice(""), 3000);
    return () => window.clearTimeout(timer);
  }, [notice, noticeError]);
  const [busy, setBusy] = useState(false);
  const [revision, refresh] = useState(0);
  const [, tick] = useState(0);
  const pending = useRef(false);
  const fastPoll = useRef(false);

  useEffect(() => {
    let live = true;
    let loading = false;
    let failures = 0;
    let paused = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    function schedule() {
      clearTimeout(timer);
      if (!live || paused) return;
      // One visible page × at most two requests per poll: 5 s while a bot is
      // working or waiting, 12 s idle, backing off to 30 s on failures.
      const base = fastPoll.current ? 5000 : 12000;
      const delay = failures ? Math.min(30000, base * 2 ** Math.min(failures, 2)) : base;
      timer = setTimeout(() => void load(), delay);
    }

    async function load() {
      clearTimeout(timer);
      if (!live || paused) return;
      // No timer while backgrounded: visibilitychange starts the next poll.
      if (document.hidden) return;
      if (loading) return;
      loading = true;
      try {
        const extra =
          tab === "History"
            ? client.listRuns()
            : tab === "Inbox"
              ? client.listApprovals()
              : tab === "Routines"
                ? client.listRoutines()
                : null;
        // Start the tab's extra request beside the workspace poll so a phone
        // never waits two round trips for History, Inbox or Routines.
        const [workspace, list] = await Promise.allSettled([client.cloudWorkspace(), extra]);
        if (!live) return;
        if (workspace.status === "rejected") throw workspace.reason;
        setSnap(workspace.value);
        if (list.status === "rejected") throw list.reason;
        if (list.status === "fulfilled" && list.value) {
          if (tab === "History") setRuns(list.value as RunSummary[]);
          else if (tab === "Inbox") setApprovals(list.value as ApprovalItem[]);
          else if (tab === "Routines") setRoutines(list.value as MobileRoutineSummary[]);
        }
        setError("");
        setRevoked(false);
        failures = 0;
      } catch (e) {
        failures = Math.min(failures + 1, 4);
        if (!live) return;
        const text = message(e);
        setError(text);
        if (/revoked/i.test(text)) {
          setRevoked(true);
          setSnap(undefined);
          setRuns([]);
          setApprovals([]);
          setRoutines([]);
          setChat(undefined);
        }
      } finally {
        loading = false;
        if (live && !document.hidden) schedule();
      }
    }

    function onVisible() {
      if (!document.hidden && !paused) void load();
    }
    function onPageHide() {
      paused = true;
      clearTimeout(timer);
    }
    function onPageShow() {
      paused = false;
      failures = 0;
      void load();
    }
    function onOnline() {
      failures = 0;
      void load();
    }
    void load();
    // Relative times ("2 min ago") stay honest between polls.
    const clock = setInterval(() => {
      if (!paused && !document.hidden) tick((n) => n + 1);
    }, 30000);
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("online", onOnline);
    window.addEventListener("pagehide", onPageHide);
    window.addEventListener("pageshow", onPageShow);
    return () => {
      live = false;
      clearTimeout(timer);
      clearInterval(clock);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("online", onOnline);
      window.removeEventListener("pagehide", onPageHide);
      window.removeEventListener("pageshow", onPageShow);
    };
  }, [client, tab, revision]);

  const online = Boolean(snap?.online) && !error;
  const t3 = useT3(client, online, signingIn, revision);
  const verified = t3 === "connected";
  const t3Label = { connected: "Connected", checking: "Checking…", offline: "Offline", unknown: "Status unavailable", disconnected: "Not connected" }[t3];
  const act = useCallback(
    async (fn: () => Promise<unknown>, success: string) => {
      if (pending.current || !online) return false;
      pending.current = true;
      setBusy(true);
      setNotice("");
      try {
        await fn();
        setNoticeError(false);
        setNotice(success);
        refresh((n) => n + 1);
        return true;
      } catch (e) {
        setNoticeError(true);
        setNotice(message(e) + " Check the task before retrying.");
        return false;
      } finally {
        pending.current = false;
        setBusy(false);
      }
    },
    [online],
  );

  // Locally started tasks show at once and give way to the synced copy.
  const sessions = useMemo(() => {
    const synced = snap?.sessions ?? [];
    const ids = new Set(synced.map((s) => s.id));
    return [...started.filter((s) => !ids.has(s.id)), ...synced];
  }, [snap, started]);
  // A working or waiting bot deserves quicker updates than an idle roster.
  fastPoll.current =
    sessions.some((s) => s.status === "running" || waiting(s)) ||
    (tab === "Inbox" && approvals.length > 0) ||
    (tab === "History" && runs.some((r) => r.active));
  useEffect(() => {
    const ids = new Set((snap?.sessions ?? []).map((s) => s.id));
    setStarted((list) => {
      const keep = (s: ComputerSessionSummary) => !ids.has(s.id) && !s.id.startsWith("pending-");
      return list.some((s) => !keep(s)) ? list.filter(keep) : list;
    });
  }, [snap]);

  // History owns retired bots. Never repopulate the directory from old sessions.
  const bots = (snap?.bots ?? []) as Portrait[];
  const portrait = useCallback(
    (id: string): Portrait =>
      bots.find((b) => b.id === id) ?? {
        id,
        name: sessions.find((s) => botOf(s) === id)?.bot_name || (id === MAIN_BOT ? "Taskmaster" : "Bot"),
      },
    [bots, sessions],
  );
  const needsYou = sessions.filter(waiting);
  const inboxCount = needsYou.length + approvals.length;

  const openBot = (bot: string, focus: string | null = null) => {
    setTab("Bots");
    // Pin the chosen thread so finishing a run doesn't clear the open chat.
    const current = focus ?? sessions.find(s => botOf(s) === bot && (waiting(s) || s.status === "running"))?.id ?? "";
    setChat({ bot, focus: current });
    setNotice("");
    window.scrollTo(0, 0);
  };

  // Native screens (Computer, notifications) can open the owning bot at an
  // exact session without falling back to whichever task is newest.
  useEffect(() => {
    const open = (request: { bot?: unknown; session?: unknown } | null | undefined) => {
      if (!request || typeof request.bot !== "string" || !request.bot.trim()) return;
      setTab("Bots");
      setChat({
        bot: request.bot,
        focus: typeof request.session === "string" ? request.session : "",
      });
      setNotice("");
      window.scrollTo(0, 0);
    };
    window.tmOpenSession = open;
    return () => {
      if (window.tmOpenSession === open) delete window.tmOpenSession;
    };
  }, []);

  const thread = chat?.focus ? threadOf(sessions, chat.focus) : [];
  const opening = Boolean(chat?.focus && !thread.length);

  const name = snap?.name || profile.name;
  let status = "Connecting…";
  if (revoked) status = "Access revoked";
  else if (error) status = "Disconnected";
  else if (snap && !snap.online) status = "Offline";
  else if (snap && !snap.current) status = "Synced " + ago(snap.synced);
  else if (snap) status = "Live";

  let banner = "";
  if (snap && !error) {
    if (!snap.online)
      banner = name + " is offline. Showing what it last sent " + ago(snap.seen) + ". Wake it to send tasks.";
    else if (!snap.current)
      banner =
        name + " is online, but its bots haven’t synced since " + ago(snap.synced) +
        ". On the computer, open Devices → Cloud relay and choose Sync now.";
  }

  return (
    <main className={"cloud-app" + (chat && tab === "Bots" ? " is-chat" : "")}>
      <header className="cloud-top">
        <div className="cloud-brand">
          <Mark />
          <h1>{tab}</h1>
        </div>
        <Connections client={client} profile={profile} name={name} project={snap?.project}/>
        <span className="cloud-status" data-state={revoked || error ? "error" : snap?.online ? (snap.current ? "live" : "stale") : "off"}>
          <i aria-hidden />
          {status}
        </span>
        <button className="cloud-icon" aria-label="Bot notifications" disabled={!online}
          onClick={() => host ? native("alerts") : void togglePush(client).then(setNotice, (error) => setNotice(message(error)))}>
          <Bell size={17} />
        </button>
        <button className="cloud-icon" aria-label="Refresh" onClick={() => refresh((n) => n + 1)}>
          <RefreshCw size={17} />
        </button>
        {!host && <button
          className="cloud-icon"
          aria-label="Forget computer"
          onClick={() => {
            if (confirm("Remove " + name + " from this browser? To revoke access, use Devices on the computer.")) forget();
          }}
        >
          <LogOut size={17} />
        </button>}
      </header>

      {error && (
        <div className="cloud-banner cloud-banner-row" role="alert" data-tone="error">
          <span>{error}</span>
          <button type="button" className="cloud-chip" onClick={() => refresh((n) => n + 1)}>
            Try again
          </button>
        </div>
      )}
      {banner && <p className="cloud-banner">{banner}</p>}
      {notice && (
        <button className="cloud-toast" role="status" onClick={() => setNotice("")}>
          {notice}
        </button>
      )}

      {!snap && !error && <p className="cloud-empty">Connecting to {name}…</p>}

      {snap && tab === "Bots" &&
        (chat ? (
          <Chat
            key={chat.bot}
            bot={portrait(chat.bot)}
            thread={thread}
            client={client}
            act={act}
            online={online}
            busy={busy}
            back={() => setChat(undefined)}
            fresh={() => setChat({ bot: chat.bot, focus: "" })}
            opening={opening}
            started={(s) => {
              setStarted((list) => [s, ...list]);
              setChat({ bot: chat.bot, focus: s.id });
            }}
          />
        ) : (
          <>
            <Voice client={client} online={online} created={id => { refresh(n => n+1); openBot(id, ""); }} />
            {!bots.length && <p className="cloud-empty">No bots synced yet. Earlier tasks are in History.</p>}
            <button className="phone-t3" onClick={() => setTab("Inbox")}>
              <span>T3 Code</span><span role="status" data-connected={verified}>{t3Label}</span><ChevronRight size={15}/>
            </button>
            <Directory bots={bots} sessions={sessions} open={(id) => openBot(id)} />
          </>
        ))}

      {snap && tab === "History" && (
        <History
          sessions={sessions}
          runs={runs}
          portrait={portrait}
          open={(s) => openBot(botOf(s), s.id)}
          disabled={!online || busy}
          cancel={(r) => {
            if (confirm("Cancel this run?")) void act(() => client.cancelRun(r.id), "Cancellation requested");
          }}
        />
      )}

      {snap && tab === "Inbox" && (
        <>
          <section className="cloud-card cloud-t3">
            <strong><span aria-hidden>T3</span> T3 Code MCP</strong>
            <p role="status">{signingIn ? "Verifying access on your computer…" :
              verified ? "T3 Code connected and tools verified." :
              (loginMessage && !loginMessage.includes("tools verified") ? loginMessage : "") ||
              (t3 === "checking" ? "Checking T3 Code…" : t3 === "unknown" ? "Status unavailable. Refresh to check again." : "") ||
              (online ? "Approve access in T3 Connect to work with coding threads from your phone." : "Bring your computer online to connect.")}</p>
            {verified ? <button className="cloud-primary" onClick={() => setTab("Bots")}>Open Bots <ChevronRight size={16} /></button>
              : t3 === "checking" || t3 === "unknown" ? null : <button className="cloud-primary" disabled={!online || signingIn || busy} onClick={() => void connectT3()}>
                  Connect T3 Code <ChevronRight size={16} />
                </button>}
          </section>
          {!needsYou.length && !approvals.length && <p className="cloud-empty">Nothing needs you right now.</p>}
          {needsYou.length > 0 && (
            <ul className="cloud-list">
              {needsYou.map((s) => (
                <li key={s.id} className="cloud-card">
                  <small>
                    {portrait(botOf(s)).name} · {ago(s.created_at * 1000)}
                  </small>
                  <strong>{s.handoff?.reason}</strong>
                  <p>{s.task}</p>
                  <button className="cloud-primary" onClick={() => openBot(botOf(s), s.id)}>
                    Open conversation <ChevronRight size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          {approvals.length > 0 && (
            <>
              <h2 className="cloud-section">Approvals</h2>
              <ul className="cloud-list">
                {approvals.map((a) => (
                  <li key={a.id} className="cloud-card">
                    <small>Tool · {a.tool}</small>
                    <strong>{a.reason}</strong>
                    {(a.command || a.paths?.length) && <pre>{a.command || a.paths?.join("\n")}</pre>}
                    <div className="cloud-actions">
                      <button className="cloud-primary" disabled={!online || busy} onClick={() => void act(() => client.decideApproval(a.id, "allow"), "Allowed")}>
                        Allow
                      </button>
                      <button className="cloud-ghost" disabled={!online || busy} onClick={() => void act(() => client.decideApproval(a.id, "deny"), "Denied")}>
                        Deny
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            </>
          )}
        </>
      )}

      {snap && tab === "Routines" && (
        <>
          {!routines.length && <p className="cloud-empty">No routines yet. Create them in Taskmaster on your computer.</p>}
          <ul className="cloud-list">
            {routines.map((r) => (
              <li key={r.id} className="cloud-card cloud-routine">
                <span>
                  <strong>{r.name}</strong>
                  <small>
                    {r.enabled ? r.schedule || r.kind : "Paused"} · {r.run_count} {r.run_count === 1 ? "run" : "runs"}
                  </small>
                </span>
                <button className="cloud-ghost" disabled={!online || busy} onClick={() => void act(() => client.runRoutine(r.id), "Routine started")}>
                  Run now
                </button>
              </li>
            ))}
          </ul>
        </>
      )}

      <nav className="cloud-nav">
        {(Object.keys(tabs) as Tab[]).map((t) => {
          const Icon = tabs[t];
          return (
            <button
              key={t}
              aria-current={t === tab ? "page" : undefined}
              onClick={() => {
                setTab(t);
                setChat(undefined);
                setNotice("");
                window.scrollTo(0, 0);
              }}
            >
              <span className="cloud-nav-icon">
                <Icon size={20} />
                {t === "Inbox" && inboxCount > 0 && <b aria-label={inboxCount + " waiting"}>{inboxCount}</b>}
              </span>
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
const active = host?.hosts.find(h => h.id === host?.active);
const saved: MachineProfile | null = active ? { id: active.id, name: active.name, role: "laptop", tier: active.cloud ? "relay" : "direct", online: true } : restore();
let callback = readLogin(saved?.supabaseMachineId);
createRoot(document.getElementById("root")!).render(
  <Shell>{saved && !initial && !location.search.includes("pair=1") ? <Workspace profile={saved} /> : <Pair initial={initial} />}</Shell>,
);
initial = "";
