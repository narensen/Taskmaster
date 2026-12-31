import * as Notifications from "expo-notifications";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Alert, AppState, Image, KeyboardAvoidingView, Modal, Platform, ScrollView, StyleSheet, View, useColorScheme,
} from "react-native";
import { SafeAreaProvider, SafeAreaView, useSafeAreaInsets } from "react-native-safe-area-context";
import { StatusBar } from "expo-status-bar";
import { fetch as streamFetch } from "expo/fetch";
import * as Linking from "expo-linking";
import { themeForScheme, type ThemePalette } from "./src/theme";
import { Action, Notice, Pressable, Text, Typography, ui, useBack } from "./src/components/UI";
import type { ComputerSessionSummary, MachineProfile } from "./src/types";
import {
  type LidCloseFailover, detectLidCloseFailover, ensureSupabaseSession, learnRoad, loadMachines, probeMachineTier, saveMachines,
} from "./src/store/machines";
import { TaskmasterClient } from "./src/transport/client";
import { demoClient } from "./src/transport/demo";
import { provideRoad, roadWay } from "./src/transport/road";
import {
  attachNotificationActionListener, notifyApprovalNeeded, registerActionableNotifications,
  syncRunProgressActivity,
} from "./src/native/notifications";
import { PairScreen } from "./src/screens/PairScreen";
import { MachinesScreen } from "./src/screens/MachinesScreen";
import { RunsScreen } from "./src/screens/RunsScreen";
import { RunDetailScreen } from "./src/screens/RunDetailScreen";
import { FilesScreen } from "./src/screens/FilesScreen";
import { IssuesScreen } from "./src/screens/IssuesScreen";
import { PhoneShell } from "./src/screens/PhoneShell";
import { Assistant } from "./src/screens/Assistant";
import { BotChat } from "./src/screens/BotsScreen";
import type { BotSummary } from "./src/types";
import { ComputerScreen } from "./src/screens/ComputerScreen";
import { sessionOpenRequest, type SessionOpenRequest } from "./src/handoff";
import { inboxItems, runAction, runProgressKey } from "./src/runState";
import { messageOf, useResource } from "./src/useResource";
import { startTalk, useNotices } from "./src/notices";
import { openPage, useUpdates } from "./src/updates";
import { PLAY, TO_THE_EDGE } from "./src/play";
import { getLocalVoiceNative } from "./modules/taskmaster-local-voice";
import { PrivacyScreen } from "./src/screens/PrivacyScreen";

const localVoice = getLocalVoiceNative();
/** A notification about another computer opens its chat once that one is in front. */
let openNext: { host: string; bot: string; session?: string } | null = null;
provideRoad(
  localVoice?.openRoad ? async (road) => `http://127.0.0.1:${await localVoice.openRoad!(road.id, road.relay ?? null, road.near)}` : null,
  async (id) => {
    const now = await localVoice?.roadState?.(id);
    return now ? (now.straight ? "straight" : "relay") : undefined;
  },
);
const primaryDestinations = ["Bots", "Computer", "Inbox", "Devices"] as const;
const codingDestinations = ["Home", "Runs", "Issues", "Files"] as const;
type Destination = (typeof primaryDestinations)[number] | (typeof codingDestinations)[number];
const connection = { direct: "Direct", realtime: "Realtime", relay: "Cloud queue", offline: "Offline" };
export default function App() {
  const theme = themeForScheme(useColorScheme());
  // The bots page paints its own sky. The bars around it take the same colours, and give them back on other screens.
  const [tint, setTint] = useState<{ top: string; bottom: string } | null>(null);
  const top = tint?.top ?? theme.bg;
  const bottom = tint?.bottom ?? theme.bg;
  // Android's own bar carries on where the app ends. Said again when the app comes back, as another window may have changed it.
  useEffect(() => {
    const paint = () => void localVoice?.barColour?.(bottom, theme.mode === "light").catch(() => {});
    paint();
    const sub = AppState.addEventListener("change", (state) => { if (state === "active") paint(); });
    return () => sub.remove();
  }, [bottom, theme.mode]);
  return (
    <SafeAreaProvider>
      <Typography>
        <SafeAreaView edges={["top", "left", "right"]} style={[ui.flex, { backgroundColor: top }]}>
          <StatusBar backgroundColor={top} style={theme.mode === "dark" ? "light" : "dark"} />
          <SafeAreaView edges={["bottom"]} style={[ui.flex, { backgroundColor: bottom }]}>
            <AboveKeyboard>
              <Devices theme={theme} onTint={setTint} />
            </AboveKeyboard>
          </SafeAreaView>
        </SafeAreaView>
      </Typography>
    </SafeAreaProvider>
  );
}

