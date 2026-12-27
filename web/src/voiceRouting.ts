/**
 * Shared spoken-turn routing, progress-cue matching, sentence splitting, and monochrome voice
 * status formatting for web chat, desktop, and Orb (`docs/voice-assistant-plan.md` Sections 3 & 7.2).
 */

export type SpokenTurnAction =
  | "barge_in_only"
  | "wake_ignored"
  | "wake_ack"
  | "block_secret"
  | "tap_required_to_send"
  | "send_draft_now"
  | "draft_action"
  | "confirm_cancel"
  | "cancel_confirmed"
  | "steer"
  | "ask"
  | "start_task";

export interface SpokenTurnInput {
  text: string;
  is_speaking?: boolean;
  job_status?: string;
  secret_handoff?: boolean;
  pending_cancel_confirm?: boolean;
  voice_send_enabled?: boolean;
  has_open_draft?: boolean;
  draft_changed_since_readback?: boolean;
  multi_recipient_or_money?: boolean;
  via_push_to_talk?: boolean;
  ms_since_readback?: number | null;
  wake_word?: string;
}

export interface SpokenTurnRoute {
  action: SpokenTurnAction;
  payload: string;
  spoken_prompt?: string;
  progress_only: boolean;
}

const PROGRESS_CUES = [
  "progress",
  "progresd",
  "status",
  "update",
  "what are you doing",
  "what r u doing",
  "wyd",
  "where are you",
  "how far",
  "how's it going",
  "hows it going",
  "how is it going",
  "eta",
  "done yet",
  "are you done",
  "still working",
  "what's happening",
  "whats happening",
  "what are you on",
  "what step",
  "stuck",
  "yo",
];

export function isProgressQuestion(q: string): boolean {
  const low = q
    .trim()
    .toLowerCase()
    .replace(/[.!?]+$/, "")
    .trim();
  if (!low) return true;
  const words = low.split(/[^a-z0-9]+/).filter(Boolean);
  return PROGRESS_CUES.some((cue) => (cue.length <= 3 ? words.includes(cue) : low.includes(cue)));
}

export function matchWakeWord(transcript: string, wakeWord: string): string | null {
  const wakeTokens = (wakeWord.toLowerCase().match(/[a-z0-9]+/g) ?? []);
  if (!wakeTokens.length) return transcript.trim();
  const matches = [...transcript.matchAll(/[a-z0-9]+/gi)];
  if (matches.length < wakeTokens.length) return null;
  for (let i = 0; i < wakeTokens.length; i++) {
    if (matches[i]![0].toLowerCase() !== wakeTokens[i]) return null;
  }
  const last = matches[wakeTokens.length - 1]!;
  const endIdx = (last.index ?? 0) + last[0].length;
  return transcript
    .slice(endIdx)
    .replace(/^[\s,.:;!?-]+/, "")
    .trim();
}

export function classifySpokenTurn(input: SpokenTurnInput): SpokenTurnRoute {
  const initialRaw = input.text.trim();
  const initialLow = initialRaw
    .toLowerCase()
    .replace(/[.!?]+$/, "")
    .trim();

  if (
    input.is_speaking &&
    ["stop", "wait", "hold on", "pause", "quiet", "shut up", "stop talking"].includes(initialLow)
  ) {
    return { action: "barge_in_only", payload: "", progress_only: false };
  }

  let raw = initialRaw;
  const wake = input.wake_word?.trim() ?? "";
  if (!input.via_push_to_talk && !input.pending_cancel_confirm && wake) {
    const stripped = matchWakeWord(initialRaw, wake);
    if (stripped === null) {
      return { action: "wake_ignored", payload: "", progress_only: false };
    }
    if (!stripped) {
      return { action: "wake_ack", payload: "", spoken_prompt: "Yes?", progress_only: false };
    }
    raw = stripped;
  }

  const low = raw
    .toLowerCase()
    .replace(/[.!?]+$/, "")
    .trim();

  const secretCues = [
    "password",
    "passcode",
    "one time code",
    "otp",
    "2fa",
    "two factor",
    "api key",
    "secret key",
    "access token",
    "pin code",
  ];
  if (input.secret_handoff || secretCues.some((cue) => low.includes(cue))) {
    return {
      action: "block_secret",
      payload: "",
      spoken_prompt: "I've put it on your screen.",
      progress_only: false,
    };
  }

  if (input.pending_cancel_confirm) {
    if (
      ["yes", "yeah", "yep", "confirm", "stop it", "stop the job", "cancel it", "cancel the job"].includes(low)
    ) {
      return {
        action: "cancel_confirmed",
        payload: raw,
        spoken_prompt: "Stopping the job.",
        progress_only: false,
      };
    }
    if (["no", "nope", "keep going", "never mind", "continue"].includes(low)) {
      return {
        action: "ask",
        payload: "progress",
        spoken_prompt: "Keeping the job running.",
        progress_only: true,
      };
    }
  }

  if (input.has_open_draft) {
    if (
      low.includes("read it back") ||
      low.includes("read back") ||
      low.startsWith("shorten") ||
      low.includes("discard") ||
      low.startsWith("draft ") ||
      low.startsWith("edit ")
    ) {
      return { action: "draft_action", payload: raw, progress_only: false };
    }
    const sendIntent =
      low === "send it now" ||
      low === "send it" ||
      low === "post it" ||
      low === "publish it" ||
      low === "submit it" ||
      (low === "yes" && input.ms_since_readback != null);
    if (sendIntent) {
      const withinWindow = input.ms_since_readback != null && input.ms_since_readback <= 15_000;
      if (
        input.voice_send_enabled &&
        input.via_push_to_talk &&
        !input.multi_recipient_or_money &&
        !input.draft_changed_since_readback &&
        withinWindow &&
        low === "send it now"
      ) {
        return {
          action: "send_draft_now",
          payload: raw,
          spoken_prompt: "Sending now.",
          progress_only: false,
        };
      }
      return {
        action: "tap_required_to_send",
        payload: raw,
        spoken_prompt: "Sending needs a tap on the card.",
        progress_only: false,
      };
    }
  }

  if (input.job_status === "running") {
    if (
      ["cancel the job", "stop the job", "abort the job", "cancel task", "stop working"].includes(low)
    ) {
      return {
        action: "cancel_confirmed",
        payload: raw,
        spoken_prompt: "Stopping the job.",
        progress_only: false,
      };
    }
    if (["stop", "cancel", "wait"].includes(low)) {
      return {
        action: "confirm_cancel",
        payload: raw,
        spoken_prompt: "Stop the job, yes?",
        progress_only: false,
      };
    }
    const steerPrefix = /^(\/steer\s+|steer:\s*|steer\s+)/i.exec(raw);
    if (steerPrefix) {
      const clean = raw.slice(steerPrefix[0].length).trim();
      if (clean) {
        return { action: "steer", payload: clean, progress_only: false };
      }
    }
    const steerCues = [
      "also ",
      "instead ",
      "skip ",
      "change ",
      "focus on ",
      "switch to ",
      "don't ",
      "do not ",
      "make sure ",
    ];
    if (steerCues.some((cue) => low.startsWith(cue))) {
      return { action: "steer", payload: raw, progress_only: false };
    }
    return { action: "ask", payload: raw, progress_only: isProgressQuestion(raw) };
  }

  return { action: "start_task", payload: raw, progress_only: false };
}

