// T3 Code-inspired Run Flow: crisp live headlines, glimpses of reasoning (never raw response
// walls), click-to-inspect activity & accessed files for Master and every Worker, and a clean
// Overall Plan card under Master showing worker delegation and phases.

import { createContext, memo, useCallback, useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Brain,
  ChevronRight,
  Circle,
  CircleAlert,
  CircleCheck,
  CircleDot,
  CircleX,
  FileText,
  GitFork,
  Globe,
  Hammer,
  ListChecks,
  RotateCcw,
  Search,
  Square,
  SquareTerminal,
} from "lucide-react";
import { api, followCommandOutput, type DiffStat, type DiffStats, type PendingInteraction, type Phase, type Plan, type RunDetail, type ToolApproval } from "../api";
import { tokens, usd } from "../format";
import { KnownPath, Rich, looksLikePath } from "../paths";
import { GlobFiles } from "./GlobFiles";
import { ReadAloudButton } from "../components/ReadAloudButton";
import { SemanticLink } from "../components/SemanticLink";
import { InteractionCard } from "./InteractionCard";
import { RunMarkdown } from "./RunMarkdown";
import { isAgentUnit, unitPrefix, type Call, type Item, type SubagentRef, type Surface, type ToolItem } from "./model";

export function subagentRoute(runId: string, agentId: string): string {
  return `/runs/${encodeURIComponent(runId)}/subagents/${encodeURIComponent(agentId)}`;
}

export function botSubagentRoute(sessionId: string, agentId: string): string {
  return `/bots/subagents/${encodeURIComponent(sessionId)}/${encodeURIComponent(agentId)}`;
}

/** Optional handler provided by RunView/Bots so inline subagent links open in the right inspector without leaving the parent chat. */
export const SubagentInspectContext = createContext<((agentId: string) => void) | null>(null);

export const SubagentInlineLink = memo(function SubagentInlineLink({
  runId,
  subagent,
  onInspect,
}: {
  runId: string;
  subagent: SubagentRef;
  onInspect?: (agentId: string) => void;
}) {
  const ctxInspect = useContext(SubagentInspectContext);
  const handler = onInspect ?? ctxInspect;
  const k = (subagent.kind ?? "").toLowerCase();
  const variant =
    k === "research"
      ? "research"
      : k === "review"
        ? "review"
        : k === "test" || k === "implementation"
          ? "test"
          : "agent";
  const failed = subagent.state === "failed";
  const meta = subagent.state === "working" ? "running" : failed ? "failed" : undefined;

  return (
    <SemanticLink
      kind="agent"
      variant={variant}
      label={subagent.title}
      meta={meta}
      failed={failed}
      to={subagentRoute(runId, subagent.id)}
      onClick={handler ? () => handler(subagent.id) : undefined}
      className={`subagent-inline-link state-${subagent.state ?? "done"}`}
      testId="subagent-inline-link"
      title={handler ? `Inspect ${subagent.title} in side panel` : `Open subagent ${subagent.title} in its own page`}
    />
  );
});

const VERB: [RegExp, string, "read" | "edit" | "run" | "search" | "look"][] = [
  [/edit|write|patch|strreplace|apply_patch|create_file|replace/, "Edit", "edit"],
  [/bash|shell|command|exec|terminal|run_code/, "Run", "run"],
  [/search|grep|find|rg\b|glob/, "Search", "search"],
  [/computer_screen|computer_act|browser_(?:tabs|dom|click|fill|eval)/, "Desktop", "look"],
  [/browser|preview|screenshot|navigate/, "Look", "look"],
  [/read|cat\b|open|view|list/, "Read", "read"],
];

function verbOf(name: string): { label: string; kind: "read" | "edit" | "run" | "search" | "look" } {
  const n = name.toLowerCase();
  for (const [re, label, kind] of VERB) if (re.test(n)) return { label, kind };
  return { label: name, kind: "read" };
}

function Glyph({ kind }: { kind: "read" | "edit" | "run" | "search" | "look" }) {
  const Icon =
    kind === "edit" ? Hammer : kind === "run" ? SquareTerminal : kind === "search" ? Search : kind === "look" ? Globe : FileText;
  return <Icon size={13} strokeWidth={1.75} aria-hidden />;
}

/** Strip internal planner protocol tags (<tm_plan>, <plan>) and raw JSON plan payloads from stream prose. */
export function sanitizeStreamProse(raw: string): string {
  if (!raw) return "";
  let clean = raw
    .replace(/<tm_plan\b[^>]*>[\s\S]*?(?:<\/tm_plan>|$)/gi, "")
    .replace(/<plan\b[^>]*>[\s\S]*?(?:<\/plan>|$)/gi, "")
    .replace(/```json\s*\{[\s\S]*?"(?:contracts|pages|units)"[\s\S]*?```/gi, "");

  // Drop bare top-level JSON plan objects/arrays that leaked outside <tm_plan> tags.
  const trimmed = clean.trim();
  if (
    (trimmed.startsWith("{") && (trimmed.includes("\"owned_glob\"") || trimmed.includes("\"contracts\"") || trimmed.includes("\"pages\""))) ||
    (trimmed.startsWith("[") && trimmed.includes("\"failure\""))
  ) {
    const firstBrace = clean.indexOf(trimmed.startsWith("{") ? "{" : "[");
    clean = clean.slice(0, firstBrace);
  }
  return clean.replace(/\n{3,}/g, "\n\n").trim();
}

