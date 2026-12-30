import {
  api,
  type BotCard,
  type BotPage,
  type ComputerSession,
  type DocArtifact,
  type UiPreviewCard,
} from "./api";

const STREAM_EVENTS = [
  "text_reset",
  "text_delta",
  "thought_delta",
  "activity",
  "step",
  "step_failed",
  "artifact",
  "ui_preview",
  "card",
  "page",
  "noted",
  "notice",
  "handoff",
  "needs_human",
  "milestone",
  "aside",
  "said",
  "steer_delivered",
  "done",
] as const;

export interface StreamEventEffect {
  next: ComputerSession;
  openedCanvas: boolean;
  needsRefresh: boolean;
  terminal: boolean;
  card?: BotCard;
  page?: BotPage;
  noted?: string;
}

function jobOf(turn: ComputerSession) {
  return turn.job ?? { milestones: [], asides: [], steers: [] };
}

/** Apply a single decoded SSE event payload from `/api/computer/sessions/{id}/stream` onto a session copy. */
export function applyComputerStreamEvent(
  turn: ComputerSession,
  eventName: string,
  ev: Record<string, unknown>,
): StreamEventEffect {
  const kind = String(ev.kind ?? ev.type ?? eventName);
  let next = turn;
  let openedCanvas = false;
  let needsRefresh = false;
  let terminal = false;
  let cardOut: BotCard | undefined;
  let pageOut: BotPage | undefined;
  let notedOut: string | undefined;

  if (kind === "text_reset") {
    if (turn.stream_text) next = { ...turn, stream_text: "" };
  } else if (kind === "text_delta" && typeof ev.text === "string" && ev.text) {
    next = { ...turn, stream_text: (turn.stream_text || "") + ev.text };
  } else if (kind === "thought_delta" && typeof ev.thought === "string" && ev.thought) {
    next = { ...turn, stream_thought: (turn.stream_thought || "") + ev.thought };
  } else if (kind === "activity") {
    const line = String(ev.summary ?? ev.activity ?? "").trim();
    if (line && turn.agents.length > 0) {
      const targetAgent = typeof ev.agent === "string" ? ev.agent : "main";
      let matched = false;
      const agents = turn.agents.map((a, idx) => {
        if (a.id === targetAgent || (targetAgent === "main" && idx === 0)) {
          matched = true;
          return { ...a, activity: [...a.activity.slice(-19), line] };
        }
        return a;
      });
      if (matched) next = { ...turn, agents };
    }
  } else if (kind === "step") {
    const nested = ev.step as
      | { seq: number; ts: number; agent: string; tool: string; summary: string; ok: boolean }
      | undefined;
    const step = nested ?? {
      seq: Number(ev.seq ?? turn.steps.length + 1),
      ts: Math.floor(Date.now() / 1000),
      agent: String(ev.agent ?? "main"),
      tool: String(ev.tool ?? "tool"),
      summary: String(ev.summary ?? ""),
      ok: ev.ok === undefined ? true : Boolean(ev.ok),
    };
    const idx = turn.steps.findIndex((s) => s.seq === step.seq);
    if (idx >= 0) {
      const prev = turn.steps[idx]!;
      if (
        prev.ts !== step.ts ||
        prev.agent !== step.agent ||
        prev.tool !== step.tool ||
        prev.summary !== step.summary ||
        prev.ok !== step.ok
      ) {
        const steps = turn.steps.slice();
        steps[idx] = step;
        next = { ...turn, steps };
      }
    } else {
      next = { ...turn, steps: [...turn.steps, step] };
    }
  } else if (kind === "step_failed" && typeof ev.seq === "number") {
    const idx = turn.steps.findIndex((s) => s.seq === ev.seq);
    if (idx >= 0 && turn.steps[idx]!.ok) {
      const steps = turn.steps.slice();
      steps[idx] = { ...steps[idx]!, ok: false };
      next = { ...turn, steps };
    }
  } else if (kind === "artifact" && ev.artifact) {
    const art = ev.artifact as DocArtifact;
    const arts = [...(turn.artifacts ?? []).filter((a) => a.id !== art.id), art];
    next = { ...turn, artifacts: arts };
  } else if (kind === "ui_preview") {
    const card = (ev.preview ?? ev.ui_preview) as UiPreviewCard | undefined;
    if (card) {
      const previews = [...(turn.ui_previews ?? []).filter((p) => p.id !== card.id), card];
      next = { ...turn, ui_previews: previews };
      openedCanvas = true;
    }
  } else if (kind === "handoff" || kind === "needs_human") {
    const ho = (ev.handoff as ComputerSession["handoff"] | undefined) ?? turn.handoff;
    next = { ...turn, status: "needs_human", handoff: ho ?? null };
    needsRefresh = true;
  } else if (kind === "milestone" && typeof ev.summary === "string" && ev.summary) {
    const job = jobOf(turn);
    const seq = Number(ev.seq ?? job.milestones.length + 1);
    if (!job.milestones.some((m) => m.seq === seq)) {
      const milestone = {
        seq,
        ts: Math.floor(Date.now() / 1000),
        text: ev.summary,
        kind: typeof ev.status === "string" ? ev.status : "progress",
      };
      next = { ...turn, job: { ...job, milestones: [...job.milestones.slice(-39), milestone] } };
    }
  } else if (kind === "said" && typeof ev.text === "string") {
    const job = jobOf(turn);
    const said = job.said ?? [];
    const ts = Number(ev.seq ?? Math.floor(Date.now() / 1000));
    if (!said.some((m) => m.ts === ts && m.text === ev.text)) {
      next = { ...turn, job: { ...job, said: [...said, { ts, text: ev.text }] } };
    }
  } else if (kind === "aside" && typeof ev.text === "string") {
    const job = jobOf(turn);
    const question = String(ev.summary ?? "");
    if (!job.asides.some((a) => a.question === question && a.answer === ev.text)) {
      const aside = { ts: Math.floor(Date.now() / 1000), question, answer: ev.text, source: "digest" };
      next = { ...turn, job: { ...job, asides: [...job.asides, aside] } };
    }
  } else if (kind === "steer_delivered") {
    const job = jobOf(turn);
    if (job.steers.some((s) => s.state === "queued")) {
      const steers = job.steers.map((s) => (s.state === "queued" ? { ...s, state: "delivered" } : s));
      next = { ...turn, job: { ...job, steers } };
    }
  } else if (kind === "card") {
    if (ev.card) cardOut = ev.card as BotCard;
    else needsRefresh = true;
  } else if (kind === "page") {
    if (ev.page) pageOut = ev.page as BotPage;
    else needsRefresh = true;
  } else if (kind === "noted") {
    const raw =
      typeof ev.text === "string" && ev.text.trim()
        ? ev.text.trim()
        : typeof ev.summary === "string" && ev.summary.trim()
          ? ev.summary.trim()
          : typeof (ev.noted as { content?: unknown; text?: unknown } | undefined)?.content === "string"
            ? String((ev.noted as { content?: string }).content).trim()
            : typeof (ev.noted as { text?: unknown } | undefined)?.text === "string"
              ? String((ev.noted as { text?: string }).text).trim()
              : "";
    if (raw) notedOut = raw.replace(/^Noted:\s*/i, "");
  } else if (kind === "done") {
    terminal = true;
    needsRefresh = true;
  }

  return {
    next,
    openedCanvas,
    needsRefresh,
    terminal,
    ...(cardOut ? { card: cardOut } : {}),
    ...(pageOut ? { page: pageOut } : {}),
    ...(notedOut ? { noted: notedOut } : {}),
  };
}