/** Split spoken text into concise clauses so sentence 1 synthesizes & plays immediately. */
export function splitSpeechSentences(text: string): string[] {
  const clean = text.replace(/\s+/g, " ").trim();
  if (!clean) return [];
  const out: string[] = [];
  let buf = "";
  for (let i = 0; i < clean.length; i++) {
    const ch = clean[i]!;
    buf += ch;
    const next = clean[i + 1];
    if (
      (ch === "." || ch === "!" || ch === "?") &&
      (next === undefined || /\s/.test(next)) &&
      buf.trim().length >= 18
    ) {
      const s = buf.trim();
      if (s) out.push(s);
      buf = "";
    }
  }
  const tail = buf.trim();
  if (tail) out.push(tail);
  return out;
}

/** The first words matter most: a long first sentence is spoken up to a natural pause while the rest is being made. */
const FIRST_PIECE = 70;
export function speechPieces(text: string): string[] {
  const all = splitSpeechSentences(text);
  const first = all[0];
  if (!first || first.length <= FIRST_PIECE) return all;
  let cut = -1;
  for (const m of first.matchAll(/[,;:](?=\s)|\s(?=(?:and|but|so|because|which|while|then)\s)/g)) {
    const at = m.index + (m[0].trim() ? 1 : 0);
    if (at > FIRST_PIECE + 10) break;
    // A pause after a word or two sounds broken, and so does a scrap left over at the end.
    if (at >= 18 && first.length - at >= 14) cut = at;
  }
  return cut < 0 ? all : [first.slice(0, cut).trim(), first.slice(cut).trim(), ...all.slice(1)];
}

/** Written text as somebody would say it: no markup, addresses, tables or pictures, and a pause after each line. */
export function speakable(raw: string): string {
  const said = raw
    .replace(/```[\s\S]*?(?:```|$)/g, "\n")
    .replace(/^\s*\|.*\|\s*$/gm, "")
    .replace(/!\[([^\]]*)\]\([^)]+\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/https?:\/\/(?:www\.)?([^\s/)]+)\S*/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/(?:[\w.@-]+\/){2,}([\w.-]+)/g, "$1")
    .replace(/^\s{0,3}(?:#{1,6}|>|[-*+•]|\d+[.)])\s+/gm, "")
    .replace(/\s*(?:→|=>|->)\s*/g, " to ")
    .replace(/\s+[—–]\s+/g, ", ")
    .replace(/(\*{1,3}|~~)(\S[^*~\n]*?)\1/g, "$2")
    .replace(/_+/g, " ")
    // Written out, because not every phone knows the short names for these.
    .replace(/[\u{1F000}-\u{1FAFF}\u{2600}-\u{27BF}\u{2B00}-\u{2BFF}\u{2300}-\u{23FF}]|\u{FE0F}|\u{200D}|\u{20E3}/gu, "")
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => /[^\s.,;:!?'"()|*#>=+-]/.test(l))
    .map((l) => (/[.!?:;,]["”’)]?$/.test(l) ? l : `${l}.`))
    .join(" ")
    .replace(/\s+/g, " ")
    .trim();
  if (said.length <= 1800) return said;
  const cut = said.slice(0, 1800);
  return cut.slice(0, Math.max(cut.lastIndexOf(". "), cut.lastIndexOf("? "), cut.lastIndexOf("! "), 900) + 1).trim();
}

/** Monochrome plain-text voice state line shown on job cards and overlays (no pills). */
export function formatVoiceStateLine(
  phase: "idle" | "listening" | "processing" | "speaking",
  cloudFallback: boolean,
): string | null {
  if (phase === "idle" && !cloudFallback) return null;
  if (phase === "idle") return "Voice: cloud fallback";
  const base =
    phase === "listening"
      ? "Voice: listening"
      : phase === "processing"
        ? "Voice: thinking"
        : "Voice: speaking";
  return cloudFallback ? `${base} · cloud fallback` : base;
}
