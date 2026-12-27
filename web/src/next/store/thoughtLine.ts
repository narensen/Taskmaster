const TAIL = 700;
const LONGEST = 110;

/** Words for the time before a bot has said or done anything. They claim nothing but thinking. */
export const MUSINGS = [
  "Pondering", "Noodling", "Percolating", "Mulling it over", "Puzzling", "Musing", "Flibbertigibbeting",
  "Cogitating", "Simmering", "Ruminating", "Brewing", "Contemplating",
] as const;

/**
 * The last whole sentence of what the harness sent as its thinking, or "" when there is none yet.
 * Reads only the end of the text, so its cost stays the same however long the bot thinks.
 */
export function thoughtLine(raw: string): string {
  const cut = raw.length > TAIL;
  const parts = raw
    .slice(-TAIL)
    .replace(/```[\s\S]*?(```|$)/g, "\n")
    .split(/\n+|(?<=[.!?…])\s+/);
  // The first may have lost its beginning, and the last is still being written unless it ends like a sentence.
  if (cut) parts.shift();
  if (parts.length && !/[.!?…]["”’)*]*\s*$/.test(parts[parts.length - 1]!)) parts.pop();
  for (let i = parts.length - 1; i >= 0; i--) {
    const line = parts[i]!.replace(/^[\s#>*•-]+|[*`]+/g, "").replace(/\s+/g, " ").trim();
    if (line.length < 6 || !/\p{L}{2}/u.test(line)) continue;
    if (line.length <= LONGEST) return line;
    return `${line.slice(0, LONGEST).replace(/\s+\S*$/, "").replace(/[,;:]$/, "")}…`;
  }
  return "";
}

/** "Reading example.com" is "Reading" in the small cloud over the bot's head. */
export function stepWord(step: string): string {
  return /^(\p{L}+ing)\b/u.exec(step)?.[1] ?? "";
}
