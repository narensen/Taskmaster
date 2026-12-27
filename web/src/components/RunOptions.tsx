// Two run options beside the mode picker in a composer: the run's permission mode (A3) and
// a goal the daemon checks after each turn (A4). Neither is remembered across runs: a run
// that skips every question, or keeps going on its own, is asked for each time.

import * as Popover from "@radix-ui/react-popover";
import { Check, ChevronDown, Flag, FolderGit2, GitBranch, Monitor, Paperclip, ShieldCheck, Target, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { GoalProgress, PermissionMode, Provider, StagedAttachmentInput, WorkspaceMode } from "../api";

export interface StagedAttachment extends StagedAttachmentInput {
  bytes: number;
}

export async function readStagedAttachments(
  files: FileList | null,
  onWarn: (title: string, detail?: string) => void,
): Promise<StagedAttachment[]> {
  if (!files || files.length === 0) return [];
  const next: StagedAttachment[] = [];
  for (const file of Array.from(files)) {
    if (file.size > 4 * 1024 * 1024) {
      onWarn("Attachment too large", `${file.name} exceeds 4 MB`);
      continue;
    }
    const buf = await file.arrayBuffer();
    let binary = "";
    const bytes = new Uint8Array(buf);
    for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i] ?? 0);
    next.push({
      name: file.name,
      mime: file.type || "application/octet-stream",
      data_base64: btoa(binary),
      bytes: file.size,
    });
  }
  return next;
}

export function AttachmentStrip({
  files,
  onRemove,
  testId = "staged-attachments",
}: {
  files: StagedAttachment[];
  onRemove: (index: number) => void;
  testId?: string;
}) {
  if (!files.length) return null;
  return (
    <div className="ask-attachments" data-testid={testId}>
      {files.map((f, idx) => (
        <span key={`${f.name}-${idx}`} className="ops-chip">
          <Paperclip size={11} aria-hidden />
          <span className="mono">{f.name}</span>
          <button type="button" className="icon" aria-label={`Remove ${f.name}`} onClick={() => onRemove(idx)}>
            <X size={11} />
          </button>
        </span>
      ))}
    </div>
  );
}

export const PERMISSIONS: { id: PermissionMode; label: string; desc: string }[] = [
  {
    id: "supervised",
    label: "Supervised",
    desc: "Asks before every tool call.",
  },
  {
    id: "auto_edits",
    label: "Auto-accept edits",
    desc: "Edits in the run's files go through. Shell commands, network fetches and writes elsewhere still ask.",
  },
  {
    id: "auto",
    label: "Auto",
    desc: "Never asks. The worktree, the sandbox and the owned files still hold.",
  },
  {
    id: "full_access",
    label: "Full access",
    desc: "Never asks and lifts the sandbox: agents can run any command and edit any file on this machine.",
  },
];

/** Where a provider cannot stop to ask, said once under the list. */
const ASK_NOTE =
  "Claude Code and Codex can only stop to ask inside Code Mode (run_code). With their own tools they accept edits in the worktree and stay sandboxed.";

export function permissionLabel(mode: PermissionMode | null | undefined): string {
  return PERMISSIONS.find((p) => p.id === mode)?.label ?? "As in Settings";
}

