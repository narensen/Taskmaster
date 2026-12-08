// Reads a reply aloud: the daemon's TTS (OpenAI, then espeak-ng) with the browser's speech
// as the fallback, through the same VoiceController the assistant uses.

import { useEffect, useRef, useState } from "react";
import { Square, Volume2 } from "lucide-react";
import { VoiceController, type VoicePhase } from "../voice";

export function ReadAloudButton({ text }: { text: string }) {
  const [phase, setPhase] = useState<VoicePhase>("idle");
  const ctl = useRef<VoiceController | null>(null);

  useEffect(
    () => () => {
      ctl.current?.dispose();
      ctl.current = null;
    },
    [],
  );

  const speaking = phase === "speaking";
  const toggle = () => {
    if (speaking) {
      ctl.current?.stopSpeaking();
      return;
    }
    ctl.current ??= new VoiceController({ onPhase: setPhase });
    void ctl.current.speak(text);
  };

  return (
    <button
      type="button"
      className="ghost small read-aloud"
      aria-label={speaking ? "Stop reading aloud" : "Read this reply aloud"}
      aria-pressed={speaking}
      data-testid="read-aloud"
      onClick={toggle}
    >
      {speaking ? <Square size={12} aria-hidden /> : <Volume2 size={12} aria-hidden />}
      {speaking ? "Stop" : "Read aloud"}
    </button>
  );
}
