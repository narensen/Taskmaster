import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  AppState,
  Platform,
  FlatList,
  Modal,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  View,
} from "react-native";
import { Text, TextInput } from "../components/UI";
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
import {
  SECRET_HANDOFF_NOTICE,
  handoffComposerAction,
  handoffOptionAction,
  handoffReturnAction,
  handoffScope,
  handoffView,
  shouldResetHandoffInput,
  type HandoffAction,
} from "../handoff";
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

export interface BotsScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  repoFiles: string[];
  runContext: () => string;
}

const roles: Record<string, string> = { user: "You", aside: "Update", steer: "Guidance" };

/** One message. Typing and a reply being written leave the others alone. */
const Message = memo(function Message({ row, name, theme }: { row: BotMessageRow; name: string; theme: ThemePalette }) {
  const isUser = row.role === "user" || row.role === "steer";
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
          borderLeftWidth: !isUser && row.role !== "assistant" ? 2 : 0,
        },
      ]}
    >
      <Text style={[styles.msgRole, { color: theme.muted }]}>{row.role === "assistant" ? name : roles[row.role] ?? row.role}</Text>
      <Text style={[styles.msgText, { color: theme.ink }]}>{row.text}</Text>
    </View>
  );
});

export function BotChat({ theme, client, repoFiles, runContext, initialBot, back }: BotsScreenProps & { initialBot: BotSummary; back: () => void }) {
  const [assistant, setAssistant] = useState(false);
  const [bots, setBots] = useState<BotSummary[]>([initialBot]);
  const [showConnectors, setShowConnectors] = useState(false);
  const [showRoutines, setShowRoutines] = useState(false);
  const [routines, setRoutines] = useState<MobileRoutineSummary[]>([]);
  const [newWatchOpen, setNewWatchOpen] = useState(false);
  const [watchTitle, setWatchTitle] = useState("");
  const [watchUrl, setWatchUrl] = useState("");
  const [watchPrompt, setWatchPrompt] = useState("");
  const [routineBusyId, setRoutineBusyId] = useState<string | null>(null);
  const activeBotId = initialBot.id;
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
  const [handoffBusy, setHandoffBusy] = useState(false);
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
  const [tools, setTools] = useState(false);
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
  const list = useRef<FlatList<BotMessageRow>>(null);
  const follow = useRef(true);
  const lastReadbackAtRef = useRef<number | null>(null);
  const lastDraftEditedRef = useRef(false);

  const symbolIndex = useMemo(() => buildRepoSymbolIndex(repoFiles), [repoFiles]);

  const activeBot = useMemo(
    () => bots.find((b) => b.id === activeBotId) ?? initialBot,
    [bots, activeBotId, initialBot]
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
  const loadData = useCallback(async (full = true) => {
    const version = ++loadVersion.current;
    try {
      // The live subscription already carries new messages; the poll only needs the
      // cheap core lists. Cards/pages/tasks/routines/settings refresh on mount, actions,
      // foreground and every few polls instead of nine calls every six seconds.
      const [botsList, sessList] = await Promise.all([
        client.listBots(),
        client.listComputerSessions(),
      ]);
      if (version !== loadVersion.current) return;
      const [msgRows, caps, cardRows, pageRows, taskRows, routineRows, compSettings] = await Promise.all([
        client.listBotMessages(activeBot.id, 0, sessList),
        full ? probeMobileSpeechCapabilities() : Promise.resolve(null),
        full ? client.listBotCards(activeBot.id).catch(() => []) : Promise.resolve([]),
        full ? client.listBotPages(activeBot.id).catch(() => []) : Promise.resolve([]),
        full ? client.listBotTasks(activeBot.id).catch(() => []) : Promise.resolve([]),
        full ? client.listRoutines(activeBot.id).catch(() => []) : Promise.resolve([]),
        full ? client.getComputerSettings().catch(() => ({ voice_wake_word: "", voice_send_enabled: false })) : Promise.resolve(null),
      ]);
      if (version !== loadVersion.current) return;
      setBots(botsList);
      setSessions(sessList);
      const nextMessages = msgRows.filter(row => row.via !== "local-stream");
      setMessages((prev) => {
        if (prev.length === nextMessages.length) {
          const prevTail = prev[prev.length - 1];
          const nextTail = nextMessages[nextMessages.length - 1];
          if (!prevTail && !nextTail) return prev;
          if (
            prevTail &&
            nextTail &&
            prevTail.message_key === nextTail.message_key &&
            prevTail.text === nextTail.text
          ) {
            return prev;
          }
        }
        return nextMessages;
      });
      setLiveReply(previous => {
        const latest = msgRows.find(row => row.via === "local-stream" &&
          sessList.some(session => session.id === row.session_id && session.status === "running"));
        if (previous && sessList.some(s => s.id === previous.session_id && s.status === "running")
            && (!latest || latest.text.length < previous.text.length)) return previous;
        return latest ?? null;
      });
      if (full) {
        setCards(
          cardRows.filter(
            (c) => c.status === "open" || c.kind === "result" || c.kind === "team",
          ),
        );
        setPages(pageRows);
        setTasks(taskRows);
        setRoutines(routineRows);
        if (compSettings) {
          setWakeWord(compSettings.voice_wake_word?.trim() ?? "");
          setVoiceSendEnabled(Boolean(compSettings.voice_send_enabled));
        }
        if (caps) setCloudFallback(caps.cloudFallback);
      }
      setError(old => old?.startsWith("Couldn’t refresh") ? null : old);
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
    let ticks = 0;
    async function poll() {
      if (AppState.currentState === "active") {
        const full = ticks % 5 === 0;
        ticks += 1;
        await loadData(full);
      }
      if (!stopped) timer = setTimeout(poll, 6000);
    }
    void poll();
    const foreground = AppState.addEventListener("change", state => {
      if (state === "active") void loadData(true);
    });
    return () => {
      stopped = true;
      ++loadVersion.current;
      clearTimeout(timer);
      foreground.remove();
    };
  }, [client, activeBot.id, loadData]);

  const activeSessionId = activeSession?.id;
  useEffect(() => {
    setLiveReply(null);
    // One open chat × every word that arrives. The screen redraws ten times a second at most.
    let newest: BotMessageRow | null = null;
    let drawing: ReturnType<typeof setTimeout> | undefined;
    const sub = client.subscribeBotMessages(activeBot.id, {
      onMessage: (row) => {
        // Partial text updates the footer without copying the message history.
        if (row.via === "local-stream") {
          newest = row;
          drawing ??= setTimeout(() => {
            drawing = undefined;
            setLiveReply(newest);
          }, 100);
          return;
        }
        if (newest?.message_key === row.message_key) {
          clearTimeout(drawing);
          drawing = undefined;
        }
        setLiveReply(prev => prev?.message_key === row.message_key ? null : prev);
        setMessages((prev) =>
          prev.some((m) => m.message_key === row.message_key) ? prev : [...prev, row]
        );
      },
      onComputerState: (nextSessions) => setSessions(nextSessions),
    }, activeSessionId);
    return () => {
      clearTimeout(drawing);
      sub.close();
    };
  }, [client, activeBot.id, activeSessionId]);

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

    if (activeSession?.status === "needs_human") {
      if (activeSession.handoff?.category === "secret") {
        setError(SECRET_HANDOFF_NOTICE);
        return;
      }
      if (!handoffView(activeSession)) {
        setError("Refresh this conversation to answer the waiting step.");
        return;
      }
    }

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
      if (activeSession?.status === "needs_human" && activeSession.handoff) {
        const view = handoffView(activeSession);
        if (!view) {
          setError("Refresh this conversation to answer the waiting step.");
          return;
        }
        if (!view.secret) {
          const action = handoffComposerAction(activeSession, clean);
          if (!action) {
            if (view.options.length > 0) setError("Choose one of the options above.");
            else if (view.canReturn) setError("Return control to the bot when you finish on the computer.");
            return;
          }
          await client.resumeComputerSession(action.sessionId, action.note, action.handoffId);
          if (!fromVoice) setDraft(current => current === rawText ? "" : current);
          await loadData();
          if (fromVoice || autoSpeak) await speakLine("Sent, resuming.");
          return;
        }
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
  const liveHandoff = handoffView(liveJob);
  const liveScope = handoffScope(liveJob);
  const previousLiveScope = useRef(liveScope);
  useEffect(() => {
    if (shouldResetHandoffInput(previousLiveScope.current, liveScope)) {
      setSteerInput("");
      setSteeringOpen(false);
      setCheckpoint(undefined);
      setPendingAside(null);
      setDraft("");
      setError((old) => (old?.startsWith("Couldn’t refresh") ? old : null));
    }
    previousLiveScope.current = liveScope;
  }, [liveScope]);

  const handoffBlocksSend = Boolean(liveHandoff && !liveHandoff.canReply);
  const canSendDraft = Boolean(draft.trim()) && !submitting && !handoffBusy && !handoffBlocksSend;
  const composerPlaceholder = liveHandoff
    ? liveHandoff.secret
      ? "Enter secrets on your computer"
      : liveHandoff.canReturn
        ? "Return control to bot above"
        : liveHandoff.options.length > 0
          ? "Choose an option above"
          : `Reply to ${activeBot.name}…`
    : liveJob
      ? "Ask about progress or steer…"
      : `Message ${activeBot.name}…`;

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
  async function runHandoffAction(action: HandoffAction | null) {
    if (!action || handoffBusy) return;
    setHandoffBusy(true);
    setError(null);
    try {
      await client.resumeComputerSession(action.sessionId, action.note, action.handoffId);
      await loadData();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setHandoffBusy(false);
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
            <Pressable accessibilityRole="button" onPress={back} style={{ minHeight: 44, justifyContent: "center" }}>
              <Text style={{ color: theme.muted, fontSize: 16 }}>‹ Bots</Text>
            </Pressable>
            <Text numberOfLines={1} style={{ flex: 1, color: theme.ink, fontSize: 18, fontWeight: "600" }}>{activeBot.name}</Text>
            <Pressable accessibilityRole="button" accessibilityState={{ expanded: tools }}
              onPress={() => setTools(!tools)} style={{ minHeight: 44, justifyContent: "center" }}>
              <Text style={{ color: theme.ink, fontWeight: "600" }}>{tools ? "Done" : "Tools"}</Text>
            </Pressable>
            {Platform.OS === "android" && <Pressable onPress={() => {
              void stopMobileSpeech();
              setAssistant(true);
            }} style={{ paddingVertical: 14 }}>
              <Text style={{ color: theme.ink }}>Voice</Text>
            </Pressable>}
          </View>
          {tools && <ScrollView keyboardShouldPersistTaps="handled" nestedScrollEnabled
            style={{ maxHeight: "45%", flexGrow: 0, backgroundColor: theme.surface, borderColor: theme.line, borderBottomWidth: 1 }}>
          <Pressable accessibilityRole="button" onPress={() => void showProviders()}
            style={{ flexDirection: "row", alignItems: "center", paddingHorizontal: 16, gap: 10, minHeight: 44 }}>
            <Text style={{ color: theme.ink, fontWeight: "600" }}>Provider settings</Text>
            <Text numberOfLines={1} style={{ flex: 1, textAlign: "right", color: theme.muted }}>
              {[selected?.name || activeBot.harness || "Bot default", selected ? choice.model : activeBot.model].filter(Boolean).join(" · ")}
            </Text>
          </Pressable>
          <Modal visible={picker} animationType="slide" transparent onRequestClose={() => setPicker(false)}>
            <View style={{ flex: 1, backgroundColor: "#0008", justifyContent: "flex-end" }}>
              <View style={{ maxHeight: "80%", backgroundColor: theme.surface, padding: 20, paddingTop: 12, paddingBottom: 36, borderRadius: 20 }}>
                <View accessible={false} style={{ alignSelf: "center", width: 38, height: 5, borderRadius: 3, backgroundColor: theme.line, marginBottom: 12 }} />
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
          <Pressable accessibilityRole="button" accessibilityState={{ expanded: t3Open }}
            onPress={() => setT3Open(!t3Open)} style={{ paddingHorizontal: 16, minHeight: 46, justifyContent: "center" }}>
            <Text style={{ color: theme.ink }}>{t3Open ? "Hide T3 Code" : "T3 Code"}</Text>
          </Pressable>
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

          </ScrollView>}
      {(liveJob || voicePhase !== "idle" || error || cards.length > 0) && <ScrollView
        style={{ flexGrow: 0, maxHeight: tools ? "15%" : "30%" }} keyboardShouldPersistTaps="handled">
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
          {liveHandoff && liveJob.status === "needs_human" ? (
            <View style={styles.handoffView}>
              {liveHandoff.instructions ? (
                <Text style={[styles.handoffText, { color: theme.muted }]}>{liveHandoff.instructions}</Text>
              ) : null}
              {liveHandoff.secret ? (
                <Text accessibilityLiveRegion="polite" style={[styles.handoffNotice, { color: theme.ink, borderLeftColor: theme.line }]}>
                  {SECRET_HANDOFF_NOTICE}
                </Text>
              ) : liveHandoff.canReturn ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Return control to bot"
                  disabled={handoffBusy || submitting}
                  onPress={() => void runHandoffAction(handoffReturnAction(liveJob))}
                  style={[
                    styles.ghostBtn,
                    {
                      borderColor: theme.line,
                      backgroundColor: theme.surfaceElevated,
                      alignSelf: "flex-start",
                      opacity: handoffBusy || submitting ? 0.5 : 1,
                    },
                  ]}
                >
                  <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "600" }}>
                    {handoffBusy ? "Returning…" : "Return control to bot"}
                  </Text>
                </Pressable>
              ) : liveHandoff.options.length > 0 ? (
                <View style={styles.handoffOptions}>
                  {liveHandoff.options.map((option) => (
                    <Pressable
                      key={option}
                      accessibilityRole="button"
                      accessibilityLabel={option}
                      disabled={handoffBusy || submitting}
                      onPress={() => void runHandoffAction(handoffOptionAction(liveJob, option))}
                      style={[
                        styles.ghostBtn,
                        {
                          borderColor: theme.line,
                          backgroundColor: theme.surfaceElevated,
                          opacity: handoffBusy || submitting ? 0.5 : 1,
                        },
                      ]}
                    >
                      <Text style={{ color: theme.ink, fontSize: 13 }}>{option}</Text>
                    </Pressable>
                  ))}
                </View>
              ) : liveHandoff.canReply ? (
                <Text style={[styles.handoffText, { color: theme.muted }]}>Reply below or hold to talk.</Text>
              ) : null}
            </View>
          ) : null}
          {checkpoint?.id === liveJob.id && <Text accessibilityLiveRegion="polite" style={{ color: theme.ink, lineHeight: 20 }}>{checkpoint.answer}</Text>}
          <View style={styles.jobActions}>
            {liveJob.status === "running" && <Pressable disabled={checking}
              onPress={() => void checkProgress(liveJob.id)}
              style={[styles.ghostBtn, { borderColor: theme.line, backgroundColor: theme.surfaceElevated }]}>
              <Text style={{ color: theme.ink, fontSize: 13 }}>{checking ? "Checking…" : "Check progress"}</Text>
            </Pressable>}
            {liveJob.status === "running" && (
              <Pressable
                onPress={() => setSteeringOpen((v) => !v)}
                style={[styles.ghostBtn, { borderColor: theme.line }]}
              >
                <Text style={{ color: theme.ink, fontSize: 12 }}>Steer</Text>
              </Pressable>
            )}
            <Pressable
              disabled={handoffBusy}
              onPress={() => void client.cancelComputerSession(liveJob.id).then(() => loadData())}
              style={[styles.ghostBtn, { borderColor: theme.line }]}
            >
              <Text style={{ color: theme.ink, fontSize: 12 }}>Stop</Text>
            </Pressable>
          </View>
          {liveJob.status === "running" && steeringOpen ? (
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

      {error ? <Text accessibilityLiveRegion="polite" style={[styles.errorLine, { color: theme.ink }]}>{error}</Text> : null}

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

      </ScrollView>}
      <FlatList
        style={{ flex: 1 }}
        ref={list}
        onScroll={({ nativeEvent: e }) => {
          follow.current = e.contentSize.height - e.layoutMeasurement.height - e.contentOffset.y < 80;
        }}
        onContentSizeChange={() => { if (follow.current) list.current?.scrollToEnd({ animated: false }); }}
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
        renderItem={({ item }) => <Message row={item} name={activeBot.name} theme={theme} />}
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
            Message {activeBot.name} or hold to talk.
          </Text>
        }
      />

      <View style={[styles.composer, { borderColor: theme.line, backgroundColor: theme.surface }]}>
        <TextInput
          value={draft}
          onChangeText={setDraft}
          accessibilityLabel={liveHandoff?.canReply ? "Reply" : "Message"}
          accessibilityState={{ disabled: handoffBlocksSend }}
          editable={!handoffBlocksSend}
          multiline
          placeholder={composerPlaceholder}
          placeholderTextColor={theme.muted}
          style={{ color: theme.ink, minHeight: 48, maxHeight: 112, fontSize: 16, paddingHorizontal: 6 }}
        />
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
        <Pressable
          accessibilityRole="button" accessibilityLabel="Hold to talk"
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
        <Pressable
          accessibilityRole="switch" accessibilityState={{ checked: autoSpeak }} accessibilityLabel="Read replies aloud"
          onPress={() => setAutoSpeak((v) => !v)}
          style={[styles.ghostBtn, { borderColor: theme.line }]}
        >
          <Text style={{ color: autoSpeak ? theme.ink : theme.muted, fontSize: 13 }}>
            {autoSpeak ? "Read aloud" : "Muted"}
          </Text>
        </Pressable>
        <View style={{ flex: 1 }} />
        {liveJob?.status === "running" && draft.trim() ? (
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
          accessibilityRole="button"
          accessibilityState={{ disabled: !canSendDraft }}
          disabled={!canSendDraft}
          onPress={() => void dispatchText(draft, false)}
          style={[styles.sendBtn, { backgroundColor: theme.accentBg, opacity: canSendDraft ? 1 : 0.5 }]}
        >
          {submitting ? (
            <ActivityIndicator size="small" color={theme.accentInk} />
          ) : (
            <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
              {liveHandoff?.canReply ? "Reply" : liveJob ? "Ask" : "Send"}
            </Text>
          )}
        </Pressable>
        </View>
      </View>
        </>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1 },
  hero: { flexDirection: "row", alignItems: "center", paddingHorizontal: 14, paddingVertical: 4, gap: 14 },
  botTabs: { paddingHorizontal: 12, paddingVertical: 8, gap: 8, flexGrow: 0 },
  botTab: { borderWidth: 1, borderTopWidth: 3, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 8 },
  jobCard: { marginHorizontal: 12, marginBottom: 8, padding: 12, borderWidth: 1, borderRadius: 16, gap: 6 },
  jobStatus: { fontSize: 13, fontWeight: "600" },
  handoffView: { gap: 8 },
  handoffText: { fontSize: 13, lineHeight: 19 },
  handoffNotice: { fontSize: 13, lineHeight: 19, borderLeftWidth: 2, paddingLeft: 10 },
  handoffOptions: { flexDirection: "row", flexWrap: "wrap", gap: 8 },
  jobMilestone: { fontSize: 12 },
  voiceState: { fontSize: 11, fontFamily: "monospace" },
  voiceOnlyWrap: { paddingHorizontal: 14, paddingBottom: 4 },
  jobActions: { flexDirection: "row", flexWrap: "wrap", gap: 8, marginTop: 4 },
  steerRow: { flexDirection: "row", gap: 8, marginTop: 6, alignItems: "center" },
  errorLine: { paddingHorizontal: 14, paddingBottom: 6, fontSize: 12 },
  listContent: { padding: 12, gap: 8, flexGrow: 1 },
  msgCard: { borderRadius: 16, padding: 12, gap: 6 },
  msgRole: { fontSize: 11, textTransform: "uppercase", fontFamily: "monospace" },
  msgText: { fontSize: 16, lineHeight: 24 },
  empty: { padding: 20, textAlign: "center", fontSize: 13 },
  composer: { borderWidth: 1, marginHorizontal: 12, marginVertical: 8, padding: 8, borderRadius: 20 },
  voiceBtn: { minHeight: 44, justifyContent: "center", borderWidth: 1, borderRadius: 14, paddingHorizontal: 10, paddingVertical: 8 },
  ghostBtn: { minHeight: 44, justifyContent: "center", borderWidth: 1, borderRadius: 14, paddingHorizontal: 8, paddingVertical: 8 },
  sendBtn: { minHeight: 44, justifyContent: "center", borderRadius: 14, paddingHorizontal: 12, paddingVertical: 8 },
  input: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 7, fontSize: 13 },
});
