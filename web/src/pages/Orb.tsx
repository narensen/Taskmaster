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
  const [openCards, setOpenCards] = useState<BotCard[]>([]);
  const [draft, setDraft] = useState("");
  const [interim, setInterim] = useState("");
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [voiceCloudFallback, setVoiceCloudFallback] = useState(false);
  const [audioLevel, setAudioLevel] = useState(0);
  const voiceRef = useRef<VoiceController | null>(null);
  const lastSpokenId = useRef<string | null>(null);
  const pendingCancelRef = useRef(false);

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
        void api.botCards(picked.id, "open").then((r) => setOpenCards(r.cards), () => {});
      }
    }, () => {});
  }, []);

  const speakShort = (text: string) => {
    void voiceRef.current?.speak(text, { voice: bot?.voice, botId: bot?.id });
  };

  const sendMessage = async (text: string, fromVoice = false) => {
    const clean = text.trim();
    if (!clean) return;
    setDraft("");
    setInterim("");
    try {
      const openDraft = openCards.find((c) => c.kind === "draft" && c.status === "open") ?? null;
      const route = classifySpokenTurn({
        text: clean,
        is_speaking: voicePhase === "speaking",
        job_status: session?.status ?? "",
        secret_handoff: session?.status === "needs_human" && session?.handoff?.category === "secret",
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
      if (route.action === "cancel_confirmed" && session?.id) {
        await api.cancelComputerSession(session.id);
        speakShort(route.spoken_prompt || "Stopped the job.");
        return;
      }
      if (route.action === "steer" && session?.id) {
        await api.steerComputerSession(session.id, route.payload);
        if (fromVoice) speakShort("Steer sent.");
        return;
      }
      if (route.action === "ask" && session?.id) {
        const res = await api.askComputerSession(session.id, route.payload);
        if (res.session) setSession(res.session);
        if (res.aside?.answer) speakShort(res.aside.answer);
        return;
      }
      if (fromVoice && started.is_inline === false && started.ack_line) {
        speakShort(started.ack_line);
      } else if (fromVoice) {
        speakShort("On it.");
      }
      const started = await api.startComputerSession({
        task: route.payload || clean,
        bot_id: bot?.id || "taskmaster-pa",
        parent_session_id: session?.id,
      });
      setSession(started);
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
  }, [bot?.id, session?.id, session?.status]);

  useEffect(() => {
    if (!session || session.status !== "running") return;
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
        let effCard: BotCard | undefined;
        setSession((prev) => {
          if (!prev) return prev;
          const eff = applyComputerStreamEvent(prev, eventName, data);
          effCard = eff.card;
          return eff.next;
        });
        if (effCard) {
          const c = effCard;
          setOpenCards((prev) => [...prev.filter((x) => x.id !== c.id), c]);
          speakShort(c.prompt);
        }
        if (terminal) {
          void api.getComputerSession(session.id).then((full) => {
            setSession(full);
            speakReply(full);
          });
          if (bot?.id) {
            void api.botCards(bot.id, "open").then((r) => setOpenCards(r.cards), () => {});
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

      {openCards.length > 0 && bot && (
        <div className="orb-companion-card">
          <BotCardView
            card={openCards[0]!}
            onAnswer={async (card, body) => {
              await api.answerBotCard(bot.id, card.id, body);
              const res = await api.botCards(bot.id, "open");
              setOpenCards(res.cards);
            }}
            onSendDraft={async (card) => {
              await api.sendBotDraftCard(bot.id, card.id, { via: "tap" });
              const res = await api.botCards(bot.id, "open");
              setOpenCards(res.cards);
            }}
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
