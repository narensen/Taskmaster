import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, Mic, MicOff, Square, X } from "lucide-react";
import { api, type Bot, type ComputerSession } from "../api";
import { BotAvatar } from "../components/BotAvatar";
import type { BotMood } from "../components/BotScene3D";
import { openMainRoute } from "../desktop";
import { VoiceController, type VoicePhase } from "../voice";
import { applyComputerStreamEvent, subscribeComputerStream } from "../computerStream";

/** Floating transparent always-on-top Dots / Bot companion route (`/orb`). */
export function OrbCompanion() {
  const [bot, setBot] = useState<Bot | null>(null);
  const [session, setSession] = useState<ComputerSession | null>(null);
  const [draft, setDraft] = useState("");
  const [interim, setInterim] = useState("");
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [audioLevel, setAudioLevel] = useState(0);
  const voiceRef = useRef<VoiceController | null>(null);
  const lastSpokenId = useRef<string | null>(null);

  useEffect(() => {
    void api.bots().then((res) => {
      const sp = new URLSearchParams(window.location.search).get("bot");
      const picked =
        res.bots.find((b) => b.id === (sp || res.default_bot_id)) ??
        res.bots.find((b) => b.model_3d === "orb") ??
        res.bots[0] ??
        null;
      setBot(picked);
    }, () => {});
  }, []);

  const sendMessage = async (text: string) => {
    const clean = text.trim();
    if (!clean) return;
    setDraft("");
    setInterim("");
    try {
      const started = await api.startComputerSession({
        task: clean,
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
      onTranscript: (text) => void sendMessage(text),
    });
    voiceRef.current = vc;
    return () => vc.dispose();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bot?.id, session?.id]);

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
        setSession((prev) =>
          prev ? applyComputerStreamEvent(prev, eventName, data).next : prev,
        );
        if (terminal) {
          void api.getComputerSession(session.id).then((full) => {
            setSession(full);
            speakReply(full);
          });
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
    session?.final_reply || session?.stream_text || (session?.status === "running" ? "Thinking…" : "");

  return (
    <div className="orb-companion" data-testid="orb-companion">
      <div className="orb-companion-top" data-tauri-drag-region>
        <span className="small strong clip">{bot?.name || "Taskmaster Orb"}</span>
        <div className="row gap small">
          <button
            type="button"
            className="orb-mini-btn"
            onClick={() => void openMainRoute(`/computer${bot ? `?bot=${encodeURIComponent(bot.id)}` : ""}`)}
            title="Open full workspace"
          >
            <ArrowUpRight size={12} />
          </button>
          <button
            type="button"
            className="orb-mini-btn"
            onClick={() => window.close()}
            title="Close companion"
          >
            <X size={12} />
          </button>
        </div>
      </div>

      <div className="orb-companion-stage">
        <BotAvatar
          avatar={bot?.avatar}
          model3d={bot?.model_3d || "orb"}
          colors={bot?.colors}
          name={bot?.name || "Dots Orb"}
          size={132}
          mood={mood}
          audioLevel={audioLevel}
          isMainPa={bot?.id === "taskmaster-pa"}
        />
      </div>

      {(interim || replyPreview) && (
        <div className="orb-companion-caption small muted clip">
          {interim || replyPreview}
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
