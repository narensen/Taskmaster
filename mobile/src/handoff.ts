import type { ComputerSessionSummary } from "./types";

/**
 * Pure rules shared by the cloud chat, the native bot chat and the computer
 * screen. Keeping these decisions here ensures both surfaces scope every
 * response to the exact awaiting handoff and never leak reload/secret/blocked
 * edge cases into individual views.
 */

export const MAIN_BOT = "taskmaster-pa";
export const SECRET_HANDOFF_NOTICE =
  "Enter secrets on your computer. They never pass through the relay.";
export const STALE_FRAME_NOTICE = "Wait for a fresh desktop image.";
export const HANDOFF_FRAME_MAX_AGE_MS = 6000;

export type SessionHandoff = NonNullable<ComputerSessionSummary["handoff"]>;

export interface HandoffView {
  sessionId: string;
  id: string;
  /** Stable per session + handoff. Local inputs reset when this changes. */
  scope: string;
  category: string;
  reason: string;
  instructions: string;
  secret: boolean;
  options: string[];
  /** Blocked with no choices offers returning control to the bot. */
  canReturn: boolean;
  /** Non-secret replies without choices use the inline/composer reply. */
  canReply: boolean;
}

export interface HandoffAction {
  sessionId: string;
  handoffId: string;
  scope: string;
  note?: string;
}

export const TERMINAL_SESSION_STATUSES = ["done", "failed", "cancelled"] as const;

export function isTerminalSession(session: Pick<ComputerSessionSummary, "status">): boolean {
  return (TERMINAL_SESSION_STATUSES as readonly string[]).includes(session.status);
}

/** A session still showing a handoff prompt (also used for list badges). */
export function isWaitingSession(
  session: Pick<ComputerSessionSummary, "status" | "handoff"> | null | undefined
): boolean {
  return session?.status === "needs_human" && Boolean(session.handoff);
}

function cleanOptions(options: readonly string[] | undefined): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const raw of options ?? []) {
    if (typeof raw !== "string") continue;
    const value = raw.trim();
    if (!value || seen.has(value)) continue;
    seen.add(value);
    out.push(value);
  }
  return out;
}

/**
 * The actionable view of a session's handoff. Returns null when there is no
 * handoff or the handoff has no usable id (an unscoped action must never be
 * sent).
 */
export function handoffView(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined
): HandoffView | null {
  if (!session || !isWaitingSession(session) || !session.handoff) return null;
  const sessionId = typeof session.id === "string" ? session.id : "";
  const id = typeof session.handoff.id === "string" ? session.handoff.id.trim() : "";
  if (!sessionId || !id) return null;
  const category = session.handoff.category || "";
  const secret = category === "secret";
  const options = secret ? [] : cleanOptions(session.handoff.options);
  const scope = `${sessionId}:${id}`;
  const canReturn = !secret && category === "blocked" && options.length === 0;
  return {
    sessionId,
    id,
    scope,
    category,
    reason: session.handoff.reason || "",
    instructions: session.handoff.instructions || "",
    secret,
    options,
    canReturn,
    canReply: !secret && !canReturn && options.length === 0,
  };
}

/** Scoped key for resetting stale local input when a handoff changes. */
export function handoffScope(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined
): string {
  return handoffView(session)?.scope ?? "";
}

/**
 * Clear reply/typed/steer state only when a previous handoff scope is replaced
 * or ends. Initial mount (and a fresh handoff arriving with no predecessor)
 * leaves ordinary composer input alone.
 */
export function shouldResetHandoffInput(previousScope: string, nextScope: string): boolean {
  return Boolean(previousScope) && previousScope !== nextScope;
}

/** True while a response still targets the session's current handoff. */
export function handoffStillCurrent(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined,
  action: Pick<HandoffAction, "sessionId" | "handoffId" | "scope"> | null | undefined
): boolean {
  if (!action) return false;
  const view = handoffView(session);
  return Boolean(
    view &&
      view.sessionId === action.sessionId &&
      view.id === action.handoffId &&
      view.scope === action.scope
  );
}

export function handoffOptionAction(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined,
  option: string
): HandoffAction | null {
  const view = handoffView(session);
  if (!view || view.secret) return null;
  if (typeof option !== "string" || !view.options.includes(option)) return null;
  return {
    sessionId: view.sessionId,
    handoffId: view.id,
    scope: view.scope,
    note: option,
  };
}

