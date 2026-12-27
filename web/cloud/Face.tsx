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

/** A bot's face: the 3D still once it is taken, its drawing until then. */
export function Face({ bot, size, state = "rest", travels = false }: { bot: Portrait; size: number; state?: BotMoodState; travels?: boolean }) {
  const look = lookOf(bot);
  const still = usePortrait(look.shape, look.body, state, size > 90);
  return (
    <span className="ph-face" data-face={travels ? bot.id : undefined} data-shape={look.shape} data-state={state} style={{ width: size, height: size }}>
      {still ? <img src={still} alt="" width={size} height={size} draggable={false} /> : <BotMark bot={bot as unknown as Bot} size={size} state={state} />}
    </span>
  );
}
