import { useEffect, useMemo, useRef, useState } from "react";
import type { BotColors } from "../api";
import type { BotController, BotModel3D, BotMood } from "./BotScene3D";

type BotModel = BotModel3D;

type NetworkInfo = { saveData?: boolean; effectiveType?: string };
type NavigatorHints = Navigator & { connection?: NetworkInfo; deviceMemory?: number };

/**
 * Constrained clients (data saver, slow cellular, low-memory/low-core hardware or
 * reduced motion) keep the crisp 2D portraits and skip the Three.js/WebGL chunk.
 */
export function preferLiteAvatars(): boolean {
  if (typeof window === "undefined") return false;
  if (typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    return true;
  }
  if (typeof navigator === "undefined") return false;
  const nav = navigator as NavigatorHints;
  const network = nav.connection;
  if (network?.saveData) return true;
  if (network?.effectiveType && /^(slow-2g|2g|3g)$/.test(network.effectiveType)) return true;
  if (typeof nav.deviceMemory === "number" && nav.deviceMemory <= 2) return true;
  const cores = nav.hardwareConcurrency;
  return typeof cores === "number" && cores > 0 && cores <= 2;
}

/** The card or button that encloses an avatar, so a logo reacts to its whole box. */
function findHoverBox(el: HTMLElement): HTMLElement {
  return el.closest<HTMLElement>("[data-bot-hover-box], a, button") ?? el;
}

