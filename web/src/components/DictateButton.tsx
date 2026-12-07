// Reusable inline voice dictation trigger for coding composers (NewRun, RunView, Gallery).
// Reuses VoiceController (Web Speech API live interim captions + MediaRecorder -> /api/computer/voice/transcribe).

import { useEffect, useRef, useState, type RefObject } from "react";
import { Loader2, Mic, MicOff } from "lucide-react";
import { VoiceController, type VoicePhase } from "../voice";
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

  useEffect(() => {
    const vc = new VoiceController({
      onPhase: (next) => {
        setPhase(next);
        if (next === "idle") setInterim("");
      },
      onInterim: (text) => setInterim(text),
      onTranscript: (text) => {
        const clean = text.trim();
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
        aria-label={live ? "Stop voice dictation" : "Dictate prompt with microphone"}
        aria-pressed={live}
        title={live ? "Stop listening & insert transcript" : "Dictate with microphone"}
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
