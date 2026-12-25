import { memo } from "react";
import type { Bot } from "../../api";
import { botPalette } from "../store/humanize";
import type { BotMoodState, BotShape } from "../store/types";

function eyeInk(hex: string): string {
  const clean = hex.replace("#", "");
  if (/^[0-9a-fA-F]{6}$/.test(clean)) {
    const r = parseInt(clean.slice(0, 2), 16) / 255;
    const g = parseInt(clean.slice(2, 4), 16) / 255;
    const b = parseInt(clean.slice(4, 6), 16) / 255;
    if (0.2126 * r + 0.7152 * g + 0.0722 * b < 0.24) return "#F7F6F2";
  }
  return "#151412";
}

function Eyes({
  state,
  cxLeft,
  cxRight,
  cy,
  color,
  scale = 1,
}: {
  state: BotMoodState;
  cxLeft: number;
  cxRight: number;
  cy: number;
  color: string;
  scale?: number;
}) {
  if (state === "asleep") {
    const r = 1.65 * scale;
    const sw = 1.35 * scale;
    return (
      <g className="tm-eyes tm-eyes-asleep" stroke={color} strokeWidth={sw} strokeLinecap="round" fill="none">
        <path d={`M ${cxLeft - r} ${cy} Q ${cxLeft} ${cy + r * 1.15} ${cxLeft + r} ${cy}`} />
        <path d={`M ${cxRight - r} ${cy} Q ${cxRight} ${cy + r * 1.15} ${cxRight + r} ${cy}`} />
      </g>
    );
  }
  if (state === "stopped") {
    const hw = 1.55 * scale;
    const sw = 1.45 * scale;
    return (
      <g className="tm-eyes tm-eyes-stopped" stroke={color} strokeWidth={sw} strokeLinecap="round">
        <line x1={cxLeft - hw} y1={cy} x2={cxLeft + hw} y2={cy} />
        <line x1={cxRight - hw} y1={cy} x2={cxRight + hw} y2={cy} />
      </g>
    );
  }

  const w = (state === "working" ? 1.85 : 2.05) * scale;
  const h = (state === "waiting" ? 4.8 : state === "working" ? 3.5 : 4.2) * scale;
  const dy = state === "waiting" ? -0.45 * scale : 0;

  return (
    <g className={`tm-eyes tm-eyes-${state}`} fill={color}>
      <rect x={cxLeft - w / 2} y={cy - h / 2 + dy} width={w} height={h} rx={w / 2} />
      <rect x={cxRight - w / 2} y={cy - h / 2 + dy} width={w} height={h} rx={w / 2} />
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
  if (deleted) {
    return (
      <svg
        className="tm-bot-mark is-stopped"
        viewBox="0 0 24 24"
        width={size}
        height={size}
        role={label ? "img" : undefined}
        aria-label={label}
        aria-hidden={label ? undefined : true}
      >
        <circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" strokeOpacity="0.4" strokeWidth="1.5" strokeDasharray="2.5 2.5" />
        <line x1="8.5" y1="12" x2="10.8" y2="12" stroke="currentColor" strokeOpacity="0.5" strokeWidth="1.4" strokeLinecap="round" />
        <line x1="13.2" y1="12" x2="15.5" y2="12" stroke="currentColor" strokeOpacity="0.5" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    );
  }
  const palette = botPalette(bot);
  const shape = shapeProp ?? palette.shape;
  const fill = colorProp ?? palette.body;

  if (shape === "chad") {
    return (
      <svg
        className={`tm-bot-mark is-${state}`}
        viewBox="0 0 100 100"
        width={size}
        height={size}
        role={label ? "img" : undefined}
        aria-label={label}
        aria-hidden={label ? undefined : true}
        data-bot-state={state}
      >
        <path
          fill={fill}
          d="M22 12h56q14 0 14 14v14q0 14-14 14H61v5q6 1.5 6 10v8q0 11-11 11H44q-11 0-11-11v-8q0-8.5 6-10v-5H22Q8 54 8 40V26q0-14 14-14Z"
        />
        <rect x="21" y="19" width="58" height="28" rx="8" fill="#14131A" />
        <Eyes state={state} cxLeft={40} cxRight={60} cy={33} color="#FFFDF5" scale={3.1} />
      </svg>
    );
  }

  let body: React.ReactNode;
  let eyeY = 12;
  let tilt = 0;
  const stroke = "rgba(20, 19, 17, 0.14)";

  if (shape === "lumi") {
    body = <circle cx="12" cy="12" r="9.2" fill={fill} stroke={stroke} strokeWidth="0.7" />;
  } else if (shape === "pip") {
    tilt = -7;
    body = <rect x="3.5" y="3.5" width="17" height="17" rx="5" fill={fill} stroke={stroke} strokeWidth="0.7" />;
  } else if (shape === "nova") {
    body = (
      <path
        d="M12 2.2C13.8 6.8 17.2 10.2 21.8 12C17.2 13.8 13.8 17.2 12 21.8C10.2 17.2 6.8 13.8 2.2 12C6.8 10.2 10.2 6.8 12 2.2Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.7"
      />
    );
  } else if (shape === "bolt") {
    eyeY = 13.6;
    body = (
      <path
        d="M12 2.5C15.2 7.2 20 11.4 20 15.2C20 19.6 16.5 21.8 12 21.8C7.5 21.8 4 19.6 4 15.2C4 11.4 8.8 7.2 12 2.5Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.7"
      />
    );
  } else if (shape === "hex") {
    body = (
      <path
        d="M8.5 3.6C10.6 3.6 11.4 4.8 12 4.8C12.6 4.8 13.4 3.6 15.5 3.6C18.6 3.6 20.4 5.4 20.4 8.5C20.4 10.6 19.2 11.4 19.2 12C19.2 12.6 20.4 13.4 20.4 15.5C20.4 18.6 18.6 20.4 15.5 20.4C13.4 20.4 12.6 19.2 12 19.2C11.4 19.2 10.6 20.4 8.5 20.4C5.4 20.4 3.6 18.6 3.6 15.5C3.6 13.4 4.8 12.6 4.8 12C4.8 11.4 3.6 10.6 3.6 8.5C3.6 5.4 5.4 3.6 8.5 3.6Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.7"
      />
    );
  } else if (shape === "rex") {
    eyeY = 14;
    body = (
      <path
        d="M10.4 4.2C11.1 2.9 12.9 2.9 13.6 4.2L20.8 17.5C21.5 18.8 20.6 20.4 19.1 20.4L4.9 20.4C3.4 20.4 2.5 18.8 3.2 17.5Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.7"
      />
    );
  } else if (shape === "orb") {
    body = (
      <path
        d="M8.6 5.2C10.6 3.6 13.8 3.8 15.6 5.6C18.4 5.8 20.8 7.8 20.8 10.6C20.8 12.8 19.6 14.4 18.2 15.4C18.2 18.2 15.8 20.2 13 20.2C11.6 20.2 10.4 19.6 9.6 18.8C7.8 19.4 5.4 18.6 4.4 16.8C3 14.8 3.2 11.8 4.8 10.2C4.8 7.6 6.4 5.8 8.6 5.2Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.7"
      />
    );
  } else {
    tilt = -6;
    body = (
      <path
        d="M12 2.4C13.2 2.4 18.4 5.4 19.4 6.5C20.4 7.6 20.4 16.4 19.4 17.5C18.4 18.6 13.2 21.6 12 21.6C10.8 21.6 5.6 18.6 4.6 17.5C3.6 16.4 3.6 7.6 4.6 6.5C5.6 5.4 10.8 2.4 12 2.4Z"
        fill={fill}
        stroke={stroke}
        strokeWidth="0.7"
      />
    );
  }

  return (
    <svg
      className={`tm-bot-mark is-${state}`}
      viewBox="0 0 24 24"
      width={size}
      height={size}
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      data-bot-state={state}
    >
      <g transform={tilt ? `rotate(${tilt} 12 12)` : undefined}>
        {body}
        <Eyes state={state} cxLeft={9.7} cxRight={14.3} cy={eyeY} color={eyeInk(fill)} scale={0.95} />
      </g>
    </svg>
  );
});
