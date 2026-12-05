import { useEffect, useMemo, useRef } from "react";
import type { BotColors } from "../api";
import type { BotModel3D, BotMood } from "./BotScene3D";

type BotModel = BotModel3D;

export const DEFAULT_MODEL_COLORS: Record<BotModel, BotColors> = {
  chad: {
    primary: "#E5E7EB",
    secondary: "#C4B5A0",
    accent: "#F59E0B",
    eyes: "#FFFFFF",
    bg: "#0A0A0D",
    finish: "marble",
  },
  milo: {
    primary: "#2A9D8F",
    secondary: "#F1E3D3",
    accent: "#7AE582",
    eyes: "#A5F3FC",
    bg: "#0F1517",
    finish: "clay",
  },
  pip: {
    primary: "#F27A66",
    secondary: "#F6B96D",
    accent: "#9D4E7B",
    eyes: "#FDE68A",
    bg: "#151014",
    finish: "clay",
  },
  bolt: {
    primary: "#60C5F1",
    secondary: "#7C3AED",
    accent: "#38BDF8",
    eyes: "#67E8F9",
    bg: "#0E121B",
    finish: "glossy",
  },
  nova: {
    primary: "#C4B5FD",
    secondary: "#67E8F9",
    accent: "#F59E0B",
    eyes: "#FEF08A",
    bg: "#12101A",
    finish: "clay",
  },
  hex: {
    primary: "#86EFAC",
    secondary: "#334155",
    accent: "#92400E",
    eyes: "#5EEAD4",
    bg: "#0D1512",
    finish: "clay",
  },
  rex: {
    primary: "#FB7144",
    secondary: "#FFF1DB",
    accent: "#FDBA74",
    eyes: "#FFE4E6",
    bg: "#16110E",
    finish: "clay",
  },
  lumi: {
    primary: "#F9A8D4",
    secondary: "#FDE68A",
    accent: "#FACC15",
    eyes: "#FFFBEB",
    bg: "#161016",
    finish: "glossy",
  },
  orb: {
    primary: "#38BDF8",
    secondary: "#818CF8",
    accent: "#22D3EE",
    eyes: "#F0F9FF",
    bg: "#090D16",
    finish: "glossy",
  },
};

function resolveModel(model3d?: string | null, avatar?: string | null, isMainPa?: boolean): BotModel {
  const m = (model3d ?? "").trim().toLowerCase();
  if (m === "orb" || m === "dots" || m === "voice") return "orb";
  if (
    m === "chad" ||
    m === "milo" ||
    m === "pip" ||
    m === "bolt" ||
    m === "nova" ||
    m === "hex" ||
    m === "rex" ||
    m === "lumi"
  ) {
    return m;
  }
  if (isMainPa) return "chad";
  const hint = (avatar ?? "").toLowerCase();
  if (hint.includes("icon.png") || hint.includes("chad")) return "chad";
  if (hint.includes("meet")) return "milo";
  if (hint.includes("studio")) return "pip";
  if (hint.includes("routine")) return "bolt";
  if (hint.includes("scout")) return "nova";
  if (hint.includes("coder")) return "hex";
  if (hint.includes("ops")) return "rex";
  if (hint.includes("orb") || hint.includes("dots")) return "orb";
  return "lumi";
}

export function BotAvatar({
  avatar,
  model3d,
  colors,
  name,
  size = 36,
  isMainPa = false,
  interactive = true,
  mood = "idle",
  audioLevel = 0,
  className = "",
}: {
  avatar?: string | null;
  model3d?: string | null;
  colors?: BotColors | null;
  name: string;
  size?: number;
  isMainPa?: boolean;
  interactive?: boolean;
  mood?: BotMood;
  audioLevel?: number;
  className?: string;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const ctrlRef = useRef<{
    update: (next: {
      model3d: BotModel;
      colors: BotColors;
      size: number;
      interactive?: boolean;
      mood?: BotMood;
    }) => void;
    setHovered: (h: boolean) => void;
    poke: () => void;
    dispose: () => void;
  } | null>(null);

  const resolvedModel = resolveModel(model3d, avatar, isMainPa);
  const resolvedColors = useMemo<BotColors>(() => {
    const base = DEFAULT_MODEL_COLORS[resolvedModel];
    if (!colors || !colors.primary) return base;
    return {
      primary: colors.primary || base.primary,
      secondary: colors.secondary || base.secondary,
      accent: colors.accent || base.accent,
      eyes: colors.eyes || base.eyes,
      bg: colors.bg || base.bg,
      finish: colors.finish || base.finish,
    };
  }, [resolvedModel, colors]);

  useEffect(() => {
    let alive = true;
    const canvas = canvasRef.current;
    if (!canvas) return;
    void import("./BotScene3D").then(({ getSharedBotStage }) => {
      if (!alive || !canvasRef.current) return;
      const stage = getSharedBotStage();
      ctrlRef.current = stage.register(canvasRef.current, {
        model3d: resolvedModel,
        colors: resolvedColors,
        size,
        interactive,
        mood,
      });
    });
    return () => {
      alive = false;
      ctrlRef.current?.dispose();
      ctrlRef.current = null;
    };
  }, []);

  useEffect(() => {
    ctrlRef.current?.update({
      model3d: resolvedModel,
      colors: resolvedColors,
      size,
      interactive,
      mood,
    });
  }, [resolvedModel, resolvedColors, size, interactive, mood]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    void import("./BotScene3D").then(({ setBotAudioLevel }) => {
      setBotAudioLevel(canvas, audioLevel);
    });
  }, [audioLevel]);

  const radius = size >= 64 ? 18 : size >= 40 ? 12 : size >= 24 ? 8 : 6;

  return (
    <span
      className={`bot-avatar ${isMainPa ? "is-chad-pa" : ""} ${className}`}
      style={{ width: size, height: size, borderRadius: radius }}
      title={name}
      data-model-3d={resolvedModel}
      onPointerEnter={() => ctrlRef.current?.setHovered(true)}
      onPointerLeave={() => ctrlRef.current?.setHovered(false)}
      onClick={() => ctrlRef.current?.poke()}
    >
      <canvas
        ref={canvasRef}
        className="bot-avatar-canvas"
        width={size}
        height={size}
        style={{ width: size, height: size }}
        aria-label={`${name} 3D avatar`}
      />
    </span>
  );
}
