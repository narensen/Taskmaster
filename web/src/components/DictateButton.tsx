// Reusable inline voice dictation trigger for coding composers (Home, RunView).
// Reuses VoiceController (Web Speech API live interim captions + MediaRecorder -> /api/computer/voice/transcribe)
// and respects the configured optional wake word from Computer settings.

import { useEffect, useRef, useState, type RefObject } from "react";
import { useQuery } from "@tanstack/react-query";
import { Loader2, Mic, MicOff } from "lucide-react";
import { api } from "../api";
import { VoiceController, type VoicePhase } from "../voice";
import { matchWakeWord } from "../voiceRouting";
import type { ComposerHandle } from "../composer";
import { toast } from "../overlay";

export function DictateButton({
  composer,
  testId = "composer-dictate-btn",
}: {
  composer: RefObject<ComposerHandle | null>;
  testId?: string;
}) {
  const [phase, setPhase] = useState<VoicePhase>("idle");
  const [interim, setInterim] = useState("");
  const controllerRef = useRef<VoiceController | null>(null);
  const compSettings = useQuery({
    queryKey: ["computer-settings-wake"],
    queryFn: () => api.computerSettings().catch(() => null),
    staleTime: 60_000,
    retry: false,
  });
  const wakeWord = compSettings.data?.voice_wake_word?.trim() ?? "";
  const wakeRef = useRef(wakeWord);
  wakeRef.current = wakeWord;

  useEffect(() => {
    const vc = new VoiceController({
      onPhase: (next) => {
        setPhase(next);
        if (next === "idle") setInterim("");
      },
      onInterim: (text) => setInterim(text),
      onTranscript: (text, meta) => {
        let clean = text.trim();
        const wake = wakeRef.current;
        if (wake && clean) {
          const stripped = matchWakeWord(clean, wake);
          if (!meta?.viaPushToTalk && stripped === null) {
            setInterim("");
            return;
          }
          if (stripped !== null) clean = stripped;
        }
        if (clean) {
          composer.current?.insertText(clean);
        }
        setInterim("");
      },
      onError: (msg) => {
        setInterim("");
        toast("Voice dictation", msg, 3000);
      },
    });
    controllerRef.current = vc;
    return () => {
      vc.dispose();
      controllerRef.current = null;
    };
  }, [composer]);

  const toggle = async () => {
    const vc = controllerRef.current;
    if (!vc) return;
    if (phase === "listening") {
      await vc.stopListening();
    } else if (phase === "idle") {
      await vc.startListening({ autoVad: false });
    }
  };

  const live = phase === "listening";
  const processing = phase === "processing";

  return (
    <span className="composer-dictate-wrap">
      {interim ? (
        <span className="composer-dictate-interim" title={interim}>
          {interim}
        </span>
      ) : null}
      <button
        type="button"
        className={`comp-icon-btn ${live ? "is-live" : ""}`}
        data-testid={testId}
        data-wake-word={wakeWord || undefined}
        aria-label={live ? "Stop voice dictation" : wakeWord ? `Dictate prompt (wake word: ${wakeWord})` : "Dictate prompt with microphone"}
        aria-pressed={live}
        title={live ? "Stop listening & insert transcript" : wakeWord ? `Dictate (wake word: “${wakeWord}”)` : "Dictate with microphone"}
        disabled={processing}
        onClick={() => void toggle()}
      >
        {processing ? (
          <Loader2 size={13} className="spin" aria-hidden />
        ) : live ? (
          <MicOff size={13} aria-hidden />
        ) : (
          <Mic size={13} aria-hidden />
        )}
      </button>
    </span>
  );
}
