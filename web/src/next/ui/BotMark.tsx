import { memo, type CSSProperties } from "react";
import type { Bot } from "../../api";
import { botPalette } from "../store/humanize";
import type { BotMoodState, BotShape } from "../store/types";
import { CHARACTERS } from "./characters";

const DARK_EYES = "#151412";

function eyeInk(hex: string): string {
  const clean = hex.replace("#", "");
  if (/^[0-9a-fA-F]{6}$/.test(clean)) {
    const [r, g, b] = [0, 2, 4].map((i) => parseInt(clean.slice(i, i + 2), 16) / 255) as [number, number, number];
    if (0.2126 * r + 0.7152 * g + 0.0722 * b < 0.24) return "#F7F6F2";
  }
  return DARK_EYES;
}

function Eyes({ state, x, y, gap, scale, color }: { state: BotMoodState; x: number; y: number; gap: number; scale: number; color: string }) {
  const at = [x - gap, x + gap];
  if (state === "asleep" || state === "stopped") {
    const r = 1.8 * scale;
    const bend = state === "asleep" ? r * 1.2 : 0;
    return (
      <g className={`tm-eyes tm-eyes-${state}`} stroke={color} strokeWidth={1.35 * scale} strokeLinecap="round" fill="none">
        {at.map((c) => <path key={c} d={`M ${c - r} ${y} Q ${c} ${y + bend} ${c + r} ${y}`} />)}
      </g>
    );
  }
  const w = 2.3 * scale;
  const h = (state === "waiting" || state === "listening" ? 5.1 : state === "working" ? 3.6 : 4.4) * scale;
  const top = y - h / 2 - (state === "waiting" ? 0.5 * scale : 0);
  return (
    <g className={`tm-eyes tm-eyes-${state}`} fill={color}>
      {at.map((c) => <rect key={c} x={c - w / 2} y={top} width={w} height={h} rx={w / 2} />)}
    </g>
  );
}

export const BotMark = memo(function BotMark({
  bot,
  shape: shapeProp,
  color: colorProp,
  state = "rest",
  size = 32,
  label,
  deleted = false,
}: {
  bot?: Pick<Bot, "id" | "name" | "model_3d" | "avatar" | "colors"> | null;
  shape?: BotShape;
  color?: string;
  state?: BotMoodState;
  size?: number;
  label?: string;
  deleted?: boolean;
}) {
  const named = { width: size, height: size, role: label ? "img" : undefined, "aria-label": label, "aria-hidden": label ? undefined : true };
  if (deleted) {
    return (
      <svg className="tm-bot-mark is-stopped" viewBox="0 0 24 24" {...named}>
        <circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" strokeOpacity="0.4" strokeWidth="1.5" strokeDasharray="2.5 2.5" />
        <line x1="8.5" y1="12" x2="10.8" y2="12" stroke="currentColor" strokeOpacity="0.5" strokeWidth="1.4" strokeLinecap="round" />
        <line x1="13.2" y1="12" x2="15.5" y2="12" stroke="currentColor" strokeOpacity="0.5" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    );
  }
  const palette = botPalette(bot);
  const shape = shapeProp ?? palette.shape;
  const fill = colorProp ?? palette.body;
  const { back, body, front, eyes, mouth, pale } = CHARACTERS[shape];
  const x = eyes.x ?? 24;
  const ink = shape === "chad" ? "#FFFDF5" : pale ? DARK_EYES : eyeInk(fill);
  const { y: mouthY, scale: mouthScale } = mouth ?? { y: eyes.y + 4.8 * eyes.scale, scale: eyes.scale };

  return (
    <svg
      className={`tm-bot-mark is-${state}`}
      viewBox="0 0 48 48"
      data-bot-state={state}
      data-character={shape}
      style={{ "--mark-body": fill, fill: "var(--mark-body)" } as CSSProperties}
      {...named}
    >
      {back}
      {body}
      {front}
      <Eyes state={state} x={x} y={state === "speaking" ? eyes.y - (mouth ? 1.7 : 1) * eyes.scale : eyes.y} gap={eyes.gap} scale={eyes.scale} color={ink} />
      {state === "speaking" && <ellipse className="tm-mouth" cx={x} cy={mouthY} rx={1.9 * mouthScale} ry={1.7 * mouthScale} fill={ink} />}
    </svg>
  );
});
