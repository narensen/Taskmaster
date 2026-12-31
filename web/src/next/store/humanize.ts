import type { Bot, CheckedItem, ComputerRoutine, ComputerSession, ComputerSessionSummary, FollowUp } from "../../api";
import type { BotShape, ComputerWait } from "./types";

const DEFAULT_SHAPE_ACCENTS: Record<BotShape, string> = {
  chad: "#E65A24",
  lumi: "#2563EB",
  pip: "#D9531E",
  nova: "#7C4DFF",
  bolt: "#C99600",
  hex: "#159957",
  rex: "#D62E49",
  orb: "#0F9680",
  milo: "#4C6A7B",
  ink: "#D6336C",
  cap: "#C2410C",
  fin: "#1C7ED6",
  dune: "#2B8A3E",
};

export function resolveBotShape(bot?: Pick<Bot, "id" | "model_3d" | "avatar"> | null): BotShape {
  if (!bot) return "chad";
  const m = (bot.model_3d ?? "").trim().toLowerCase();
  if (Object.hasOwn(DEFAULT_SHAPE_ACCENTS, m)) return m as BotShape;
  if (bot.id === "taskmaster-pa") return "chad";
  const hint = (bot.avatar ?? "").toLowerCase();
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

function parseHex(hex: string): [number, number, number] | null {
  const clean = hex.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]{6}$/.test(clean)) return null;
  return [
    parseInt(clean.slice(0, 2), 16),
    parseInt(clean.slice(2, 4), 16),
    parseInt(clean.slice(4, 6), 16),
  ];
}

function toHex(r: number, g: number, b: number): string {
  const clamp = (n: number) => Math.max(0, Math.min(255, Math.round(n))).toString(16).padStart(2, "0");
  return `#${clamp(r)}${clamp(g)}${clamp(b)}`;
}

function luminance(rgb: [number, number, number]): number {
  const lin = (c: number) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
}

function contrastRatio(a: [number, number, number], b: [number, number, number]): number {
  const la = luminance(a);
  const lb = luminance(b);
  const [hi, lo] = la > lb ? [la, lb] : [lb, la];
  return (hi + 0.05) / (lo + 0.05);
}

function scaleRgb(rgb: [number, number, number], target: [number, number, number], t: number): [number, number, number] {
  return [
    rgb[0] + (target[0] - rgb[0]) * t,
    rgb[1] + (target[1] - rgb[1]) * t,
    rgb[2] + (target[2] - rgb[2]) * t,
  ];
}

/** Shift `rgb` toward `target` until its contrast against `bg` is at least `minRatio`. */
function ensureContrast(
  rgb: [number, number, number],
  bg: [number, number, number],
  target: [number, number, number],
  minRatio: number,
): [number, number, number] {
  if (contrastRatio(rgb, bg) >= minRatio) return rgb;
  let lo = 0;
  let hi = 1;
  for (let i = 0; i < 12; i++) {
    const mid = (lo + hi) / 2;
    if (contrastRatio(scaleRgb(rgb, target, mid), bg) >= minRatio) hi = mid;
    else lo = mid;
  }
  return scaleRgb(rgb, target, hi);
}

export interface BotPalette {
  shape: BotShape;
  /** Raw colour for the bot SVG body. */
  body: string;
  /** Room tint hue (used in CSS color-mix). */
  accent: string;
  /** High-contrast button fill (>= 4.6:1 with `onButton`). */
  buttonBg: string;
  /** Foreground text/icon colour on `buttonBg`. */
  onButton: string;
  /** Readable accent colour for links/focus on light canvas. */
  accentLight: string;
  /** Readable accent colour for links/focus on dark canvas. */
  accentDark: string;
}

const WHITE: [number, number, number] = [255, 255, 255];
const INK_DARK: [number, number, number] = [20, 19, 17];
const LIGHT_BG: [number, number, number] = [247, 246, 242];
const DARK_BG: [number, number, number] = [17, 17, 16];

const paletteCache = new WeakMap<object, BotPalette>();
let defaultPalette: BotPalette | null = null;

