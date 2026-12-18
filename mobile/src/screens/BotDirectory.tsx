import React, { useCallback, useEffect, useMemo, useState } from "react";
import { AppState, FlatList, Image, Platform, View } from "react-native";
import type { BotSummary, ComputerSessionSummary } from "../types";
import { botActivity } from "../store/botActivity";
import { Pressable, Text, TextInput, useBack } from "../components/UI";
import { Assistant } from "./Assistant";
import { BotChat, type BotsScreenProps } from "./BotsScreen";

const portraits: Record<string, number> = {
  "/icon.png": require("../../assets/bots/icon.png"),
  "/bots/spark-bot.png": require("../../assets/bots/spark-bot.png"),
  "/bots/meet-bot.png": require("../../assets/bots/meet-bot.png"),
  "/bots/ops-bot.png": require("../../assets/bots/ops-bot.png"),
  "/bots/coder-bot.png": require("../../assets/bots/coder-bot.png"),
  "/bots/routine-bot.png": require("../../assets/bots/routine-bot.png"),
  "/bots/studio-bot.png": require("../../assets/bots/studio-bot.png"),
  "/bots/scout-bot.png": require("../../assets/bots/scout-bot.png"),
};

type Snapshot = { bots: BotSummary[]; sessions: ComputerSessionSummary[]; warning?: string };

