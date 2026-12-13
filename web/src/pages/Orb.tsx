import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, Mic, MicOff, Square, X } from "lucide-react";
import { api, type Bot, type BotCard, type ComputerSession } from "../api";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "../components/BotAvatar";
import type { BotModel3D, BotMood } from "../components/BotScene3D";
import { BotCardView } from "../components/BotCard";
import { openMainRoute } from "../desktop";
import { VoiceController, type VoicePhase } from "../voice";
import { classifySpokenTurn, formatVoiceStateLine } from "../voiceRouting";
import { applyComputerStreamEvent, subscribeComputerStream } from "../computerStream";

/** Floating transparent always-on-top Dots / Bot companion route (`/orb`). */
export function OrbCompanion() {
  const [bot, setBot] = useState<Bot | null>(null);
  const [session, setSession] = useState<ComputerSession | null>(null);
  const [cardError, setCardError] = useState("");
  const [cardBusy, setCardBusy] = useState(false);
  const [openCards, setOpenCards] = useState<BotCard[]>([]);
  const [draft, setDraft] = useState("");
  const [interim, setInterim] = useState("");
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [voiceCloudFallback, setVoiceCloudFallback] = useState(false);
  const [audioLevel, setAudioLevel] = useState(0);
  const voiceRef = useRef<VoiceController | null>(null);
  const lastSpokenId = useRef<string | null>(null);
  const pendingCancelRef = useRef(false);
  const botRef = useRef<Bot | null>(null);
  const sessionRef = useRef<ComputerSession | null>(null);
  const voicePhaseRef = useRef<VoicePhase>("idle");
  async function updateCard(botId: string, submit: () => Promise<unknown>) {
    setCardBusy(true);
    setCardError("");
    try {
      await submit();
      const res = await api.botCards(botId, "open");
      setOpenCards(res.cards);
      return true;
    } catch {
      setCardError("Couldn’t confirm the change. Check your Inbox before trying again.");
      return false;
    } finally {
      setCardBusy(false);
    }
  }
  const openCardsRef = useRef<BotCard[]>([]);
  botRef.current = bot;
  sessionRef.current = session;
  voicePhaseRef.current = voicePhase;
  openCardsRef.current = openCards;

  useEffect(() => {
    void api.bots().then((res) => {
      const sp = new URLSearchParams(window.location.search).get("bot");
      const picked =
        res.bots.find((b) => b.id === (sp || res.default_bot_id)) ??
        res.bots.find((b) => b.model_3d === "orb") ??
        res.bots[0] ??
        null;
      setBot(picked);
      if (picked) {
        void api.botCards(picked.id).then(
          (r) => setOpenCards(r.cards.filter((c) => c.status === "open" || c.kind === "result" || c.kind === "team").slice(0, 3)),
          () => {},
        );
      }
    }, () => {});
  }, []);

  const speakShort = (text: string) => {
    const b = botRef.current;
    void voiceRef.current?.speak(text, { voice: b?.voice, botId: b?.id });
  };

  const sendMessage = async (text: string, fromVoice = false) => {
    const clean = text.trim();
    if (!clean) return;
    setDraft("");
    setInterim("");
    const curSession = sessionRef.current;
    const curBot = botRef.current;
    try {
      const openDraft = openCardsRef.current.find((c) => c.kind === "draft" && c.status === "open") ?? null;
      const route = classifySpokenTurn({
        text: clean,
        is_speaking: voicePhaseRef.current === "speaking",
        job_status: curSession?.status ?? "",
        secret_handoff: curSession?.status === "needs_human" && curSession?.handoff?.category === "secret",
        pending_cancel_confirm: pendingCancelRef.current,
        has_open_draft: Boolean(openDraft),
        multi_recipient_or_money: Boolean(openDraft?.payload?.multi_recipient_or_money),
        via_push_to_talk: fromVoice,
      });
      pendingCancelRef.current = route.action === "confirm_cancel";

      if (route.action === "barge_in_only") {
        voiceRef.current?.stopSpeaking();
        return;
      }
      if (route.action === "block_secret" || route.action === "tap_required_to_send" || route.action === "confirm_cancel") {
        if (route.spoken_prompt) speakShort(route.spoken_prompt);
        return;
      }
      if (route.action === "cancel_confirmed" && curSession?.id) {
        await api.cancelComputerSession(curSession.id);
        speakShort(route.spoken_prompt || "Stopped the job.");
        return;
      }
      if (route.action === "steer" && curSession?.id) {
        await api.steerComputerSession(curSession.id, route.payload);
        if (fromVoice) speakShort("Steer sent.");
        return;
      }
      if (route.action === "ask" && curSession?.id) {
        const res = await api.askComputerSession(curSession.id, route.payload);
        if (res.session) setSession(res.session);
        if (res.aside?.answer) speakShort(res.aside.answer);
        return;
      }
      const started = await api.startComputerSession({
        task: route.payload || clean,
        bot_id: curBot?.id || "taskmaster-pa",
        parent_session_id: curSession?.id,
      });
      setSession(started);
      if (fromVoice && started.is_inline === false && started.ack_line) {
        speakShort(started.ack_line);
      } else if (fromVoice && started.is_inline === false) {
        speakShort("On it.");
      }
    } catch {
      // Ignore transient error in mini overlay
    }
  };

  useEffect(() => {
    const vc = new VoiceController({
      onPhase: setVoicePhase,
      onLevel: setAudioLevel,
      onInterim: setInterim,
      onFallbackChange: setVoiceCloudFallback,
      onTranscript: (text, meta) => {
        if (meta?.cloudFallback) setVoiceCloudFallback(true);
        void sendMessage(text, true);
      },
    });
    voiceRef.current = vc;
    return () => vc.dispose();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!session || (session.status !== "running" && session.status !== "needs_human")) return;
    const speakReply = (full: ComputerSession) => {
      if (full.final_reply && lastSpokenId.current !== full.id) {
        lastSpokenId.current = full.id;
        void voiceRef.current?.speak(full.final_reply, {
          voice: bot?.voice,
          botId: bot?.id,
        });
      }
    };
    let closeStream: (() => void) | null = null;
    closeStream = subscribeComputerStream(session.id, {
      onSnapshot: (snap) => {
        setSession(snap);
        if (snap.status !== "running" && snap.status !== "needs_human") {
          speakReply(snap);
          closeStream?.();
        }
      },
      onEvent: (eventName, data) => {
        const evKind = String(data.kind ?? data.type ?? eventName);
        const terminal = evKind === "done";
        const effCard = evKind === "card" ? (data.card as BotCard | undefined) : undefined;
        setSession((prev) =>
          prev ? applyComputerStreamEvent(prev, eventName, data).next : prev,
        );
        if (effCard) {
          setOpenCards((prev) => [...prev.filter((x) => x.id !== effCard.id), effCard]);
          speakShort(effCard.prompt);
        }
        if (terminal) {
          void api.getComputerSession(session.id).then((full) => {
            setSession(full);
            speakReply(full);
          });
          if (bot?.id) {
            void api.botCards(bot.id).then(
              (r) => setOpenCards(r.cards.filter((c) => c.status === "open" || c.kind === "result" || c.kind === "team").slice(0, 3)),
              () => {},
            );
          }
          closeStream?.();
        }
      },
      onError: () => closeStream?.(),
    });
    return () => closeStream?.();
  }, [session?.id, session?.status, bot?.voice, bot?.id]);

  const mood: BotMood =
    voicePhase === "speaking"
      ? "speaking"
      : voicePhase === "listening"
        ? "listening"
        : voicePhase === "processing" || session?.status === "running"
          ? "thinking"
          : session?.status === "failed"
            ? "error"
            : session?.status === "done"
              ? "done"
              : "idle";

  const moodLabel =
    mood === "speaking"
      ? "Speaking"
      : mood === "listening"
        ? "Listening"
        : mood === "thinking"
          ? "Thinking"
          : mood === "error"
            ? "Check error"
            : mood === "done"
              ? "Done"
              : "";

  const resolvedModel = (bot?.model_3d || "orb") as BotModel3D;
  const activeColors = {
    ...(bot?.colors ?? DEFAULT_MODEL_COLORS[resolvedModel] ?? DEFAULT_MODEL_COLORS.orb),
    bg: "transparent",
  };

  const toggleMic = () => {
    const vc = voiceRef.current;
    if (!vc) return;
    if (voicePhase === "speaking") {
      vc.stopSpeaking();
      void vc.startListening({ autoVad: true });
    } else if (voicePhase === "listening") {
      void vc.stopListening();
    } else {
      void vc.startListening({ autoVad: true });
    }
  };

  const replyPreview =
    session?.final_reply || session?.stream_text || session?.ack_line || (session?.status === "running" ? "Thinking…" : "");

  return (
    <div
      className={`orb-companion mood-${mood}`}
      data-testid="orb-companion"
      style={{ "--bot-glow": activeColors.primary } as React.CSSProperties}
    >
      <div className="orb-companion-top" data-tauri-drag-region>
        <div className="row gap small" style={{ minWidth: 0 }}>
          <span className={`studio-hero-dot mood-${mood}`} aria-hidden />
          <span className="small strong clip">{bot?.name || "Taskmaster Orb"}</span>
        </div>
        <div className="row gap small">
          {moodLabel && <span className="orb-mood-pill">{moodLabel}</span>}
          <button
            type="button"
            className="orb-mini-btn"
            onClick={() =>
              void openMainRoute(bot ? `/bots?bot=${encodeURIComponent(bot.id)}` : "/bots?bot=taskmaster-pa")
            }
            title="Open full workspace"
            aria-label="Open full workspace"
          >
            <ArrowUpRight size={12} />
          </button>
          <button
            type="button"
            className="orb-mini-btn"
            onClick={() => window.close()}
            title="Close companion"
            aria-label="Close companion"
          >
            <X size={12} />
          </button>
        </div>
      </div>

      <div className="orb-companion-stage">
        <div
          className="orb-companion-aura"
          style={{ transform: `scale(${1 + audioLevel * 0.08})` }}
        >
          <BotAvatar
            avatar={bot?.avatar}
            model3d={resolvedModel}
            colors={activeColors}
            name={bot?.name || "Dots Orb"}
            size={132}
            mood={mood}
            audioLevel={audioLevel}
            isMainPa={bot?.id === "taskmaster-pa"}
          />
        </div>
      </div>

      {(interim || replyPreview || formatVoiceStateLine(voicePhase, voiceCloudFallback)) && (
        <div className="orb-companion-caption small muted clip">
          {interim || replyPreview || formatVoiceStateLine(voicePhase, voiceCloudFallback)}
        </div>
      )}

      {session?.status === "needs_human" && (
        <div className="orb-companion-caption small">
          <button
            type="button"
            className="ghost small"
            onClick={() =>
              void openMainRoute(bot ? `/bots?bot=${encodeURIComponent(bot.id)}` : "/bots?bot=taskmaster-pa")
            }
          >
            Needs your input — open workspace
          </button>
        </div>
      )}

      {openCards.length > 0 && bot && (
        <div className="orb-companion-card">
          {cardError && <p role="alert">{cardError}</p>}
          <BotCardView
            key={openCards[0]!.id}
            card={openCards[0]!}
            busy={cardBusy}
            onAnswer={(card, body) => updateCard(bot.id, () => api.answerBotCard(bot.id, card.id, body))}
            onSendDraft={card => updateCard(bot.id, () =>
              api.sendBotDraftCard(bot.id, card.id, { via: "tap", reviewed_payload: card.payload }))}
            onOpenPage={(pageId) =>
              void openMainRoute(`/bots?bot=${encodeURIComponent(bot.id)}&page=${encodeURIComponent(pageId)}`)
            }
          />
        </div>
      )}

      <form
        className="orb-companion-bar"
        onSubmit={(e) => {
          e.preventDefault();
          void sendMessage(draft);
        }}
      >
        <button
          type="button"
          className={`orb-mic-btn ${voicePhase === "listening" ? "is-live" : ""}`}
          onClick={toggleMic}
          title={voicePhase === "listening" ? "Finish speaking" : "Talk to bot"}
          aria-label="Toggle voice mic"
        >
          {voicePhase === "speaking" ? (
            <Square size={12} />
          ) : voicePhase === "listening" ? (
            <MicOff size={13} />
          ) : (
            <Mic size={13} />
          )}
        </button>
        <input
          type="text"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder="Ask anything…"
          aria-label="Quick message"
        />
      </form>
    </div>
  );
}