export function botPalette(bot?: Pick<Bot, "id" | "model_3d" | "avatar" | "colors"> | null): BotPalette {
  if (!bot) {
    if (defaultPalette) return defaultPalette;
  } else {
    const hit = paletteCache.get(bot);
    if (hit) return hit;
  }
  const shape = resolveBotShape(bot);
  const raw = bot?.colors?.primary?.trim();
  const parsedRaw = raw ? parseHex(raw) : null;
  // Taskmaster keeps its signature vermilion orange; very pale monochrome defaults fall back to the shape colour.
  const tooNeutral =
    parsedRaw &&
    Math.max(...parsedRaw) - Math.min(...parsedRaw) < 14 &&
    (luminance(parsedRaw) > 0.72 || luminance(parsedRaw) < 0.04);
  const baseHex =
    shape === "chad" && (!parsedRaw || tooNeutral)
      ? DEFAULT_SHAPE_ACCENTS.chad
      : parsedRaw && !tooNeutral
        ? raw!
        : DEFAULT_SHAPE_ACCENTS[shape];
  const baseRgb = parseHex(baseHex) ?? [230, 90, 36];

  const onWhiteContrast = contrastRatio(baseRgb, WHITE);
  const onDarkContrast = contrastRatio(baseRgb, INK_DARK);
  let buttonRgb = baseRgb;
  let onButton = "#FFFFFF";
  if (onDarkContrast >= 4.7 && onDarkContrast > onWhiteContrast) {
    onButton = "#141311";
  } else if (onWhiteContrast >= 4.7) {
    onButton = "#FFFFFF";
  } else if (luminance(baseRgb) > 0.36) {
    buttonRgb = ensureContrast(baseRgb, INK_DARK, WHITE, 4.8);
    onButton = "#141311";
  } else {
    buttonRgb = ensureContrast(baseRgb, WHITE, INK_DARK, 4.8);
    onButton = "#FFFFFF";
  }

  const lightTextRgb = ensureContrast(baseRgb, LIGHT_BG, INK_DARK, 4.7);
  const darkTextRgb = ensureContrast(baseRgb, DARK_BG, WHITE, 4.7);

  const result: BotPalette = {
    shape,
    body: shape === "chad" ? "#FF692C" : baseHex,
    accent: baseHex,
    buttonBg: toHex(...buttonRgb),
    onButton,
    accentLight: toHex(...lightTextRgb),
    accentDark: toHex(...darkTextRgb),
  };
  if (bot) paletteCache.set(bot, result);
  else defaultPalette = result;
  return result;
}

/** True when a session was started by a schedule/watch/other bot and must never render `task`. */
export function isNonUserSession(s: Pick<ComputerSessionSummary, "origin" | "task">): boolean {
  if (s.origin && s.origin !== "user") return true;
  return (s.task ?? "").trimStart().startsWith("[SCHEDULED");
}

/** Titles the engine gives a follow-up that ended: "Priya replied", "No reply from Priya". */
const FOLLOW_UP_ENDED = /\b(replied|answered|wrote back)[.!]?$|^(still )?no (reply|answer|word)\b/i;

/** True when the bot came to the person by itself: a catch-up, or news about someone it was waiting for. */
export function isBotFirst(s: Pick<ComputerSessionSummary, "origin" | "title">): boolean {
  if (s.origin === "checkin") return true;
  return s.origin === "promise" && FOLLOW_UP_ENDED.test(s.title?.trim() ?? "");
}

/** A catch-up is a few separate lines. Each gets its own paragraph, so a wrapped line never runs into the next. */
export function catchUpText(text: string): string {
  return text.includes("```") || text.includes("|") ? text : text.replace(/\n+/g, "\n\n");
}