export const DEFAULT_MODEL_COLORS: Record<BotModel, BotColors> = {
  chad: {
    primary: "#F2F2F6",
    secondary: "#18181E",
    accent: "#FFFFFF",
    eyes: "#FFFFFF",
    bg: "transparent",
    finish: "marble",
  },
  milo: {
    primary: "#F4F4F6",
    secondary: "#18181E",
    accent: "#FFFFFF",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  lumi: {
    primary: "#1A84FF",
    secondary: "#0F2744",
    accent: "#60A5FA",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  pip: {
    primary: "#F25C19",
    secondary: "#3B1808",
    accent: "#FB923C",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  nova: {
    primary: "#9364FF",
    secondary: "#241744",
    accent: "#C4B5FD",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  bolt: {
    primary: "#F7CE00",
    secondary: "#3D3204",
    accent: "#FEF08A",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  hex: {
    primary: "#1CC86E",
    secondary: "#0D3520",
    accent: "#6EE7B7",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  rex: {
    primary: "#EF2E48",
    secondary: "#3B0E16",
    accent: "#FDA4AF",
    eyes: "#111116",
    bg: "transparent",
    finish: "glossy",
  },
  orb: {
    primary: "#12B59A",
    secondary: "#0B332C",
    accent: "#5EEAD4",
    eyes: "#111116",
    bg: "transparent",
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

function flatEyeColor(primaryHex: string): string {
  const clean = (primaryHex || "#F4F4F4").replace("#", "");
  if (clean.length === 6) {
    const r = parseInt(clean.slice(0, 2), 16) / 255;
    const g = parseInt(clean.slice(2, 4), 16) / 255;
    const b = parseInt(clean.slice(4, 6), 16) / 255;
    const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if (lum < 0.14) return "#F5F5F5";
  }
  return "#111111";
}

/** Equal-channel grey with the same luminance, so a bot stays distinct without a hue. */
export function monochromeHex(hex: string | undefined | null): string | null {
  if (!hex) return null;
  const raw = hex.trim();
  if (raw === "transparent") return null;
  const h = raw.replace("#", "");
  if (!/^[0-9a-fA-F]{6}$/.test(h)) return null;
  const r = parseInt(h.slice(0, 2), 16);
  const g = parseInt(h.slice(2, 4), 16);
  const b = parseInt(h.slice(4, 6), 16);
  if (r === g && g === b) return `#${h.toLowerCase()}`;
  const lin = (n: number) => {
    const c = n / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  const y = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
  const s = y <= 0.0031308 ? y * 12.92 : 1.055 * y ** (1 / 2.4) - 0.055;
  const v = Math.max(0, Math.min(255, Math.round(s * 255)));
  const byte = v.toString(16).padStart(2, "0");
  return `#${byte}${byte}${byte}`;
}

export function toMonochromeColors(colors: Partial<BotColors> | null | undefined): BotColors {
  const base = DEFAULT_MODEL_COLORS.chad;
  return {
    primary: monochromeHex(colors?.primary) ?? monochromeHex(base.primary) ?? "#c8c8c8",
    secondary: monochromeHex(colors?.secondary) ?? "#2a2a2a",
    accent: monochromeHex(colors?.accent) ?? "#a0a0a0",
    eyes: monochromeHex(colors?.eyes) ?? "#111111",
    bg: !colors?.bg || colors.bg === "transparent" ? colors?.bg || "transparent" : monochromeHex(colors.bg) ?? "transparent",
    finish: colors?.finish || base.finish,
  };
}

function FlatBotSvg({ model, primary, size }: { model: BotModel; primary: string; size: number }) {
  const eye = flatEyeColor(primary);
  const fill = primary || "#F4F4F6";
  let shape: React.ReactNode;
  let eyeY = 12;
  let tilt = 0;

  const stroke = "rgba(17, 17, 22, 0.16)";
  if (model === "lumi") {
    shape = <circle cx="12" cy="12" r="9.2" fill={fill} stroke={stroke} strokeWidth="0.75" />;
  } else if (model === "pip") {
    tilt = -10;
    shape = <rect x="3.4" y="3.4" width="17.2" height="17.2" rx="5.2" fill={fill} stroke={stroke} strokeWidth="0.75" />;
  } else if (model === "nova") {
    shape = (
      <path
        d="M12 2.2 C13.8 6.8 17.2 10.2 21.8 12 C17.2 13.8 13.8 17.2 12 21.8 C10.2 17.2 6.8 13.8 2.2 12 C6.8 10.2 10.2 6.8 12 2.2 Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.75"
      />
    );
  } else if (model === "bolt") {
    eyeY = 13.4;
    shape = (
      <path
        d="M12 2.6 C15.2 7.2 20.2 11.4 20.2 15.2 C20.2 19.6 16.6 22 12 22 C7.4 22 3.8 19.6 3.8 15.2 C3.8 11.4 8.8 7.2 12 2.6 Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.75"
      />
    );
  } else if (model === "hex") {
    shape = (
      <path
        d="M8.5 3.6 C10.6 3.6 11.4 4.8 12 4.8 C12.6 4.8 13.4 3.6 15.5 3.6 C18.6 3.6 20.4 5.4 20.4 8.5 C20.4 10.6 19.2 11.4 19.2 12 C19.2 12.6 20.4 13.4 20.4 15.5 C20.4 18.6 18.6 20.4 15.5 20.4 C13.4 20.4 12.6 19.2 12 19.2 C11.4 19.2 10.6 20.4 8.5 20.4 C5.4 20.4 3.6 18.6 3.6 15.5 C3.6 13.4 4.8 12.6 4.8 12 C4.8 11.4 3.6 10.6 3.6 8.5 C3.6 5.4 5.4 3.6 8.5 3.6 Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.75"
      />
    );
  } else if (model === "rex") {
    eyeY = 13.6;
    shape = (
      <path
        d="M10.4 4.2 C11.1 2.9 12.9 2.9 13.6 4.2 L20.8 17.5 C21.5 18.8 20.6 20.4 19.1 20.4 L4.9 20.4 C3.4 20.4 2.5 18.8 3.2 17.5 Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.75"
      />
    );
  } else if (model === "orb") {
    shape = (
      <path
        d="M8.6 5.2 C10.6 3.6 13.8 3.8 15.6 5.6 C18.4 5.8 20.8 7.8 20.8 10.6 C20.8 12.8 19.6 14.4 18.2 15.4 C18.2 18.2 15.8 20.2 13 20.2 C11.6 20.2 10.4 19.6 9.6 18.8 C7.8 19.4 5.4 18.6 4.4 16.8 C3 14.8 3.2 11.8 4.8 10.2 C4.8 7.6 6.4 5.8 8.6 5.2 Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.75"
      />
    );
  } else {
    // milo: soft rounded hexagon
    tilt = -8;
    shape = (
      <path
        d="M12 2.4 C13.2 2.4 18.4 5.4 19.4 6.5 C20.4 7.6 20.4 16.4 19.4 17.5 C18.4 18.6 13.2 21.6 12 21.6 C10.8 21.6 5.6 18.6 4.6 17.5 C3.6 16.4 3.6 7.6 4.6 6.5 C5.6 5.4 10.8 2.4 12 2.4 Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.75"
      />
    );
  }

  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
      <g transform={tilt ? `rotate(${tilt} 12 12)` : undefined}>
        {shape}
        <rect x="8.8" y={eyeY - 2.2} width="2.1" height="4.4" rx="1.05" fill={eye} />
        <rect x="13.1" y={eyeY - 2.2} width="2.1" height="4.4" rx="1.05" fill={eye} />
      </g>
    </svg>
  );
}

export function TaskmasterMark({ size, monochrome = false }: { size: number; monochrome?: boolean }) {
  return (
    <svg className="taskmaster-mark" viewBox="0 0 100 100" width={size} height={size} aria-hidden>
      <path fill={monochrome ? "#eee" : "#ff692c"} d="M24 13h52q15 0 15 15v12q0 15-15 15H60v4q6 1 6 10v8q0 12-12 12h-8q-12 0-12-12v-8q0-9 6-10v-4H24Q9 55 9 40V28q0-15 15-15Z" />
      <rect x="22" y="20" width="56" height="28" rx="8" fill="#14131a" />
      <path d="M40 30v8m20-8v8" stroke="#fffdf5" strokeWidth="6" strokeLinecap="round" />
    </svg>
  );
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
  flat,
  monochrome = false,
  hoverBox = true,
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
  /** Skip loading Three.js/WebGL and render a crisp zero-GPU badge when explicitly requested. */
  flat?: boolean;
  /** Draw this avatar in equal-channel greys. Used on the Bots screens. */
  monochrome?: boolean;
  /** React while the pointer is anywhere in the surrounding card or button, not only the logo. */
  hoverBox?: boolean;
  className?: string;
}) {
  const [lite] = useState(preferLiteAvatars);
  const useFlat = Boolean(flat) || lite;
  const avatarRef = useRef<HTMLSpanElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const ctrlRef = useRef<BotController | null>(null);
  const hoveredRef = useRef(false);
  const dragState = useRef({
    distance: 0,
    active: false,
    moved: false,
    lastX: 0,
    lastY: 0,
  });

  const resolvedModel = resolveModel(model3d, avatar, isMainPa);
  const resolvedColors = useMemo<BotColors>(() => {
    const base = DEFAULT_MODEL_COLORS[resolvedModel] ?? DEFAULT_MODEL_COLORS.lumi;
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
  const paint = useMemo(
    () => (monochrome ? toMonochromeColors(resolvedColors) : resolvedColors),
    [monochrome, resolvedColors],
  );

  // Registration can finish after the bot or voice level has changed.
  const config = useMemo(() => ({
    model3d: resolvedModel, colors: paint, size, interactive, mood, monochrome,
  }), [resolvedModel, paint, size, interactive, mood, monochrome]);
  const latest = useRef(config);
  const level = useRef(audioLevel);
  useEffect(() => {
    latest.current = config;
    ctrlRef.current?.update(config);
  }, [config]);
  useEffect(() => {
    level.current = audioLevel;
    ctrlRef.current?.setAudioLevel(audioLevel);
  }, [audioLevel]);

  useEffect(() => {
    if (useFlat) return;
    let alive = true;
    void import("./BotScene3D").then(({ getSharedBotStage }) => {
      if (!alive || !canvasRef.current) return;
      ctrlRef.current = getSharedBotStage().register(canvasRef.current, latest.current);
      ctrlRef.current.setAudioLevel(level.current);
      if (hoveredRef.current) ctrlRef.current.setHovered(true);
    });
    return () => {
      alive = false;
      ctrlRef.current?.dispose();
      ctrlRef.current = null;
    };
  }, [useFlat]);

  useEffect(() => {
    if (useFlat || !interactive) return;
    const el = avatarRef.current;
    if (!el) return;
    const target = hoverBox ? findHoverBox(el) : el;
    const enter = () => {
      hoveredRef.current = true;
      ctrlRef.current?.setHovered(true);
    };
    const leave = () => {
      hoveredRef.current = false;
      ctrlRef.current?.setHovered(false);
      if (dragState.current.active) {
        dragState.current.active = false;
        ctrlRef.current?.setDragging(false);
      }
    };
    target.addEventListener("pointerenter", enter);
    target.addEventListener("pointerleave", leave);
    return () => {
      target.removeEventListener("pointerenter", enter);
      target.removeEventListener("pointerleave", leave);
    };
  }, [useFlat, interactive, hoverBox]);

  const radius = size >= 64 ? 18 : size >= 40 ? 12 : size >= 24 ? 8 : 6;

  if (useFlat) {
    return (
      <span
        ref={avatarRef}
        className={`bot-avatar bot-avatar-flat ${isMainPa ? "is-chad-pa" : ""} ${className}`}
        style={{ width: size, height: size, borderRadius: radius }}
        title={name}
        data-model={resolvedModel}
        data-render-mode="2d"
        data-mood={mood}
        aria-label={`${name} avatar`}
      >
        {resolvedModel === "chad" ? (
          <TaskmasterMark size={size} monochrome={monochrome} />
        ) : (
          <FlatBotSvg model={resolvedModel} primary={paint.primary} size={size} />
        )}
      </span>
    );
  }

  return (
    <span
      ref={avatarRef}
      className={`bot-avatar ${isMainPa ? "is-chad-pa" : ""} ${interactive ? "is-360" : ""} ${className}`}
      style={{
        width: size,
        height: size,
        borderRadius: radius,
        cursor: interactive ? "grab" : undefined,
        touchAction: interactive && size >= 44 ? "none" : undefined,
      }}
      title={interactive ? `${name} — drag to rotate 360° or click to spin` : name}
      data-model-3d={resolvedModel}
      onPointerDown={(e) => {
        if (!interactive) return;
        dragState.current = { active: true, moved: false, distance: 0, lastX: e.clientX, lastY: e.clientY };
        ctrlRef.current?.setDragging(true);
        try {
          e.currentTarget.setPointerCapture(e.pointerId);
        } catch {
          // Ignore pointer capture errors on synthetic events.
        }
      }}
      onPointerMove={(e) => {
        if (!interactive || !dragState.current.active) return;
        const dx = e.clientX - dragState.current.lastX;
        const dy = e.clientY - dragState.current.lastY;
        dragState.current.distance += Math.hypot(dx, dy);
        if (dragState.current.distance > 4) dragState.current.moved = true;
        dragState.current.lastX = e.clientX;
        dragState.current.lastY = e.clientY;
        ctrlRef.current?.drag(dx, dy);
      }}
      onPointerUp={(e) => {
        if (!interactive) return;
        const wasMoved = dragState.current.moved;
        dragState.current.active = false;
        ctrlRef.current?.setDragging(false);
        try {
          e.currentTarget.releasePointerCapture(e.pointerId);
        } catch {
          // Ignore.
        }
        if (wasMoved) {
          e.preventDefault();
          e.stopPropagation();
        }
      }}
      onPointerCancel={() => {
        dragState.current.active = false;
        dragState.current.moved = false;
        ctrlRef.current?.setDragging(false);
      }}
      onClick={(e) => {
        if (dragState.current.moved && e.detail !== 0) {
          dragState.current.moved = false;
          e.preventDefault();
          e.stopPropagation();
          return;
        }
        ctrlRef.current?.poke();
      }}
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
