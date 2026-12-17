import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Platform,
  FlatList,
  Modal,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import * as Haptics from "expo-haptics";
import type { ThemePalette } from "../theme";
import type {
  BotCard,
  BotMessageRow,
  BotPage,
  BotProvider,
  BotSummary,
  BotTask,
  ComputerSessionSummary,
  MobileRoutineSummary,
  T3CodeStatusSummary,
  T3PromptResult,
  T3ThreadSummary,
} from "../types";
import type { TaskmasterClient } from "../transport/client";
import { Assistant } from "./Assistant";
import { BotCardMobile } from "../components/BotCardMobile";
import { PageReaderScreen } from "./PageReaderScreen";
import {
  type ActiveVoiceRecording,
  buildRepoSymbolIndex,
  startPushToTalk,
} from "../voice/steering";
import { classifySpokenTurn, formatVoiceStateLine } from "../voice/voiceRouting";
import {
  probeMobileSpeechCapabilities,
  speakOnMobile,
  stopMobileSpeech,
} from "../voice/localSpeech";

const BOT_SHADES = ["#E4E4E4", "#C8C8C8", "#A6A6A6", "#8A8A8A", "#6E6E6E", "#525252", "#3C3C3C", "#2A2A2A"];

function botShade(id: string): string {
  if (id === "taskmaster-pa") return "#D0D0D0";
  let hash = 0;
  for (let i = 0; i < id.length; i += 1) hash = (hash * 33 + id.charCodeAt(i)) >>> 0;
  return BOT_SHADES[hash % BOT_SHADES.length] ?? "#A6A6A6";
}

interface BotsScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  repoFiles: string[];
  runContext: () => string;
}