/** What the engine answers when a look found nothing. It is a signal and never something to read. */
const SILENT = "NOTHING_NEW";
const SILENT_ANYWHERE = /[*_`"']*NOTHING_NEW[*_`"'.!]*/g;

export function withoutSilentWord(text: string): string {
  return text.includes(SILENT) ? text.replace(SILENT_ANYWHERE, "").trim() : text;
}

/** The same for a reply still arriving, so the word never shows half written either. */
export function streamedText(text: string): string {
  if (!text) return "";
  // Fast-path multi-KB streaming text: avoid scanning the full buffer or allocating a trimmed copy every frame.
  if (text.length > 256) {
    if (text.indexOf(SILENT, text.length - 64) === -1 && text.lastIndexOf(SILENT, 64) === -1) {
      return text;
    }
    return withoutSilentWord(text);
  }
  const clean = withoutSilentWord(text);
  const start = clean.trim();
  return start && SILENT.startsWith(start) ? "" : clean;
}

/** A run that looked, found nothing and said so. It leaves no trace in the conversation. */
export function isSilentRun(s: Pick<ComputerSession, "origin" | "task" | "status" | "final_reply">): boolean {
  const reply = s.final_reply ?? "";
  return s.status === "done" && isNonUserSession(s) && reply.includes(SILENT) && !withoutSilentWord(reply);
}

/** True when a session was asked by another bot (`origin: "peer"` or legacy `"bot"`). */
export function isPeerSession(s: Pick<ComputerSessionSummary, "origin">): boolean {
  return s.origin === "peer" || s.origin === "bot";
}

export interface PeerResolution {
  peerBot: Bot | null;
  peerName: string;
  /** Optional trailing text after the bot name, e.g. ": check the logs". */
  suffix: string;
}

/** A bot's answer to this one, as against a question from it. */
export function isPeerReply(s: Pick<ComputerSessionSummary, "title">): boolean {
  return /^reply from /i.test(s.title ?? "");
}

/** Resolve the asking bot from a peer-origin session's title so tapping the name can open its room. */
export function resolvePeerSession(
  s: Pick<ComputerSessionSummary, "origin" | "title">,
  bots: Bot[],
): PeerResolution {
  const raw = (s.title ?? "").trim();
  const stripped = raw.replace(/^(?:asked\s+by|reply\s+from|from)\s+/i, "").trim();
  if (!stripped) {
    return { peerBot: null, peerName: "another bot", suffix: "" };
  }

  // Try exact match by name or id first, then prefix match (e.g. "Scout: check logs" or "Scout asked to ...").
  const lower = stripped.toLowerCase();
  const sortedBots = [...bots].sort((a, b) => b.name.length - a.name.length);
  for (const bot of sortedBots) {
    const name = bot.name.trim();
    if (!name) continue;
    const nameLower = name.toLowerCase();
    if (lower === nameLower || lower === bot.id.toLowerCase()) {
      return { peerBot: bot, peerName: name, suffix: "" };
    }
    if (lower.startsWith(nameLower)) {
      const rest = stripped.slice(name.length);
      if (rest === "" || /^[\s:·–—,-]/.test(rest)) {
        return { peerBot: bot, peerName: name, suffix: rest };
      }
    }
  }

  return { peerBot: null, peerName: stripped, suffix: "" };
}

/** Plain label for a scheduled or bot-originated session; never returns the raw internal prompt. */
export function nonUserSessionLabel(s: Pick<ComputerSessionSummary, "origin" | "title" | "task">): string {
  const title = s.title?.trim();
  if (s.origin === "checkin") return title || "Catch-up";
  if (title && isBotFirst(s)) return title;
  if (isPeerSession(s)) {
    if (!title) return "From another bot";
    if (/^(?:asked\s+by|reply\s+from|from)\s+/i.test(title)) return title;
    return `Asked by ${title}`;
  }
  if (title) {
    return /^scheduled\b/i.test(title) ? title : `Scheduled: ${title}`;
  }
  const task = s.task ?? "";
  // Extract quoted routine name from formats like `[SCHEDULED ROUTINE "Check the build"] ...`
  const quoted = task.match(/\[SCHEDULED[^\]]*["“]([^"”]+)["”]/i) ?? task.match(/["“]([^"”]{2,80})["”]/);
  if (quoted?.[1]?.trim()) {
    return `Scheduled: ${quoted[1].trim()}`;
  }
  const bracketed = task.match(/^\[SCHEDULED(?:\s+ROUTINE|\s+WATCH|\s+TASK)?\s*[:–-]?\s*([^\]]+)\]/i);
  if (bracketed?.[1]?.trim()) {
    const clean = bracketed[1].trim().replace(/^["']|["']$/g, "");
    if (clean && !/^(routine|watch|task)$/i.test(clean)) {
      return `Scheduled: ${clean}`;
    }
  }
  return "Scheduled run";
}

const PLAIN_PREVIEW_CACHE_MAX = 256;
const plainPreviewCache = new Map<string, string>();

/** Strip raw markdown markers and long bare URLs for single-line previews and screen-reader announcements. */
export function plainPreview(raw: string, maxLen = 96): string {
  if (!raw) return "";
  const cacheKey = `${maxLen}\0${raw}`;
  const hit = plainPreviewCache.get(cacheKey);
  if (hit !== undefined) {
    plainPreviewCache.delete(cacheKey);
    plainPreviewCache.set(cacheKey, hit);
    return hit;
  }
  let text = raw
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/\*([^*]+)\*/g, "$1")
    .replace(/~~([^~]+)~~/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/^>\s?/gm, "")
    .replace(/https?:\/\/[^\s<>()]+/gi, (url) => extractHost(url) ?? "link")
    .replace(/\s+/g, " ")
    .trim();
  if (maxLen > 0 && text.length > maxLen) {
    text = `${text.slice(0, maxLen - 1).trimEnd()}…`;
  }
  if (plainPreviewCache.size >= PLAIN_PREVIEW_CACHE_MAX) {
    const oldest = plainPreviewCache.keys().next().value;
    if (oldest !== undefined) plainPreviewCache.delete(oldest);
  }
  plainPreviewCache.set(cacheKey, text);
  return text;
}

export function waitKindLabel(kind?: string | null): string {
  if (kind === "t3_thread") return "T3 Code";
  if (kind === "code_thread") return "Code";
  if (kind === "coding_run") return "Coding run";
  if (kind === "bot_job") return "Bot job";
  return kind?.trim() || "Task";
}

export function formatCheckedAgo(unixSec: number, nowSec = Math.floor(Date.now() / 1000)): string {
  if (!unixSec) return "";
  const diff = Math.max(0, nowSec - unixSec);
  if (diff < 60) return `${diff} s ago`;
  if (diff < 3600) return `${Math.floor(diff / 60)} m ago`;
  return `${Math.floor(diff / 3600)} h ago`;
}

export function waitRoomText(wait: Pick<ComputerWait, "kind" | "title" | "status">): string {
  const kindLabel = waitKindLabel(wait.kind);
  const title = plainPreview(wait.title || "", 80);
  if (wait.status === "unreachable") {
    return `Can't reach ${kindLabel} right now. Still trying.`;
  }
  if (wait.status === "needs_you") {
    return title ? `Needs you in ${kindLabel}: ${title}` : `Needs you in ${kindLabel}`;
  }
  return title ? `Watching ${kindLabel}: ${title}` : `Watching ${kindLabel}`;
}

export function waitStatusLabel(wait: Pick<ComputerWait, "kind" | "status">): string {
  const kindLabel = waitKindLabel(wait.kind);
  switch (wait.status) {
    case "waiting":
      return `Watching ${kindLabel}`;
    case "unreachable":
      return `Can't reach ${kindLabel} right now. Still trying.`;
    case "needs_you":
      return `Needs you in ${kindLabel}`;
    case "finished":
      return "Finished";
    case "failed":
      return "Failed";
    case "expired":
      return "Timed out";
    case "cancelled":
      return "Stopped";
    default:
      return wait.status;
  }
}

function extractHost(text: string): string | null {
  const m = text.match(/https?:\/\/([^/\s"']+)/i);
  if (!m?.[1]) return null;
  const host = m[1].replace(/^www\./i, "").toLowerCase();
  if (host.includes("mail.google.com")) return "Gmail";
  if (host.includes("docs.google.com")) return "Google Docs";
  if (host.includes("calendar.google.com")) return "Google Calendar";
  if (host.includes("github.com")) return "GitHub";
  if (host.includes("linkedin.com")) return "LinkedIn";
  if (host.includes("youtube.com")) return "YouTube";
  return host;
}

/** Turn any step/tool call into a plain, human sentence with zero raw tool identifiers. */
export function humanizeStep(toolRaw: string, summaryRaw: string): string {
  const tool = (toolRaw || "").toLowerCase();
  const summary = (summaryRaw || "").trim();
  const host = extractHost(summary);

  if (tool.includes("search_web") || tool.includes("web_search")) {
    const q = summary
      .replace(/^.*?(?:search_web|web_search)[:\s"']*/i, "")
      .replace(/["']+$/g, "")
      .trim();
    if (q && !/^[a-z0-9_]+$/.test(q) && q.length <= 72) return `Searching for “${q}”`;
    return "Searching the web";
  }
  if (tool.includes("web_fetch") || tool.includes("fetch_url")) {
    return host ? `Reading ${host}` : "Reading a web page";
  }
  if (tool.includes("browser") || /open_url|navigate/i.test(summary)) {
    if (host) return `Opening ${host}`;
    // The words the bot aimed at, unless it used a page selector nobody would recognise.
    const aimed = summary.match(/"([^"]+)"/)?.[1]?.trim() ?? "";
    const label = aimed && !/[#.>=[\]{}()]|^[a-z]+(_[a-z]+)+$/.test(aimed) ? aimed : "";
    if (tool.includes("click")) return label ? `Choosing “${label}”` : "Choosing an item on the page";
    if (tool.includes("fill")) return label ? `Filling in “${label}”` : "Filling in the page";
    if (tool.includes("upload")) return label ? `Attaching ${label}` : "Attaching a file";
    if (tool.includes("download")) return "Downloading a file";
    if (tool.includes("batch")) return /fill|press/.test(summary) ? "Filling in the page" : "Working through the page";
    if (/dom|extract|eval/.test(tool)) return "Reading the page";
    if (/"(switch|list)"/.test(summary)) return "Looking through open tabs";
    if (summary.includes('"close"')) return "Closing a tab";
    return "Using the browser";
  }
  if (tool.includes("computer_screen") || tool.includes("screenshot")) {
    return "Looking at the screen";
  }
  if (tool.includes("computer_act")) {
    if (host) return `Opening ${host}`;
    const app = summary.match(/(?:switch_app|open_app|focus_window)\s+"?([^"\n[]+)"?/i);
    if (app?.[1]) return `Switching to ${app[1].trim()}`;
    if (/\btype\b/i.test(summary)) return "Typing on screen";
    if (/\bclick\b/i.test(summary)) return "Clicking on screen";
    if (/\bscroll\b/i.test(summary)) return "Scrolling the page";
    return "Working on screen";
  }
  if (tool.includes("pptx")) return "Preparing slides";
  if (tool.includes("docx")) return "Drafting a document";
  if (tool.includes("xlsx")) return "Building a spreadsheet";
  if (tool.includes("pdf") || tool.includes("doc_")) return "Preparing a document";
  if (tool.includes("memory")) return "Checking saved memory";
  if (tool.includes("schedule") || tool.includes("routine")) return "Updating a promise";
  if (tool.includes("terminal") || tool.includes("bash") || tool.includes("shell")) return "Running a local check";
  if (tool.includes("files") || tool.includes("read") || tool.includes("write") || tool.includes("edit")) {
    return /\b(write|save|create|edit)\b/.test(`${tool} ${summary}`) ? "Saving a file" : "Looking through files";
  }
  if (tool.includes("handoff") || tool.includes("intervention")) return "Waiting for your input";
  if (tool.includes("bot")) return "Checking with another bot";
  if (tool.includes("mail") || tool.includes("gmail")) return "Checking mail";
  if (tool.includes("calendar")) return "Checking calendar";
  if (tool.includes("preview") || tool.includes("canvas")) return "Preparing a preview";
  if (host) return `Checking ${host}`;
  // Strip raw snake_case or mcp__ prefixes if summary itself looks like a readable phrase.
  if (summary && !/^[a-z0-9_.:/-]+$/i.test(summary) && !/mcp__|computer_|doc_|user_/.test(summary)) {
    return summary.length > 96 ? `${summary.slice(0, 93)}…` : summary;
  }
  return "Working on the next step";
}

const CHECK_ORDER = ["missing", "unknown", "confirmed"] as const;
export type CheckState = (typeof CHECK_ORDER)[number];

const EMPTY_CHECKED: { text: string; state: CheckState }[] = [];
const checkedCache = new WeakMap<object, { text: string; state: CheckState }[]>();

/** What was looked at, what needs attention first. A state this version does not know is never a success. */
export function checkedItems(verification?: ComputerSession["verification"] | null): { text: string; state: CheckState }[] {
  if (!verification) return EMPTY_CHECKED;
  const hit = checkedCache.get(verification);
  if (hit) return hit;
  const stateOf = (item: CheckedItem): CheckState =>
    item.state === "confirmed" || item.state === "missing" ? item.state : "unknown";
  const raw = verification.checked;
  if (!raw || raw.length === 0) {
    checkedCache.set(verification, EMPTY_CHECKED);
    return EMPTY_CHECKED;
  }
  const items = raw
    .filter((item) => item?.text?.trim())
    .slice(0, 6)
    .map((item) => ({ text: item.text.trim(), state: stateOf(item) }))
    .sort((a, b) => CHECK_ORDER.indexOf(a.state) - CHECK_ORDER.indexOf(b.state));
  const result = items.length === 0 ? EMPTY_CHECKED : items;
  checkedCache.set(verification, result);
  return result;
}

/**
 * Said beside a finished reply when the record does not back it up. Null when there is nothing to warn about.
 * Looking at the result beats guessing from the steps, so the guesses go once something was checked.
 */
export function unconfirmedNote(verification?: ComputerSession["verification"] | null): string | null {
  if (!verification || verification.verified) return null;
  const note = verification.note ?? "";
  const checks = checkedItems(verification);
  if (checks.length > 0 && !note.startsWith("A tool was denied")) {
    // A file can be there while a send stays unproven. That is a different thing, so it is still said.
    if (!note.startsWith("No send or submit") || checks.some((c) => c.state !== "confirmed")) return null;
  }
  if (note.startsWith("No successful action")) return "No action was recorded for this request. Check before relying on it.";
  if (note.startsWith("No send or submit")) return "Sending was not confirmed. Check the destination before trying again.";
  if (note.startsWith("The last action failed")) return "The last action did not go through. Check the result.";
  if (note.startsWith("A tool was denied")) return "One step was not allowed, so this may be incomplete.";
  return null;
}

/** One calm, truthful sentence explaining why a run stopped; technical details stay in disclosure. */
export function humanizeFailure(session: Pick<ComputerSession, "limit" | "error" | "verification">): string {
  if (session.limit?.sentence?.trim()) return session.limit.sentence.trim();
  const raw = (session.error ?? "").trim();
  if (!raw) return "This stopped before it could finish.";
  if (/^goal unverified\./i.test(raw) || session.verification?.verified === false) {
    return "Couldn’t confirm the result was finished.";
  }
  if (/rate.?limit|429|too many requests/i.test(raw)) {
    return "Paused because the AI service asked to slow down.";
  }
  if (/quota|usage limit|credit|billing|balance/i.test(raw)) {
    return "Stopped because this service reached its usage limit.";
  }
  if (/unauthorized|401|403|sign.?in|auth|api.?key|token expired/i.test(raw)) {
    return "Stopped because this service needs you to sign in again.";
  }
  if (/timed?\s*out|timeout|deadline/i.test(raw)) {
    return "Stopped because the work took too long without progress.";
  }
  if (/enoent|not found on path|command not found|not installed|executable/i.test(raw)) {
    return "Stopped because an engine isn’t ready on this computer.";
  }
  if (/network|econnrefused|dns|fetch failed|connection refused|offline/i.test(raw)) {
    return "Stopped because the connection dropped.";
  }
  if (/cancel/i.test(raw)) {
    return "Stopped before finishing.";
  }
  // If the error is already short, plain prose (no stack trace, JSON, path, or exit code), show it calmly.
  const firstLine = raw.split("\n")[0]?.trim() ?? "";
  const looksTechnical =
    /[{}[\]\\]|exit code|stderr|stdout|stack|at \w+\.|status \d{3}|\/usr\/|\/home\/|Error:|panic/i.test(firstLine);
  if (firstLine && !looksTechnical && firstLine.length <= 130) {
    return firstLine.endsWith(".") ? firstLine : `${firstLine}.`;
  }
  return "This stopped unexpectedly before finishing.";
}

export function formatLimitReset(limit?: ComputerSession["limit"] | null): string | null {
  if (!limit) return null;
  if (limit.reset?.trim()) return limit.reset.trim();
  if (limit.retry_at_unix && Number.isFinite(limit.retry_at_unix) && limit.retry_at_unix > 0) {
    return formatClock(limit.retry_at_unix * 1000);
  }
  return null;
}

export function formatElapsed(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  const rem = s % 60;
  if (m < 60) return rem ? `${m} m ${rem} s` : `${m} m`;
  const h = Math.floor(m / 60);
  const remM = m % 60;
  return remM ? `${h} h ${remM} m` : `${h} h`;
}

const clockFmt = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hour12: false });
const shortDateFmt = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const postedDateFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });

export function formatClock(ms: number): string {
  return clockFmt.format(ms);
}

export function formatNextTime(iso?: string | null): string {
  if (!iso) return "";
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return iso;
  const now = new Date();
  const target = new Date(ts);
  const sameDay =
    now.getFullYear() === target.getFullYear() &&
    now.getMonth() === target.getMonth() &&
    now.getDate() === target.getDate();
  const clock = formatClock(ts);
  if (sameDay) return `at ${clock}`;
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  const isTomorrow =
    tomorrow.getFullYear() === target.getFullYear() &&
    tomorrow.getMonth() === target.getMonth() &&
    tomorrow.getDate() === target.getDate();
  if (isTomorrow) return `tomorrow at ${clock}`;
  return `${shortDateFmt.format(target)} at ${clock}`;
}

/** The time something was posted, with the day when that was not today. */
export function formatPosted(ms: number): string {
  const at = new Date(ms);
  if (at.toDateString() === new Date().toDateString()) return formatClock(ms);
  return `${postedDateFmt.format(at)}, ${formatClock(ms)}`;
}

/** "Waiting for Priya, about Friday practice" */
export function followUpTitle(f: FollowUp, ended = false): string {
  const who = f.who?.trim() || "a reply";
  const about = f.about?.trim().replace(/^about\s+/i, "");
  return `${ended ? "Waited" : "Waiting"} for ${who}${about ? `, about ${about}` : ""}`;
}

export function followUpPlace(f: FollowUp): string | null {
  const where = f.where?.trim();
  return where ? `Looks in ${extractHost(where) ?? where}` : null;
}

/** When it stops looking. Words it cannot read as a date are shown as they came. */
export function followUpUntil(f: FollowUp): string | null {
  const until = f.until;
  if (typeof until === "number") return until > 0 ? formatNextTime(new Date(until * 1000).toISOString()) : null;
  const text = until?.trim();
  if (!text) return null;
  const day = text.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  if (day) {
    const date = new Date(Number(day[1]), Number(day[2]) - 1, Number(day[3]));
    return postedDateFmt.format(date);
  }
  return /^\d{4}-\d{2}-\d{2}T/.test(text) ? formatNextTime(text) : text;
}

export function formatRelativeUnix(unixSec: number): string {
  if (!unixSec) return "";
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSec);
  if (diff < 45) return "just now";
  if (diff < 3600) return `${Math.round(diff / 60)} min ago`;
  if (diff < 86_400) return `${Math.round(diff / 3600)} h ago`;
  return shortDateFmt.format(unixSec * 1000);
}

export function humanizeSchedule(r: ComputerRoutine): string {
  if (r.kind === "once") return "One-time follow-up";
  if (r.kind === "watch") return r.watch_path ? `Watches ${r.watch_path}` : "File watch";
  if (r.kind === "webhook") return "Runs when triggered";
  const s = (r.schedule || "").trim();
  const prefix = r.kind === "feed" ? "Feed watch · " : "";
  if (s === "morning" || s === "0 9 * * *") return `${prefix}Every morning at 09:00`;
  if (s === "weekdays" || s === "0 9 * * 1-5") return `${prefix}Weekdays at 09:00`;
  if (s === "hourly" || s === "0 * * * *") return `${prefix}Every hour`;
  if (s === "every_15m" || s === "*/15 * * * *") return `${prefix}Every 15 minutes`;
  if (s === "nightly" || s === "0 2 * * *") return `${prefix}Every night at 02:00`;
  if (s === "weekly" || s === "0 3 * * 1") return `${prefix}Every Monday`;
  return `${prefix}${cronWords(s) ?? (s || "Scheduled")}`;
}

/** "30 18 * * 1-5" as "Weekdays at 18:30". Null for a line that is not one time on some days. */
function cronWords(cron: string): string | null {
  const m = /^(\d{1,2}) (\d{1,2}) \* \* (\*|[\d,-]+)$/.exec(cron);
  if (!m) return null;
  const at = `${m[2]!.padStart(2, "0")}:${m[1]!.padStart(2, "0")}`;
  const day = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][Number(m[3])];
  const days = m[3] === "*" ? "Every day" : m[3] === "1-5" ? "Weekdays" : /^(0,6|6,0|6,7)$/.test(m[3]!) ? "Weekends" : day ? `Every ${day}` : null;
  return days && `${days} at ${at}`;
}