/** Subscribe to both named (`snapshot`, `text_delta`, …) and default SSE events for one session. */
export function subscribeComputerStream(
  sessionId: string,
  handlers: {
    onSnapshot: (snap: ComputerSession) => void;
    onEvent: (eventName: string, data: Record<string, unknown>) => void;
    onError?: () => void;
  },
): () => void {
  if (typeof EventSource === "undefined") return () => {};
  const es = new EventSource(api.computerSessionStreamUrl(sessionId));

  es.addEventListener("snapshot", (ev) => {
    try {
      const snap = JSON.parse((ev as MessageEvent<string>).data) as ComputerSession;
      if (snap && snap.id) handlers.onSnapshot(snap);
    } catch {
      // Ignore malformed snapshot frame
    }
  });

  const handleNamed = (eventName: string) => (ev: Event) => {
    try {
      const data = JSON.parse((ev as MessageEvent<string>).data) as Record<string, unknown>;
      handlers.onEvent(eventName, data);
    } catch {
      // Ignore keepalive / malformed chunk
    }
  };

  for (const name of STREAM_EVENTS) {
    es.addEventListener(name, handleNamed(name));
  }
  es.onmessage = (ev) => {
    try {
      const data = JSON.parse(ev.data) as Record<string, unknown>;
      const kind = String(data.kind ?? data.type ?? "message");
      if (kind === "snapshot" && typeof data.id === "string") {
        handlers.onSnapshot(data as unknown as ComputerSession);
      } else {
        handlers.onEvent(kind, data);
      }
    } catch {
      // Ignore keepalive
    }
  };
  if (handlers.onError) {
    es.onerror = () => handlers.onError?.();
  }

  return () => es.close();
}