export function BotsScreen({ theme, client, repoFiles, runContext }: BotsScreenProps) {
  const [assistant, setAssistant] = useState(false);
  const [bots, setBots] = useState<BotSummary[]>([{ id: "taskmaster-pa", name: "Taskmaster" }]);
  const [showConnectors, setShowConnectors] = useState(false);
  const [showRoutines, setShowRoutines] = useState(false);
  const [routines, setRoutines] = useState<MobileRoutineSummary[]>([]);
  const [newWatchOpen, setNewWatchOpen] = useState(false);
  const [watchTitle, setWatchTitle] = useState("");
  const [watchUrl, setWatchUrl] = useState("");
  const [watchPrompt, setWatchPrompt] = useState("");
  const [routineBusyId, setRoutineBusyId] = useState<string | null>(null);
  const [activeBotId, setActiveBotId] = useState<string>("taskmaster-pa");
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [liveReply, setLiveReply] = useState<BotMessageRow | null>(null);
  const [messages, setMessages] = useState<BotMessageRow[]>([]);
  const [draft, setDraft] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [providers, setProviders] = useState<BotProvider[]>();
  const [picker, setPicker] = useState(false);
  const [providerError, setProviderError] = useState("");
  const [choice, setChoice] = useState({ bot: "", harness: "", model: "" });
  const [checkpoint, setCheckpoint] = useState<{ id: string; answer: string }>();
  const [checking, setChecking] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [pendingAside, setPendingAside] = useState<{ text: string; kind: "ask" | "steer" } | null>(null);
  const [autoSpeak, setAutoSpeak] = useState(true);
  const [voicePhase, setVoicePhase] = useState<"idle" | "listening" | "processing" | "speaking">(
    "idle"
  );
  const [wakeWord, setWakeWord] = useState("");
  const [voiceSendEnabled, setVoiceSendEnabled] = useState(false);
  const [cloudFallback, setCloudFallback] = useState(false);
  const [steerInput, setSteerInput] = useState("");
  const [steeringOpen, setSteeringOpen] = useState(false);
  const [cards, setCards] = useState<BotCard[]>([]);
  const [pages, setPages] = useState<BotPage[]>([]);
  const [tasks, setTasks] = useState<BotTask[]>([]);
  const [openPage, setOpenPage] = useState<BotPage | null>(null);
  const [newBotOpen, setNewBotOpen] = useState(false);
  const [newBotPrompt, setNewBotPrompt] = useState("");
  const [t3Open, setT3Open] = useState(false);
  const [t3Error, setT3Error] = useState("");
  const [t3Status, setT3Status] = useState<T3CodeStatusSummary | null>(null);
  const [t3Threads, setT3Threads] = useState<T3ThreadSummary[]>([]);
  const [t3ThreadId, setT3ThreadId] = useState<string>("");
  const [t3Project, setT3Project] = useState<string>("");
  const [t3Goal, setT3Goal] = useState("");
  const [t3Busy, setT3Busy] = useState(false);
  const [t3Result, setT3Result] = useState<T3PromptResult | null>(null);
  const [cardBusy, setCardBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const activeRec = useRef<ActiveVoiceRecording | null>(null);
  const pendingCancelRef = useRef(false);
  const spokenEventsRef = useRef<Set<string>>(new Set());
  const lastSeqRef = useRef(0);
  const lastReadbackAtRef = useRef<number | null>(null);
  const lastDraftEditedRef = useRef(false);

  const symbolIndex = useMemo(() => buildRepoSymbolIndex(repoFiles), [repoFiles]);

  const activeBot = useMemo(
    () => bots.find((b) => b.id === activeBotId) ?? bots[0] ?? { id: "taskmaster-pa", name: "Taskmaster" },
    [bots, activeBotId]
  );

  const botSessions = useMemo(
    () => sessions.filter((s) => (s.bot_id || "taskmaster-pa") === activeBot.id),
    [sessions, activeBot.id]
  );

  const activeSession = useMemo(
    () =>
      botSessions.find((s) => s.status === "running" || s.status === "needs_human") ??
      botSessions[0] ??
      null,
    [botSessions]
  );

  const speakLine = useCallback(
    async (text: string) => {
      const clean = text.trim();
      if (!clean) return;
      setVoicePhase("speaking");
      try {
        const res = await speakOnMobile(client, clean, {
          voice: activeBot.voice,
          botId: activeBot.id,
        });
        if (res.cloudFallback) setCloudFallback(true);
      } catch {
        // Fallback speech optional if offline without local TTS
      } finally {
        setVoicePhase("idle");
      }
    },
    [client, activeBot.voice, activeBot.id]
  );

  const loadVersion = useRef(0);
  const loadData = useCallback(async () => {
    const version = ++loadVersion.current;
    try {
      const [botsList, sessList, msgRows, caps, cardRows, pageRows, taskRows, routineRows, compSettings] = await Promise.all([
        client.listBots(),
        client.listComputerSessions(),
        client.listBotMessages(activeBot.id, 0),
        probeMobileSpeechCapabilities(),
        client.listBotCards(activeBot.id).catch(() => []),
        client.listBotPages(activeBot.id).catch(() => []),
        client.listBotTasks(activeBot.id).catch(() => []),
        client.listRoutines(activeBot.id).catch(() => []),
        client.getComputerSettings().catch(() => ({ voice_wake_word: "", voice_send_enabled: false })),
      ]);
      if (version !== loadVersion.current) return;
      setBots(botsList);
      setSessions(sessList);
      setMessages(msgRows.filter(row => row.via !== "local-stream"));
      setLiveReply(previous => {
        const latest = msgRows.find(row => row.via === "local-stream" &&
          sessList.some(session => session.id === row.session_id && session.status === "running"));
        if (previous && sessList.some(s => s.id === previous.session_id && s.status === "running")
            && (!latest || latest.text.length < previous.text.length)) return previous;
        return latest ?? null;
      });
      setCards(
        cardRows.filter(
          (c) => c.status === "open" || c.kind === "result" || c.kind === "team",
        ),
      );
      setPages(pageRows);
      setTasks(taskRows);
      setRoutines(routineRows);
      setWakeWord(compSettings.voice_wake_word?.trim() ?? "");
      setVoiceSendEnabled(Boolean(compSettings.voice_send_enabled));
      if (msgRows.length > 0) {
        lastSeqRef.current = Math.max(...msgRows.map((m) => m.seq || 0));
      }
      setCloudFallback(caps.cloudFallback);
    } catch (err) {
      if (version === loadVersion.current) setError("Couldn’t refresh this conversation. Pull down to try again.");
    }
  }, [client, activeBot.id]);

  useEffect(() => {
    setOpenPage(null);
    setShowConnectors(false);
    setError(null);
    setSteeringOpen(false);
    setSteerInput("");
    pendingCancelRef.current = false;
    lastReadbackAtRef.current = null;
    lastDraftEditedRef.current = false;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function poll() {
      await loadData();
      if (!stopped) timer = setTimeout(poll, 6000);
    }
    void poll();
    setLiveReply(null);
    const sub = client.subscribeBotMessages(activeBot.id, {
      onMessage: (row) => {
        // Partial text updates the footer without copying the message history.
        if (row.via === "local-stream") {
          setLiveReply(row);
          return;
        }
        setLiveReply(prev => prev?.message_key === row.message_key ? null : prev);
        setMessages((prev) =>
          prev.some((m) => m.message_key === row.message_key) ? prev : [...prev, row]
        );
      },
      onComputerState: (nextSessions) => setSessions(nextSessions),
    });
    return () => {
      stopped = true;
      ++loadVersion.current;
      clearTimeout(timer);
      sub.close();
    };
  }, [client, activeBot.id, loadData]);

  // Speak blocked / handoff / done / failed events once per event when autoSpeak is on.
  useEffect(() => {
    if (assistant || !autoSpeak || !activeSession) return;
    const key = `${activeSession.id}:${activeSession.status}:${activeSession.handoff?.id ?? ""}`;
    if (spokenEventsRef.current.has(key)) return;
    if (activeSession.status === "needs_human") {
      spokenEventsRef.current.add(key);
      const msg =
        activeSession.handoff?.category === "secret"
          ? "I've put it on your screen."
          : `Waiting on you: ${activeSession.handoff?.reason || "needs your input"}`;
      void speakLine(msg);
    } else if (activeSession.status === "done" && activeSession.final_reply?.trim()) {
      spokenEventsRef.current.add(key);
      void speakLine(activeSession.final_reply);
    } else if (activeSession.status === "failed") {
      spokenEventsRef.current.add(key);
      void speakLine(
        activeSession.error ? `Job failed: ${activeSession.error}` : "The job failed."
      );
    }
  }, [assistant, autoSpeak, activeSession, speakLine]);

  async function dispatchText(rawText: string, fromVoice: boolean) {
    const clean = rawText.trim();
    if (!clean || submitting) return;
    setError(null);

    const openDraft = cards.find((c) => c.kind === "draft" && c.status === "open") ?? null;
    const route = classifySpokenTurn({
      text: clean,
      is_speaking: voicePhase === "speaking",
      job_status: activeSession?.status ?? "",
      secret_handoff:
        activeSession?.status === "needs_human" && activeSession?.handoff?.category === "secret",
      pending_cancel_confirm: pendingCancelRef.current,
      voice_send_enabled: voiceSendEnabled,
      has_open_draft: Boolean(openDraft),
      multi_recipient_or_money: Boolean(openDraft?.payload?.multi_recipient_or_money),
      draft_changed_since_readback: lastDraftEditedRef.current,
      ms_since_readback:
        lastReadbackAtRef.current != null ? Date.now() - lastReadbackAtRef.current : null,
      via_push_to_talk: fromVoice,
      wake_word: wakeWord || undefined,
    });
    pendingCancelRef.current = route.action === "confirm_cancel";

    if (route.action === "wake_ignored") {
      return;
    }
    if (route.action === "wake_ack") {
      if (fromVoice || autoSpeak) await speakLine(route.spoken_prompt || "Yes?");
      return;
    }

    if (route.action === "barge_in_only") {
      await stopMobileSpeech();
      setVoicePhase("idle");
      return;
    }
    if (route.action === "send_draft_now" && openDraft) {
      setSubmitting(true);
      try {
        await client.sendBotDraftCard(activeBot.id, openDraft.id, {
          reviewed_payload: openDraft.payload,
          via: "voice",
          transcript: clean,
          via_push_to_talk: fromVoice,
          ms_since_readback:
            lastReadbackAtRef.current != null ? Date.now() - lastReadbackAtRef.current : undefined,
          draft_changed_since_readback: lastDraftEditedRef.current,
        });
        await loadData();
        if (fromVoice || autoSpeak) await speakLine(route.spoken_prompt || "Sent.");
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setSubmitting(false);
      }
      return;
    }
    if (route.action === "draft_action" && openDraft) {
      const low = clean.toLowerCase();
      if (low.includes("read")) {
        const preview = String(openDraft.payload?.preview ?? openDraft.prompt);
        lastReadbackAtRef.current = Date.now();
        lastDraftEditedRef.current = false;
        await speakLine(preview);
      } else if (low.includes("discard")) {
        await client.answerBotCard(activeBot.id, openDraft.id, { action: "discard", via: "voice" });
        await loadData();
        await speakLine("Draft discarded.");
      } else {
        await client.answerBotCard(activeBot.id, openDraft.id, {
          action: "edit",
          text: route.payload,
          via: "voice",
        });
        lastDraftEditedRef.current = true;
        await loadData();
        await speakLine("Updated the draft.");
      }
      return;
    }
    if (
      route.action === "block_secret" ||
      route.action === "tap_required_to_send" ||
      route.action === "confirm_cancel"
    ) {
      if (route.spoken_prompt && (fromVoice || autoSpeak)) {
        await speakLine(route.spoken_prompt);
      }
      return;
    }

    setSubmitting(true);
    try {
      if (activeSession?.status === "needs_human" && activeSession.handoff?.category !== "secret") {
        setDraft("");
        await client.resumeComputerSession(activeSession.id, clean);
        await loadData();
        if (fromVoice || autoSpeak) await speakLine("Sent, resuming.");
        return;
      }
      if (route.action === "cancel_confirmed" && activeSession) {
        setDraft("");
        await client.cancelComputerSession(activeSession.id);
        await loadData();
        if (fromVoice || autoSpeak) await speakLine(route.spoken_prompt || "Stopped.");
        return;
      }
      if (route.action === "steer" && activeSession) {
        setDraft("");
        setPendingAside({ text: route.payload, kind: "steer" });
        await client.steerComputerSession(activeSession.id, route.payload);
        setPendingAside(null);
        await loadData();
        if (fromVoice) await speakLine("Steer sent.");
        return;
      }
      if (route.action === "ask" && activeSession) {
        setDraft("");
        setPendingAside({ text: route.payload, kind: "ask" });
        const res = await client.askComputerSession(activeSession.id, route.payload, true);
        setPendingAside(null);
        await loadData();
        if (res.aside?.answer && (fromVoice || autoSpeak)) {
          await speakLine(res.aside.answer);
        }
        return;
      }
      if (fromVoice && autoSpeak) {
        void speakLine("On it.");
      }
      setDraft("");
      await client.startComputerSession({
        task: route.payload || clean,
        harness: selected?.id,
        model: selected ? choice.model || undefined : undefined,
        bot_id: activeBot.id,
        parent_session_id: activeSession?.id,
      });
      await loadData();
    } catch (err) {
      setPendingAside(null);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  }

  async function handleVoiceStart() {
    setError(null);
    if (voicePhase === "speaking") {
      await stopMobileSpeech();
    }
    try {
      activeRec.current = await startPushToTalk();
      setVoicePhase("listening");
      try {
        await Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      } catch {
        // Optional
      }
    } catch (err) {
      setVoicePhase("idle");
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleVoiceStop() {
    const rec = activeRec.current;
    activeRec.current = null;
    if (!rec) {
      setVoicePhase("idle");
      return;
    }
    setVoicePhase("processing");
    try {
      const grounded = await rec.stopAndTranscribe(client, symbolIndex);
      setVoicePhase("idle");
      if (grounded.text) {
        await dispatchText(grounded.text, true);
      }
    } catch (err) {
      setVoicePhase("idle");
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  const voiceLine = formatVoiceStateLine(voicePhase, cloudFallback);
  useEffect(() => {
    if (!t3Open) return;
    let current = true;
    setT3Error("");
    setT3Status(null);
    setT3Threads([]);
    setT3ThreadId("");
    setT3Result(null);
    void client.getT3CodeStatus().then(async (st) => {
      if (!current) return;
      setT3Status(st);
      if (st.connection_error || !st.mcp_reachable) return;
      setT3Project(previous => previous || st.projects[0] || "");
      const threads = await client.listT3Threads({ limit: 12 });
      if (current) setT3Threads(threads);
    }).catch(err => {
      if (current) setT3Error(err instanceof Error ? err.message : "Could not reach T3 Code.");
    });
    return () => { current = false; };
  }, [client, t3Open]);
  const t3Ready = Boolean(t3Status?.mcp_reachable && t3Status.discovered_tools?.length && !t3Status.connection_error);

  const liveJob =
    activeSession &&
    (activeSession.status === "running" ||
      activeSession.status === "needs_human" ||
      activeSession.status === "paused")
      ? activeSession
      : null;

  const accent = botShade(activeBot.id);
  const selected = choice.bot === activeBot.id ? providers?.find(p => p.id === choice.harness) : undefined;
  async function showProviders() {
    setPicker(true);
    if (providers?.length) return;
    setProviderError("");
    try {
      setProviders(await client.botProviders());
    } catch (e) {
      setProviderError(e instanceof Error ? e.message : "Could not load providers.");
    }
  }
  async function checkProgress(id: string) {
    setChecking(true);
    try {
      const { aside } = await client.askComputerSession(id, "How is it going?", false);
      setCheckpoint({ id, answer: aside.answer });
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not check progress.");
    } finally {
      setChecking(false);
    }
  }

  return (
    <View style={[styles.root, { backgroundColor: theme.bg }]}>
      {assistant && <Assistant theme={theme} client={client} close={() => setAssistant(false)} context={() => [
        runContext(), activeBot.name,
        ...botSessions.slice(0, 3).map(s => s.status + " " + s.task.slice(0, 120)),
        ...messages.slice(-4).filter(m => m.role === "user" || m.role === "assistant").map(m => m.role + ": " + m.text.slice(0, 180)),
      ].join("\n")} />}
      {openPage ? (
        <PageReaderScreen page={openPage} theme={theme} onClose={() => setOpenPage(null)} />
      ) : null}
      {!openPage ? (
        <>
          <View style={styles.hero}>
            <View style={[styles.mark, { borderColor: theme.line, backgroundColor: theme.surfaceElevated }]}>
              <Text style={{ color: theme.ink, fontSize: 16, fontWeight: "700" }}>
                {(activeBot.name || "B").slice(0, 1).toUpperCase()}
              </Text>
            </View>
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={[styles.kicker, { color: theme.muted }]}>ROSTER</Text>
              <Text style={[styles.heroTitle, { color: theme.ink }]}>Bots</Text>
              <Text style={{ color: theme.muted, fontSize: 13 }}>
                {bots.length} {bots.length === 1 ? "assistant" : "assistants"}
                {liveJob ? " · one is working" : " · ready when you are"}
              </Text>
            </View>
            {Platform.OS === "android" && <Pressable accessibilityRole="button" onPress={() => {
              void stopMobileSpeech();
              setAssistant(true);
            }} style={[styles.ghostBtn, { borderColor: theme.line, minHeight: 44, justifyContent: "center" }]}>
              <Text style={{ color: theme.ink, fontWeight: "600" }}>Assistant</Text>
            </Pressable>}
          </View>
          <View style={[styles.rule, { backgroundColor: theme.line }]} accessibilityElementsHidden>
            <View style={{ width: "28%", height: 2, backgroundColor: accent }} />
          </View>
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={styles.botTabs}
          >
            {bots.map((b) => {
              const active = b.id === activeBot.id;
              const color = botShade(b.id);
              return (
                <Pressable
                  key={b.id}
                  onPress={() => setActiveBotId(b.id)}
                  style={[
                    styles.botTab,
                    {
                      borderColor: theme.line,
                      borderTopColor: color,
                      backgroundColor: active ? theme.surfaceElevated : theme.surface,
                    },
                  ]}
                >
                  <Text style={{ color: active ? theme.ink : theme.muted, fontSize: 12, fontWeight: "600" }}>
                    {b.name}
                  </Text>
                </Pressable>
              );
            })}
            <Pressable
              onPress={() => setNewBotOpen((v) => !v)}
              style={[styles.botTab, { borderColor: theme.line, backgroundColor: theme.surface }]}
            >
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>+ New</Text>
            </Pressable>
            <Pressable
              onPress={() => {
                setT3Open(!t3Open);
              }}
              style={[
                styles.botTab,
                {
                  borderColor: t3Open ? theme.ink : theme.line,
                  backgroundColor: t3Open ? theme.surfaceElevated : theme.surface,
                },
              ]}
            >
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>T3 Code</Text>
            </Pressable>
          </ScrollView>
          <Pressable accessibilityRole="button" onPress={() => void showProviders()}
            style={{ flexDirection: "row", alignItems: "center", paddingHorizontal: 16, gap: 10, minHeight: 44 }}>
            <Text style={{ color: theme.ink, fontWeight: "600" }}>Provider settings</Text>
            <Text numberOfLines={1} style={{ flex: 1, textAlign: "right", color: theme.muted }}>
              {[selected?.name || activeBot.harness || "Bot default", selected ? choice.model : activeBot.model].filter(Boolean).join(" · ")}
            </Text>
          </Pressable>
          <Modal visible={picker} animationType="slide" transparent onRequestClose={() => setPicker(false)}>
            <View style={{ flex: 1, backgroundColor: "#0008", justifyContent: "flex-end" }}>
              <View style={{ maxHeight: "80%", backgroundColor: theme.surface, padding: 20, paddingBottom: 36, borderRadius: 20 }}>
                <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center" }}>
                  <Text style={{ color: theme.ink, fontSize: 18, fontWeight: "600" }}>Provider settings</Text>
                  <Pressable accessibilityRole="button" onPress={() => setPicker(false)} style={{ padding: 12 }}>
                    <Text style={{ color: theme.ink }}>Done</Text>
                  </Pressable>
                </View>
                <Text style={{ color: theme.muted, marginBottom: 12 }}>Applies to the next task with {activeBot.name}.</Text>
                <ScrollView>
                  {providerError ? <Text style={{ color: theme.ink }}>{providerError}</Text> :
                    !providers ? <ActivityIndicator color={theme.ink} /> :
                    !providers.length ? <Text style={{ color: theme.muted }}>No installed providers found.</Text> : <>
                      {[{ id: "", name: "Bot default" }, ...providers].map(p => (
                        <Pressable key={p.id} accessibilityRole="radio" accessibilityState={{ checked: p.id === (selected?.id || "") }}
                          style={{ paddingVertical: 14 }} onPress={() => setChoice({ bot: activeBot.id, harness: p.id, model: "" })}>
                          <Text style={{ color: theme.ink }}>{p.id === (selected?.id || "") ? "✓  " : ""}{p.name}</Text>
                        </Pressable>
                      ))}
                      {selected && <>
                        <Text style={{ color: theme.muted, marginTop: 12 }}>Model</Text>
                        {[{ id: "", name: "Default model" }, ...selected.models].map(m => (
                          <Pressable key={m.id} accessibilityRole="radio" accessibilityState={{ checked: choice.model === m.id }}
                            style={{ paddingVertical: 14 }} onPress={() => setChoice({ ...choice, model: m.id })}>
                            <Text style={{ color: theme.ink }}>{choice.model === m.id ? "✓  " : ""}{m.name || m.id}</Text>
                          </Pressable>
                        ))}
                      </>}
                    </>}
                </ScrollView>
              </View>
            </View>
          </Modal>
          {t3Open ? (
            <View style={{ paddingHorizontal: 16, paddingBottom: 10, gap: 8, borderBottomWidth: 1, borderBottomColor: theme.line }}>
              <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "600" }}>
                Send coding task to T3 Code
              </Text>
              <Text style={{ color: theme.muted, fontSize: 12 }}>
                {t3Error || t3Status?.connection_error || (t3Ready ? "T3 Code MCP verified"
                  : t3Status ? "Check T3 Code MCP in Devices on your computer." : "Checking T3 Code…")}
              </Text>
              {t3Status && t3Status.projects.length > 0 ? (
                <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 6 }}>
                  {t3Status.projects.slice(0, 6).map((p) => {
                    const name = p.split("/").filter(Boolean).pop() || p;
                    const selected = t3Project === p;
                    return (
                      <Pressable
                        key={p}
                        onPress={() => setT3Project(p)}
                        style={[
                          styles.botTab,
                          {
                            borderColor: selected ? theme.ink : theme.line,
                            backgroundColor: selected ? theme.surfaceElevated : theme.surface,
                          },
                        ]}
                      >
                        <Text style={{ color: selected ? theme.ink : theme.muted, fontSize: 11 }}>{name}</Text>
                      </Pressable>
                    );
                  })}
                </ScrollView>
              ) : null}
              {t3Threads.length > 0 ? (
                <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 6 }}>
                  <Pressable
                    onPress={() => setT3ThreadId("")}
                    style={[
                      styles.botTab,
                      {
                        borderColor: !t3ThreadId ? theme.ink : theme.line,
                        backgroundColor: !t3ThreadId ? theme.surfaceElevated : theme.surface,
                      },
                    ]}
                  >
                    <Text style={{ color: !t3ThreadId ? theme.ink : theme.muted, fontSize: 11 }}>+ New thread</Text>
                  </Pressable>
                  {t3Threads.slice(0, 10).map((th) => {
                    const selected = t3ThreadId === th.id;
                    const label = th.title.length > 26 ? `${th.title.slice(0, 26)}…` : th.title;
                    return (
                      <Pressable
                        key={th.id}
                        onPress={() => setT3ThreadId(th.id)}
                        style={[
                          styles.botTab,
                          {
                            borderColor: selected ? theme.ink : theme.line,
                            backgroundColor: selected ? theme.surfaceElevated : theme.surface,
                          },
                        ]}
                      >
                        <Text style={{ color: selected ? theme.ink : theme.muted, fontSize: 11 }}>
                          {label} · {th.status}
                        </Text>
                      </Pressable>
                    );
                  })}
                </ScrollView>
              ) : null}
              <TextInput
                value={t3Goal}
                onChangeText={setT3Goal}
                placeholder={t3ThreadId ? "Follow-up prompt for selected thread…" : "Describe what T3 Code should build, fix, or refactor…"}
                placeholderTextColor={theme.muted}
                multiline
                style={[styles.input, { color: theme.ink, borderColor: theme.line, minHeight: 54 }]}
              />
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Pressable
                  disabled={!t3Ready || t3Busy || !t3Goal.trim()}
                  onPress={async () => {
                    const goal = t3Goal.trim();
                    if (!goal || t3Busy) return;
                    setT3Busy(true);
                    setError(null);
                    try {
                      const res = await client.promptT3Code({
                        goal,
                        thread_id: t3ThreadId || undefined,
                        project_path: t3Project || undefined,
                        context: "Sent from Taskmaster Mobile",
                      });
                      setT3Result(res);
                      setT3Goal("");
                    } catch (err) {
                      setError(err instanceof Error ? err.message : "Could not send to T3 Code.");
                    } finally {
                      setT3Busy(false);
                    }
                  }}
                  style={[
                    styles.botTab,
                    {
                      borderColor: theme.ink,
                      backgroundColor: theme.surfaceElevated,
                      opacity: !t3Ready || t3Busy || !t3Goal.trim() ? 0.5 : 1,
                    },
                  ]}
                >
                  <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>
                    {t3Busy ? "Sending…" : t3ThreadId ? "Send to thread" : "Launch in T3 Code"}
                  </Text>
                </Pressable>
                <Pressable onPress={() => setT3Open(false)} style={{ paddingHorizontal: 8, paddingVertical: 6 }}>
                  <Text style={{ color: theme.muted, fontSize: 12 }}>Close</Text>
                </Pressable>
              </View>
              {t3Result ? (
                <Text style={{ color: theme.muted, fontSize: 12 }}>
                  {t3Result.mode === "mcp"
                    ? `Launched in T3 Code${t3Result.link ? ` · ${t3Result.link}` : t3Result.thread_id ? ` · ${t3Result.thread_id}` : ""}`
                    : t3Result.mode === "mcp_send" ? "Sent to the selected T3 Code thread." : t3Result.note || "Delivery unconfirmed."}
                </Text>
              ) : null}
            </View>
          ) : null}
          <View style={{ paddingHorizontal: 16 }}>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ expanded: showRoutines }}
                onPress={() => setShowRoutines((open) => !open)}
                style={{ minHeight: 44, justifyContent: "center" }}
              >
                <Text style={{ color: theme.ink }}>
                  {showRoutines ? "Hide watches" : "Watches & routines"} · {routines.length}
                </Text>
              </Pressable>
              {showRoutines ? (
                <Pressable
                  accessibilityRole="button"
                  onPress={() => setNewWatchOpen((v) => !v)}
                  style={{ minHeight: 44, justifyContent: "center", paddingHorizontal: 8 }}
                >
                  <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>
                    {newWatchOpen ? "Cancel" : "+ New watch"}
                  </Text>
                </Pressable>
              ) : null}
            </View>
            {showRoutines ? (
              <View style={{ gap: 8, paddingBottom: 8 }}>
                {newWatchOpen ? (
                  <View style={{ gap: 6, borderBottomWidth: 1, borderBottomColor: theme.line, paddingBottom: 10 }}>
                    <TextInput
                      value={watchTitle}
                      onChangeText={setWatchTitle}
                      placeholder="Watch title (optional)"
                      placeholderTextColor={theme.muted}
                      style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
                    />
                    <TextInput
                      value={watchUrl}
                      onChangeText={setWatchUrl}
                      placeholder="https://example.org/feed.xml"
                      placeholderTextColor={theme.muted}
                      autoCapitalize="none"
                      style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
                    />
                    <TextInput
                      value={watchPrompt}
                      onChangeText={setWatchPrompt}
                      placeholder="What should the bot look for and draft?"
                      placeholderTextColor={theme.muted}
                      style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
                    />
                    <Pressable
                      disabled={routineBusyId === "new"}
                      onPress={async () => {
                        const cleanUrl = watchUrl.trim();
                        const cleanPrompt = watchPrompt.trim();
                        if (!cleanUrl || !cleanPrompt) {
                          setError("Enter a public feed URL and instructions.");
                          return;
                        }
                        setRoutineBusyId("new");
                        setError(null);
                        try {
                          await client.createFeedWatch({
                            bot_id: activeBot.id,
                            name: watchTitle.trim() || "Feed watch",
                            schedule: "hourly",
                            prompt: cleanPrompt,
                            urls: [cleanUrl],
                            output: "draft",
                          });
                          setWatchTitle("");
                          setWatchUrl("");
                          setWatchPrompt("");
                          setNewWatchOpen(false);
                          await loadData();
                        } catch (err) {
                          setError(err instanceof Error ? err.message : "Could not save watch.");
                        } finally {
                          setRoutineBusyId(null);
                        }
                      }}
                      style={[styles.sendBtn, { backgroundColor: theme.accentBg, alignSelf: "flex-start" }]}
                    >
                      <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "600" }}>
                        {routineBusyId === "new" ? "Saving..." : "Create watch"}
                      </Text>
                    </Pressable>
                  </View>
                ) : null}
                {routines.length === 0 ? (
                  <Text style={{ color: theme.muted, fontSize: 12 }}>No routines for {activeBot.name} yet.</Text>
                ) : (
                  <ScrollView style={{ maxHeight: 180 }}>
                    {routines.map((rt) => {
                      const active = rt.enabled && !rt.watch_summary?.paused;
                      return (
                        <View
                          key={rt.id}
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            justifyContent: "space-between",
                            paddingVertical: 6,
                            borderBottomWidth: 1,
                            borderBottomColor: theme.line,
                            gap: 8,
                          }}
                        >
                          <View style={{ flex: 1 }}>
                            <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "600" }} numberOfLines={1}>
                              {rt.name}
                            </Text>
                            <Text style={{ color: theme.muted, fontSize: 11 }} numberOfLines={1}>
                              {active ? "Active" : "Paused"}
                              {rt.last_status ? ` · ${rt.last_status}` : ""}
                              {rt.watch_summary ? ` · ${rt.watch_summary.source_count} sources` : ""}
                            </Text>
                          </View>
                          <Pressable
                            disabled={routineBusyId === rt.id}
                            onPress={async () => {
                              setRoutineBusyId(rt.id);
                              try {
                                await client.toggleRoutine(rt.id, !active);
                                await loadData();
                              } catch {
                                setError("Couldn’t change routine status.");
                              } finally {
                                setRoutineBusyId(null);
                              }
                            }}
                            style={[styles.ghostBtn, { borderColor: theme.line }]}
                          >
                            <Text style={{ color: theme.ink, fontSize: 11 }}>{active ? "Pause" : "Resume"}</Text>
                          </Pressable>
                          <Pressable
                            disabled={routineBusyId === rt.id}
                            onPress={async () => {
                              setRoutineBusyId(rt.id);
                              try {
                                await client.runRoutine(rt.id);
                                await loadData();
                              } catch {
                                setError("Couldn’t run routine.");
                              } finally {
                                setRoutineBusyId(null);
                              }
                            }}
                            style={[styles.ghostBtn, { borderColor: theme.line }]}
                          >
                            <Text style={{ color: theme.ink, fontSize: 11 }}>Run</Text>
                          </Pressable>
                        </View>
                      );
                    })}
                  </ScrollView>
                )}
              </View>
            ) : null}
          </View>
          {!!activeBot.connectors?.length && (
            <View style={{ paddingHorizontal: 16 }}>
              <Pressable accessibilityRole="button" accessibilityState={{ expanded: showConnectors }}
                onPress={() => setShowConnectors(open => !open)} style={{ minHeight: 44, justifyContent: "center" }}>
                <Text style={{ color: theme.ink }}>{showConnectors ? "Hide connectors" : "Connectors"} · {activeBot.connectors.length}</Text>
              </Pressable>
              {showConnectors && <ScrollView style={{ maxHeight: 152 }}>
                {activeBot.connectors.map(item => (
                  <Text key={item.name} style={{ color: theme.muted, paddingVertical: 6 }}>{item.name} · {item.health}</Text>
                ))}
              </ScrollView>}
            </View>
          )}
          {newBotOpen ? (
            <View style={[styles.steerRow, { paddingHorizontal: 12, marginBottom: 6 }]}>
              <TextInput
                value={newBotPrompt}
                onChangeText={setNewBotPrompt}
                placeholder="What should this bot do?"
                placeholderTextColor={theme.muted}
                style={[styles.input, { color: theme.ink, borderColor: theme.line, flex: 1 }]}
              />
              <Pressable
                onPress={async () => {
                  const clean = newBotPrompt.trim();
                  if (!clean) return;
                  try {
                    const res = await client.converseBot(clean);
                    setNewBotPrompt("");
                    setNewBotOpen(false);
                    setActiveBotId(res.bot.id);
                    await loadData();
                  } catch (err) {
                    setError(err instanceof Error ? err.message : String(err));
                  }
                }}
                style={[styles.sendBtn, { backgroundColor: theme.accentBg }]}
              >
                <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "600" }}>
                  Create
                </Text>
              </Pressable>
            </View>
          ) : null}
          {(pages.length > 0 || tasks.length > 0) ? (
            <ScrollView
              horizontal
              showsHorizontalScrollIndicator={false}
              contentContainerStyle={styles.botTabs}
            >
              {pages.slice(0, 5).map((pg) => (
                <Pressable
                  key={pg.id}
                  onPress={() => setOpenPage(pg)}
                  style={[styles.botTab, { borderColor: theme.line, backgroundColor: theme.surface }]}
                >
                  <Text style={{ color: theme.ink, fontSize: 11 }}>{pg.title}</Text>
                </Pressable>
              ))}
              {tasks.slice(0, 3).map((tk) => (
                <View
                  key={tk.id}
                  style={[styles.botTab, { borderColor: theme.line, backgroundColor: theme.surface }]}
                >
                  <Text style={{ color: theme.muted, fontSize: 11 }}>
                    {tk.title.slice(0, 24)} · {tk.status}
                  </Text>
                </View>
              ))}
            </ScrollView>
          ) : null}

      {liveJob ? (
        <View style={[styles.jobCard, { backgroundColor: theme.surface, borderColor: theme.line, borderLeftColor: accent, borderLeftWidth: 3 }]}>
          <Text style={[styles.jobStatus, { color: theme.ink }]}>
            {liveJob.status === "needs_human"
              ? `Waiting on you: ${liveJob.handoff?.reason || "needs input"}`
              : liveJob.job?.status_line || "Working"}
          </Text>
          {liveJob.job?.milestones?.length ? (
            <Text style={[styles.jobMilestone, { color: theme.muted }]} numberOfLines={1}>
              {liveJob.job.milestones[liveJob.job.milestones.length - 1]?.text}
            </Text>
          ) : null}
          {voiceLine ? (
            <Text style={[styles.voiceState, { color: theme.muted }]}>{voiceLine}</Text>
          ) : null}
          {checkpoint?.id === liveJob.id && <Text accessibilityLiveRegion="polite" style={{ color: theme.ink, lineHeight: 20 }}>{checkpoint.answer}</Text>}
          <View style={styles.jobActions}>
            {liveJob.status === "running" && <Pressable disabled={checking}
              onPress={() => void checkProgress(liveJob.id)}
              style={[styles.ghostBtn, { borderColor: theme.line, backgroundColor: theme.surfaceElevated }]}>
              <Text style={{ color: theme.ink, fontSize: 13 }}>{checking ? "Checking…" : "Check progress"}</Text>
            </Pressable>}
            <Pressable
              onPress={() => setSteeringOpen((v) => !v)}
              style={[styles.ghostBtn, { borderColor: theme.line }]}
            >
              <Text style={{ color: theme.ink, fontSize: 12 }}>Steer</Text>
            </Pressable>
            <Pressable
              onPress={() => void client.cancelComputerSession(liveJob.id).then(() => loadData())}
              style={[styles.ghostBtn, { borderColor: theme.line }]}
            >
              <Text style={{ color: theme.ink, fontSize: 12 }}>Stop</Text>
            </Pressable>
          </View>
          {steeringOpen ? (
            <View style={styles.steerRow}>
              <TextInput
                value={steerInput}
                onChangeText={setSteerInput}
                placeholder="Steer next step..."
                placeholderTextColor={theme.muted}
                style={[styles.input, { color: theme.ink, borderColor: theme.line, flex: 1 }]}
              />
              <Pressable
                onPress={async () => {
                  const clean = steerInput.trim();
                  if (!clean) return;
                  setSteerInput("");
                  setSteeringOpen(false);
                  await client.steerComputerSession(liveJob.id, clean);
                  await loadData();
                }}
                style={[styles.sendBtn, { backgroundColor: theme.accentBg }]}
              >
                <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "600" }}>Send</Text>
              </Pressable>
            </View>
          ) : null}
        </View>
      ) : voiceLine ? (
        <View style={styles.voiceOnlyWrap}>
          <Text style={[styles.voiceState, { color: theme.muted }]}>{voiceLine}</Text>
        </View>
      ) : null}

      {error ? <Text style={[styles.errorLine, { color: theme.ink }]}>{error}</Text> : null}

      {cards.length > 0 ? (
        <View style={{ paddingHorizontal: 12, gap: 6, marginBottom: 6 }}>
          {cards.map((card) => (
            <BotCardMobile
              key={card.id}
              card={card}
              theme={theme}
              busy={cardBusy}
              onAnswer={async (c, body) => {
                setCardBusy(true);
                try {
                  await client.answerBotCard(activeBot.id, c.id, body);
                  await loadData();
                } catch {
                  setError("Couldn’t save this response. Try again.");
                  return false;
                } finally {
                  setCardBusy(false);
                }
              }}
              onSendDraft={async (c) => {
                setCardBusy(true);
                try {
                  await client.sendBotDraftCard(activeBot.id, c.id, { via: "tap", reviewed_payload: c.payload });
                  await loadData();
                } catch (err) {
                  setError(err instanceof Error ? err.message : String(err));
                } finally {
                  setCardBusy(false);
                }
              }}
              onOpenPage={(pageId) => {
                const found = pages.find((p) => p.id === pageId);
                if (found) {
                  setOpenPage(found);
                } else {
                  void client.getBotPage(activeBot.id, pageId).then(setOpenPage, () => {});
                }
              }}
            />
          ))}
        </View>
      ) : null}

      <FlatList
        data={messages}
        keyExtractor={(m) => m.message_key}
        contentContainerStyle={styles.listContent}
        refreshControl={
          <RefreshControl
            refreshing={refreshing}
            onRefresh={async () => {
              setRefreshing(true);
              await loadData();
              setRefreshing(false);
            }}
            tintColor={theme.ink}
          />
        }
        renderItem={({ item }) => {
          const isUser = item.role === "user" || item.role === "steer";
          return (
            <View
              style={[
                styles.msgCard,
                {
                  backgroundColor: isUser ? theme.surfaceElevated : "transparent",
                  alignSelf: isUser ? "flex-end" : "stretch",
                  maxWidth: isUser ? "88%" : "100%",
                  borderBottomRightRadius: isUser ? 5 : 0,
                  borderLeftColor: theme.line,
                  borderLeftWidth: !isUser && item.role !== "assistant" ? 2 : 0,
                },
              ]}
            >
              <Text style={[styles.msgRole, { color: theme.muted }]}>{item.role === "user" ? "You" : item.role === "assistant" ? activeBot.name : item.role === "aside" ? "Update" : item.role === "steer" ? "Guidance" : item.role}</Text>
              <Text style={[styles.msgText, { color: theme.ink }]}>{item.text}</Text>
            </View>
          );
        }}
        ListFooterComponent={
          liveReply?.bot_id === activeBot.id ? (
            <View style={styles.msgCard}>
              <Text style={[styles.msgRole, { color: theme.muted }]}>{activeBot.name} · Local</Text>
              <Text style={[styles.msgText, { color: theme.ink }]}>{liveReply.text}</Text>
            </View>
          ) : pendingAside ? (
            <View
              style={[
                styles.msgCard,
                { backgroundColor: theme.surfaceElevated, borderColor: theme.line, marginTop: 8 },
              ]}
            >
              <Text style={[styles.msgRole, { color: theme.muted }]}>
                {pendingAside.kind === "steer" ? "steer · sending…" : "you · replying…"}
              </Text>
              <Text style={[styles.msgText, { color: theme.ink }]}>{pendingAside.text}</Text>
            </View>
          ) : null
        }
        ListEmptyComponent={
          <Text style={[styles.empty, { color: theme.muted }]}>
            Ask {activeBot.name} by typing or holding Hold to Talk.
          </Text>
        }
      />

      <View style={[styles.composer, { borderTopColor: accent, backgroundColor: theme.surface }]}>
        <Pressable
          onPressIn={() => void handleVoiceStart()}
          onPressOut={() => void handleVoiceStop()}
          style={[
            styles.voiceBtn,
            {
              borderColor: theme.line,
              backgroundColor: voicePhase === "listening" ? theme.accentBg : theme.surfaceElevated,
            },
          ]}
        >
          <Text
            style={{
              color: voicePhase === "listening" ? theme.accentInk : theme.ink,
              fontSize: 12,
              fontWeight: "600",
            }}
          >
            {voicePhase === "listening"
              ? "Release"
              : voicePhase === "processing"
                ? "..."
                : voicePhase === "speaking"
                  ? "Interrupt"
                  : "Hold to Talk"}
          </Text>
        </Pressable>
        <TextInput
          value={draft}
          onChangeText={setDraft}
          placeholder={liveJob ? "Ask progress or /steer..." : `Message ${activeBot.name}...`}
          placeholderTextColor={theme.muted}
          style={[styles.input, { color: theme.ink, borderColor: theme.line, flex: 1 }]}
          onSubmitEditing={() => void dispatchText(draft, false)}
        />
        <Pressable
          onPress={() => setAutoSpeak((v) => !v)}
          style={[styles.ghostBtn, { borderColor: theme.line }]}
        >
          <Text style={{ color: autoSpeak ? theme.ink : theme.muted, fontSize: 11 }}>
            {autoSpeak ? "Voice On" : "Muted"}
          </Text>
        </Pressable>
        {liveJob && draft.trim() ? (
          <Pressable
            disabled={submitting}
            onPress={async () => {
              const clean = draft.trim();
              if (!clean) return;
              setDraft("");
              setSubmitting(true);
              setPendingAside({ text: clean, kind: "steer" });
              try {
                await client.steerComputerSession(liveJob.id, clean);
                await loadData();
              } catch (err) {
                setError(err instanceof Error ? err.message : String(err));
              } finally {
                setPendingAside(null);
                setSubmitting(false);
              }
            }}
            style={[styles.ghostBtn, { borderColor: theme.line }]}
          >
            <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Steer</Text>
          </Pressable>
        ) : null}
        <Pressable
          disabled={submitting || !draft.trim()}
          onPress={() => void dispatchText(draft, false)}
          style={[styles.sendBtn, { backgroundColor: theme.accentBg }]}
        >
          {submitting ? (
            <ActivityIndicator size="small" color={theme.accentInk} />
          ) : (
            <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
              {liveJob ? "Ask" : "Send"}
            </Text>
          )}
        </Pressable>
      </View>
        </>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1 },
  hero: { flexDirection: "row", alignItems: "center", paddingHorizontal: 14, paddingTop: 14, paddingBottom: 10, gap: 12 },
  mark: { width: 44, height: 44, borderRadius: 12, borderWidth: 1, alignItems: "center", justifyContent: "center" },
  kicker: { fontSize: 11, fontWeight: "700", letterSpacing: 1.4 },
  heroTitle: { fontSize: 28, fontWeight: "700", letterSpacing: -0.6 },
  rule: { height: 2, marginHorizontal: 14, marginBottom: 6, borderRadius: 1, overflow: "hidden" },
  botTabs: { paddingHorizontal: 12, paddingVertical: 8, gap: 8, flexGrow: 0 },
  botTab: { borderWidth: 1, borderTopWidth: 3, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 8 },
  jobCard: { marginHorizontal: 12, marginBottom: 8, padding: 12, borderWidth: 1, borderRadius: 16, gap: 6 },
  jobStatus: { fontSize: 13, fontWeight: "600" },
  jobMilestone: { fontSize: 12 },
  voiceState: { fontSize: 11, fontFamily: "monospace" },
  voiceOnlyWrap: { paddingHorizontal: 14, paddingBottom: 4 },
  jobActions: { flexDirection: "row", flexWrap: "wrap", gap: 8, marginTop: 4 },
  steerRow: { flexDirection: "row", gap: 8, marginTop: 6, alignItems: "center" },
  errorLine: { paddingHorizontal: 14, paddingBottom: 6, fontSize: 12 },
  listContent: { padding: 12, gap: 8, flexGrow: 1 },
  msgCard: { borderRadius: 16, padding: 12, gap: 6 },
  msgRole: { fontSize: 11, textTransform: "uppercase", fontFamily: "monospace" },
  msgText: { fontSize: 15, lineHeight: 23 },
  empty: { padding: 20, textAlign: "center", fontSize: 13 },
  composer: { flexDirection: "row", borderTopWidth: 1, padding: 10, gap: 6, alignItems: "center" },
  voiceBtn: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 8 },
  ghostBtn: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 8, paddingVertical: 8 },
  sendBtn: { borderRadius: 6, paddingHorizontal: 12, paddingVertical: 8 },
  input: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 7, fontSize: 13 },
});