export function handoffReplyAction(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined,
  text: string
): HandoffAction | null {
  const view = handoffView(session);
  if (!view || !view.canReply) return null;
  const note = typeof text === "string" ? text.trim() : "";
  if (!note) return null;
  return {
    sessionId: view.sessionId,
    handoffId: view.id,
    scope: view.scope,
    note,
  };
}

/**
 * A composer/voice reply for a waiting session. When options are present only
 * an exact option may be sent; secrets never accept relay text.
 */
export function handoffComposerAction(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined,
  text: string
): HandoffAction | null {
  const view = handoffView(session);
  if (!view || view.secret) return null;
  const clean = typeof text === "string" ? text.trim() : "";
  if (!clean) return null;
  if (view.options.length > 0) {
    const match = view.options.find((option) => option === clean);
    return match ? handoffOptionAction(session, match) : null;
  }
  return handoffReplyAction(session, clean);
}

export function handoffReturnAction(
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined
): HandoffAction | null {
  const view = handoffView(session);
  if (!view || view.secret || !view.canReturn) return null;
  return {
    sessionId: view.sessionId,
    handoffId: view.id,
    scope: view.scope,
  };
}

export interface FreshFrameInput {
  session: Pick<ComputerSessionSummary, "id" | "status" | "handoff"> | null | undefined;
  handoffId?: string | null;
  /** Scope recorded when the frame arrived; must match the current handoff. */
  frameScope: string | null;
  receivedAt?: number | null;
  now?: number;
  online?: boolean;
  busy?: boolean;
  maxAgeMs?: number;
}

/**
 * Safe fresh frame eligibility for a handoff-bound desktop action: the session
 * must still await a non-secret handoff, the frame must belong to that scoped
 * handoff, and it must have arrived within the freshness window.
 */
export function freshFrameEligible(input: FreshFrameInput): boolean {
  if (input.online === false || input.busy) return false;
  const view = handoffView(input.session);
  if (!view || view.secret) return false;
  if (input.handoffId != null && view.id !== input.handoffId) return false;
  if (input.frameScope !== view.scope) return false;
  return freshDesktopFrame(input.receivedAt ?? 0, input.now ?? Date.now(), input.maxAgeMs);
}

export function freshDesktopFrame(receivedAt: number, now: number, limit = HANDOFF_FRAME_MAX_AGE_MS) {
  if (!Number.isFinite(receivedAt) || receivedAt <= 0) return false;
  if (!Number.isFinite(now)) return false;
  const age = now - receivedAt;
  return age >= 0 && age < limit;
}

/** The bot that owns a computer session. */
export function botIdForSession(
  session: Pick<ComputerSessionSummary, "bot_id"> | null | undefined
): string {
  const id = typeof session?.bot_id === "string" ? session.bot_id.trim() : "";
  return id || MAIN_BOT;
}

export interface SessionConversation {
  bot: string;
  session: string;
}

/** Cloud/native conversation target for a session, preserving its exact id. */
export function sessionConversation(
  session: Pick<ComputerSessionSummary, "id" | "bot_id"> | null | undefined
): SessionConversation {
  return {
    bot: botIdForSession(session),
    session: typeof session?.id === "string" ? session.id : "",
  };
}

export interface SessionOpenRequest {
  bot: string;
  /** Left out for the bot's latest conversation. */
  session?: string;
  /** A coding thread instead of a bot's chat. `bot` is empty then. */
  code?: string;
  nonce: number;
}

/** The chat a notification is about, from the address it carries: `/?bot=scout&turn=comp-1`, or `/code/<thread>`. */
export function chatOf(path: unknown): { bot: string; session?: string; code?: string } | null {
  const thread = typeof path === "string" ? /^\/code\/([\w-]+)$/.exec(path)?.[1] : undefined;
  if (thread) return { bot: "", code: thread };
  if (typeof path !== "string" || !path.startsWith("/?")) return null;
  const query = new Map(path.slice(2).split("&").map((part) => {
    const [key = "", value = ""] = part.split("=");
    try { return [key, decodeURIComponent(value)] as const; } catch { return [key, ""] as const; }
  }));
  const bot = query.get("bot");
  return bot ? { bot, session: query.get("turn") || undefined } : null;
}

/** Native-to-phone-shell request to open the owning bot at this exact session. */
export function sessionOpenRequest(
  session: Pick<ComputerSessionSummary, "id" | "bot_id">,
  nonce = Date.now()
): SessionOpenRequest {
  return { ...sessionConversation(session), nonce };
}