export function PermissionPicker({
  value,
  onChange,
  side = "bottom",
}: {
  value: PermissionMode | null;
  onChange: (mode: PermissionMode | null) => void;
  side?: "top" | "bottom";
}) {
  const [open, setOpen] = useState(false);
  const pick = (mode: PermissionMode | null) => {
    onChange(mode);
    setOpen(false);
  };
  const options: { id: PermissionMode | null; label: string; desc: string }[] = [
    { id: null, label: "As in Settings", desc: "The approval policy in Settings → Approvals." },
    ...PERMISSIONS,
  ];
  return (
    <Popover.Root open={open} onOpenChange={setOpen} modal={false}>
      <Popover.Trigger asChild>
        <button
          type="button"
          className={`model-pill run-opt ${value ? "on" : ""} ${value === "full_access" ? "risky" : ""}`}
          aria-label={`Permissions: ${permissionLabel(value)}`}
          title="Permissions for this run"
          data-testid="permission-picker"
        >
          <ShieldCheck size={12} strokeWidth={1.9} aria-hidden />
          <span>{value ? permissionLabel(value) : "Permissions"}</span>
          <ChevronDown size={11} strokeWidth={1.8} aria-hidden />
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content className="run-opt-layer" side={side} align="start" sideOffset={6} collisionPadding={12}>
          <div className="pop run-opt-pop" role="dialog" aria-label="Permissions for this run" data-testid="permission-popover">
            <div className="run-opt-list" role="radiogroup" aria-label="Permission mode">
              {options.map((o) => {
                const on = o.id === value;
                return (
                  <button
                    key={o.id ?? "settings"}
                    type="button"
                    role="radio"
                    aria-checked={on}
                    className={`run-opt-row ${on ? "on" : ""}`}
                    data-testid={`permission-${o.id ?? "settings"}`}
                    onClick={() => pick(o.id)}
                  >
                    <span className="run-opt-check" aria-hidden>
                      {on && <Check size={12} strokeWidth={2.2} />}
                    </span>
                    <span className="run-opt-body">
                      <span className="run-opt-title">{o.label}</span>
                      <span className="run-opt-desc">{o.desc}</span>
                    </span>
                  </button>
                );
              })}
            </div>
            <p className="run-opt-note">{ASK_NOTE}</p>
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

export interface GoalChoice {
  condition: string;
  /** Unset: it goes on until the goal holds. */
  maxTurns?: number;
}

const GOAL_IDEAS = ["All tests pass", "The preview opens", "`npm test` is green", "`cargo test` is green"];

export function GoalButton({
  value,
  onChange,
  side = "bottom",
}: {
  value: GoalChoice | null;
  onChange: (goal: GoalChoice | null) => void;
  side?: "top" | "bottom";
}) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState(value?.condition ?? "");
  const [turns, setTurns] = useState(value?.maxTurns ? String(value.maxTurns) : "");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!open) return;
    setText(value?.condition ?? "");
    setTurns(value?.maxTurns ? String(value.maxTurns) : "");
  }, [open, value]);
  const save = () => {
    const condition = text.trim();
    onChange(condition ? { condition, maxTurns: Math.max(0, Math.round(Number(turns)) || 0) || undefined } : null);
    setOpen(false);
  };
  return (
    <Popover.Root open={open} onOpenChange={setOpen} modal={false}>
      <Popover.Trigger asChild>
        <button
          type="button"
          className={`model-pill run-opt ${value ? "on" : ""}`}
          aria-label={value ? `Goal: ${value.condition}` : "Set a goal"}
          title={value ? `Keeps going until: ${value.condition} ${value.maxTurns ? ` (up to ${value.maxTurns} turns)` : ""}` : "Keep going until a condition holds"}
          data-testid="goal-button"
        >
          <Target size={12} strokeWidth={1.9} aria-hidden />
          <span className="run-opt-clip">{value ? value.condition : "Goal"}</span>
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          className="run-opt-layer"
          side={side}
          align="start"
          sideOffset={6}
          collisionPadding={12}
          onOpenAutoFocus={(e) => {
            e.preventDefault();
            input.current?.focus();
          }}
        >
          <form
            className="pop run-opt-pop goal-pop"
            aria-label="Goal for this run"
            data-testid="goal-popover"
            onSubmit={(e) => {
              e.preventDefault();
              save();
            }}
          >
            <label className="goal-field">
              <span className="run-opt-title">Keep going until</span>
              <input
                ref={input}
                value={text}
                onChange={(e) => setText(e.target.value)}
                placeholder="All tests pass"
                aria-label="Goal condition"
                data-testid="goal-input"
              />
            </label>
            <div className="goal-ideas">
              {GOAL_IDEAS.map((idea) => (
                <button key={idea} type="button" className="chip-btn" onClick={() => setText(idea)}>
                  {idea}
                </button>
              ))}
            </div>
            <p className="run-opt-desc">
              After each turn the daemon checks it: the project's tests, a command in backticks, or the preview. If it does not hold, one agent
              gets the failure as its next task.
            </p>
            <div className="goal-foot">
              <label className="goal-turns">
                <span>Stop after</span>
                <input
                  type="number"
                  min={1}
                  value={turns}
                  placeholder="any"
                  onChange={(e) => setTurns(e.target.value)}
                  aria-label="Most turns"
                  data-testid="goal-turns"
                />
                <span>turns</span>
              </label>
              {value && (
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => {
                    onChange(null);
                    setOpen(false);
                  }}
                >
                  <X size={12} aria-hidden /> Clear
                </button>
              )}
              <button type="submit" className="primary small" data-testid="goal-save">
                Set goal
              </button>
            </div>
          </form>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** The goal line in a run's header: the condition, the turns used, and where it stands. */