/** Android makes room for the keyboard by itself, but not for an app that draws to the edges. */
function AboveKeyboard({ children }: { children: React.ReactNode }) {
  const { top } = useSafeAreaInsets();
  return <KeyboardAvoidingView style={ui.flex} behavior={Platform.OS === "ios" || PLAY ? "padding" : undefined} keyboardVerticalOffset={PLAY ? top : 0}>{children}</KeyboardAvoidingView>;
}

type Tint = (tint: { top: string; bottom: string } | null) => void;

function Devices({ theme, onTint }: { theme: ThemePalette; onTint: Tint }) {
  const [machines, setMachines] = useState<MachineProfile[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [pairingOpen, setPairingOpen] = useState(false);
  const [incomingLink, setIncomingLink] = useState<string | null>(null);
  const [failover, setFailover] = useState<LidCloseFailover | null>(null);
  const probeId = useRef(0);
  const machinesRef = useRef(machines);
  machinesRef.current = machines;
  const active = machines.find((m) => m.id === activeId) ?? machines[0];
  const activeIdRef = useRef(active?.id ?? null);
  activeIdRef.current = active?.id ?? null;
  const onSession = useCallback((next: MachineProfile) => {
    const curr = machinesRef.current;
    const list = curr.map((m) => m.id === next.id ? {
      ...m,
      supabasePhoneToken: next.supabasePhoneToken,
      supabaseRefreshToken: next.supabaseRefreshToken,
      supabaseTokenExpiresAt: next.supabaseTokenExpiresAt,
    } : m);
    const changed = list.some((m, index) => m.supabasePhoneToken !== curr[index]?.supabasePhoneToken
      || m.supabaseRefreshToken !== curr[index]?.supabaseRefreshToken
      || m.supabaseTokenExpiresAt !== curr[index]?.supabaseTokenExpiresAt);
    if (!changed) return;
    setMachines(list);
    void saveMachines(list, activeIdRef.current);
  }, []);

  useNotices(machines);

  function closePairing() {
    setPairingOpen(false);
    setIncomingLink(null);
  }

  useBack(pairingOpen && !!active, closePairing);
  useEffect(() => {
    void Promise.all([loadMachines(), openPage()]).then(([saved]) => {
      setMachines(saved.machines);
      setActiveId(saved.activeId);
      setLoaded(true);
    });
    function openLink(url: string | null) {
      if (!url?.includes("pair")) return;
      setIncomingLink(url);
      setPairingOpen(true);
    }
    void Linking.getInitialURL().then(openLink);
    const sub = Linking.addEventListener("url", ({ url }) => openLink(url));
    void registerActionableNotifications(false).catch(() => false);
    return () => sub.remove();
  }, []);

  function select(next: MachineProfile[], id: string | null) {
    ++probeId.current;
    setMachines(next);
    setActiveId(id);
    setFailover(null);
    void saveMachines(next, id);
  }

  const probe = useCallback(async () => {
    const curr = machinesRef.current;
    const currentActiveId = activeIdRef.current;
    const currentActive = curr.find((m) => m.id === currentActiveId) ?? curr[0];
    if (!currentActive) return;
    const id = ++probeId.current;
    const next = await Promise.all(curr.map(async (m) => {
      if (m.demo) return m;
      const prepared = await ensureSupabaseSession(m);
      const result = await probeMachineTier(prepared);
      // Reached, the computer says where else it can be found, so the phone finds it from the next network too.
      const road = result.tier === "direct" ? await learnRoad(prepared, result.activeEndpoint) : undefined;
      return { ...prepared, ...(road !== undefined && { road: road ?? undefined }), tier: result.tier, activeEndpoint: result.activeEndpoint, way: await roadWay(result.activeEndpoint), latencyMs: result.latencyMs,
        online: result.online, lastSeenAt: result.online ? new Date().toISOString() : prepared.lastSeenAt };
    }));
    if (probeId.current !== id) return;
    const updated = next.find((m) => m.id === currentActive.id);
    setFailover(detectLidCloseFailover(updated, currentActive.online, next));
    setMachines(next);
    void saveMachines(next, currentActive.id);
  }, []);

  const activeMachineId = active?.id;
  const probedHost = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!activeMachineId) return;
    if (probedHost.current !== activeMachineId) {
      probedHost.current = activeMachineId;
      void probe().catch(() => {});
    }
    const sub = AppState.addEventListener("change", (state) => {
      if (state === "active") void probe().catch(() => {});
    });
    return () => sub.remove();
  }, [activeMachineId, probe]);

  if (!loaded) return <View style={ui.list}><Notice theme={theme} title="Opening Taskmaster…" loading /></View>;
  if (!active || pairingOpen) {
    return <PairScreen theme={theme} initialLink={incomingLink} onCancel={active ? closePairing : undefined}
      onPaired={(p) => {
        const same = (m: MachineProfile) => p.id === m.id ||
          (!!p.supabaseMachineId && p.supabaseMachineId === m.supabaseMachineId && p.supabaseUrl === m.supabaseUrl) ||
          (!!p.road && p.road.id === m.road?.id) || (!!p.cloudId && p.cloudId === m.supabaseMachineId) || (!!m.cloudId && m.cloudId === p.supabaseMachineId) ||
          (!!p.directUrl && p.directUrl === m.directUrl) || (!!p.tailscaleUrl && p.tailscaleUrl === m.tailscaleUrl);
        // Pairing one road again keeps the other one.
        const had = machines.find(same);
        const machine = { ...p,
          ...(p.token && { directUrl: p.directUrl ?? had?.directUrl, tailscaleUrl: p.tailscaleUrl ?? had?.tailscaleUrl, road: p.road ?? had?.road }),
          ...(!p.token && had?.token && { token: had.token, directUrl: had.directUrl, tailscaleUrl: had.tailscaleUrl, road: had.road, cloudId: had.cloudId }),
          ...(!p.supabaseMachineId && had?.supabaseMachineId && {
            supabaseUrl: had.supabaseUrl, supabaseAnonKey: had.supabaseAnonKey, supabaseMachineId: had.supabaseMachineId,
            supabasePhoneToken: had.supabasePhoneToken, supabaseRefreshToken: had.supabaseRefreshToken, supabaseTokenExpiresAt: had.supabaseTokenExpiresAt,
          }) };
        select([...machines.filter(m => !same(m) && !m.demo), machine], machine.id);
        closePairing();
      }} />;
  }

  return <Workspace key={JSON.stringify([active.id, active.activeProject])}
    theme={theme} machines={machines} active={active} probe={probe} failover={failover}
    dismissFailover={() => setFailover(null)} add={() => setPairingOpen(true)}
    switchMachine={(id) => select(machines, id)}
    switchProject={(path) => select(machines.map((m) => m === active ? { ...m, activeProject: path } : m), active.id)}
    onSession={onSession} onTint={onTint}
    remove={(id) => {
      const all = id === "all";
      const one = machines.find((m) => m.id === id);
      if (!all && !one) return;
      Alert.alert(all ? `Remove all ${machines.length} computers?` : `Remove ${one!.name}?`,
        one?.demo ? "You can open it again from the first screen." : "Your bots and chats stay on the computer. To use it from this phone again, pair it again.", [
          { text: "Cancel", style: "cancel" },
          { text: "Remove", style: "destructive", onPress: () => {
            const next = all ? [] : machinesRef.current.filter((m) => m.id !== id);
            select(next, id === activeIdRef.current || all ? next[0]?.id ?? null : activeIdRef.current);
          } },
        ]);
    }} />;
}

