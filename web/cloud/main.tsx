import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { Bot, ChevronRight, Clock3, History as HistoryIcon, Inbox as InboxIcon } from "lucide-react";
import type { ApprovalItem, ComputerSessionSummary, MachineProfile, MobileRoutineSummary, RunSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { BotMark } from "../src/next/ui/BotMark";
import { skyFor } from "../src/next/world/sky";
import { Chat } from "./Chat";
import { Connections } from "./Connections";
import { embeddedClient, host, native } from "./embedded";
import { lookOf, type Portrait } from "./Face";
import { morph, touch } from "./feel";
import { Home, NewBot } from "./Home";
import { useBack } from "./layers";
import { History, Inbox, Routines } from "./Lists";
import { MAIN_BOT, ago, botOf, isChat, threadOf, waiting } from "./model";
import { PersonaCall } from "./Persona";
import { togglePush } from "./push";
import { clientFor, forget, parseLink, restore } from "./session";
import { readLogin, startLogin } from "./t3";
import { TaskVoice } from "./TaskVoice";
import { useT3 } from "./useT3";
import "../src/next/styles/tokens.css";
import "../src/next/ui/ui.css";
import "./style.css";

const tabs = { Bots: Bot, Inbox: InboxIcon, History: HistoryIcon, Routines: Clock3 };
type Tab = keyof typeof tabs;
type Snapshot = Awaited<ReturnType<TaskmasterClient["cloudWorkspace"]>>;
const message = (e: unknown) => (e instanceof Error ? e.message : "Connection failed.");

/** Follow the phone's light or dark setting. */
function useDark() {
  const query = "(prefers-color-scheme: dark)";
  const [dark, setDark] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const m = matchMedia(query);
    const on = () => setDark(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  return dark;
}

/** The air of the bot in front: its sky, its paper and its key, on everything below. */
function Air({ bot, dark, children }: { bot: Portrait | null; dark: boolean; children: ReactNode }) {
  const look = lookOf(bot);
  const sky = skyFor(look.accent, dark ? "dark" : "light");
  useEffect(() => {
    document.querySelector('meta[name="theme-color"]')?.setAttribute("content", sky.top);
    native("tint", sky.top, sky.paper);
  }, [sky]);
  return (
    <div
      className="cloud"
      style={{
        "--sky-top": sky.top, "--sky-low": sky.low, "--paper": sky.paper,
        "--bot-accent": look.accent, "--bot-btn-bg": look.buttonBg, "--bot-btn-ink": look.onButton,
        "--bot-accent-ink": dark ? look.accentDark : look.accentLight,
      } as CSSProperties}
    >
      {children}
    </div>
  );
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
        <BotMark size={44} />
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

/** Names and looks of the bots from last time, so the first screen is there before the computer answers. No words are kept. */
const KNOWN = "tm.phone.bots.";
function knownBots(id: string): Portrait[] {
  try {
    const list = JSON.parse(localStorage.getItem(KNOWN + id) ?? "[]");
    return Array.isArray(list) ? list : [];
  } catch {
    return [];
  }
}

function Workspace({ profile, dark }: { profile: MachineProfile; dark: boolean }) {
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
  const [routines, setRoutines] = useState<MobileRoutineSummary[]>();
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
        // What has not changed keeps its identity, so a quiet poll draws nothing.
        setSnap((was) => {
          const now = workspace.value;
          if (!was) return now;
          const same = <T,>(a: T, b: T) => (JSON.stringify(a) === JSON.stringify(b) ? a : b);
          return { ...now, bots: same(was.bots, now.bots), sessions: same(was.sessions, now.sessions) };
        });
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
          setRoutines(undefined);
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
        if (success) {
          setNotice(success);
          touch("good");
        }
        refresh((n) => n + 1);
        return true;
      } catch (e) {
        setNoticeError(true);
        touch("bad");
        setNotice(message(e) + " Check the task before retrying.");
        return false;
      } finally {
        pending.current = false;
        setBusy(false);
      }
    },
    [online],
  );

  // Locally started tasks show at once and give way to the synced copy. Newest first.
  const sessions = useMemo(() => {
    const synced = (snap?.sessions ?? []).filter(isChat);
    const ids = new Set(synced.map((s) => s.id));
    return [...started.filter((s) => !ids.has(s.id)), ...synced].sort((a, b) => b.created_at - a.created_at);
  }, [snap?.sessions, started]);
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

  const [known] = useState(() => knownBots(profile.id));
  // History owns retired bots. Never repopulate the list from old sessions.
  const bots = useMemo(() => (revoked ? [] : ((snap?.bots as Portrait[] | undefined) ?? known)), [snap?.bots, known, revoked]);
  useEffect(() => {
    try {
      if (revoked) localStorage.removeItem(KNOWN + profile.id);
      else if (snap?.bots) localStorage.setItem(KNOWN + profile.id, JSON.stringify(snap.bots.map(({ id, name, tagline, avatar, model_3d, colors }) => ({ id, name, tagline, avatar, model_3d, colors }))));
    } catch {
      // Only the first moment of the next visit is slower.
    }
  }, [snap?.bots, profile.id, revoked]);
  const portrait = useCallback(
    (id: string): Portrait =>
      bots.find((b) => b.id === id) ?? { id, name: sessions.find((s) => botOf(s) === id)?.bot_name || (id === MAIN_BOT ? "Taskmaster" : "Bot") },
    [bots, sessions],
  );
  const needsYou = sessions.filter(waiting);
  const inboxCount = needsYou.length + approvals.length;

  // The bot whose island is in front, kept for the next visit.
  const [picked, setPicked] = useState(() => {
    try { return localStorage.getItem("tm.phone.front") ?? ""; } catch { return ""; }
  });
  const front = chat && tab === "Bots" ? chat.bot : (bots.find((b) => b.id === picked) ?? bots[0])?.id ?? MAIN_BOT;
  const pick = useCallback((id: string) => {
    setPicked(id);
    try { localStorage.setItem("tm.phone.front", id); } catch { /* this visit only */ }
  }, []);

  const list = useRef(sessions);
  list.current = sessions;
  /** With no session given: what needs the person or runs now, else what was last talked about. */
  const openBot = useCallback((bot: string, session?: string) => {
    const mine = list.current.filter((s) => botOf(s) === bot);
    const focus = session ?? (mine.find((s) => waiting(s) || s.status === "running") ?? mine[0])?.id ?? "";
    touch("tick");
    morph(bot, () => {
      setTab("Bots");
      setChat({ bot, focus });
      setNotice("");
      pick(bot);
    });
  }, [pick]);
  const closeChat = () => { if (chat) morph(chat.bot, () => setChat(undefined)); };
  useBack(Boolean(chat) && tab === "Bots", closeChat);
  useBack(tab !== "Bots", () => setTab("Bots"));

  const [voice, setVoice] = useState(false);
  const [calling, setCalling] = useState(false);
  const [creating, setCreating] = useState(false);
  const talk = useCallback(() => {
    touch("tick");
    if (host) native("voice", front);
    else setVoice(true);
  }, [front]);

  // Native screens (Computer, notifications) can open the owning bot at an
  // exact session without falling back to whichever task is newest.
  useEffect(() => {
    const open = (request: { bot?: unknown; session?: unknown } | null | undefined) => {
      if (!request || typeof request.bot !== "string" || !request.bot.trim()) return;
      setTab("Bots");
      setChat({ bot: request.bot, focus: typeof request.session === "string" ? request.session : "" });
      setNotice("");
    };
    window.tmOpenSession = open;
    return () => {
      if (window.tmOpenSession === open) delete window.tmOpenSession;
    };
  }, []);

  const thread = useMemo(() => (chat?.focus ? threadOf(sessions, chat.focus) : []), [sessions, chat?.focus]);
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

  const inChat = Boolean(chat) && tab === "Bots";
  const state = revoked || error ? "error" : snap?.online ? (snap.current ? "live" : "stale") : "off";
  const signIn = signingIn ? "Verifying access on your computer…"
    : verified ? "T3 Code connected and tools verified."
    : (loginMessage && !loginMessage.includes("tools verified") ? loginMessage : "") || (!online ? "Bring your computer online to connect." : t3Label);
  return (
    <Air bot={portrait(front)} dark={dark}>
      <main className="cloud-app" data-screen={inChat ? "chat" : tab}>
        {!inChat && (
          <header className="cloud-top">
            <Connections
              client={client} profile={profile} name={name} project={snap?.project} state={state} status={status} online={online}
              alerts={() => (host ? native("alerts") : void togglePush(client).then(setNotice, (e) => setNotice(message(e))))}
              persona={() => (host?.nativeVoice || host?.hosts.find((h) => h.id === host?.active)?.direct ? native("persona") : setCalling(true))}
              leave={host ? undefined : () => {
                if (confirm("Remove " + name + " from this browser? To revoke access, use Devices on the computer.")) forget();
              }}
            />
          </header>
        )}
        {error && (
          <div className="cloud-banner cloud-banner-row" role="alert" data-tone="error">
            <span>{error}</span>
            <button type="button" className="ph-quiet" onClick={() => refresh((n) => n + 1)}>Try again</button>
          </div>
        )}
        {banner && !inChat && <p className="cloud-banner">{banner}</p>}
        {notice && <button type="button" className="cloud-toast" role="status" data-tone={noticeError ? "error" : undefined} onClick={() => setNotice("")}>{notice}</button>}

        {tab === "Bots" && (chat ? (
          <Chat
            key={chat.bot}
            bot={portrait(chat.bot)}
            thread={thread}
            client={client}
            act={act}
            online={online}
            busy={busy}
            back={closeChat}
            fresh={() => setChat({ bot: chat.bot, focus: "" })}
            opening={opening}
            talk={talk}
            say={(words) => { setNoticeError(false); setNotice(words); }}
            started={(s) => {
              setStarted((l) => [s, ...l]);
              setChat({ bot: chat.bot, focus: s.id });
            }}
          />
        ) : !revoked && (
          <Home bots={bots} sessions={sessions} front={front} dark={dark} loading={!snap} pick={pick} open={openBot} talk={talk} create={() => setCreating(true)} />
        ))}

        {tab !== "Bots" && (
          <section className="ph-paper ph-page" key={tab}>
            <h1>{tab}</h1>
            {!snap && !error && <p className="cloud-empty">Connecting to {name}…</p>}
            {snap && tab === "Inbox" && <Inbox needs={needsYou} approvals={approvals} face={portrait} open={openBot} act={act} client={client} online={online} busy={busy} t3={{ verified, words: signIn, connect: verified || t3 === "checking" || t3 === "unknown" || signingIn ? undefined : () => void connectT3() }} />}
            {snap && tab === "History" && (
              <History
                client={client} online={online} sessions={sessions} runs={runs} face={portrait} open={openBot} disabled={!online || busy}
                cancel={(r) => { if (confirm("Cancel this run?")) void act(() => client.cancelRun(r.id), "Cancellation requested"); }}
              />
            )}
            {snap && tab === "Routines" && <Routines routines={routines ?? []} loaded={Boolean(routines)} face={portrait} act={act} client={client} off={!online || busy} />}
          </section>
        )}

        {!inChat && (
          <nav className="cloud-nav" aria-label="Screens">
            {(Object.keys(tabs) as Tab[]).map((t) => {
              const Icon = tabs[t];
              return (
                <button
                  type="button"
                  key={t}
                  aria-current={t === tab ? "page" : undefined}
                  onClick={() => {
                    if (t !== tab) touch("tick");
                    setTab(t);
                    setChat(undefined);
                    setNotice("");
                  }}
                >
                  <span className="cloud-nav-icon">
                    <Icon size={21} strokeWidth={t === tab ? 2.2 : 1.8} aria-hidden />
                    {t === "Inbox" && inboxCount > 0 && <b aria-label={inboxCount + " waiting"}>{inboxCount}</b>}
                  </span>
                  {t}
                </button>
              );
            })}
          </nav>
        )}
        {voice && <TaskVoice client={client} bot={portrait(front)} busyWith={sessions.find((s) => botOf(s) === front && s.status === "running")} close={() => setVoice(false)} />}
        {calling && <PersonaCall client={client} end={(reason) => { setCalling(false); if (reason) { setNoticeError(true); setNotice(reason); } }} />}
        {creating && <NewBot client={client} online={online} close={() => setCreating(false)} created={(id) => { setCreating(false); refresh((n) => n + 1); openBot(id, ""); }} />}
      </main>
    </Air>
  );
}

function App({ start }: { start: string }) {
  const dark = useDark();
  if (saved && !start && !location.search.includes("pair=1")) return <Workspace profile={saved} dark={dark} />;
  return <Air bot={null} dark={dark}><Pair initial={start} /></Air>;
}

let initial = location.hash.startsWith("#pair=") ? location.href : "";
if (location.hash) history.replaceState(null, "", location.pathname);
const active = host?.hosts.find(h => h.id === host?.active);
const saved: MachineProfile | null = active ? { id: active.id, name: active.name, role: "laptop", tier: active.cloud ? "relay" : "direct", online: true } : restore();
let callback = readLogin(saved?.supabaseMachineId);
createRoot(document.getElementById("root")!).render(<App start={initial} />);
initial = "";