export function GoalStatus({ goal }: { goal: GoalProgress }) {
  const where =
    goal.state === "met"
      ? "met"
      : goal.state === "stopped"
        ? "not met, stopped"
        : goal.state === "checking"
          ? "checking…"
          : goal.attempts === 0
            ? "checked after this turn"
            : "not met yet";
  return (
    <span className={`goal-status ${goal.state}`} data-testid="goal-status" title={goal.last_check ?? undefined}>
      <Target size={12} strokeWidth={1.9} aria-hidden />
      <span className="goal-cond clip">{goal.condition}</span>
      <span className="muted mono">
        {goal.attempts}/{goal.max_turns}
      </span>
      <span className="goal-where">{where}</span>
    </span>
  );
}

/** O5: race the request across two or three providers. Empty is no race. */
export function RaceButton({
  providers,
  value,
  onChange,
  side = "bottom",
}: {
  providers: Provider[];
  value: string[];
  onChange: (ids: string[]) => void;
  side?: "top" | "bottom";
}) {
  const [open, setOpen] = useState(false);
  const installed = providers.filter((p) => p.installed);
  const toggle = (id: string) => {
    const next = value.includes(id) ? value.filter((v) => v !== id) : value.length >= 3 ? value : [...value, id];
    onChange(next);
  };
  const on = value.length >= 2;
  const names = value.map((id) => providers.find((p) => p.id === id)?.name ?? id);
  return (
    <Popover.Root open={open} onOpenChange={setOpen} modal={false}>
      <Popover.Trigger asChild>
        <button
          type="button"
          className={`model-pill run-opt ${on ? "on" : ""}`}
          aria-label={on ? `Race: ${names.join(", ")}` : "Race providers"}
          title="Run the same request with two or three providers and keep the best"
          data-testid="race-button"
        >
          <Flag size={12} strokeWidth={1.9} aria-hidden />
          <span className="run-opt-clip">{on ? `Race · ${names.join(" vs ")}` : "Race"}</span>
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content className="run-opt-layer" side={side} align="start" sideOffset={6} collisionPadding={12}>
          <div className="pop run-opt-pop" role="dialog" aria-label="Race providers" data-testid="race-popover">
            <p className="run-opt-desc">
              Each provider you pick builds the whole request on its own branch. None merges until you compare them and pick one; the others are
              removed. Spend adds up: each run keeps its own budget cap.
            </p>
            <div className="run-opt-list" role="group" aria-label="Providers to race">
              {installed.map((p) => {
                const checked = value.includes(p.id);
                return (
                  <button
                    key={p.id}
                    type="button"
                    role="checkbox"
                    aria-checked={checked}
                    className={`run-opt-row ${checked ? "on" : ""}`}
                    disabled={!checked && value.length >= 3}
                    data-testid={`race-${p.id}`}
                    onClick={() => toggle(p.id)}
                  >
                    <span className="run-opt-check" aria-hidden>
                      {checked && <Check size={12} strokeWidth={2.2} />}
                    </span>
                    <span className="run-opt-body">
                      <span className="run-opt-title">{p.name}</span>
                    </span>
                  </button>
                );
              })}
            </div>
            <p className="run-opt-note">{value.length === 1 ? "Pick one more to race." : value.length >= 2 ? "Start runs the race." : "Pick two or three."}</p>
            {value.length > 0 && (
              <button type="button" className="ghost small" onClick={() => onChange([])}>
                <X size={12} aria-hidden /> No race
              </button>
            )}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** Per-run toggle allowing coding agents to access Computer & Virtual Chrome CDP while coding. */
export function ComputerAccessButton({
  value,
  onChange,
}: {
  value: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <button
      type="button"
      className={`model-pill run-opt comp-access-btn ${value ? "on" : ""}`}
      aria-pressed={value}
      aria-label={`Computer access: ${value ? "on" : "off"}`}
      title={
        value
          ? "Computer access enabled: agents can use Virtual Chrome CDP & desktop tools to set up services while coding"
          : "Allow coding agents to use Computer & Virtual Chrome CDP to set up services while coding"
      }
      data-testid="computer-access-toggle"
      onClick={() => onChange(!value)}
    >
      <Monitor size={12} strokeWidth={1.9} aria-hidden />
      <span>Computer</span>
      {value && <span className="comp-access-dot" aria-hidden />}
    </button>
  );
}

/** T3 Code-style workspace selector: isolated Worktree branch (with optional Hold for PR) vs Local checkout. */
export function WorkspacePicker({
  value,
  onChange,
  hold = false,
  onHold,
  side = "bottom",
}: {
  value: WorkspaceMode;
  onChange: (mode: WorkspaceMode) => void;
  hold?: boolean;
  onHold?: (hold: boolean) => void;
  side?: "top" | "bottom";
}) {
  const [open, setOpen] = useState(false);
  const isLocal = value === "local";
  return (
    <Popover.Root open={open} onOpenChange={setOpen} modal={false}>
      <Popover.Trigger asChild>
        <button
          type="button"
          className={`model-pill run-opt ${isLocal || hold ? "on" : ""}`}
          aria-label={`Workspace: ${isLocal ? "Local checkout" : hold ? "Worktree · Hold branch" : "Worktree"}`}
          title={
            isLocal
              ? "Local checkout: agent edits the project root directly"
              : hold
                ? "Isolated worktree branch kept open for review/PR without auto-merging"
                : "Isolated git worktree branch per run"
          }
          data-testid="workspace-picker"
        >
          {isLocal ? <FolderGit2 size={12} strokeWidth={1.9} aria-hidden /> : <GitBranch size={12} strokeWidth={1.9} aria-hidden />}
          <span>{isLocal ? "Local" : hold ? "Worktree · PR" : "Worktree"}</span>
          <ChevronDown size={11} strokeWidth={1.8} aria-hidden />
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content className="run-opt-layer" side={side} align="start" sideOffset={6} collisionPadding={12}>
          <div className="pop run-opt-pop" role="dialog" aria-label="Workspace mode" data-testid="workspace-popover">
            <div className="run-opt-list" role="radiogroup" aria-label="Workspace strategy">
              <button
                type="button"
                role="radio"
                aria-checked={value === "worktree"}
                className={`run-opt-row ${value === "worktree" ? "on" : ""}`}
                data-testid="workspace-worktree"
                onClick={() => {
                  onChange("worktree");
                  if (!onHold) setOpen(false);
                }}
              >
                <span className="run-opt-check" aria-hidden>
                  {value === "worktree" && <Check size={12} strokeWidth={2.2} />}
                </span>
                <span className="run-opt-body">
                  <span className="run-opt-title">Worktree (Isolated branch)</span>
                  <span className="run-opt-desc">Runs in its own git worktree so parallel runs never collide.</span>
                </span>
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={value === "local"}
                className={`run-opt-row ${value === "local" ? "on" : ""}`}
                data-testid="workspace-local"
                onClick={() => {
                  onChange("local");
                  setOpen(false);
                }}
              >
                <span className="run-opt-check" aria-hidden>
                  {value === "local" && <Check size={12} strokeWidth={2.2} />}
                </span>
                <span className="run-opt-body">
                  <span className="run-opt-title">Local (In-place)</span>
                  <span className="run-opt-desc">Works directly in your current checkout for rapid iteration.</span>
                </span>
              </button>
            </div>
            {value === "worktree" && onHold && (
              <label className="run-opt-hold">
                <input
                  type="checkbox"
                  checked={hold}
                  onChange={(e) => onHold(e.target.checked)}
                  data-testid="workspace-hold-checkbox"
                />
                <span>Keep branch open for PR / review (skip auto-merge)</span>
              </label>
            )}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