function Workspace({ theme, machines, active, probe, failover, dismissFailover, add, switchMachine, switchProject, remove, onSession, onTint }: {
  theme: ThemePalette;
  machines: MachineProfile[];
  active: MachineProfile;
  probe: () => Promise<void>;
  failover: LidCloseFailover | null;
  dismissFailover: () => void;
  add: () => void;
  switchMachine: (id: string) => void;
  switchProject: (path: string) => void;
  remove: (id: string) => void;
  onSession: (machine: MachineProfile) => void;
  onTint: Tint;
}) {
  const [screen, setScreen] = useState<Destination>("Bots");
  const [assistant, setAssistant] = useState<"assistant" | "persona" | "voice">();
  /** The bot Talk was pressed on, with the work it is doing. */
  const [talkTo, setTalkTo] = useState<{ bot: BotSummary; working?: ComputerSessionSummary }>();
  const [advanced, setAdvanced] = useState<BotSummary>();
  const [share, setShare] = useState<{ text: string; files: { id: string; name: string }[]; problem?: string } | null>(null);
  const clearShare = useCallback(() => setShare(null), []);
  const [pendingOpen, setPendingOpen] = useState<SessionOpenRequest | null>(null);
  const [showCoding, setShowCoding] = useState(false);
  const [runId, setRunId] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const [privacy, setPrivacy] = useState(false);
  const [prompt, setPrompt] = useState("");
  const activeRef = useRef(active);
  activeRef.current = active;
  const client = useMemo(
    () => activeRef.current.demo
      ? demoClient(activeRef.current)
      : new TaskmasterClient(activeRef.current, fetch, streamFetch, onSession),
    // Keep client identity stable across foreground probe latency updates; apply profile changes in place.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [active.id, active.demo, onSession]
  );
  if (!active.demo && client instanceof TaskmasterClient) {
    client.updateProfile(active);
  }
  const update = useUpdates(client, !!assistant);
  async function setBotAlerts(enabled: boolean) {
    try {
      if (enabled && !(await registerActionableNotifications())) {
        throw new Error("Allow notifications in your phone settings.");
      }
      const { data: token } = await Notifications.getExpoPushTokenAsync();
      await client.phonePush({ action: "native", token, enabled });
      Alert.alert(enabled ? "Bot notifications on" : "Bot notifications off", active.name);
    } catch (error) {
      Alert.alert("Could not change notifications", error instanceof Error ? error.message : "Try again.");
    }
  }

  const runs = useResource(useCallback(() => client.listRuns(), [client]), []);
  const approvals = useResource(useCallback(() => client.listApprovals(), [client]), []);
  const projects = useResource(useCallback(async () => (await client.listProjects()).projects, [client]), []);
  // The list of files is long, so it waits for a screen that uses it.
  const wantsFiles = !!runId || !!advanced || (screen !== "Bots" && screen !== "Computer" && screen !== "Devices");
  const [filesNeeded, setFilesNeeded] = useState(false);
  if (wantsFiles && !filesNeeded) setFilesNeeded(true);
  const files = useResource(useCallback(async () => filesNeeded ? client.listFiles() : [], [client, filesNeeded]), []);
  const decisions = useMemo(() => inboxItems(runs.data, approvals.data), [runs.data, approvals.data]);
  const pageShown = screen === "Bots" && !runId && !advanced;
  const shownNow = useRef(pageShown);
  shownNow.current = pageShown;
  const seen = useRef(new Set<string>());
  const progressKeys = useRef(new Map<string, string>());
  const hostKey = `${active.id}:${active.activeProject ?? ""}`;
  const activeHostRef = useRef(hostKey);
  activeHostRef.current = hostKey;

  const refresh = useCallback(async () => {
    await Promise.all([runs.refresh(), approvals.refresh()]);
  }, [runs.refresh, approvals.refresh]);

  // One visible workspace × two live lists every 8 s. In front of the bots page only the approvals
  // stay at 8 s, as they ring; the runs come every fourth time. File indexes and projects
  // update on connection changes or explicit reloads, never on a stream push.
  useEffect(() => {
    let pending = false;
    let turn = 0;
    const poll = setInterval(async () => {
      if (pending || AppState.currentState !== "active") return;
      pending = true;
      try { await (shownNow.current && ++turn % 4 ? approvals.refresh() : refresh()); } finally { pending = false; }
    }, 8000);
    return () => clearInterval(poll);
  }, [refresh, approvals.refresh]);

  useEffect(() => {
    for (const run of runs.data.slice(0, 3)) {
      const id = `${hostKey}:${run.id}`;
      const fp = runProgressKey(run);
      if (progressKeys.current.get(id) === fp) continue;
      progressKeys.current.set(id, fp);
      void syncRunProgressActivity(run).catch(() => {});
    }
    if (progressKeys.current.size > 500) {
      progressKeys.current = new Map([...progressKeys.current].slice(-250));
    }
  }, [runs.data, hostKey]);

  useEffect(() => {
    for (const item of approvals.data) {
      const key = `${hostKey}:${item.id}`;
      if (seen.current.has(key)) continue;
      seen.current.add(key);
      void notifyApprovalNeeded(item).catch(() => {});
    }
    if (seen.current.size > 500) {
      seen.current = new Set([...seen.current].slice(-250));
    }
  }, [approvals.data, hostKey]);

  useEffect(() => {
    const capturedHost = hostKey;
    async function act(send: () => Promise<void>) {
      try {
        await send();
        if (activeHostRef.current !== capturedHost) return;
        await refresh();
      } catch (err) {
        if (activeHostRef.current !== capturedHost) return;
        Alert.alert("Couldn’t complete the action", messageOf(err));
      }
    }
    return attachNotificationActionListener({
      onApprove: (id) => act(() => client.decideApproval(id, "allow")),
      onDeny: (id) => act(() => client.decideApproval(id, "deny")),
      onResumeRun: (id) => act(async () => {
        if (runAction(await client.getRun(id)) === "retry") await client.resumeRun(id);
        else setRunId(id);
      }),
      onCancelRun: (id) => act(() => client.cancelRun(id, "graceful")),
      onOpenRun: (id) => { setMenu(false); setRunId(id); },
      onOpenChat: openChat,
    });
  }, [client, refresh]);

  const navigate = (next: Destination) => {
    setMenu(false);
    setRunId(null);
    setAdvanced(undefined);
    setPendingOpen(null);
    setScreen(next);
  };
  const pageTint = useRef<{ top: string; bottom: string } | null>(null);
  const tintPage = useCallback((top: string, bottom: string) => {
    pageTint.current = { top, bottom };
    if (shownNow.current) onTint(pageTint.current);
  }, [onTint]);
  useEffect(() => onTint(pageShown ? pageTint.current : null), [pageShown, onTint]);
  useEffect(() => () => onTint(null), [onTint]);
  const clearPendingOpen = useCallback(() => setPendingOpen(null), []);
  function openChat(chat: { bot: string; session?: string; code?: string }) {
    setMenu(false);
    setRunId(null);
    setAdvanced(undefined);
    setPendingOpen({ ...chat, nonce: Date.now() });
    setScreen("Bots");
  }
  function openComputerSession(session: ComputerSessionSummary) {
    if (session?.id) openChat(sessionOpenRequest(session));
  }
  // Shared from another app, or a shortcut under the icon.
  async function arrived() {
    const launch = await localVoice?.takeLaunch?.().catch(() => null);
    if (!launch) return;
    if (launch.kind === "open") {
      if (!launch.bot) return;
      const chat = { bot: launch.bot, session: launch.session || undefined };
      if (launch.talk) phoneAction("voice", launch.bot);
      else if (launch.host && launch.host !== active.id && machines.some((m) => m.id === launch.host)) {
        openNext = { host: launch.host, ...chat };
        switchMachine(launch.host);
      } else openChat(chat);
      return;
    }
    navigate("Bots");
    let problem = launch.skipped ? "Some files were left out. A file can be up to 8 MB, and four go at once." : undefined;
    const sent = await Promise.all(launch.files.map((file) => client.sendFile(file.name, file.data).then(({ id }) => ({ id, name: file.name }), (err) => { problem = messageOf(err); })));
    const files = sent.flatMap((file) => file ? [file] : []);
    if (launch.text || files.length || problem) setShare({ text: launch.text, files, problem });
  }
  const onArrived = useRef(arrived);
  onArrived.current = arrived;
  useEffect(() => {
    if (openNext?.host === active.id) openChat(openNext);
    openNext = null;
    void onArrived.current();
    const sub = localVoice?.takeLaunch ? localVoice.addListener("onLaunch", () => void onArrived.current()) : undefined;
    return () => sub?.remove();
  }, []);
  const shortcuts = useRef("");
  const names = useRef(new Map<string, string>());
  const keepShortcuts = useCallback((bots: BotSummary[], sessions: ComputerSessionSummary[]) => {
    // The bots last talked to, then the rest in their own order. Set only when that changes.
    const recent = [...sessions].sort((a, b) => b.created_at - a.created_at).map((s) => s.bot_id || "taskmaster-pa");
    const place = (id: string) => { const at = recent.indexOf(id); return at < 0 ? recent.length : at; };
    const top = [...bots].sort((a, b) => place(a.id) - place(b.id)).slice(0, 3).map(({ id, name }) => ({ id, name }));
    for (const bot of bots) names.current.set(bot.id, bot.name);
    const key = JSON.stringify(top);
    if (key === shortcuts.current) return;
    shortcuts.current = key;
    void localVoice?.setShortcuts?.(top).catch(() => {});
  }, []);
  useBack(!!runId || !!advanced || screen !== "Bots", () => runId ? setRunId(null) : navigate("Bots"));

  const project = projects.data.find((p) => active.activeProject ? p.path === active.activeProject : p.current);
  const context = [screen !== "Bots" && (project?.name || active.activeProject), active.name, connection[client.transportMeta.tier]]
    .filter(Boolean).join(" · ");
  const runContext = () => [context, approvals.data.length + " pending approvals",
    ...runs.data.slice(0, 4).map(r => r.state + " " + (r.prompt_head || r.id).slice(0, 100))].join("\n");
  /** Talk is a call the person starts, so it goes on with the screen dark. Only through the cloud it is the older screen. */
  async function talk(id = "taskmaster-pa", title?: string) {
    try {
      const name = title || names.current.get(id) || (await client.listBots().catch(() => [])).find((b) => b.id === id)?.name || "Taskmaster";
      if (await startTalk(client.profile, id, name)) return;
    } catch (e) {
      Alert.alert("Couldn’t start Talk", messageOf(e));
      return;
    }
    talkInApp(id);
  }
  function talkInApp(id: string) {
    setTalkTo(undefined);
    // It waits a moment to learn who it is for. If the computer is slow it opens anyway, for the main bot.
    const known = Promise.all([client.listBots(), client.listComputerSessions()]).then(([bots, sessions]) => {
      const bot = bots.find(b => b.id === id);
      if (bot) setTalkTo({ bot, working: sessions.find(s => (s.bot_id || "taskmaster-pa") === id && s.status === "running") });
    });
    const wait = new Promise<void>(done => setTimeout(done, 1200));
    void Promise.race([known.catch(() => {}), wait]).then(() => setAssistant("voice"));
  }
  function phoneAction(action: string, id?: string, title?: string) {
    if (action === "pair") add();
    if (action === "switch" && id && machines.some(m => m.id === id)) switchMachine(id);
    if (action === "forget" && id) remove(id);
    if (action === "menu") setMenu(true);
    if (action === "devices") navigate("Devices");
    if (action === "persona" || action === "assistant") { setTalkTo(undefined); setAssistant(action); }
    if (action === "voice") void talk(id, title);
    if (action === "advanced" && id) void client.listBots().then(bots => {
      const bot = bots.find(b => b.id === id);
      if (bot) setAdvanced(bot);
    }).catch(() => Alert.alert("Couldn’t open bot tools"));
    if (action === "alerts") Alert.alert("Bot notifications", "Receive approvals and run updates from " + active.name + " through Expo, including thread titles.", [
      { text: "Cancel", style: "cancel" },
      { text: "Turn off", onPress: () => void setBotAlerts(false) },
      { text: "Turn on", onPress: () => void setBotAlerts(true) },
    ]);
  }

  return (
    <View style={styles.frame}>
      {assistant && <Assistant theme={theme} client={client} autoListen={assistant === "voice"} persona={assistant === "persona"} tasks={() => setAssistant("assistant")} talkTo={talkTo} context={runContext} close={() => setAssistant(undefined)} />}
      {!runId && screen !== "Bots" && <View style={[styles.bar, { borderColor: theme.line }]}>
        <Action theme={theme} label="Open navigation" glyph="☰" onPress={() => setMenu(true)} />
        <Pressable style={ui.flex} accessibilityLabel={`${screen}. ${context}. Choose device or project`}
          onPress={() => navigate("Devices")}>
          <Text numberOfLines={1} style={[ui.title, { color: theme.ink }]}>{screen}</Text>
          <Text numberOfLines={1} style={[ui.meta, { color: theme.muted }]}>{context}</Text>
        </Pressable>
        {decisions.length > 0 && screen !== "Inbox" &&
          <Action theme={theme} label="Inbox" onPress={() => navigate("Inbox")} />}
      </View>}
      {update.version && pageShown && <View style={[styles.update, { backgroundColor: theme.bg, borderColor: theme.line }]} accessibilityLiveRegion="polite">
        <View style={ui.flex}>
          <Text style={{ color: theme.ink, fontSize: 15, fontWeight: "600" }}>Taskmaster {update.version} is ready</Text>
          <Text style={[ui.meta, { color: theme.muted }]}>{update.working ? "Installing. The app closes when it’s done." : "The app closes, then you open it again."}</Text>
        </View>
        <Action theme={theme} label="Install" primary disabled={update.working} onPress={update.install} />
        <Action theme={theme} label="Not now" glyph="×" onPress={update.later} />
      </View>}
      {/* Kept while another screen is in front, so coming back shows the same chat at once and loads nothing. */}
      <View style={pageShown ? ui.flex : styles.away} pointerEvents={pageShown ? "auto" : "none"}>
        <PhoneShell client={client} theme={theme} machines={machines} action={phoneAction} shown={pageShown}
          open={pendingOpen} onOpenConsumed={clearPendingOpen} onTint={tintPage}
          onBots={keepShortcuts} share={share} onShareConsumed={clearShare} />
      </View>
      {runId ? <RunDetailScreen key={runId} theme={theme} client={client} runId={runId}
        repoFiles={files.data} approvals={approvals.data} approvalError={approvals.error} onBack={() => setRunId(null)} onRefreshParent={refresh} />
      : advanced ? <BotChat theme={theme} client={client} initialBot={advanced} back={() => setAdvanced(undefined)}
          repoFiles={files.data} runContext={runContext} />
      : screen === "Bots" ? null
      : screen === "Computer" ? <ComputerScreen theme={theme} client={client} onOpenBots={() => navigate("Bots")}
          onOpenSession={openComputerSession} />
      : screen === "Issues" ? <IssuesScreen theme={theme} client={client} onStartFixRun={async (issue) => {
          const created = await client.createRun({ prompt: `Fix issue ${issue.key}: ${issue.title}\n${issue.url}`, mode: "auto" });
          setRunId(created.id);
          void refresh();
        }} />
      : screen === "Files" ? <FilesScreen theme={theme} client={client} files={files.data} onRefreshFiles={files.refresh} />
      : screen === "Devices" ? <MachinesScreen theme={theme} machines={machines} activeMachineId={active.id}
          client={client} projects={projects.data} onSelectMachine={switchMachine}
          onSelectProject={(path) => { switchProject(path); navigate("Home"); }}
          onRemoveMachine={remove} onAddMachine={add} onRefreshAll={probe} />
      : <RunsScreen key={screen} theme={theme} screen={screen} client={client} runs={runs}
          approvals={approvals} decisions={decisions} repoFiles={files.data} failoverBanner={failover}
          onAcceptFailover={switchMachine} onDismissFailover={dismissFailover} onOpenRun={setRunId}
          onRefresh={refresh} onNavigate={navigate} prompt={prompt} setPrompt={setPrompt} />}
      <Modal {...TO_THE_EDGE} visible={menu} onRequestClose={() => setMenu(false)}>
        <SafeAreaProvider>
          <SafeAreaView style={[ui.flex, { backgroundColor: theme.bg }]} onAccessibilityEscape={() => setMenu(false)}>
            <ScrollView contentContainerStyle={[styles.frame, ui.list, { flex: 0 }]}>
              <View style={[ui.row, { justifyContent: "space-between" }]}>
                <Image source={require("./assets/icon.png")} style={{ width: 42, height: 42, borderRadius: 12 }} />
                <Text accessibilityRole="header" style={[ui.heading, ui.flex, { color: theme.ink }]}>Taskmaster</Text>
                <Action theme={theme} label="Close navigation" glyph="×" onPress={() => setMenu(false)} />
              </View>
              <Text style={[ui.meta, { color: theme.muted, marginBottom: 18 }]}>{context}</Text>
              {primaryDestinations.map((name) => (
                <Pressable key={name} style={[styles.destination, { borderColor: theme.line }]}
                  accessibilityState={{ selected: name === screen }} onPress={() => navigate(name)}>
                  <Text style={[ui.title, { color: theme.ink }]}>{name}</Text>
                  {name === "Inbox" && <Text style={[ui.meta, { color: theme.muted }]}>{decisions.length} pending</Text>}
                  {name === screen && <Text style={{ color: theme.ink }}>✓</Text>}
                </Pressable>
              ))}
              <Pressable style={[styles.destination, { borderColor: theme.line }]}
                onPress={() => setShowCoding((v) => !v)}>
                <Text style={[ui.meta, { color: theme.muted }]}>
                  ADE Studio
                </Text>
                <Text style={[ui.meta, { color: theme.muted }]}>{showCoding ? "−" : "+"}</Text>
              </Pressable>
              {showCoding && codingDestinations.map((name) => (
                <Pressable key={name} style={[styles.destination, { borderColor: theme.line }]}
                  accessibilityState={{ selected: name === screen }} onPress={() => navigate(name)}>
                  <Text style={[ui.title, { color: theme.ink }]}>{name}</Text>
                  {name === screen && <Text style={{ color: theme.ink }}>✓</Text>}
                </Pressable>
              ))}
              <Pressable style={[styles.destination, { borderColor: theme.line }]} onPress={() => { setMenu(false); setPrivacy(true); }}>
                <Text style={[ui.title, { color: theme.ink }]}>Privacy</Text>
              </Pressable>
            </ScrollView>
          </SafeAreaView>
        </SafeAreaProvider>
      </Modal>
      {privacy && <PrivacyScreen theme={theme} close={() => setPrivacy(false)} />}
    </View>
  );
}

const styles = StyleSheet.create({
  away: { display: "none" },
  frame: { flex: 1, width: "100%", maxWidth: 820, alignSelf: "center" },
  bar: { ...ui.row, paddingLeft: 4, paddingRight: 16, paddingVertical: 8, borderBottomWidth: StyleSheet.hairlineWidth },
  update: { ...ui.row, paddingLeft: 16, paddingRight: 4, paddingVertical: 8, borderBottomWidth: StyleSheet.hairlineWidth },
  destination: { ...ui.row, minHeight: 58, justifyContent: "space-between", borderTopWidth: StyleSheet.hairlineWidth },
});
