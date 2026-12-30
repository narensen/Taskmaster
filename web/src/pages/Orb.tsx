import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowUpRight, Mic, MicOff, Send, Square, Volume2, X } from "lucide-react";
import { api, type Bot, type BotCard, type ComputerSession, type ComputerSettings } from "../api";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "../components/BotAvatar";
import type { BotModel3D, BotMood } from "../components/BotScene3D";
import { BotCardView, isConversationCard } from "../components/BotCard";
import { isOrbWindow, openMainRoute, windowControls } from "../desktop";
import { navigate } from "../router";
import { Problem } from "../ui";
import { VoiceController, type VoicePhase } from "../voice";
import { classifySpokenTurn, formatVoiceStateLine } from "../voiceRouting";
import { applyComputerStreamEvent, subscribeComputerStream } from "../computerStream";
import "./Orb.css";

const WAVE_BARS = [0.34, 0.55, 0.82, 0.64, 0.96, 0.72, 1.0, 0.86, 0.94, 0.68, 0.88, 0.58, 0.76, 0.48, 0.62, 0.36];

/** Floating monochrome voice companion route (`/orb`). */
export function OrbCompanion() {
  const [bot, setBot] = useState<Bot | null>(null);
  const [settings, setSettings] = useState<ComputerSettings | null>(null);
  const [loadError, setLoadError] = useState("");
  const [sendError, setSendError] = useState("");
  const [voiceError, setVoiceError] = useState("");
  const [session, setSession] = useState<ComputerSession | null>(null);
  const [cardError, setCardError] = useState("");
  const [cardBusy, setCardBusy] = useState(false);
  const [openCards, setOpenCards] = useState<BotCard[]>([]);
  const [draft, setDraft] = useState("");
  const [interim, setInterim] = useState("");
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [handsFree, setHandsFree] = useState(true);
  const [voiceCloudFallback, setVoiceCloudFallback] = useState(false);
  const voiceRef = useRef<VoiceController | null>(null);
  const outerRingRef = useRef<HTMLSpanElement | null>(null);
  const innerRingRef = useRef<HTMLSpanElement | null>(null);
  const micBtnRef = useRef<HTMLButtonElement | null>(null);
  const waveBarRefs = useRef<(HTMLSpanElement | null)[]>([]);
  const lastSpokenId = useRef<string | null>(null);
  const pendingCancelRef = useRef(false);
  const lastReadbackAtRef = useRef<number | null>(null);
  const lastDraftEditedRef = useRef(false);
  const botRef = useRef<Bot | null>(null);
  const settingsRef = useRef<ComputerSettings | null>(null);
  const sessionRef = useRef<ComputerSession | null>(null);
  const voicePhaseRef = useRef<VoicePhase>("idle");
  const openCardsRef = useRef<BotCard[]>([]);
  const handsFreeRef = useRef(true);
  const prevVoicePhaseRef = useRef<VoicePhase>("idle");
  const spaceHoldActiveRef = useRef(false);

  botRef.current = bot;
  settingsRef.current = settings;
  sessionRef.current = session;
  voicePhaseRef.current = voicePhase;
  openCardsRef.current = openCards;
  handsFreeRef.current = handsFree;

  const loadInitial = useCallback(async () => {
    setLoadError("");
    try {
      const [res, compSettings] = await Promise.all([
        api.bots(),
        api.computerSettings().catch(() => null),
      ]);
      if (compSettings) setSettings(compSettings);
      const sp = new URLSearchParams(window.location.search).get("bot");
      const picked =
        res.bots.find((b) => b.id === (sp || res.default_bot_id)) ??
        res.bots.find((b) => b.model_3d === "orb") ??
        res.bots[0] ??
        null;
      setBot(picked);
      if (picked) {
        void api.botCards(picked.id).then(
          (r) => setOpenCards(r.cards.filter(isConversationCard).slice(0, 3)),
          () => {},
        );
      }
    } catch {
      setLoadError("Couldn’t connect to Taskmaster.");
    }
  }, []);

  const quitVoiceMode = useCallback(() => {
    setHandsFree(false);
    voiceRef.current?.stopSpeaking();
    void voiceRef.current?.abortListening();
    if (isOrbWindow()) {
      windowControls.close();
    } else {
      const b = botRef.current;
      navigate(b ? `/bots?bot=${encodeURIComponent(b.id)}` : "/bots");
    }
  }, []);

  useEffect(() => {
    void loadInitial();
  }, [loadInitial]);

  useEffect(() => {
    let lastEscAt = 0;
    const isEditable = (el: EventTarget | null) =>
      el instanceof HTMLElement &&
      (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable);
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        const now = Date.now();
        const isDoubleEsc = now - lastEscAt <= 450;
        lastEscAt = isDoubleEsc ? 0 : now;
        if (isDoubleEsc && sessionRef.current?.status === "running") {
          void api.cancelComputerSession(sessionRef.current.id).catch(() => {});
        }
        quitVoiceMode();
        return;
      }
      // Hold Space to speak long prompts without silence auto-cutoff.
      if (e.code === "Space" && !e.repeat && !isEditable(e.target)) {
        e.preventDefault();
        spaceHoldActiveRef.current = true;
        setVoiceError("");
        void voiceRef.current?.startListening({ autoVad: false, autoStopOnSilence: false });
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.code === "Space" && spaceHoldActiveRef.current) {
        e.preventDefault();
        spaceHoldActiveRef.current = false;
        if (voicePhaseRef.current === "listening") {
          void voiceRef.current?.stopListening();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [quitVoiceMode]);

  async function updateCard(botId: string, submit: () => Promise<unknown>) {
    setCardBusy(true);
    setCardError("");
    try {
      await submit();
      const res = await api.botCards(botId, "open");
      setOpenCards(res.cards.filter(isConversationCard).slice(0, 3));
      return true;
    } catch {
      setCardError("Couldn’t confirm the change. Check your Inbox before trying again.");
      return false;
    } finally {
      setCardBusy(false);
    }
  }

  const speakShort = (text: string) => {
    const b = botRef.current;
    void voiceRef.current?.speak(text, { voice: b?.voice, botId: b?.id });
  };

  const sendMessage = async (text: string, fromVoice = false, viaPushToTalk = true) => {
    const clean = text.trim();
    if (!clean) return;
    setSendError("");
    setInterim("");
    const curSession = sessionRef.current;
    const curBot = botRef.current;
    const curSettings = settingsRef.current;
    try {
      const openDraft = openCardsRef.current.find((c) => c.kind === "draft" && c.status === "open") ?? null;
      const route = classifySpokenTurn({
        text: clean,
        is_speaking: voicePhaseRef.current === "speaking",
        job_status: curSession?.status ?? "",
        secret_handoff: curSession?.status === "needs_human" && curSession?.handoff?.category === "secret",
        pending_cancel_confirm: pendingCancelRef.current,
        voice_send_enabled: Boolean(curSettings?.voice_send_enabled),
        has_open_draft: Boolean(openDraft),
        multi_recipient_or_money: Boolean(openDraft?.payload?.multi_recipient_or_money),
        draft_changed_since_readback: lastDraftEditedRef.current,
        ms_since_readback:
          lastReadbackAtRef.current != null ? Date.now() - lastReadbackAtRef.current : null,
        via_push_to_talk: fromVoice ? viaPushToTalk : true,
        wake_word: fromVoice ? curSettings?.voice_wake_word : undefined,
      });
      pendingCancelRef.current = route.action === "confirm_cancel";

      if (route.action === "wake_ignored") {
        return;
      }
      if (route.action === "wake_ack") {
        speakShort(route.spoken_prompt || "Yes?");
        return;
      }
      if (route.action === "barge_in_only") {
        voiceRef.current?.stopSpeaking();
        return;
      }
      if (route.action === "block_secret" || route.action === "tap_required_to_send" || route.action === "confirm_cancel") {
        if (route.spoken_prompt) speakShort(route.spoken_prompt);
        return;
      }
      if (route.action === "send_draft_now" && openDraft && curBot) {
        await updateCard(curBot.id, () =>
          api.sendBotDraftCard(curBot.id, openDraft.id, {
            reviewed_payload: openDraft.payload,
            via: "voice",
            transcript: clean,
            via_push_to_talk: viaPushToTalk,
            ms_since_readback:
              lastReadbackAtRef.current != null ? Date.now() - lastReadbackAtRef.current : undefined,
            draft_changed_since_readback: lastDraftEditedRef.current,
          }),
        );
        speakShort(route.spoken_prompt || "Sent.");
        return;
      }
      if (route.action === "draft_action" && openDraft && curBot) {
        const low = clean.toLowerCase();
        if (low.includes("read")) {
          lastReadbackAtRef.current = Date.now();
          lastDraftEditedRef.current = false;
          speakShort(String(openDraft.payload?.preview ?? openDraft.prompt));
        } else if (low.includes("discard")) {
          await updateCard(curBot.id, () =>
            api.answerBotCard(curBot.id, openDraft.id, { action: "discard", via: "voice" }),
          );
          speakShort("Draft discarded.");
        } else {
          await updateCard(curBot.id, () =>
            api.answerBotCard(curBot.id, openDraft.id, { action: "edit", text: route.payload, via: "voice" }),
          );
          lastDraftEditedRef.current = true;
          speakShort("Updated the draft.");
        }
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
      if (!fromVoice) setDraft("");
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
      setSendError("Couldn’t send that message. Check the connection and try again.");
    }
  };

  useEffect(() => {
    const vc = new VoiceController({
      onPhase: (next) => {
        const prev = prevVoicePhaseRef.current;
        prevVoicePhaseRef.current = next;
        setVoicePhase(next);
        if (next === "listening" || next === "speaking") {
          setVoiceError("");
        }
        // Auto-resume hands-free listening cleanly after Taskmaster finishes speaking.
        if (next === "idle" && prev === "speaking" && handsFreeRef.current && !spaceHoldActiveRef.current) {
          window.setTimeout(() => {
            if (handsFreeRef.current && voicePhaseRef.current === "idle" && !spaceHoldActiveRef.current) {
              void voiceRef.current?.startListening({ autoVad: true });
            }
          }, 360);
        }
      },
      onLevel: (lvl) => {
        const active = voicePhaseRef.current === "listening" || voicePhaseRef.current === "speaking";
        if (outerRingRef.current) outerRingRef.current.style.transform = `scale(${(1 + lvl * 0.22).toFixed(4)})`;
        if (innerRingRef.current) innerRingRef.current.style.transform = `scale(${(1 + lvl * 0.12).toFixed(4)})`;
        if (micBtnRef.current) micBtnRef.current.style.transform = `scale(${(1 + lvl * 0.06).toFixed(4)})`;
        const bars = waveBarRefs.current;
        for (let i = 0; i < WAVE_BARS.length; i++) {
          const bar = bars[i];
          if (!bar) continue;
          const weight = WAVE_BARS[i]!;
          const amp = active
            ? Math.max(0.18, Math.min(1, 0.16 + lvl * 1.15 * weight))
            : 0.14 + weight * 0.08;
          bar.style.transform = `scaleY(${amp.toFixed(3)})`;
        }
      },
      onInterim: setInterim,
      onFallbackChange: setVoiceCloudFallback,
      onTranscript: (text, meta) => {
        setVoiceError("");
        if (meta?.cloudFallback) setVoiceCloudFallback(true);
        void sendMessage(text, true, meta?.viaPushToTalk ?? true);
      },
      onError: (msg) => {
        setVoiceError(msg);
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
        if (effCard && isConversationCard(effCard)) {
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
              (r) => setOpenCards(r.cards.filter(isConversationCard).slice(0, 3)),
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

  const statusText =
    voicePhase === "speaking"
      ? "Speaking"
      : voicePhase === "listening"
        ? handsFree ? "Listening hands-free" : "Listening"
        : voicePhase === "processing" || session?.status === "running"
          ? "Working"
          : session?.status === "needs_human"
            ? "Waiting on you"
            : session?.status === "failed"
              ? "Check error"
              : session?.status === "done"
                ? "Done"
                : "Ready";

  const wakeWord = settings?.voice_wake_word?.trim() ?? "";

  const toggleMic = () => {
    const vc = voiceRef.current;
    if (!vc) return;
    setVoiceError("");
    if (voicePhase === "speaking") {
      vc.stopSpeaking();
      void vc.startListening({ autoVad: handsFree });
    } else if (voicePhase === "listening") {
      setHandsFree(false);
      void vc.stopListening();
    } else {
      void vc.startListening({ autoVad: handsFree });
    }
  };

  const toggleHandsFree = () => {
    const vc = voiceRef.current;
    if (!vc) return;
    setVoiceError("");
    const next = !handsFree;
    setHandsFree(next);
    if (next && voicePhase === "idle") {
      void vc.startListening({ autoVad: true });
    } else if (!next && voicePhase === "listening") {
      void vc.abortListening();
    }
  };

  const replyPreview =
    session?.final_reply || session?.stream_text || session?.ack_line || (session?.status === "running" ? "Working…" : "");
  const voiceStateLine =
    formatVoiceStateLine(voicePhase, voiceCloudFallback) ||
    (wakeWord
      ? `Voice: ready · Say “${wakeWord}” or hold Space`
      : "Voice: ready · Tap mic or hold Space to speak");
  const isPa = !bot || bot.id === "taskmaster-pa";
  const orbModel3d = (bot?.model_3d || (isPa ? "chad" : "lumi")) as BotModel3D;
  const orbColors = {
    ...(bot?.colors ?? DEFAULT_MODEL_COLORS[orbModel3d] ?? DEFAULT_MODEL_COLORS.chad),
    bg: "transparent",
  };
  const orbMood: BotMood =
    voicePhase === "speaking"
      ? "speaking"
      : voicePhase === "listening"
        ? "listening"
        : voicePhase === "processing" || session?.status === "running"
          ? "thinking"
          : session?.status === "needs_human"
            ? "listening"
            : session?.status === "failed"
              ? "error"
              : session?.status === "done"
                ? "done"
                : "idle";
  const waveActive = voicePhase === "listening" || voicePhase === "speaking";

  useEffect(() => {
    if (waveActive) return;
    if (outerRingRef.current) outerRingRef.current.style.transform = "scale(1)";
    if (innerRingRef.current) innerRingRef.current.style.transform = "scale(1)";
    if (micBtnRef.current) micBtnRef.current.style.transform = "scale(1)";
    const bars = waveBarRefs.current;
    for (let i = 0; i < WAVE_BARS.length; i++) {
      const bar = bars[i];
      if (bar) bar.style.transform = `scaleY(${(0.14 + WAVE_BARS[i]! * 0.08).toFixed(3)})`;
    }
  }, [waveActive]);

  return (
    <div className="orb-companion" data-testid="orb-companion" data-phase={voicePhase}>
      <header className="orb-companion-top" data-tauri-drag-region>
        <div className="orb-companion-identity">
          <span className="orb-companion-title clip">{bot?.name || "Taskmaster"}</span>
          <span className="orb-companion-status" data-testid="orb-status">{statusText}</span>
        </div>
        <div className="orb-companion-actions">
          <button
            type="button"
            className="orb-companion-handsfree"
            aria-pressed={handsFree}
            onClick={toggleHandsFree}
            data-testid="orb-handsfree-btn"
          >
            {handsFree ? "Hands-free on" : "Hands-free"}
          </button>
          <button
            type="button"
            className="orb-mini-btn"
            onClick={() =>
              void openMainRoute(bot ? `/bots?bot=${encodeURIComponent(bot.id)}` : "/bots?bot=taskmaster-pa")
            }
            title="Open full workspace"
            aria-label="Open full workspace"
          >
            <ArrowUpRight size={15} aria-hidden />
          </button>
          <button
            type="button"
            className="orb-mini-btn"
            onClick={quitVoiceMode}
            title="Quit voice mode (Esc)"
            aria-label="Quit voice mode"
          >
            <X size={15} aria-hidden />
          </button>
        </div>
      </header>

      <Problem error={loadError} onRetry={() => void loadInitial()} />
      <Problem error={sendError} />
      <Problem error={voiceError} onRetry={toggleMic} />

      <main className="orb-companion-stage">
        <div className={`orb-presence-wrap is-${orbMood}`} data-bot-hover-box>
          <span
            ref={outerRingRef}
            className="orb-acoustic-ring orb-ring-outer"
            aria-hidden
            style={{ transform: "scale(1)" }}
          />
          <span
            ref={innerRingRef}
            className="orb-acoustic-ring orb-ring-inner"
            aria-hidden
            style={{ transform: "scale(1)" }}
          />
          <div className="orb-avatar-pedestal">
            <BotAvatar
              avatar={bot?.avatar}
              model3d={orbModel3d}
              colors={orbColors}
              name={bot?.name || "Taskmaster"}
              size={132}
              isMainPa={isPa}
              interactive
              mood={orbMood}
            />
          </div>
        </div>

        <div className={`orb-waveform ${waveActive ? "is-active" : ""}`} aria-hidden>
          {WAVE_BARS.map((weight, idx) => (
            <span
              key={idx}
              ref={(el) => { waveBarRefs.current[idx] = el; }}
              className="orb-wave-bar"
              style={{ transform: `scaleY(${(0.14 + weight * 0.08).toFixed(3)})` }}
            />
          ))}
        </div>

        <div className="orb-stage-controls">
          <button
            ref={micBtnRef}
            type="button"
            className={`orb-glyph-btn ${voicePhase === "listening" ? "is-live" : ""}`}
            style={{ transform: "scale(1)" }}
            onClick={toggleMic}
            aria-label={voicePhase === "speaking" ? "Interrupt speech" : voicePhase === "listening" ? "Stop listening" : "Start speaking"}
            data-testid="orb-stage-mic"
          >
            {voicePhase === "speaking" ? (
              <Volume2 size={20} strokeWidth={1.7} aria-hidden />
            ) : voicePhase === "listening" ? (
              <MicOff size={20} strokeWidth={1.7} aria-hidden />
            ) : (
              <Mic size={20} strokeWidth={1.7} aria-hidden />
            )}
          </button>
          <button
            type="button"
            className="orb-quit-link"
            onClick={quitVoiceMode}
            data-testid="orb-quit-voice"
          >
            Quit voice
          </button>
        </div>

        <p className="orb-companion-voice-line" role="status" data-testid="orb-voice-state">
          {voiceStateLine}
        </p>

        {(interim || replyPreview) && (
          <p className="orb-companion-caption">
            {interim || replyPreview}
          </p>
        )}

        {session?.status === "needs_human" && (
          <button
            type="button"
            className="ghost small"
            onClick={() =>
              void openMainRoute(bot ? `/bots?bot=${encodeURIComponent(bot.id)}` : "/bots?bot=taskmaster-pa")
            }
          >
            Waiting on you — open workspace
          </button>
        )}
      </main>

      {openCards.length > 0 && bot && (
        <div className="orb-companion-card">
          {cardError && <p role="alert">{cardError}</p>}
          <BotCardView
            key={openCards[0]!.id}
            card={openCards[0]!}
            busy={cardBusy}
            onAnswer={(card, body) => updateCard(bot.id, () => api.answerBotCard(bot.id, card.id, body))}
            onSendDraft={(card) =>
              updateCard(bot.id, () =>
                api.sendBotDraftCard(bot.id, card.id, { via: "tap", reviewed_payload: card.payload }),
              )
            }
          />
        </div>
      )}

      <form
        className="orb-companion-bar"
        onSubmit={(e) => {
          e.preventDefault();
          void sendMessage(draft, false, true);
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
            <Square size={14} aria-hidden />
          ) : voicePhase === "listening" ? (
            <MicOff size={15} aria-hidden />
          ) : (
            <Mic size={15} aria-hidden />
          )}
        </button>
        <input
          type="text"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder="Ask anything…"
          aria-label="Quick message"
        />
        <button
          type="submit"
          className="orb-mic-btn"
          disabled={!draft.trim()}
          aria-label="Send message"
        >
          <Send size={14} aria-hidden />
        </button>
      </form>
    </div>
  );
}
