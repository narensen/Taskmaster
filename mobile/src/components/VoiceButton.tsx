import React, { useEffect, useMemo, useRef, useState } from "react";
import * as Haptics from "expo-haptics";
import { Action } from "./UI";
import type { ThemePalette } from "../theme";
import type { TaskmasterClient } from "../transport/client";
import { buildRepoSymbolIndex, startPushToTalk, type ActiveVoiceRecording } from "../voice/steering";
import { messageOf } from "../useResource";

export function VoiceButton({ theme, client, files, disabled, onTranscript, onError, onPhase, interrupt }: {
  theme: ThemePalette;
  client: TaskmasterClient;
  files: string[];
  disabled?: boolean;
  onTranscript: (text: string, paths: string[]) => void | Promise<void>;
  onError: (message: string | null) => void;
  onPhase?: (phase: "idle" | "listening" | "processing") => void;
  interrupt?: () => Promise<void>;
}) {
  const index = useMemo(() => buildRepoSymbolIndex(files), [files]);
  const capture = useRef<Promise<ActiveVoiceRecording> | null>(null);
  const [phase, setPhase] = useState<"idle" | "listening" | "processing">("idle");
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      void capture.current?.then((rec) => rec.cancel(), () => {});
      capture.current = null;
    };
  }, []);

  function update(next: typeof phase) {
    setPhase(next);
    onPhase?.(next);
  }

  function start() {
    if (capture.current || phase !== "idle" || disabled) return;
    onError(null);
    update("listening");
    const pending = interrupt ? interrupt().then(startPushToTalk) : startPushToTalk();
    capture.current = pending;
    void pending.then(() => {
      if (capture.current === pending) void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
    }, (err) => {
      if (capture.current !== pending) return;
      capture.current = null;
      update("idle");
      onError(messageOf(err));
    });
  }

  async function stop() {
    const pending = capture.current;
    if (!pending) return;
    capture.current = null;
    update("processing");
    try {
      const recording = await pending;
      if (!mounted.current) return await recording.cancel();
      const result = await recording.stopAndTranscribe(client, index);
      if (!mounted.current) return;
      update("idle");
      if (result.text) await onTranscript(result.text, result.matchedPaths);
      else onError("No speech detected. Hold to speak again.");
    } catch (err) {
      if (mounted.current) {
        update("idle");
        onError(messageOf(err));
      }
    }
  }

  return <Action theme={theme} onPressIn={start} onPressOut={stop}
    disabled={phase === "processing" || (disabled && phase === "idle")}
    label={phase === "listening" ? "Release" : phase === "processing" ? "Transcribing…" : "Hold to talk"}
    accessibilityHint="Hold while speaking, then release to transcribe." />;
}