export function BotsScreen(props: BotsScreenProps) {
  const { client, theme, runContext } = props;
  const [chat, open] = useState<BotSummary>();
  const [voice, setVoice] = useState<"assistant" | "persona">();
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [history, setHistory] = useState(false);
  const [search, setSearch] = useState("");
  const [setup, setSetup] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState("");
  const [createError, setCreateError] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [retry, setRetry] = useState(0);
  const refresh = useCallback(() => { setRefreshing(true); setRetry(n => n + 1); }, []);
  useBack(!!chat || history || setup, () => {
    if (chat) open(undefined);
    else if (setup) setSetup(false);
    else setHistory(false);
  });

  // One visible directory × six polls/min. Share a single cloud snapshot or
  // two direct lists across all rows. No message or session detail fan-out.
  useEffect(() => {
    if (chat) return;
    let stopped = false;
    let pending = false;
    async function load() {
      if (pending || AppState.currentState === "background") return;
      pending = true;

      try {
        let next: Snapshot;
        if (client.transportMeta.tier !== "direct" && client.profile.supabaseMachineId) {
          const cloud = await client.cloudWorkspace();
          next = { bots: cloud.bots, sessions: cloud.sessions,
            warning: cloud.online && cloud.current ? undefined :
              cloud.synced ? "Showing the last sync from " + new Date(cloud.synced).toLocaleString() : "Waiting for the computer to sync." };
        } else {
          const [bots, sessions] = await Promise.all([client.listBots(), client.listComputerSessions()]);
          next = { bots, sessions };
        }
        if (!stopped) { setSnapshot(next); setError(""); }
      } catch (e) {
        if (!stopped) {
          const revoked = e instanceof Error && /revoked/i.test(e.message);
          if (revoked) setSnapshot(undefined);
          setError(revoked ? "Access revoked. Pair again in Devices." : "Couldn’t refresh. Check the computer in Devices.");
        }
      } finally {
        pending = false;
        if (!stopped) setRefreshing(false);
      }
    }
    void load();
    const timer = setInterval(load, 10000);
    const foreground = AppState.addEventListener("change", state => { if (state === "active") void load(); });
    return () => { stopped = true; clearInterval(timer); foreground.remove(); };
  }, [client, chat, retry]);

  const { byId, latest } = useMemo(() => {
    const byId = new Map(snapshot?.bots.map(bot => [bot.id, bot]));
    const latest = botActivity(snapshot?.sessions ?? []);
    return { byId, latest };
  }, [snapshot]);

  async function create() {
    if (!prompt.trim() || creating) return;
    setCreating(true);
    setCreateError("");
    try {
      const result = await client.converseBot(prompt.trim());
      setPrompt("");
      setSetup(false);
      open(result.bot);
    } catch { setCreateError("Couldn’t create this bot. Try again."); }
    finally { setCreating(false); }
  }

  if (chat) return <BotChat {...props} initialBot={chat} back={() => open(undefined)} />;
  const button = (label: string, action: () => void, selected = false) =>
    <Pressable accessibilityRole="button" onPress={action} style={{ minHeight: 44, paddingHorizontal: 12,
      justifyContent: "center", alignItems: "center", borderRadius: 12, backgroundColor: selected ? theme.ink : theme.surfaceElevated }}>
      <Text style={{ color: selected ? theme.bg : theme.ink, fontWeight: "600" }}>{label}</Text>
    </Pressable>;
  const field = { color: theme.ink, borderWidth: 1, borderColor: theme.line, borderRadius: 12, minHeight: 46, paddingHorizontal: 14 };
  const query = search.trim().toLowerCase();
  const rows: (BotSummary | ComputerSessionSummary)[] = history ? snapshot?.sessions ?? [] :
    snapshot?.bots.filter(b => b.name.toLowerCase().includes(query)) ?? [];
  const header = <View style={{ gap: 14, paddingTop: 16, paddingBottom: 4 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
      <Text accessibilityRole="header" style={{ color: theme.ink, fontSize: 30, letterSpacing: -1, fontWeight: "600" }}>Bots</Text>
      {button(setup ? "Close setup" : "+ New bot", () => setSetup(!setup), true)}
    </View>
    {Platform.OS === "android" && !setup && !history &&
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
        {(["persona", "assistant"] as const).map(mode => {
          const persona = mode === "persona";
          const color = persona ? theme.bg : theme.ink;
          return <Pressable key={mode} onPress={() => setVoice(mode)}
            style={{ flexGrow: 1, flexBasis: 136, padding: 16, borderRadius: 18, gap: 4,
              backgroundColor: persona ? theme.ink : theme.surfaceElevated }}>
            <View style={{ height: 32, flexDirection: "row", alignItems: "center", gap: 3, marginBottom: 8 }}>
              {persona ? [9, 18, 28, 14, 22, 10].map((height, i) =>
                <View key={i} style={{ height, width: 3, borderRadius: 2, backgroundColor: color }} />)
                : <Image source={portraits["/icon.png"]} style={{ width: 32, height: 32, borderRadius: 10 }} />}
            </View>
            <Text style={{ color, fontSize: 17, fontWeight: "600" }}>{persona ? "PersonaPlex" : "Assistant"}</Text>
            <Text style={{ color, fontSize: 14 }}>{persona ? "Live voice" : "Chat & reminders"}</Text>
          </Pressable>;
        })}
      </View>}
    {setup && <>
      <TextInput style={field} value={prompt} onChangeText={setPrompt} placeholder="Describe a new bot…" placeholderTextColor={theme.muted} />
      {button(creating ? "Creating…" : "Create bot", () => void create())}
      {!!createError && <Text style={{ color: theme.ink }}>{createError}</Text>}
    </>}
    <View style={{ flexDirection: "row", borderBottomWidth: 1, borderColor: theme.line, gap: 24 }}>
      {["Directory", "Run history"].map((label, i) => <Pressable key={label} accessibilityRole="tab"
        accessibilityState={{ selected: history === !!i }} onPress={() => setHistory(!!i)}
        style={{ paddingVertical: 13, borderBottomWidth: 2, borderColor: history === !!i ? theme.ink : "transparent" }}>
        <Text style={{ color: history === !!i ? theme.ink : theme.muted, fontWeight: "600" }}>{label}</Text>
      </Pressable>)}
    </View>
    {!history && byId.size > 1 && <TextInput placeholder="Search bots" placeholderTextColor={theme.muted} value={search} onChangeText={setSearch} style={field} />}
    {!!(error || snapshot?.warning) && <Pressable onPress={refresh} style={{ paddingVertical: 8 }}>
      <Text style={{ color: theme.ink }}>{error || snapshot?.warning} · Retry</Text>
    </Pressable>}
  </View>;
  return <View style={{ flex: 1 }}>
    {voice && <Assistant persona={voice === "persona"} theme={theme} client={client} context={runContext} close={() => setVoice(undefined)} />}
    <FlatList data={rows} keyExtractor={item => (history ? "run-" : "bot-") + item.id} refreshing={refreshing} onRefresh={refresh}
      keyboardShouldPersistTaps="handled" keyboardDismissMode="on-drag" ListHeaderComponent={header}
      contentContainerStyle={{ paddingHorizontal: 18, paddingBottom: 32 }}
      ListEmptyComponent={<Text style={{ color: theme.muted }}>{!snapshot ? error ? "" : "Syncing…" : history ? "No runs yet." : query ? "No matching bots." : "No bots yet."}</Text>}
      renderItem={({ item }) => {
        const bot = "task" in item ? byId.get(item.bot_id || "taskmaster-pa") : item;
        const session = "task" in item ? item : latest.get(item.id);
        const detail = history || session?.status === "running" || session?.status === "needs_human"
          ? session?.task : bot?.tagline || session?.task;
        const status = session?.status === "needs_human" ? "Waiting for you" :
          session?.status === "running" ? "Working" : session?.status.replaceAll("_", " ");
        return <Pressable accessibilityRole="button" disabled={!bot} onPress={() => open(bot)}
          style={{ paddingVertical: 18, gap: 14, flexDirection: "row", alignItems: "center", borderBottomWidth: 1, borderColor: theme.line }}>
          {!history && <Image source={portraits[bot?.avatar || ""] ?? portraits["/bots/spark-bot.png"]} resizeMode="contain" style={{ width: 62, height: 62, borderRadius: 16 }} />}
          <View style={{ flex: 1, gap: 5 }}>
            <Text style={{ color: theme.ink, fontSize: 17, fontWeight: "600" }}>{bot?.name || session?.bot_name || "Bot"}</Text>
            {session && <Text style={{ color: theme.muted }}>{status} · {new Date(session.created_at * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" })}</Text>}
            {!!detail && <Text numberOfLines={2} style={{ color: theme.muted, lineHeight: 19 }}>{detail}</Text>}
          </View>
          {bot && <Text style={{ color: theme.muted, fontSize: 24 }}>›</Text>}
        </Pressable>;
      }} />
  </View>;
}