function formatShortClock(iso: string | null): string | null {
  if (!iso) return null;
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return null;
  return new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

/** The first line of a thought, short enough to stand in for the block once it is done. */
export function thinkTitle(text: string): string {
  const line = text
    .trim()
    .split("\n")
    .map((s) => s.trim())
    .find(Boolean);
  if (!line) return "Reasoning";
  return line.length > 96 ? `${line.slice(0, 95).trimEnd()}…` : line;
}

function stepSeconds(call: Call, index: number): string | null {
  const item = call.items[index];
  if (!item) return null;
  const next = call.items[index + 1]?.at ?? call.end?.at;
  if (!next) return null;
  const ms = Date.parse(next) - Date.parse(item.at);
  if (!Number.isFinite(ms) || ms < 0) return null;
  if (ms < 1000) return `${Math.max(1, Math.round(ms))}ms`;
  const s = ms / 1000;
  return `${s.toFixed(s < 10 ? 1 : 0)}s`;
}

/** A path the e key can open: the latest tool target that names a file. */
export function fileTarget(surface: Surface): string | null {
  if (surface.summary.editedFiles.length) return surface.summary.editedFiles[surface.summary.editedFiles.length - 1]!;
  if (surface.summary.readFiles.length) return surface.summary.readFiles[surface.summary.readFiles.length - 1]!;
  for (let c = surface.calls.length - 1; c >= 0; c--) {
    const call = surface.calls[c];
    if (!call) continue;
    for (let i = call.items.length - 1; i >= 0; i--) {
      const item = call.items[i];
      if (item?.t === "tool" && item.target && looksLikePath(item.target.split(/\s+/)[0] ?? "")) {
        return item.target.split(/\s+/)[0]!;
      }
    }
  }
  return null;
}

export function statusWord(surface: Surface, phase: Phase | undefined): string {
  if (surface.id === "master" && phase === "planning" && surface.state !== "failed") return "planning";
  if (surface.id === "master" && phase === "awaiting_approval" && surface.state !== "failed") return "asking";
  if (surface.state === "working") return "working";
  if (surface.state === "stopped") return "stopped";
  if (surface.state === "failed") return "failed";
  if (surface.state === "done") return "done";
  return "waiting";
}

export function StatusGlyph({ state }: { state: string }) {
  if (state === "working" || state === "planning") {
    return <CircleDot size={14} strokeWidth={1.75} className="agent-ico working" aria-hidden />;
  }
  if (state === "done") {
    return <CircleCheck size={14} strokeWidth={1.75} className="agent-ico done" aria-hidden />;
  }
  if (state === "failed") {
    return <CircleX size={14} strokeWidth={1.75} className="agent-ico failed" aria-hidden />;
  }
  if (state === "asking") {
    return <CircleAlert size={14} strokeWidth={1.75} className="agent-ico asking" aria-hidden />;
  }
  if (state === "stopped") {
    return <Square size={10} strokeWidth={2} className="agent-ico stopped" aria-hidden />;
  }
  return <Circle size={12} strokeWidth={1.75} className="agent-ico waiting" aria-hidden />;
}

/** How long the agent's open call has run, ticking each second, as `2:05`. */
export const Since = memo(function Since({ at }: { at: string }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  const secs = Math.max(0, Math.floor((now - Date.parse(at)) / 1000));
  const text =
    secs >= 3600
      ? `${Math.floor(secs / 3600)}:${String(Math.floor((secs % 3600) / 60)).padStart(2, "0")}:${String(secs % 60).padStart(2, "0")}`
      : `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
  return (
    <span className="agent-since mono" aria-label={`running for ${text}`}>
      {text}
    </span>
  );
});

export function formatDuration(start: string | null, end: string | null): string | null {
  if (!start || !end) return null;
  const ms = Date.parse(end) - Date.parse(start);
  if (!Number.isFinite(ms) || ms < 0) return null;
  const secs = Math.round(ms / 1000);
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}m ${String(s).padStart(2, "0")}s`;
}

/** While the master writes its plan, how many units the reply has laid out so far. */
function planSoFar(call: Call | undefined): number {
  if (!call) return 0;
  const text = call.items.map((item) => (item.t === "text" ? item.text : "")).join("");
  return (text.match(/"owned_glob"\s*:/g) ?? []).length;
}

interface DraftWorker {
  id: string;
  glob: string;
  route?: string;
  brief?: string;
  dependsOn?: string[];
}

interface DraftPlan {
  summary?: string;
  workers: DraftWorker[];
}

function unescapeJsonString(raw: string): string {
  try {
    return JSON.parse(`"${raw}"`) as string;
  } catch {
    return raw;
  }
}

/** Incrementally parse partial worker entries while Master streams its plan JSON. */
function parseDraftPlan(call: Call | undefined): DraftPlan | null {
  if (!call) return null;
  const text = call.items.map((item) => (item.t === "text" ? item.text : "")).join("");
  if (!text.includes("\"owned_glob\"") && !text.includes("\"summary\"")) return null;

  const summaryMatch = text.match(/"summary"\s*:\s*"((?:\\.|[^"\\])*)"/);
  const summary = summaryMatch ? unescapeJsonString(summaryMatch[1]!) : undefined;

  const workers: DraftWorker[] = [];
  const seen = new Set<string>();
  const globRe = /"owned_glob"\s*:\s*"((?:\\.|[^"\\])*)"/g;
  let match: RegExpExecArray | null;
  while ((match = globRe.exec(text)) !== null) {
    const objStart = text.lastIndexOf("{", match.index);
    if (objStart < 0) continue;
    const objEnd = text.indexOf("}", match.index + match[0].length);
    const slice = text.slice(objStart, objEnd > 0 ? objEnd + 1 : text.length);
    const idMatch = slice.match(/"id"\s*:\s*"((?:\\.|[^"\\])*)"/);
    if (!idMatch) continue;
    const id = unescapeJsonString(idMatch[1]!);
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const glob = unescapeJsonString(match[1]!);
    const routeMatch = slice.match(/"route"\s*:\s*"((?:\\.|[^"\\])*)"/);
    const briefMatch = slice.match(/"brief"\s*:\s*"((?:\\.|[^"\\])*)"/);
    const depsMatch = slice.match(/"depends_on"\s*:\s*\[([^\]]*)\]/);
    const dependsOn = depsMatch
      ? [...depsMatch[1]!.matchAll(/"((?:\\.|[^"\\])*)"/g)].map((m) => unescapeJsonString(m[1]!)).filter(Boolean)
      : undefined;
    workers.push({
      id,
      glob,
      route: routeMatch ? unescapeJsonString(routeMatch[1]!) : undefined,
      brief: briefMatch ? unescapeJsonString(briefMatch[1]!) : undefined,
      dependsOn: dependsOn && dependsOn.length > 0 ? dependsOn : undefined,
    });
  }
  if (!summary && workers.length === 0) return null;
  return { summary, workers };
}

const DraftingPlan = memo(function DraftingPlan({ draft }: { draft: DraftPlan }) {
  return (
    <div className="plan-card plan-drafting" data-testid="drafting-plan">
      <div className="plan-card-head">
        <span className="plan-card-title">
          <CircleDot size={13} strokeWidth={2} className="agent-ico working" aria-hidden />
          Drafting overall plan
        </span>
        <span className="plan-card-meta">
          <span className="plan-pill">
            {draft.workers.length} worker{draft.workers.length === 1 ? "" : "s"} so far
          </span>
        </span>
      </div>
      {draft.summary?.trim() && <p className="plan-summary">{draft.summary.trim()}</p>}
      {draft.workers.length > 0 && (
        <div className="plan-workers">
          {draft.workers.map((w) => (
            <div key={w.id} className="plan-worker waiting">
              <div className="plan-worker-row">
                <div className="plan-worker-btn">
                  <StatusGlyph state="waiting" />
                  <span className="plan-worker-id mono">{w.id}</span>
                  {w.route && <span className="plan-worker-route muted">{w.route}</span>}
                  {w.dependsOn && w.dependsOn.length > 0 && (
                    <span className="plan-dep-pill mono" title={`Waits for ${w.dependsOn.join(", ")}`}>
                      after {w.dependsOn.join(", ")}
                    </span>
                  )}
                  <GlobFiles glob={w.glob} max={3} interactive={false} className="plan-worker-glob" />
                </div>
              </div>
              {w.brief && <p className="plan-worker-brief clip">{w.brief.split("\n")[0]}</p>}
            </div>
          ))}
        </div>
      )}
    </div>
  );
});

function HtmlPreviewBlock({ title, html, height }: { title: string; html: string; height: number }) {
  const srcDoc = useMemo(() => {
    const style = getComputedStyle(document.documentElement);
    const vars = [
      `--background: ${style.getPropertyValue("--bg").trim() || "#000000"};`,
      `--foreground: ${style.getPropertyValue("--ink").trim() || "#E6E6E6"};`,
      `--ink: ${style.getPropertyValue("--ink").trim() || "#E6E6E6"};`,
      `--muted: ${style.getPropertyValue("--muted").trim() || "#7A7A7A"};`,
      `--muted-foreground: ${style.getPropertyValue("--muted").trim() || "#7A7A7A"};`,
      `--border: ${style.getPropertyValue("--line").trim() || "#1F1F1F"};`,
      `--line: ${style.getPropertyValue("--line").trim() || "#1F1F1F"};`,
      `--secondary: #0A0A0A;`,
      `--font-sans: ${style.getPropertyValue("--sans").trim() || '"Ubuntu Mono", ui-monospace, monospace'};`,
      `--font-mono: ${style.getPropertyValue("--mono").trim() || '"Ubuntu Mono", ui-monospace, monospace'};`,
    ].join(" ");
    const inject = `<style>:root{${vars}}html,body{background:transparent;color:var(--foreground);font-family:var(--font-sans);margin:0;}</style>`;
    return html.includes("</head>") ? html.replace("</head>", `${inject}</head>`) : `${inject}${html}`;
  }, [html]);
  return (
    <div className="inline-html-preview" data-testid="inline-html-preview">
      <div className="inline-html-caption small muted">{title}</div>
      <iframe
        className="inline-html-frame"
        title={title}
        sandbox="allow-scripts"
        srcDoc={srcDoc}
        style={{ height }}
      />
    </div>
  );
}

