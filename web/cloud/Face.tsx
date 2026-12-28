import { useCallback, useState } from "react";
import type { Bot } from "../src/api";
import type { BotSummary, ComputerSessionSummary } from "../../mobile/src/types";
import { botPalette } from "../src/next/store/humanize";
import type { BotMoodState } from "../src/next/store/types";
import { BotMark } from "../src/next/ui/BotMark";
import { usePortrait } from "../src/next/world/portraits";
import { waiting } from "./model";

export type Portrait = BotSummary;

export const lookOf = (bot: Portrait | null) => botPalette(bot as unknown as Bot | null);

export function moodOf(s: ComputerSessionSummary | undefined): BotMoodState {
  if (!s) return "rest";
  if (waiting(s)) return "waiting";
  return s.status === "running" ? "working" : "rest";
}

/** A bot's face: the 3D still once its picture is really on the screen, its drawing until then. */
export function Face({ bot, size, state = "rest", travels = false }: { bot: Portrait; size: number; state?: BotMoodState; travels?: boolean }) {
  const look = lookOf(bot);
  const still = usePortrait(look.shape, look.body, state, size > 90);
  // A picture that is still being unpacked, or that the phone threw away, must not leave a hole.
  const [seen, setSeen] = useState<string | null>(null);
  const shown = Boolean(still) && seen === still;
  const check = useCallback((img: HTMLImageElement | null) => { if (img?.complete && img.naturalWidth) setSeen(img.getAttribute("src")); }, []);
  return (
    <span className="ph-face" data-face={travels ? bot.id : undefined} data-shape={look.shape} data-state={state} style={{ width: size, height: size }}>
      {!shown && <BotMark bot={bot as unknown as Bot} size={size} state={state} />}
      {still && <img key={still} ref={check} src={still} alt="" width={size} height={size} draggable={false} data-shown={shown || undefined} onLoad={(e) => check(e.currentTarget)} onError={() => setSeen(null)} />}
    </span>
  );
}