const Step = memo(function Step({
  runId,
  item,
  seconds,
  force,
  running,
}: {
  runId: string;
  item: ToolItem;
  seconds: string | null;
  force: boolean;
  running?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [loaded, setLoaded] = useState<{ text?: string | null; diff?: string | null } | null>(null);
  const [loadingBody, setLoadingBody] = useState(false);
  const [liveOutput, setLiveOutput] = useState<string>("");
  const bodyId = useId();
  const shown = force || open;
  const { label, kind } = verbOf(item.name);
  const target = item.target ?? "";
  const head = target.split(/\s+/)[0] ?? "";
  const hasBody = item.input !== undefined || !!item.output || !!item.diff || !!item.bodyOmitted || (!!running && !!item.id);
  const stepLabel = target.trim() ? `${label}: ${target.trim()}` : label;

  // P5: fetch oversized (>2 KiB) output body only when this step is expanded.
  useEffect(() => {
    if (!shown || !item.bodyOmitted || item.bodyIndex === undefined || loaded !== null) return;
    let cancelled = false;
    setLoadingBody(true);
    api
      .agentEntry(runId, item.bodyIndex)
      .then((res) => {
        if (!cancelled) setLoaded({ text: res.text, diff: res.diff });
      })
      .catch(() => {
        if (!cancelled) setLoaded({ text: null, diff: null });
      })
      .finally(() => {
        if (!cancelled) setLoadingBody(false);
      });
    return () => {
      cancelled = true;
    };
  }, [shown, item.bodyOmitted, item.bodyIndex, loaded, runId]);

  // P5: stream live command output only while this row is expanded (100ms throttled, 16 KiB cap).
  useEffect(() => {
    if (!shown || !running || !item.id || item.output || item.bodyOmitted) return;
    return followCommandOutput(runId, item.id, {
      frame: (frame) => {
        if (frame.mode === "append" && frame.chunk) {
          setLiveOutput((prev) => prev + frame.chunk);
        } else if (frame.mode === "replace" && frame.text !== undefined) {
          setLiveOutput(frame.text);
        }
      },
    });
  }, [shown, running, item.id, item.output, item.bodyOmitted, runId]);

  const outputText = item.output ?? loaded?.text ?? (liveOutput || undefined);
  const diffText = item.diff ?? loaded?.diff ?? undefined;
  const input =
    shown && item.input !== undefined
      ? typeof item.input === "string"
        ? item.input
        : JSON.stringify(item.input, null, 2)
      : "";
  const sizeHint =
    item.bodyOmitted && !loaded && (item.outputBytes || item.diffBytes)
      ? `${Math.max(1, Math.round(((item.outputBytes ?? 0) + (item.diffBytes ?? 0)) / 1024))} KB`
      : null;

  return (
    <div className={`step ${item.allowed === false ? "denied" : ""}`}>
      <button
        type="button"
        className="step-line"
        aria-expanded={shown}
        aria-controls={hasBody ? bodyId : undefined}
        aria-label={stepLabel}
        title={target || label}
        disabled={!hasBody}
        onClick={() => hasBody && setOpen((v) => !v)}
      >
        <Glyph kind={kind} />
        <span className="step-name">{label}</span>
      </button>
      <span className="step-target clip" title={target}>
        {target && looksLikePath(head) ? <KnownPath path={head} /> : target}
      </span>
      <span className="step-dur">
        {item.allowed === false ? "refused" : sizeHint ? `${sizeHint}${seconds ? ` · ${seconds}` : ""}` : (seconds ?? "")}
      </span>
      {hasBody && (
        <div className="step-body" id={bodyId} hidden={!shown}>
          {shown && input && <pre className="step-io">{input}</pre>}
          {shown && loadingBody && <p className="flow-life">Loading output…</p>}
          {shown && outputText && (
            <pre className="step-io">
              <Rich text={outputText} />
            </pre>
          )}
          {shown && diffText && <pre className="step-io">{diffText}</pre>}
        </div>
      )}
    </div>
  );
});

const ThoughtNote = memo(function ThoughtNote({
  runId,
  text,
  bodyOmitted,
  bodyIndex,
  textBytes,
  live,
}: {
  runId: string;
  text: string;
  bodyOmitted?: boolean;
  bodyIndex?: number;
  textBytes?: number;
  live: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [loaded, setLoaded] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const bodyId = useId();

  useEffect(() => {
    if (!open || !bodyOmitted || bodyIndex === undefined || loaded !== null) return;
    let cancelled = false;
    setLoading(true);
    api
      .agentEntry(runId, bodyIndex)
      .then((res) => {
        if (!cancelled) setLoaded(res.text ?? text);
      })
      .catch(() => {
        if (!cancelled) setLoaded(text);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, bodyOmitted, bodyIndex, loaded, runId, text]);

  const fullText = loaded ?? text;
  const sizeHint = bodyOmitted && loaded === null && textBytes ? `${Math.max(1, Math.round(textBytes / 1024))} KB` : null;

  return (
    <div className={`agent-thought-row ${open ? "open" : ""} ${live ? "live" : ""}`}>
      <button
        type="button"
        className="agent-thought-toggle"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => setOpen((v) => !v)}
      >
        <Brain size={13} strokeWidth={1.75} className="agent-thought-ico" aria-hidden />
        <span className="clip">{thinkTitle(text)}</span>
        {sizeHint && <span className="muted small mono">{sizeHint}</span>}
        <ChevronRight size={12} className={`agent-chev agent-thought-chev ${open ? "open" : ""}`} aria-hidden />
      </button>
      <div className="agent-thought-body" id={bodyId} hidden={!open}>
        {open &&
          (loading ? <p className="flow-life">Loading reasoning…</p> : <RunMarkdown text={fullText} />)}
        {open && live && <span className="caret" aria-hidden />}
        {open && !live && !loading && fullText.trim().length > 40 && <ReadAloudButton text={fullText} />}
      </div>
    </div>
  );
});

/** Rows an expanded agent draws before older ones fold behind a button. */
const ROWS_SHOWN = 80;

type PhaseState = "done" | "checking" | "building" | "planning" | "waiting";

/** Where each phase of the sketch stands, from the run's position in it. */
function phaseStates(detail: RunDetail): PhaseState[] {
  const phases = detail.plan?.phases ?? [];
  const at = detail.phase_at ?? 0;
  const finished = detail.phase === "done";
  return phases.map((_, i) => {
    if (i < at || (i === at && finished)) return "done";
    if (i === at) return detail.phase === "verifying" ? "checking" : "building";
    if (detail.next_phase === i) return "planning";
    return "waiting";
  });
}

/** The sketch as a vertical list: each phase with its state, the active one open with its units. */
const PhaseList = memo(function PhaseList({ detail }: { detail: RunDetail }) {
  const phases = detail.plan?.phases ?? [];
  if (!phases.length) return null;
  const states = phaseStates(detail);
  const pages = detail.plan?.pages ?? [];
  return (
    <ol className="flow-phases" data-testid="phases" aria-label="Phases">
      {phases.map((phase, i) => {
        const open = states[i] === "building" || states[i] === "checking";
        const units = pages.filter((p) => (p.phase ?? 0) === i);
        return (
          <li key={phase.id} className={`flow-phase ${states[i]}`} data-state={states[i]}>
            <div className="flow-phase-line">
              <span className="flow-phase-mark" aria-hidden>
                {states[i] === "done" ? "✓" : open ? "●" : "○"}
              </span>
              <span className="mono">{phase.id}</span>
              <span className="flow-state">{states[i]}</span>
            </div>
            <p className="flow-life">{phase.goal}</p>
            {open && units.length > 0 && <p className="flow-life mono">{units.map((u) => u.id).join(" · ")}</p>}
            {open && phase.test && <p className="flow-life mono">$ {phase.test}</p>}
          </li>
        );
      })}
    </ol>
  );
});

interface PlannedWorkerRow {
  agentId: string;
  label: string;
  route: string;
  glob: string;
  brief: string;
  context?: string;
  done?: string;
  dependsOn?: string[];
  state: string;
}

const OverallPlan = memo(function OverallPlan({
  plan,
  detail,
  surfaces,
  onJump,
}: {
  plan: Plan;
  detail: RunDetail;
  surfaces: Surface[];
  onJump?: (agentId: string) => void;
}) {
  const surfaceById = useMemo(() => {
    const map = new Map<string, Surface>();
    for (const s of surfaces) map.set(s.id, s);
    return map;
  }, [surfaces]);

  const workers: PlannedWorkerRow[] = useMemo(() => {
    return plan.pages.flatMap((page) => {
      const prefix = unitPrefix(plan, page);
      const pageState = detail.pages.find((p) => p.id === page.id)?.state;
      const parts = page.units && page.units.length >= 2 && page.units.length <= 16 ? page.units : null;
      if (parts) {
        return parts.map((u) => {
          const agentId = `${prefix}:${page.id}/${u.id}`;
          const s = surfaceById.get(agentId);
          const deps = u.depends_on?.length ? u.depends_on : page.depends_on;
          return {
            agentId,
            label: `${page.id} / ${u.id}`,
            route: page.route,
            glob: u.owned_glob,
            brief: u.brief.trim(),
            context: u.context?.trim() || page.context?.trim(),
            done: u.done?.trim() || page.done?.trim(),
            dependsOn: deps?.length ? deps : undefined,
            state: s ? s.state : pageState === "passed" ? "done" : pageState === "failed" ? "failed" : "waiting",
          };
        });
      }
      const agentId = `${prefix}:${page.id}`;
      const s = surfaceById.get(agentId);
      return [
        {
          agentId,
          label: page.id,
          route: page.route,
          glob: page.owned_glob,
          brief: page.brief.trim(),
          context: page.context?.trim(),
          done: page.done?.trim(),
          dependsOn: page.depends_on?.length ? page.depends_on : undefined,
          state: s ? s.state : pageState === "passed" ? "done" : pageState === "failed" ? "failed" : "waiting",
        },
      ];
    });
  }, [plan, detail.pages, surfaceById]);

  const [expandedWorker, setExpandedWorker] = useState<string | null>(null);
  const workerDetailId = useId();

  return (
    <div className="plan-card" data-testid="locked-plan" data-agent-text="master">
      <div className="plan-card-head">
        <span className="plan-card-title">
          <ListChecks size={14} strokeWidth={1.75} aria-hidden />
          Tasks {workers.filter((w) => w.state === "done").length}/{workers.length}
        </span>
        <span className="plan-card-meta">
          {plan.contracts.length > 0 && (
            <span className="plan-pill">
              {plan.contracts.length} contract{plan.contracts.length === 1 ? "" : "s"}
            </span>
          )}
          {plan.estimate.tokens > 0 && (
            <span className="plan-pill mono">
              ~{tokens(plan.estimate.tokens)} tok{plan.estimate.priced ? ` · ${usd(plan.estimate.usd)}` : ""}
            </span>
          )}
        </span>
      </div>

      {plan.summary?.trim() && <p className="plan-summary">{plan.summary.trim()}</p>}

      <div className="plan-workers" data-testid="plan-workers">
        {workers.map((w) => {
          const open = expandedWorker === w.agentId;
          const briefLine = w.brief.split("\n")[0] ?? "";
          return (
            <div key={w.agentId} className={`plan-worker ${w.state}`}>
              <div className="plan-worker-row">
                <button
                  type="button"
                  className="plan-worker-btn"
                  aria-expanded={open}
                  aria-controls={open ? `${workerDetailId}-${w.agentId}` : undefined}
                  onClick={() => setExpandedWorker(open ? null : w.agentId)}
                >
                  <StatusGlyph state={w.state} />
                  <span className="plan-worker-id mono">{w.label}</span>
                  {w.route && <span className="plan-worker-route muted">{w.route}</span>}
                  {w.dependsOn && w.dependsOn.length > 0 && (
                    <span className="plan-dep-pill mono" title={`Waits for ${w.dependsOn.join(", ")}`}>
                      after {w.dependsOn.join(", ")}
                    </span>
                  )}
                  <GlobFiles glob={w.glob} max={3} interactive={false} edited={surfaceById.get(w.agentId)?.summary.editedFiles} className="plan-worker-glob" />
                </button>
                {onJump && (
                  <button
                    type="button"
                    className="plan-jump"
                    title={`Jump to ${w.label}`}
                    onClick={() => onJump(w.agentId)}
                  >
                    Inspect
                  </button>
                )}
              </div>
              {briefLine && !open && <p className="plan-worker-brief clip">{briefLine}</p>}
              {open && (
                <div className="plan-worker-detail" id={`${workerDetailId}-${w.agentId}`}>
                  <GlobFiles glob={w.glob} edited={surfaceById.get(w.agentId)?.summary.editedFiles} />
                  {w.brief && (
                    <p className="plan-worker-full">
                      <Rich text={w.brief} />
                    </p>
                  )}
                  {w.context && (
                    <div className="plan-worker-ctx">
                      <span className="plan-sublabel">Context</span>
                      <p>
                        <Rich text={w.context} />
                      </p>
                    </div>
                  )}
                  {w.done && (
                    <div className="plan-worker-ctx">
                      <span className="plan-sublabel">Done when</span>
                      <p>{w.done}</p>
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>

      <PhaseList detail={detail} />

      {plan.contracts.length > 0 && (
        <details className="plan-fold">
          <summary>
            Shared contracts ({plan.contracts.length})
          </summary>
          <div className="plan-contracts">
            {plan.contracts.map((c) => (
              <div key={c.path} className="plan-contract">
                <div className="plan-contract-path mono">
                  <KnownPath path={c.path} />
                </div>
                {c.content.trim() && <pre className="step-io">{c.content.trim()}</pre>}
              </div>
            ))}
          </div>
        </details>
      )}

      {plan.design?.trim() && (
        <details className="plan-fold">
          <summary>Design system</summary>
          <pre className="flow-design">{plan.design.trim()}</pre>
        </details>
      )}
    </div>
  );
});

export function byline(surface: Surface, detail: RunDetail): string {
  if (surface.tag?.harness) return [surface.tag.harness, surface.tag.model].filter(Boolean).join(" · ");
  const role = surface.page ? (detail.pages.find((p) => p.id === surface.page)?.tier ?? "worker") : surface.role;
  const key = (["worker", "mid", "master", "reviewer", "verifier"].includes(role) ? role : "master") as
    | "worker"
    | "mid"
    | "master"
    | "reviewer"
    | "verifier";
  const harness = detail.roles?.[key];
  const model = detail.models?.[key];
  return [harness, model].filter(Boolean).join(" · ");
}

function agentOf(approval: ToolApproval): string {
  const a = approval.agent;
  if (typeof a === "string") return a;
  if (a && typeof a === "object" && "id" in a && typeof (a as { id: unknown }).id === "string") return (a as { id: string }).id;
  return "";
}

function ownerOf(approval: ToolApproval, list: Surface[]): string {
  const id = agentOf(approval);
  if (list.some((s) => s.id === id)) return id;
  const page = id.startsWith("page:") || id.startsWith("unit:") ? id.slice(5).split("/")[0] : "";
  const whole = page ? list.find((s) => s.id === `page:${page}` || s.id === `unit:${page}`) : undefined;
  if (whole) return whole.id;
  return "master";
}

function ToolAsk({ approval, onAnswer }: { approval: ToolApproval; onAnswer: (id: string, allow: boolean) => void }) {
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, []);
  const left = Math.max(0, Math.round((Date.parse(approval.at) + approval.timeout_secs * 1000 - now) / 1000));
  const act = (allow: boolean) => {
    setBusy(true);
    void Promise.resolve(onAnswer(approval.id, allow)).finally(() => setBusy(false));
  };
  return (
    <div className="flow-ask" data-testid="tool-approval">
      <p className="flow-ask-line">
        <span className="mono">{approval.tool}</span>
        <span className="flow-state">{approval.kind}</span>
        {Number.isFinite(left) && approval.timeout_secs > 0 && <span className="flow-by">denies in {left}s</span>}
      </p>
      {approval.command && <pre className="step-io">{approval.command}</pre>}
      {approval.paths.length > 0 && <p className="flow-life">{approval.paths.join("  ")}</p>}
      <p className="flow-said">{approval.reason}</p>
      <div className="flow-actions">
        <button type="button" className="small" data-testid="tool-deny" disabled={busy} onClick={() => act(false)}>
          Deny
        </button>
        <button type="button" className="primary small" data-testid="tool-approve" disabled={busy} onClick={() => act(true)}>
          Approve
        </button>
      </div>
    </div>
  );
}

const VIRTUAL_STEPS_AFTER = 60;
const TOOL_ERROR_RE = /\b(error:|failed|exit code [1-9]|command failed|permission denied)\b/i;
const toolErrorCache = new WeakMap<ToolItem, boolean>();

function hasToolOutputError(item: ToolItem): boolean {
  if (!item.output) return false;
  const cached = toolErrorCache.get(item);
  if (cached !== undefined) return cached;
  const hasErr = TOOL_ERROR_RE.test(item.output);
  toolErrorCache.set(item, hasErr);
  return hasErr;
}

function isPassedTool(r: ActivityStepRow): boolean {
  if (r.item.t !== "tool") return false;
  if (r.item.allowed === false) return false;
  const finished =
    !!r.call.end ||
    r.index < r.call.items.length - 1 ||
    r.item.output !== undefined ||
    r.item.diff !== undefined;
  if (!finished) return false;
  return !hasToolOutputError(r.item);
}

interface ActivityStepRow {
  item: Item;
  call: Call;
  index: number;
  key: string;
}

interface WorkBurst {
  type: "burst";
  key: string;
  entries: ActivityStepRow[];
  summary: string;
  icon: "command" | "mixed";
  hasActive: boolean;
  hasComputerUse: boolean;
}

type TimelineBlock =
  | { type: "thought"; row: ActivityStepRow; key: string }
  | { type: "prose"; text: string; key: string }
  | { type: "html"; row: ActivityStepRow; key: string }
  | WorkBurst;

function formatWorkSummary(commands: number, changedFiles: number, otherActions: number): string {
  const parts: string[] = [];
  if (commands > 0) parts.push(`ran ${commands} ${commands === 1 ? "command" : "commands"}`);
  if (changedFiles > 0) parts.push(`changed ${changedFiles} ${changedFiles === 1 ? "file" : "files"}`);
  if (otherActions > 0) {
    if (commands === 0 && changedFiles === 0) {
      parts.push(`performed ${otherActions} ${otherActions === 1 ? "action" : "actions"}`);
    } else {
      parts.push(`performed ${otherActions} other ${otherActions === 1 ? "action" : "actions"}`);
    }
  }
  if (parts.length === 0) return "No actions recorded";
  let sentence = "";
  if (parts.length === 1) sentence = parts[0]!;
  else if (parts.length === 2) sentence = `${parts[0]} and ${parts[1]}`;
  else sentence = `${parts.slice(0, -1).join(", ")}, and ${parts[parts.length - 1]}`;
  return sentence.charAt(0).toUpperCase() + sentence.slice(1);
}

function finalizeBurst(entries: ActivityStepRow[], key: string): WorkBurst {
  let commands = 0;
  let editFallback = 0;
  const editedTargets = new Set<string>();
  let otherActions = 0;
  let hasActive = false;
  let hasComputerUse = false;

  for (const row of entries) {
    if (!row.call.end && row.index === row.call.items.length - 1) hasActive = true;
    if (row.item.t !== "tool") {
      otherActions++;
      continue;
    }
    const name = row.item.name.toLowerCase();
    const { kind } = verbOf(name);
    if (name === "computer_use" || name.includes("computer_") || name.includes("browser_cdp")) {
      hasComputerUse = true;
    }
    if (kind === "run") {
      commands++;
    } else if (kind === "edit") {
      const target = row.item.target?.split(/\s+/)[0]?.trim();
      if (target) editedTargets.add(target);
      else editFallback++;
    } else {
      otherActions++;
    }
  }
  const changedFiles = editedTargets.size + editFallback;
  const icon: "command" | "mixed" = commands > 0 && changedFiles === 0 && otherActions === 0 ? "command" : "mixed";
  return {
    type: "burst",
    key,
    entries,
    summary: formatWorkSummary(commands, changedFiles, otherActions),
    icon,
    hasActive,
    hasComputerUse,
  };
}

const WorkBurstRow = memo(function WorkBurstRow({
  burst,
  force,
  renderRow,
}: {
  burst: WorkBurst;
  force: boolean;
  renderRow: (row: ActivityStepRow) => ReactNode;
}) {
  const [open, setOpen] = useState(() => force || burst.hasActive || burst.hasComputerUse);
  useEffect(() => {
    if (force || burst.hasComputerUse) setOpen(true);
  }, [force, burst.hasComputerUse]);

  const [showAll, setShowAll] = useState(false);
  const bodyId = useId();
  const stepsScrollRef = useRef<HTMLDivElement>(null);
  const hidden = showAll ? 0 : Math.max(0, burst.entries.length - ROWS_SHOWN);
  const visible = hidden ? burst.entries.slice(hidden) : burst.entries;
  const virtualize = open && visible.length > VIRTUAL_STEPS_AFTER;
  const stepVirtualizer = useVirtualizer({
    count: visible.length,
    getScrollElement: () => stepsScrollRef.current,
    estimateSize: () => 34,
    overscan: 12,
    enabled: virtualize,
  });

  const Icon = burst.icon === "command" ? ChevronRight : Hammer;

  return (
    <div className={`work-group ${open ? "open" : ""}`} data-testid="work-group">
      <button
        type="button"
        className="work-group-head"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => setOpen((v) => !v)}
      >
        {burst.icon === "command" ? (
          <SquareTerminal size={13} strokeWidth={1.75} className="work-group-ico" aria-hidden />
        ) : (
          <Icon size={13} strokeWidth={1.75} className="work-group-ico" aria-hidden />
        )}
        <span className="work-group-summary">{burst.summary}</span>
        <ChevronRight size={12} className={`agent-chev work-group-chev ${open ? "open" : ""}`} aria-hidden />
      </button>
      <div className="work-group-body" id={bodyId} role="group" aria-label={burst.summary} hidden={!open}>
        {open && hidden > 0 && (
          <button type="button" className="link small flow-earlier" onClick={() => setShowAll(true)}>
            Show {hidden} earlier step{hidden === 1 ? "" : "s"}
          </button>
        )}
        {open &&
          (virtualize ? (
            <div className="agent-steps-vscroll" ref={stepsScrollRef}>
              <div style={{ height: stepVirtualizer.getTotalSize(), position: "relative" }}>
                {stepVirtualizer.getVirtualItems().map((v) => {
                  const row = visible[v.index]!;
                  return (
                    <div
                      key={row.key}
                      data-index={v.index}
                      ref={stepVirtualizer.measureElement}
                      style={{ position: "absolute", top: 0, left: 0, width: "100%", transform: `translateY(${v.start}px)` }}
                    >
                      {renderRow(row)}
                    </div>
                  );
                })}
              </div>
            </div>
          ) : (
            visible.map((row) => renderRow(row))
          ))}
      </div>
    </div>
  );
});

/** Lazy expanded activity inspector: only computed & mounted when the user clicks the headline. */
export const AgentActivity = memo(function AgentActivity({
  runId,
  surface,
  force,
}: {
  runId: string;
  surface: Surface;
  force: boolean;
}) {
  const [rawOpen, setRawOpen] = useState(false);
  const [hidePassedTools, setHidePassedTools] = useState(false);
  const { editedFiles, readFiles } = surface.summary;

  const { timeline, rawOutputs } = useMemo(() => {
    const blocks: TimelineBlock[] = [];
    const texts: { text: string; key: string }[] = [];
    let pendingBurst: ActivityStepRow[] = [];
    let pendingText = "";
    let pendingTextKey = "";

    const flushBurst = () => {
      if (pendingBurst.length > 0) {
        blocks.push(finalizeBurst(pendingBurst, `b:${pendingBurst[0]!.key}`));
        pendingBurst = [];
      }
    };
    const flushText = () => {
      const cleaned = sanitizeStreamProse(pendingText);
      if (cleaned) {
        blocks.push({ type: "prose", text: cleaned, key: `p:${pendingTextKey}` });
      }
      pendingText = "";
      pendingTextKey = "";
    };

    surface.calls.forEach((call, ci) => {
      call.items.forEach((item, index) => {
        const key = `${ci}:${index}`;
        if (item.t === "text") {
          if (item.text.trim()) texts.push({ text: item.text.trim(), key });
          flushBurst();
          if (!pendingTextKey) pendingTextKey = key;
          pendingText += item.text;
        } else if (item.t === "thought") {
          flushText();
          flushBurst();
          blocks.push({ type: "thought", row: { item, call, index, key }, key: `t:${key}` });
        } else if (item.t === "html") {
          flushText();
          flushBurst();
          blocks.push({ type: "html", row: { item, call, index, key }, key: `h:${key}` });
        } else {
          flushText();
          pendingBurst.push({ item, call, index, key });
        }
      });
      if (call.end?.error) {
        flushText();
        pendingBurst.push({
          item: { t: "life", text: call.end.error, at: call.end.at },
          call,
          index: -1,
          key: `${ci}:err`,
        });
      }
    });
    flushText();
    flushBurst();
    return { timeline: blocks, rawOutputs: texts };
  }, [surface.calls]);

  const allFiles = useMemo(() => {
    const out: { path: string; edited: boolean }[] = [];
    const seen = new Set<string>();
    for (const f of editedFiles) {
      if (!seen.has(f)) {
        seen.add(f);
        out.push({ path: f, edited: true });
      }
    }
    for (const f of readFiles) {
      if (!seen.has(f)) {
        seen.add(f);
        out.push({ path: f, edited: false });
      }
    }
    return out;
  }, [editedFiles, readFiles]);
  const hasUsage = surface.usage || surface.tokens > 0 || surface.cost > 0;

  const renderRow = useCallback(
    (row: ActivityStepRow) =>
      row.item.t === "thought" ? (
        <ThoughtNote
          key={row.key}
          runId={runId}
          text={row.item.text}
          bodyOmitted={row.item.bodyOmitted}
          bodyIndex={row.item.bodyIndex}
          textBytes={row.item.textBytes}
          live={!row.call.end && row.index === row.call.items.length - 1}
        />
      ) : row.item.t === "life" ? (
        <p key={row.key} className="flow-life">
          {row.item.subagent ? (
            <>
              <span className="muted">
                {row.item.subagent.state === "working"
                  ? "Started "
                  : row.item.subagent.state === "failed"
                    ? "Failed "
                    : "Finished "}
              </span>
              <SubagentInlineLink runId={runId} subagent={row.item.subagent} />
            </>
          ) : (
            row.item.text
          )}
        </p>
      ) : row.item.t === "html" ? (
        <HtmlPreviewBlock key={row.key} title={row.item.title} html={row.item.html} height={row.item.height} />
      ) : row.item.t === "tool" ? (
        <Step
          key={row.key}
          runId={runId}
          item={row.item}
          seconds={stepSeconds(row.call, row.index)}
          force={force}
          running={!row.call.end}
        />
      ) : null,
    [runId, force],
  );

  const passedToolCount = useMemo(() => {
    let n = 0;
    for (const block of timeline) {
      if (block.type === "burst") {
        for (const r of block.entries) {
          if (isPassedTool(r)) n++;
        }
      }
    }
    return n;
  }, [timeline]);

  return (
    <div className="agent-activity" data-testid="agent-activity">
      {passedToolCount > 0 && (
        <div className="agent-activity-filter">
          <button
            type="button"
            className="link small muted"
            data-testid="toggle-passed-tools"
            aria-pressed={hidePassedTools}
            onClick={() => setHidePassedTools((v) => !v)}
          >
            {hidePassedTools
              ? `Show ${passedToolCount} passed tool call${passedToolCount === 1 ? "" : "s"}`
              : `Hide passed tools (${passedToolCount})`}
          </button>
        </div>
      )}
      {timeline.length > 0 ? (
        <div className="agent-timeline">
          {timeline.map((block) => {
            if (block.type === "thought") return renderRow(block.row);
            if (block.type === "html") return renderRow(block.row);
            if (block.type === "burst") {
              if (!hidePassedTools) {
                return (
                  <WorkBurstRow
                    key={block.key}
                    burst={block}
                    force={force}
                    renderRow={renderRow}
                  />
                );
              }
              // Keep failed tools, denied tools, active tools, and lifecycle errors visible; collapse only passed tool calls.
              const keptEntries = block.entries.filter((r) => !isPassedTool(r));
              const collapsed = block.entries.length - keptEntries.length;
              return (
                <div key={block.key} className="work-burst-filtered">
                  {collapsed > 0 && (
                    <p className="flow-life muted small" data-testid="collapsed-passed-tools">
                      {collapsed} passed tool call{collapsed === 1 ? "" : "s"} collapsed
                    </p>
                  )}
                  {keptEntries.length > 0 && (
                    <WorkBurstRow
                      burst={{ ...block, entries: keptEntries }}
                      force={true}
                      renderRow={renderRow}
                    />
                  )}
                </div>
              );
            }
            return (
              <div key={block.key} className="stream-prose" data-agent-text={surface.id}>
                <RunMarkdown text={block.text} />
              </div>
            );
          })}
        </div>
      ) : (
        <p className="flow-life">No steps recorded yet.</p>
      )}

      {(allFiles.length > 0 || hasUsage) && (
        <div className="agent-foot-meta">
          {allFiles.length > 0 && (
            <div className="agent-files compact" data-testid="agent-files">
              <span className="agent-foot-label">Files</span>
              <div className="agent-file-chips">
                {allFiles.map((f) => (
                  <span key={f.path} className={`agent-file-chip ${f.edited ? "edited" : ""}`}>
                    <KnownPath path={f.path} />
                  </span>
                ))}
              </div>
            </div>
          )}
          {hasUsage && (
            <div className="agent-usage-bar mono" data-testid="agent-usage">
              <span>{tokens(surface.split.output)} out</span>
              <span aria-hidden>·</span>
              <span>{tokens(surface.split.input)} in</span>
              {surface.split.cache_read > 0 && (
                <>
                  <span aria-hidden>·</span>
                  <span>{tokens(surface.split.cache_read)} cached</span>
                </>
              )}
              {surface.split.cache_write > 0 && (
                <>
                  <span aria-hidden>·</span>
                  <span>{tokens(surface.split.cache_write)} cache write</span>
                </>
              )}
              {surface.cost > 0 && (
                <>
                  <span aria-hidden>·</span>
                  <span className="agent-usage-cost">{usd(surface.cost)}</span>
                </>
              )}
              {surface.calls_billed > 0 && (
                <>
                  <span aria-hidden>·</span>
                  <span>
                    {surface.calls_billed} call{surface.calls_billed === 1 ? "" : "s"}
                  </span>
                </>
              )}
            </div>
          )}
        </div>
      )}

      {rawOutputs.length > 0 && (
        <details
          className="agent-raw"
          open={rawOpen}
          onToggle={(e) => setRawOpen((e.currentTarget as HTMLDetailsElement).open)}
        >
          <summary>Raw model output ({rawOutputs.length})</summary>
          {rawOpen && (
            <div className="agent-raw-body" data-agent-text={surface.id}>
              {rawOutputs.map((r) => (
                <pre key={r.key} className="step-io">
                  <Rich text={r.text} />
                </pre>
              ))}
            </div>
          )}
        </details>
      )}
    </div>
  );
});

const AgentBlock = memo(function AgentBlock({
  surface,
  detail,
  focused,
  expanded,
  onToggle,
  diffStat,
  onOpenDiff,
  onRestartWorker,
  plan,
  ask,
  idPrefix = "",
}: {
  surface: Surface;
  detail: RunDetail;
  /** Set for an earlier turn, so its blocks do not take the current turn's ids. */
  idPrefix?: string;
  focused: boolean;
  expanded: boolean;
  onToggle: (id: string) => void;
  diffStat?: DiffStat;
  onOpenDiff?: (page: string) => void;
  onRestartWorker?: (page: string) => void;
  plan?: ReactNode;
  ask?: ReactNode;
}) {
  const master = surface.id === "master";
  const subagent = surface.role === "subagent";
  const state = statusWord(surface, detail.phase);
  const openCall = surface.calls.length ? surface.calls[surface.calls.length - 1] : undefined;
  // A call left open by a cancel is not running: no spinner, no ticking clock.
  const running = openCall && !openCall.end && surface.state === "working" ? openCall : undefined;
  const planning = master && detail.phase === "planning" && surface.state !== "done" && surface.state !== "failed";
  const draft = useMemo(
    () => (planning && !detail.plan ? parseDraftPlan(running ?? openCall) : null),
    [planning, detail.plan, running, openCall],
  );
  const written = planning ? (draft?.workers.length || planSoFar(running)) : 0;

  const { headline, thoughtGlimpse, error, latestStart, latestEnd } = surface.summary;
  const duration = !running ? formatDuration(latestStart, latestEnd) : null;
  const endClock = !running ? formatShortClock(latestEnd ?? latestStart) : null;
  const soloTurn = !master && !subagent && isAgentUnit(surface.page);
  const label = master ? "Master" : soloTurn && duration ? `Worked for ${duration}` : surface.title.replace(/^Worker · /, "");

  const displayHeadline =
    planning && written > 0
      ? `Drafting plan · ${written} worker unit${written === 1 ? "" : "s"} defined`
      : headline;

  const hasDiff = !!diffStat && (diffStat.added > 0 || diffStat.removed > 0 || diffStat.files > 0);
  const canRestart = !master && !!surface.page && !!onRestartWorker && (state === "working" || state === "failed");

  return (
    <section
      className={`agent-card ${master ? "is-master" : subagent ? "is-subagent" : soloTurn ? "is-solo-turn" : "is-worker"} ${expanded ? "is-open" : ""} ${focused ? "focused" : ""}`}
      id={`agent-${idPrefix}${surface.id}`}
      data-agent={idPrefix ? undefined : surface.id}
      data-role={subagent ? "subagent" : surface.role}
      data-state={state}
      tabIndex={-1}
    >
      <div className="agent-head-row">
        <button
          type="button"
          className="agent-headline-bar"
          data-testid="agent-headline"
          aria-expanded={expanded}
          onClick={() => onToggle(surface.id)}
        >
          {!soloTurn && <StatusGlyph state={state} />}
          <span className="agent-name">{label}</span>
          {subagent && surface.subagentKind && <span className="muted small mono">{surface.subagentKind}</span>}
          {subagent && surface.isolation === "worktree" && <span className="muted small mono">worktree</span>}
          {!soloTurn && (
            <span className="agent-headline-text clip" title={displayHeadline}>
              {displayHeadline}
            </span>
          )}
          <span className="agent-meta">
            {running && <Since at={running.at} />}
            {!soloTurn && <span className="agent-by clip">{byline(surface, detail)}</span>}
            {!running && (endClock || duration) && (
              <span className="agent-clock mono">{soloTurn ? endClock ?? duration : duration}</span>
            )}
            <ChevronRight size={14} className={`agent-chev ${expanded ? "open" : ""}`} aria-hidden />
          </span>
        </button>
        {!master && surface.page && hasDiff && onOpenDiff && (
          <button
            type="button"
            className="agent-diff-btn mono"
            data-testid="worker-diff-stat"
            title={`View diff for ${surface.page} (${diffStat.files} file${diffStat.files === 1 ? "" : "s"})`}
            onClick={() => onOpenDiff(surface.page!)}
          >
            <span className="diff-add">+{diffStat.added}</span>
            {diffStat.removed > 0 && <span className="diff-del">-{diffStat.removed}</span>}
          </button>
        )}
        {canRestart && (
          <button
            type="button"
            className="agent-retry-btn"
            data-testid={state === "working" ? "worker-restart" : "worker-retry"}
            title={state === "working" ? `Restart ${label} without disturbing sibling workers` : `Retry ${label}`}
            onClick={() => onRestartWorker!(surface.page!)}
          >
            <RotateCcw size={12} aria-hidden />
            {state === "working" ? "Restart" : "Retry"}
          </button>
        )}
      </div>

      {thoughtGlimpse && !expanded && (
        <button
          type="button"
          className={`agent-glimpse ${running ? "live" : ""}`}
          data-testid="agent-glimpse"
          onClick={() => onToggle(surface.id)}
        >
          <Brain size={13} strokeWidth={1.75} className="agent-thought-ico" aria-hidden />
          <span className="agent-glimpse-text clip">{thoughtGlimpse}</span>
          <ChevronRight size={12} className="agent-chev" aria-hidden />
        </button>
      )}

      {error && !expanded && (
        <p className="agent-error-line">
          <Rich text={error} />
        </p>
      )}

      {expanded && <AgentActivity runId={detail.id} surface={surface} force={false} />}

      {master && (plan ?? (draft ? <DraftingPlan draft={draft} /> : null))}
      {ask}
    </section>
  );
});

export function FlowSkeleton() {
  return (
    <div className="flow" aria-busy="true" aria-label="Opening the run">
      {[0, 1, 2].map((i) => (
        <div key={i} className="agent-card">
          <div className="agent-headline-bar">
            <div className="skel skel-role" />
            <div className="skel skel-line short" />
          </div>
        </div>
      ))}
    </div>
  );
}

/** Match the plan on the first turn, then show only agents that participated. */
export function participants(list: Surface[], mode: RunDetail["mode"], phase: Phase, callsOnly: boolean) {
  return list.filter((s) => {
    if (s.calls.length) return true;
    if (callsOnly || (s.id === "master" && mode === "agent")) return false;
    return s.id === "master" || s.role === "worker"
      || (s.id === "reviewer" && phase === "reviewing")
      || (s.id === "verifier" && phase === "verifying");
  });
}

export const Flow = memo(function Flow({
  detail,
  list,
  focus,
  blown,
  onToggleAgent,
  diffStats,
  onOpenDiff,
  onRestartWorker,
  ask,
  approvals,
  onTool,
  interactions,
  onAnswerInteraction,
  onFocusAgent,
  turn,
  onEditFromHere,
  onForkFromHere,
}: {
  detail: RunDetail;
  list: Surface[];
  /** A turn after the first: its message, who took it, and whether it is over. */
  turn?: { n: number; text: string | null; mode: string | null; past: boolean };
  focus: string | null;
  /** Agents whose activity drawers are open. */
  blown: ReadonlySet<string>;
  onToggleAgent: (agentId: string) => void;
  diffStats?: DiffStats | null;
  onOpenDiff?: (page: string) => void;
  onRestartWorker?: (page: string) => void;
  /** Plan approval, rendered under the master. */
  ask?: ReactNode;
  approvals?: ToolApproval[];
  onTool?: (id: string, allow: boolean) => void;
  interactions?: PendingInteraction[];
  onAnswerInteraction?: (id: string, value: string) => Promise<void>;
  onFocusAgent?: (agentId: string) => void;
  onEditFromHere?: (turn: number, revertFiles: boolean) => void;
  onForkFromHere?: (turn: number) => void;
}) {
  const [confirmRewind, setConfirmRewind] = useState(false);
  const later = !!turn && turn.n > 1;
  const turnNum = turn?.n ?? 1;
  const prompt = (later ? turn.text : detail.prompt)?.trim();
  const idPrefix = turn?.past ? `t${turn.n}-` : "";
  const pending = approvals ?? [];
  const pendingInteractions = interactions ?? [];
  const shown = useMemo(
    () => participants(list, detail.mode, detail.phase, later || !!turn?.past),
    [list, detail.mode, detail.phase, later, turn?.past],
  );

  const master = shown.find((s) => s.id === "master");
  const workers = shown.filter((s) => s.role === "worker");
  const subagents = shown.filter((s) => s.role === "subagent");
  const others = shown.filter((s) => s.id !== "master" && s.role !== "worker" && s.role !== "subagent");
  const activeWorkers = workers.filter((w) => w.state === "working").length;
  const doneWorkers = workers.filter((w) => w.state === "done").length;
  // One agent owns the turn: no worker pool to count.
  const solo = workers.length === 1 && isAgentUnit(workers[0]!.page);

  const subagentsByParent = useMemo(() => {
    const shownSet = new Set(shown.map((s) => s.id));
    const fallbackParent = master ? "master" : workers[0]?.id ?? "root";
    const map = new Map<string, Surface[]>();
    for (const sub of subagents) {
      const parentKey = sub.parent && shownSet.has(sub.parent) ? sub.parent : fallbackParent;
      const bucket = map.get(parentKey) ?? [];
      bucket.push(sub);
      map.set(parentKey, bucket);
    }
    return map;
  }, [shown, subagents, master, workers]);

  const renderAgent = (surface: Surface) => {
    const mine = onTool ? pending.filter((a) => ownerOf(a, list) === surface.id) : [];
    const isMaster = surface.id === "master";
    const hasAsk = (isMaster && !!ask) || mine.length > 0;
    const stat = !isMaster && surface.page ? diffStats?.pages[surface.page] : undefined;
    return (
      <AgentBlock
        key={surface.id}
        surface={surface}
        detail={detail}
        idPrefix={idPrefix}
        focused={!idPrefix && focus === surface.id}
        expanded={blown.has(surface.id)}
        onToggle={onToggleAgent}
        diffStat={stat}
        onOpenDiff={onOpenDiff}
        onRestartWorker={onRestartWorker}
        plan={
          isMaster && detail.plan && !later ? (
            <OverallPlan plan={detail.plan} detail={detail} surfaces={list} onJump={onFocusAgent} />
          ) : undefined
        }
        ask={
          hasAsk && !turn?.past ? (
            <>
              {isMaster && ask}
              {mine.map((a) => (
                <ToolAsk key={a.id} approval={a} onAnswer={onTool!} />
              ))}
            </>
          ) : undefined
        }
      />
    );
  };

  const renderSubagentGroup = (kids: Surface[]): ReactNode => {
    const activeCount = kids.filter((k) => k.state === "working").length;
    const doneCount = kids.filter((k) => k.state === "done").length;
    return (
      <div className="subagents-group" data-testid="subagents-group">
        <div className="subagents-group-head">
          <span>
            Subagents ({doneCount}/{kids.length} done{activeCount > 0 ? ` · ${activeCount} active` : ""})
          </span>
        </div>
        <div className="subagents-stack">
          {kids.map((kid) => {
            const state = statusWord(kid, detail.phase);
            const expanded = blown.has(kid.id);
            const openCall = kid.calls.length ? kid.calls[kid.calls.length - 1] : undefined;
            const running = openCall && !openCall.end && kid.state === "working" ? openCall : undefined;
            const dur = !running ? formatDuration(kid.summary.latestStart, kid.summary.latestEnd) : null;
            const mine = onTool && !turn?.past ? pending.filter((a) => ownerOf(a, list) === kid.id) : [];
            const nested = subagentsByParent.get(kid.id);
            return (
              <div
                key={kid.id}
                className="subagent-row"
                data-agent={idPrefix ? undefined : kid.id}
                data-role={kid.role === "subagent" ? "subagent" : kid.role}
                data-state={state}
              >
                <div className="subagent-row-line">
                  <StatusGlyph state={state} />
                  <SubagentInlineLink
                    runId={detail.id}
                    subagent={{
                      id: kid.id,
                      title: kid.title,
                      kind: kid.subagentKind,
                      state: kid.state === "failed" ? "failed" : kid.state === "done" ? "done" : "working",
                    }}
                  />
                  {kid.subagentKind && <span className="muted mono small">{kid.subagentKind}</span>}
                  {kid.isolation === "worktree" && <span className="muted mono small">worktree</span>}
                  <button
                    type="button"
                    className="subagent-row-expand"
                    data-testid="agent-headline"
                    aria-expanded={expanded}
                    onClick={() => onToggleAgent(kid.id)}
                    title={kid.summary.headline || `Toggle ${kid.title} activity`}
                  >
                    <span className="subagent-row-headline muted clip">
                      {kid.summary.headline}
                    </span>
                    <span className="agent-meta">
                      {running ? <Since at={running.at} /> : dur && <span className="agent-clock mono">{dur}</span>}
                      <ChevronRight size={13} className={`agent-chev ${expanded ? "open" : ""}`} aria-hidden />
                    </span>
                  </button>
                </div>
                {kid.summary.error && !expanded && (
                  <p className="agent-error-line">
                    <Rich text={kid.summary.error} />
                  </p>
                )}
                {expanded && <AgentActivity runId={detail.id} surface={kid} force={false} />}
                {mine.map((a) => (
                  <ToolAsk key={a.id} approval={a} onAnswer={onTool!} />
                ))}
                {nested && nested.length > 0 && renderSubagentGroup(nested)}
              </div>
            );
          })}
        </div>
      </div>
    );
  };

  const renderBranch = (surface: Surface): ReactNode => {
    const kids = subagentsByParent.get(surface.id);
    if (!kids?.length) return renderAgent(surface);
    return (
      <div key={`${surface.id}-branch`} className="agent-branch">
        {renderAgent(surface)}
        {renderSubagentGroup(kids)}
      </div>
    );
  };

  return (
    <div className="flow" data-testid="run-flow" data-phase={detail.phase} role="log" aria-label="Run">
      {prompt && (
        <section
          className={`user-prompt ${!idPrefix && focus === "you" ? "focused" : ""} ${later ? "is-follow-up" : ""}`}
          id={idPrefix ? undefined : "agent-you"}
          data-agent={idPrefix ? undefined : "you"}
          data-testid={later ? "turn-prompt" : undefined}
          tabIndex={-1}
        >
          <div className="row between gap wrap">
            {later ? (
              <span className="user-prompt-label">
                Follow-up{turn.mode ? ` · ${turn.mode === "agent" ? "one agent" : turn.mode === "code" ? "master and workers" : turn.mode}` : ""}
              </span>
            ) : (
              <span className="user-prompt-label">Request</span>
            )}
            {(onEditFromHere || onForkFromHere) && !detail.active && (
              <span className="row gap small">
                {onEditFromHere && (
                  confirmRewind ? (
                    <span className="row gap small" data-testid={`rewind-choices-${turnNum}`}>
                      <button
                        type="button"
                        className="ghost small"
                        onClick={() => {
                          setConfirmRewind(false);
                          onEditFromHere(turnNum, false);
                        }}
                      >
                        Keep changes
                      </button>
                      <button
                        type="button"
                        className="small"
                        onClick={() => {
                          setConfirmRewind(false);
                          onEditFromHere(turnNum, true);
                        }}
                      >
                        Revert files too
                      </button>
                      <button type="button" className="link small" onClick={() => setConfirmRewind(false)}>
                        Cancel
                      </button>
                    </span>
                  ) : (
                    <button
                      type="button"
                      className="link small muted"
                      data-testid={`edit-from-here-${turnNum}`}
                      onClick={() => setConfirmRewind(true)}
                    >
                      Edit from here
                    </button>
                  )
                )}
                {onForkFromHere && (
                  <button
                    type="button"
                    className="link small muted"
                    title={`Fork a new branched run from turn ${turnNum}'s checkpoint`}
                    data-testid={`fork-from-turn-${turnNum}`}
                    onClick={() => onForkFromHere(turnNum)}
                  >
                    <GitFork size={11} aria-hidden /> Fork
                  </button>
                )}
              </span>
            )}
          </div>
          <div className="user-prompt-body" data-agent-text="you">
            <RunMarkdown text={prompt} />
          </div>
        </section>
      )}

      {master && renderBranch(master)}

      {solo && <div className="workers-stack solo">{workers.map(renderBranch)}</div>}

      {workers.length > 0 && !solo && (
        <div className="workers-group" data-testid="workers-group">
          <div className="workers-group-head">
            <span>
              Workers ({doneWorkers}/{workers.length} done{activeWorkers > 0 ? ` · ${activeWorkers} active` : ""})
            </span>
            {detail.parallel && detail.parallel > 1 && (
              <span className="mono muted">pool: {detail.parallel} parallel</span>
            )}
          </div>
          <div className="workers-stack">{workers.map(renderBranch)}</div>
        </div>
      )}

      {subagentsByParent.get("root") && renderSubagentGroup(subagentsByParent.get("root")!)}

      {others.map(renderBranch)}

      {!turn?.past && pendingInteractions.length > 0 && onAnswerInteraction && (
        <div className="flow-interactions" data-testid="flow-interactions">
          {pendingInteractions.map((item) => (
            <InteractionCard key={item.id} item={item} onAnswer={onAnswerInteraction} />
          ))}
        </div>
      )}

      {!later && !prompt && list.every((s) => s.calls.length === 0) && <p className="flow-empty">This run has not started.</p>}
      {later && !turn.past && shown.length === 0 && <p className="flow-empty">Starting…</p>}
    </div>
  );
});
