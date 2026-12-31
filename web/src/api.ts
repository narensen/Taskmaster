// The daemon's HTTP API, typed after the Rust structs that produce it
// (crates/tm-daemon/src/api.rs and the tm-core types it serialises).

export type Phase = "planning" | "awaiting_approval" | "building" | "reviewing" | "verifying" | "done" | "failed";
export type PageState = "queued" | "building" | "flagged" | "passed" | "failed";
export type Tier = "worker" | "mid" | "master";
export type RoleName = "worker" | "mid" | "master" | "reviewer" | "verifier";

export interface Estimate {
  /** Fresh tokens: uncached input and output. */
  tokens: number;
  usd: number;
  /** Input expected from the provider's cache, counted apart. */
  cache_read?: number;
  /** Whether `usd` is a price at all; without one the estimate is unpriced, not $0.00. */
  priced?: boolean;
}

export interface Spend {
  calls: number;
  tokens: number;
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  cost_usd: number;
  unpriced_calls: number;
  seconds: number;
}

export interface Totals {
  calls: number;
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  tokens: number;
  fresh: number;
  cost_usd: number;
  unpriced_calls: number;
  seconds: number;
  by_role: Record<string, Spend>;
  by_model: Record<string, Spend>;
  /** `master`, `page:<id>`, or `<role> page:<id>`. */
  by_agent?: Record<string, Spend>;
}

export interface PageView {
  id: string;
  route: string | null;
  state: PageState;
  tier: Tier;
  repairs: number;
}

export interface ContractFile {
  path: string;
  content: string;
}

export interface PagePlan {
  id: string;
  route: string;
  owned_glob: string;
  cites: string[];
  brief: string;
  /** Self-contained context handed by the planner to this unit's worker. */
  context?: string;
  /** How the page's agent knows it is finished. */
  done?: string;
  /** Optional upstream worker/page IDs that must finish before this worker starts. */
  depends_on?: string[];
  units?: { id: string; owned_glob: string; brief: string; context?: string; done?: string; depends_on?: string[] }[];
  /** Skills from the store the planner attached; the page's agents read each SKILL.md. */
  skills?: string[];
  /** The phase of the sketch this unit belongs to, from 0. */
  phase?: number;
  /** Shown in a browser even though the plan is not web (true), or not although it is (false). */
  ui?: boolean;
  /** Difficulty hint (`easy`, `normal`, `hard`) used for model tier and effort routing. */
  difficulty?: string;
}

/** One agent a plan starts. Mirrors `Plan::agents` in tm-core. */
export interface AgentPlan {
  id: string;
  page: string;
  owned_glob: string;
  task: string;
  done: string;
}

const DEFAULT_DONE = "every file you own is written and does its part of the brief";

/** The build agents a plan starts: one per unit of a split page, else one per page. */
export function planAgents(plan: Plan): AgentPlan[] {
  return plan.pages.flatMap((page) => {
    const units = page.units ?? [];
    const split = units.length >= 2 && units.length <= 16;
    const list = split ? units : [{ id: page.id, owned_glob: page.owned_glob, brief: page.brief, done: page.done }];
    return list.map((u) => ({
      id: split ? `page:${page.id}/${u.id}` : `page:${page.id}`,
      page: page.id,
      owned_glob: u.owned_glob,
      task: u.brief.trim(),
      done: u.done?.trim() || DEFAULT_DONE,
    }));
  });
}

/** One phase of a run's rough sketch (PROJECT.md). */
export interface PhaseSketch {
  id: string;
  goal: string;
  delivers?: string[];
  interfaces?: string;
  test?: string;
  needs?: string;
}

/** One compact research decision recorded by the planner in PROJECT.md. */
export interface ResearchNote {
  decision: string;
  source: string;
  version: string;
}

export interface Plan {
  kind?: "web" | "library" | "cli" | "server" | "migration";
  /** Concise overview of the overall plan and worker division. */
  summary?: string;
  contracts: ContractFile[];
  pages: PagePlan[];
  estimate: Estimate;
  /** The planner's design spec every agent follows, when anything is shown in a browser. */
  design?: string;
  /** The sketch, when the run is built a phase at a time. */
  phases?: PhaseSketch[];
  /** Compact decisions from the planner's research phase. */
  research?: ResearchNote[];
}

export type Roles = Record<RoleName, string>;
export type Models = Partial<Record<RoleName, string | null>>;

export type RunState = "working" | "blocked" | "idle" | "done" | "failed" | "stopped";

export interface BlockedAgent {
  id?: string;
  call?: number;
  role?: string;
  page?: string;
  reason: string;
}

export interface BudgetGuard {
  active: boolean;
  kind?: string;
  sentence: string;
  spent_usd?: number;
  budget_usd?: number;
  estimate_usd?: number;
  spent_tokens?: number;
  budget_tokens?: number;
  estimate_tokens?: number;
}

export interface RunSummary {
  id: string;
  phase: Phase;
  /** Unified H1 state rolled up from real approvals, limits, phase and activity. */
  state?: RunState;
  /** True strictly when waiting on a real pending approval, question or limit (H1). */
  needs_you?: boolean;
  /** Explain-tooltip reason for the current state (H1). */
  state_reason?: string;
  /** Pending tool approvals mapped to their blocked agents (H1). */
  blocked_agents?: BlockedAgent[];
  /** Number of parallel worker slots configured for this run. */
  parallel?: number;
  active: boolean;
  /** The run was cancelled. Its phase is `failed`. */
  cancelled: boolean;
  error: string | null;
  /** A quota, rate-limit, or sign-in stop, when the daemon classified one. */
  limit?: RunLimit | null;
  /** Estimate-relative 2x budget pause state, when the daemon paused for Continue/Switch/Stop. */
  budget_guard?: BudgetGuard | null;
  branch: string | null;
  merged: boolean | null;
  /** The branch the run was merged into, and the short merge commit. */
  base?: string | null;
  merge_commit?: string | null;
  /** Set once the merge was taken back out: the undo commit, when, and how many files. */
  undone?: { commit: string; at: string; files: number } | null;
  pages: PageView[];
  estimate: Estimate | null;
  spent: Totals;
  review_rounds: number;
  amendments: number;
  /** Risky tool calls waiting for a person. */
  pending_approvals?: number;
  /** Open agent questions or secret/sudo prompts waiting for a person. */
  pending_interactions?: number;
  /** Open MCP URL/form elicitations waiting for a person. */
  pending_elicitations?: number;
  /** The first line of the prompt, sent with the list so a card need not fetch the run. */
  prompt_head?: string | null;
  /** First and last ledger timestamps, for the sidebar's clocks. */
  started_at?: string | null;
  last_at?: string | null;
  /** The run's own permission mode, when it set one; otherwise Settings applies (A3). */
  permission_mode?: PermissionMode | null;
  /** The goal checked after each turn, and how far it got (A4). */
  goal?: GoalProgress | null;
  /** Pin, Settle and Archive, kept by the daemon so every device agrees (A8). */
  flags?: ServerRunFlags;
}

/** A run's flags on the daemon (A8). Missing fields are false. */
export interface ServerRunFlags {
  pinned?: boolean;
  settled?: boolean;
  archived?: boolean;
  /** The daemon never settles this run on its own. */
  never_settle?: boolean;
  /** `you` or `taskmaster`, and why. */
  settled_by?: "you" | "taskmaster";
  settled_reason?: string;
  settled_at?: string;
  pr_url?: string;
  snoozed_until?: string | null;
  unread?: boolean;
}

/** O5: one provider's run in a race, as the compare view shows it. */
export interface RaceRow {
  run: string;
  provider: string;
  model?: string | null;
  phase: Phase;
  active: boolean;
  error: string | null;
  pages: number;
  passed: number;
  review_rounds: number;
  cost_usd: number;
  tokens: number;
  branch: string | null;
  merged: boolean | null;
  diff: { files: number; added: number; removed: number } | null;
}

export interface RaceView {
  race: { id: string; prompt: string; created: string; runs: { run: string; provider: string; model?: string }[]; winner?: string; picked_at?: string };
  runs: RaceRow[];
}

/** One match from searching inside runs (A7). */
export interface RunSearchHit {
  run: string;
  /** The entry's index in the run's transcript. */
  entry: number;
  agent: string;
  turn: number;
  kind: string;
  snippet: string;
  at: string;
  prompt_head: string | null;
}

/** Per-run permission mode chosen in the composer (A3). `null` follows Settings. */
export type PermissionMode = "supervised" | "auto_edits" | "auto" | "full_access";

/** A goal's progress: `checking` while the daemon tests it after a turn. */
export interface GoalProgress {
  condition: string;
  max_turns: number;
  attempts: number;
  state: "active" | "checking" | "met" | "stopped";
  last_check?: string | null;
  checked_at?: string | null;
}

export interface RunLimit {
  provider: string;
  role: string;
  kind: "quota" | "rate_limit" | "auth" | "balance";
  reset?: string | null;
  raw: string;
}

export type CancelMode = "graceful" | "force";
export type WorkspaceMode = "worktree" | "local";

export interface RunCheckRecord {
  name: string;
  status: "passed" | "failed" | "timeout" | "skipped" | "warning" | "waived" | string;
  duration_ms?: number | null;
  detail?: string | null;
}

export interface RunPendingItem {
  kind: string;
  title: string;
  detail?: string | null;
  action?: string | null;
}

export interface RunSummaryReport {
  takeaway: string;
  files: string[];
  checks: RunCheckRecord[];
  pending: RunPendingItem[];
  generated_at: string;
}

export interface RunDetail extends RunSummary {
  plan: Plan | null;
  /** The phase being built, from 0, and the one being planned after it passed. */
  phase_at?: number;
  next_phase?: number | null;
  prompt: string | null;
  /** How the run was asked for. Runs from before modes are `auto`. */
  mode?: RunMode;
  /** Whether the run executes in an isolated git branch worktree or in-place on the local checkout. */
  workspace_mode?: WorkspaceMode;
  /** Whether the finished branch stays held open instead of auto-merging. */
  hold?: boolean;
  /** Open PR URL attached to this run, when created. */
  pr_url?: string | null;
  roles: Roles;
  models: Models;
  multi_repo_task_id?: string | null;
  multi_repo_task?: MultiRepoTask | null;
  /** Active cancellation mode while the run is stopping. */
  cancelling?: CancelMode | null;
  /** Per-run USD spend cap, when configured. */
  budget_usd?: number | null;
  /** O5: the race this run is one entrant of. */
  race?: string | null;
  /** A5 (Labs): the message the person may send next, suggested after the last turn. */
  suggestion?: { text: string; at: string } | null;
  /** Whether coding agents in this run may use Computer & Virtual Chrome CDP tools. */
  computer_use?: boolean;
  /** Structured run handoff report (`takeaway`, `files`, `checks`, `pending`). */
  report?: RunSummaryReport | null;
}

export interface Flag {
  page: string;
  key: string;
  issue: string;
}

export interface Finding {
  page: string;
  key: string | null;
  file: string;
  line: number;
  failure: string;
}

export type WorkerOutcome = "passed" | { check_failed: { errors: string } } | { flagged: Flag } | { blocked: { reason: string } };

// Serde's externally tagged enum: a bare string for a unit variant, else one key.
export type RunEvent =
  | "plan_approved"
  | "plan_rejected"
  | "cancelled"
  | "resumed"
  | "follow_up"
  | { plan_ready: Plan }
  | { agent_turn: { plan: Plan } }
  | { worker_finished: { page: string; outcome: WorkerOutcome } }
  | { flag_resolved: { page: string; key: string; resolution: "conform" | "amended" } }
  | { review_finished: { findings: Finding[] } }
  | { findings_verified: { confirmed: Finding[] } }
  | { verify_finished: { failing: Record<string, string>; ok: boolean } }
  | { page_fresh: { page: string } };

export interface LedgerEntry {
  at: string;
  role: string;
  page: string | null;
  harness: string;
  model: string | null;
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  cost_usd: number | null;
  seconds: number;
  ok: boolean;
  /** Tool calls the gate refused in this call. */
  refused?: string[];
  /** The agent that made the call (`page:<id>`, `unit:<id>/<part>`), on rows that have it. */
  agent?: string | null;
  unit?: string | null;
  mcp_calls?: number | null;
  mcp_reply_bytes?: number | null;
}

export type ChangeKind =
  | "contracts_locked"
  | "shared_repaired"
  | "page_built"
  | "page_repaired"
  | "entry_amended"
  | "review_finding"
  | "verify_failed"
  | "gate_warning";

export interface ChangeEntry {
  at: string;
  kind: ChangeKind;
  page: string | null;
  commit: string | null;
  model: string | null;
  files: string[];
  keys: string[];
  summary: string;
}

export interface Attempt {
  at: string;
  tier: Tier;
  model: string;
  outcome: "merged" | "discarded" | "flagged";
  fixing: string | null;
  failure: string | null;
  files: string[];
  said: string;
  diff: string | null;
}

export interface ModelChoice {
  id: string;
  name: string;
  default: boolean;
  /** Real capabilities reported by the server (e.g. "tools", "vision", "completion"). Undefined when unknown. */
  capabilities?: string[];
  /** Context window length in tokens when reported by the server. */
  context_length?: number;
}

export interface Provider {
  id: string;
  name: string;
  installed: boolean;
  install: string;
  login: string;
  models: ModelChoice[];
  error: string | null;
}

export interface ProviderStatus {
  id: string;
  name: string;
  installed: boolean;
  path: string | null;
  version: string | null;
  /** null when the CLI cannot say without starting a session. */
  signed_in: boolean | null;
  account: string | null;
  latest: string | null;
  update_available: boolean | null;
  can_install?: boolean;
  missing_runtimes: string[];
  notes: string[];
}

export interface RuntimeStatus {
  id: string;
  name: string;
  installed: boolean;
  version: string | null;
  used_for: string;
}

export type SetupAction = "install" | "update" | "login";
export type JobState = "running" | "done" | "failed" | "cancelled";

export interface SetupJob {
  id: string;
  kind: "provider" | "runtime";
  target: string;
  action: SetupAction;
  state: JobState;
  steps: { label: string; command: string; state: "waiting" | "running" | "done" | "failed" }[];
  output: string;
  prompt: { url: string | null; code: string | null };
  accepts_input: boolean;
  exit_code: number | null;
  error: string | null;
  started: string;
  finished: string | null;
}

export type TerminalKey = "enter" | "up" | "down" | "left" | "right" | "tab" | "escape" | "backspace" | "interrupt";

export interface EntryStats {
  reuses: number;
  pass_rate: number;
  passes: number;
  fails: number;
}

export interface DictionaryEntry {
  key: string;
  tier: "local" | "commons";
  kind: "schema" | "routes" | "component_api" | "pattern" | "hint";
  summary: string;
  content: string;
  hash: string;
  stack: string;
  stats: EntryStats | null;
}

export interface Mistake {
  signature: string;
  sample: string;
  count: number;
  fix: string | null;
}

export interface Book {
  models: Record<string, Mistake[]>;
}

/** One harness/model's record across recent runs, from the cost ledger. */
export interface ModelScore {
  key: string;
  harness: string;
  model?: string;
  calls: number;
  ok_calls: number;
  units_built: number;
  first_pass_units: number;
  first_pass_rate: number;
  total_tokens: number;
  cache_read: number;
  cache_hit_rate: number;
  total_usd: number;
  avg_usd_per_call: number;
  priced_calls: number;
  avg_seconds: number;
}

export interface ModelScorecard {
  runs_sampled: number;
  models: ModelScore[];
  recommended_worker?: string;
  /** Builders that pass under half their units first time, over 3 units or more. */
  struggling?: string[];
}

/** A mistake seen this often is put in front of the model that keeps making it. */
export const PROMOTE_AT = 3;

export interface Judged extends Finding {
  outcome: "confirmed" | "rejected";
  why: string | null;
}

export interface ReviewReport {
  at: string;
  base: string;
  head: string;
  dirty: boolean;
  reviewer: string;
  verifier: string;
  reviewed: boolean;
  findings: Judged[];
  dropped: number;
  duplicates: number;
}

export interface ReviewSummary {
  id: string;
  cancelled?: boolean;
  status: "running" | "done" | "failed";
  at: string;
  target: string;
  confirmed: number | null;
  run?: string | null;
}

export interface ReviewJob {
  id: string;
  status: "running" | "done" | "failed";
  at: string;
  target: string;
  reviewer: string;
  verifier: string;
  run?: string | null;
  text?: string;
  title?: string;
  html?: string;
  height?: number;
  report?: ReviewReport;
  error?: string;
}

export interface WebUpdateCheck {
  repo: string;
  current_version: string;
  latest_version: string;
  tag: string;
  update_available: boolean;
  prerelease: boolean;
  release_url: string;
  published_at: string | null;
  notes: string;
  asset_name: string | null;
  asset_url: string | null;
  sha256sums_url: string | null;
}

export interface Health {
  ok: boolean;
  version: string;
  auth: { methods: ("pairing" | "account" | "password")[]; sign_in?: string | null };
  /** False where the daemon has no terminal (Windows, for now). Older daemons leave it out. */
  terminal?: boolean;
}

/** Who does the work: the master and its workers, one agent, or the daemon's choice. */
export type RunMode = "auto" | "code" | "agent";

export interface StagedAttachmentInput {
  name: string;
  mime?: string;
  data_base64: string;
}

export interface NewRun {
  mode?: RunMode;
  permission_mode?: PermissionMode;
  goal?: string;
  goal_max_turns?: number;
  prompt?: string;
  id?: string;
  yes?: boolean;
  roles?: Partial<Roles>;
  models?: Models;
  parallel?: number;
  timeout_secs?: number;
  template?: string;
  max_cost_usd?: number;
  computer_use?: boolean;
  hold?: boolean;
  workspace?: WorkspaceMode;
  base_ref?: string;
  attachments?: StagedAttachmentInput[];
}

export interface NewProject {
  mode?: RunMode;
  permission_mode?: PermissionMode;
  goal?: string;
  goal_max_turns?: number;
  name: string;
  prompt?: string;
  yes?: boolean;
  roles?: Partial<Roles>;
  models?: Models;
  parallel?: number;
  timeout_secs?: number;
  template?: string;
  max_cost_usd?: number;
  switch?: boolean;
  computer_use?: boolean;
  hold?: boolean;
  workspace?: WorkspaceMode;
  attachments?: StagedAttachmentInput[];
}

export interface NewReview {
  target?: string;
  base?: string;
  head?: string;
  pr?: number;
  dirty?: boolean;
  reviewer?: string;
  verifier?: string;
  reviewer_model?: string;
  verifier_model?: string;
  focus?: string;
}

/** Who an agent transcript entry is from. */
export interface AgentTag {
  id: string;
  role: string;
  /** Optional display title for spawned specialist subagents. */
  title?: string;
  /** Optional specialist kind (`research`, `review`, `design`, `test`, etc.). */
  kind?: string;
  /** Parent agent id that spawned this child subagent. */
  parent?: string;
  depth?: number;
  isolation?: string;
  writable?: boolean;
  page?: string | null;
  harness?: string;
  model?: string | null;
  owned_glob?: string | null;
  /** The work unit, when a page is split across parallel workers. */
  unit?: string | null;
  worktree?: string;
  branch?: string | null;
  call?: number;
}

export interface AgentEntry {
  at: string;
  agent: AgentTag;
  kind:
    | "start"
    | "text"
    | "thought"
    | "tool_call"
    | "permission"
    | "end"
    | "command"
    | "output"
    | "tool_diff"
    | "mcp_reply"
    | "preview"
    | "approval_requested"
    | "approval_resolved"
    | "stalled"
    | "released"
    | "restarted"
    | "turn"
    | "status"
    | "session"
    | "web_search"
    | "web_fetch"
    | "docs"
    | "html_render"
    | "interaction_requested"
    | "interaction_resolved"
    | "switch"
    | "advisories"
    | "swarm_post"
    | "swarm_worker_start"
    | "swarm_worker_done"
    | "delegate_start"
    | "delegate_done"
    | "structured_output"
    | "worktree_handoff"
    | "thread_forked"
    | "thread_merged"
    | "thread_sent"
    | "watch_pull_request"
    | "computer_use"
    | "device_screenshot"
    | "meet_joined"
    | "meet_caption"
    | "meet_spoke"
    | "meet_chat"
    | "meet_left";
  /** Desktop/browser audit action name for `computer_use` entries. */
  action?: string;
  /** Tool call id, on a `tool_call` and on the `output` that belongs to it. */
  id?: string;
  text?: string;
  title?: string;
  html?: string;
  height?: number;
  /** Unified diff attached to an `output`, when the harness sent one. */
  diff?: string;
  brief?: string;
  name?: string;
  target?: string | null;
  input?: unknown;
  tool?: string;
  allowed?: boolean;
  ok?: boolean;
  usage?: { input: number; output: number; cache_read: number; cache_write: number };
  cost_usd?: number | null;
  seconds?: number;
  error?: string;
  /** On an `end` the daemon wrote for a call that was cut off by a cancel or a stop. */
  stopped?: boolean;
  branch?: string;
  worktree?: string;
  message?: string;
  worker?: string;
  child?: string;
  isolation?: string;
  task?: string;
  fork_id?: string;
  /** On a person's `turn`: which turn of the run it opens (the first is 1), and who takes it. */
  turn?: number;
  mode?: RunMode;
  /** On a person's `turn`: the ids of the notes it took. */
  notes?: string[];
  /** On a person's `turn`: structured feedback attachments delivered with the turn. */
  context?: FeedbackContextItem[];
  command?: string;
  cwd?: string;
  typed?: boolean;
  code?: number | null;
  step?: string;
  routes?: { page: string; route: string }[];
  /** `released`: the agent asked for it, and what was freed. */
  asked?: boolean;
  processes?: number;
  lingering?: number;
  /** `stalled`: which fresh agent this is. */
  restart?: number;
  /** Phase 1 web access transcript fields (`web_search`, `web_fetch`, `docs`). */
  provider?: string;
  query?: string;
  hits?: number;
  sources?: { title: string; url: string; engine?: string }[];
  url?: string;
  final_url?: string;
  host?: string;
  bytes?: number;
  cached?: boolean;
  package?: string;
  version?: string;
  ecosystem?: string;
  symbol?: string | null;
  source?: string;
  path?: string;
  injection_flagged?: boolean;
  /** P5: oversized (>2 KiB) output body omitted from the wire; fetch via `GET /api/runs/{id}/agents/{body_index}`. */
  body_omitted?: boolean;
  body_index?: number;
  text_bytes?: number;
  diff_bytes?: number;
}

export interface OlderCallSummary {
  agent: AgentTag;
  call: number;
  start_index: number;
  end_index: number;
  entries: number;
  ok: boolean | null;
  seconds: number | null;
}

export interface CommandOutputFrame {
  mode: "append" | "replace";
  chunk?: string;
  text?: string;
  title?: string;
  html?: string;
  height?: number;
  next_offset: number;
  bytes: number;
  truncated?: boolean;
}

export type FeedbackContextItem =
  | {
      kind: "diff";
      path: string;
      repo_id?: string;
      repo_name?: string;
      revision?: string | null;
      side?: "new" | "old" | "context" | string;
      start_line?: number;
      end_line?: number;
      excerpt?: string;
      note?: string;
      owner?: string;
    }
  | {
      kind: "terminal";
      terminal_id?: string;
      run_id?: string;
      worker_id?: string;
      repo_id?: string;
      repo_name?: string;
      cwd?: string;
      excerpt: string;
      note?: string;
      redacted?: boolean;
    }
  | {
      kind: "preview";
      route: string;
      viewport?: string;
      selector?: string;
      note?: string;
      owner?: string;
      source_file?: string;
    }
  | {
      kind: "subagent";
      agent_id: string;
      label?: string;
      excerpt?: string;
      link?: string;
    };

export interface FeedbackCheckItem {
  index: number;
  owner: string | null;
  owners: string[];
  ambiguous: boolean;
  stale: boolean;
  stale_reason?: string | null;
  current_revision?: string | null;
}

export interface FeedbackCheckResponse {
  current_revision?: string | null;
  available_workers: string[];
  items: FeedbackCheckItem[];
}

export interface TurnCheckpointInfo {
  turn: number;
  commit: string;
  after?: string | null;
  has_turn_diff?: boolean;
}

export interface DiffPayload {
  scope: string;
  base: string;
  branch: string;
  diff: string;
  available?: boolean;
  reason?: string | null;
  turn?: number;
  source?: string;
  before?: string;
  after?: string;
  revision?: string;
  turns?: TurnCheckpointInfo[];
}

export interface WorktreeMissingInfo {
  code: "worktree_missing";
  error: string;
  run_id: string;
  worker_id?: string | null;
  expected_cwd: string;
  project_root: string;
}

export interface Note {
  id: string;
  to: string;
  text: string;
  at: string;
  delivered: boolean;
  mode?: RunMode;
  queued?: boolean;
  context?: FeedbackContextItem[];
  client_id?: string;
}

export interface DaemonSettings {
  project: string;
  /** Parent directory where new projects are created. */
  workspace?: string;
  /** Checked-out branch of the project, when it is a git repository. */
  branch?: string | null;
  dictionary: string;
  commons: string;
  commons_remote: boolean;
  config: string | null;
  config_default: string;
  store: string;
  /** Only the roles the person chose. A role missing here has no provider yet. */
  roles: Partial<Roles>;
  models?: Models;
  /** Whether local computer access is enabled globally in Settings. */
  computer_use?: boolean;
  /** What this machine can run at once. Workers always run here. */
  machine?: { cpus: number; free_memory_gb: number | null; max_parallel: number };
  version: string;
  approvals?: { mode: ApprovalMode; timeout_secs: number; master_answers?: boolean };
  checker?: { enabled: boolean };
  code_mode?: { enabled: boolean };
  /** The workers' sandbox: a shell inside it, and fetches to the package indexes. */
  sandbox?: { shell: boolean; package_indexes: boolean; available: boolean };
  telemetry?: { enabled: boolean };
  /** Seconds one agent call may run; 0 is no limit. */
  agents?: { timeout_secs: number; budget_usd?: number };
  /** When the daemon settles finished runs on its own (A8). */
  settle?: { after_merge_mins: number; idle_days: number };
  /** Features still being tried, each off by default. */
  labs?: { suggest_next: boolean };
  /** True RSI: ask before pulling a redacted GitHub issue on errors. */
  rsi?: { ask_on_error: boolean; repo: string };
}

export type ApprovalMode = "always" | "risky" | "never";

/** One risky tool call an agent is waiting on. */
export interface ToolApproval {
  id: string;
  run: string;
  agent: unknown;
  tool: string;
  kind: "read" | "edit" | "execute" | "fetch" | "dictionary" | "other";
  command: string | null;
  paths: string[];
  reason: string;
  at: string;
  timeout_secs: number;
}

export interface PreviewView {
  available: boolean;
  state: "none" | "starting" | "running" | "stopped" | "failed";
  url?: string | null;
  port?: number | null;
  command?: string | null;
  reason?: string | null;
  output?: string | null;
  started?: string | null;
}

export interface ServerView extends PreviewView {
  proxy_url?: string | null;
  detected_command?: string | null;
  dir?: string | null;
  actions?: ProjectAction[];
  t3_json_available?: boolean;
}

export interface PreviewCapture {
  owner: string;
  page?: string | null;
  source_file?: string | null;
  selector: string;
  outer_html: string;
  styles: Record<string, string>;
  path: string;
  viewport?: string | null;
  note?: string | null;
  region?: { x: number; y: number; width: number; height: number } | null;
  screenshot_data_url?: string | null;
}

export interface EditorInfo {
  id: string;
  name: string;
  command: string;
  installed: boolean;
}

export interface Skill {
  name: string;
  description: string;
  /** store: in Taskmaster's store. project / home: found on disk, can be copied in. */
  place: "store" | "project" | "home";
  path: string;
  enabled: boolean;
  source: { repo: string; path: string; tree: string } | null;
  installed: string | null;
  updated: string | null;
}

export interface SkillHit {
  id: string;
  name: string;
  repo: string;
  skill: string;
  installs: number;
  installed: boolean;
}

export interface GhStatus {
  installed: boolean;
  account: string | null;
  error?: string;
}

export interface HostConnection {
  id: string;
  kind: string;
  name: string;
  base: string;
  account: string | null;
  connected: boolean;
  via: "cli" | "token" | null;
  error?: string | null;
}

export interface GitRemote {
  name: string;
  url: string;
}

export interface GitState {
  repo: boolean;
  branch: string | null;
  detached: boolean;
  dirty: boolean;
  remotes: GitRemote[];
}

export interface GitStatusEntry {
  path: string;
  index: string;
  worktree: string;
}

export interface GitDetailedStatus {
  branch: string | null;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  merging: boolean;
  rebasing: boolean;
  staged: GitStatusEntry[];
  unstaged: GitStatusEntry[];
  untracked: string[];
  conflicted: string[];
}

export interface GitBranchInfo {
  name: string;
  current: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  last_commit: string;
  subject: string;
}

export interface GitStashEntry {
  index: number;
  reference: string;
  message: string;
}

export interface RiskBadge {
  kind: string;
  severity: string;
  label: string;
  detail: string;
}

export interface ReviewFileTour {
  path: string;
  layer: string;
  layer_label: string;
  added: number;
  removed: number;
  risk: string;
  impacted_files: string[];
  affected_tests: string[];
  entrypoints: string[];
  impacted_units: string[];
  risk_badges: RiskBadge[];
}

export interface ReviewLayerGroup {
  id: string;
  label: string;
  order: number;
  files: string[];
  added: number;
  removed: number;
  max_risk: string;
}

export interface BlastGraphNode {
  id: string;
  label: string;
  kind: "changed" | "impacted" | "test" | "entrypoint" | string;
  layer: string;
  risk: string;
}

export interface BlastGraphEdge {
  from: string;
  to: string;
  via: string;
}

export interface ReviewTour {
  layers: ReviewLayerGroup[];
  files: ReviewFileTour[];
  graph: {
    nodes: BlastGraphNode[];
    edges: BlastGraphEdge[];
  };
  taint_findings: Array<{
    file: string;
    sink_kind: string;
    source_hint: string;
    sink_hint: string;
    sanitized: boolean;
    evidence: string;
  }>;
  supply_chain: {
    allowed: boolean;
    added_dependencies: Array<{ ecosystem: string; name: string; version: string }>;
    findings: Array<{ package: string; category: string; severity: string; reason: string }>;
  };
  summary: {
    total_files: number;
    total_added: number;
    total_removed: number;
    total_impacted_files: number;
    max_risk: string;
  };
}

export interface StackLayerPlan {
  index: number;
  name: string;
  branch: string;
  base: string;
  files: string[];
  title: string;
  url?: string;
}

export interface GrepHit {
  path: string;
  line: number;
  column: number;
  text: string;
}

export interface ProjectEntry {
  name: string;
  path: string;
  current: boolean;
}

export interface LifecycleHook {
  name: string;
  event: string;
  command: string;
  matcher?: string | null;
  timeout_secs: number;
  fail_mode: string;
}

export interface ProjectConfigData {
  setup?: string;
  preview?: string;
  test?: string;
  shared?: string[];
  copy?: string[];
  archive?: string;
  hooks?: LifecycleHook[];
}

export interface ProjectAction {
  id: string;
  name: string;
  command: string;
  icon?: string | null;
  run_on_worktree_create?: boolean;
  run_on_settle?: boolean;
  stop_on_settle?: boolean;
  async_run?: boolean;
  preview_url?: string | null;
  auto_open_preview?: boolean;
}

export interface TrackedFolder {
  path: string;
  name: string;
}

export interface BranchNamingConfig {
  mode: "repo_conventions" | "static_prefix" | "semantic" | "custom" | string;
  prefix?: string | null;
  instructions?: string | null;
  start_from_origin?: boolean;
}

export interface ProjectIcon {
  kind: "lucide" | "emoji" | "monogram" | string;
  value: string;
  color?: string | null;
}

export interface ProjectExtras {
  actions: ProjectAction[];
  tracked_folders: TrackedFolder[];
  branch_naming: BranchNamingConfig;
  project_icon?: ProjectIcon | null;
}

export interface ResolvedRunAction {
  id: string;
  name: string;
  command: string;
  kind: "finite" | "long_lived" | string;
  source: string;
  hash: string;
  trusted: boolean;
  run_on_worktree_create: boolean;
  run_on_settle: boolean;
  stop_on_settle: boolean;
  async_run: boolean;
  preview_url?: string | null;
  auto_open_preview: boolean;
}

export interface RunActionProcess extends TerminalInfo {
  kind: "finite" | "long_lived" | string;
  action_id?: string | null;
  action_name?: string | null;
  command?: string | null;
  stop_on_settle?: boolean;
  repo_id?: string | null;
  target_url?: string | null;
  ready_url?: string | null;
  url_ready?: boolean;
  auto_open_preview?: boolean;
}

export interface RunActionsPayload {
  run_id: string;
  target: {
    cwd: string;
    source: string;
    fallback_used: boolean;
    worker_id?: string | null;
    repo_id?: string | null;
  } | null;
  worktree_missing: WorktreeMissingInfo | null;
  actions: ResolvedRunAction[];
  processes: RunActionProcess[];
  warnings: string[];
}

export interface IssueSummaryItem {
  key: string;
  host: "github" | "gitlab" | "linear" | "jira" | string;
  title: string;
  state: string;
  url: string;
  labels: string[];
  assignee?: string | null;
  updated_at?: string | null;
}

export interface TrackerStatusPayload {
  linear: { connected: boolean };
  jira: { connected: boolean; base_url?: string | null; email?: string | null };
  github: { available: boolean };
}

export interface RunLinksPayload {
  issues: { url: string; key: string; host: string; title?: string | null; state?: string | null }[];
  pull_requests: {
    url: string;
    number: number;
    host?: string | null;
    repository?: string | null;
    title?: string | null;
    state?: string | null;
    base?: string | null;
    head?: string | null;
    stack_order: number;
    watching: boolean;
    until?: string | null;
  }[];
  pr_guides: { key: string; url?: string | null; number?: number | null; summary: string; layers: unknown; updated_at: string }[];
  runs?: { run_id: string; relation: string; title?: string | null; created_at?: string | null }[];
}

export interface ProjectConfigPayload {
  exists: boolean;
  path: string;
  raw?: string;
  config?: ProjectConfigData;
  hash?: string;
  has_commands: boolean;
  trusted: boolean;
  error?: string;
  extras?: ProjectExtras;
  t3_json_available?: boolean;
}

export interface TerminalInfo {
  id: string;
  cwd: string;
  shell: string;
  started: string;
  alive: boolean;
  code: number | null;
  run_id?: string | null;
  worker_id?: string | null;
  source?: "project" | "run_worktree" | "worker_worktree" | "project_fallback" | string;
  fallback_used?: boolean;
}

// Where the daemon is, and the token it gave this device. Kept in localStorage so a
// phone that paired once stays paired.

const SERVER_KEY = "taskmaster.server";
const TOKEN_KEY = "taskmaster.token";

export function server(): string {
  return localStorage.getItem(SERVER_KEY) ?? "";
}

export function setServer(url: string) {
  const clean = url.trim().replace(/\/+$/, "");
  if (clean) localStorage.setItem(SERVER_KEY, clean);
  else localStorage.removeItem(SERVER_KEY);
}

export function token(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function setToken(value: string | null) {
  if (value) localStorage.setItem(TOKEN_KEY, value);
  else localStorage.removeItem(TOKEN_KEY);
  window.dispatchEvent(new Event("taskmaster-auth"));
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
    readonly body: unknown = null,
  ) {
    super(message);
  }
}

export type DeviceKind = "browser" | "phone" | "desktop" | "machine" | "agent";

/** One way to reach the daemon: this computer, the local network, the tailnet. */
export interface ConnectRoute {
  kind: "this-computer" | "local-network" | "tailscale" | "public" | "network" | "anywhere";
  address: string;
  /** Ends in `/`. */
  url: string;
}

export interface ConnectView {
  version: string;
  bind: string;
  /** Only this computer can reach the daemon: it listens on loopback. */
  only_this_computer: boolean;
  /** Current network exposure mode. */
  network_mode?: "local" | "lan" | "tailscale" | "public" | "all";
  /** True when a secondary listener opened from Connect can be closed without restarting. */
  can_disconnect?: boolean;
  public_url?: string | null;
  password_login_enabled?: boolean;
  owner_username?: string | null;
  active_sessions?: number;
  routes: ConnectRoute[];
  /** The phones' own road, which works from any network. `far` once a relay was found for it. */
  anywhere?: { available: boolean; on: boolean; far: boolean; phones: number };
  tailscale: { running: boolean; ip: string | null; dns: string | null };
  mcp_url: string;
  project: string;
  kinds: DeviceKind[];
}

export interface PairingOffer {
  code: string;
  label: string;
  kind: DeviceKind | "";
  expires_at: string;
  links: ConnectRoute[];
}

export interface Device {
  id: string;
  label: string;
  kind: DeviceKind;
  created: string;
  last_seen: string | null;
  current: boolean;
  scopes?: string[];
}

export interface SupabasePhone {
  id: string;
  label: string;
  user_id: string;
  created_at: string;
  last_seen_at: string | null;
}

export interface UserMemory {
  id: string;
  category: string;
  content: string;
  pinned: boolean;
  importance: number;
  source: string;
  created_at: string;
  updated_at: string;
}

export interface SupabaseStatus {
  available: boolean;
  enabled: boolean;
  configured: boolean;
  url: string;
  publishable_key: string;
  has_secret_key: boolean;
  machine_id: string;
  machine_name: string;
  online: boolean;
  schema_ready: boolean;
  missing_tables: string[];
  bucket_ready: boolean;
  sql_editor_url: string | null;
  last_sync_at: string | null;
  last_error: string | null;
  paired_phones: SupabasePhone[];
}

export interface SupabasePairResult {
  phone_id: string;
  label: string;
  machine_id: string;
  machine_name: string;
  code: string;
  expires_at: string;
  supabase_url: string;
  publishable_key: string;
  email: string;
  password: string;
  pair_payload_b64: string;
  pair_fragment: string;
}

/** What this browser calls itself when it pairs: "Chrome on Android", "Firefox on Linux". */
export function deviceLabel(ua = navigator.userAgent): { label: string; kind: DeviceKind } {
  const os = /Android/i.test(ua) ? "Android" : /iPhone|iPad/i.test(ua) ? "iOS" : /Mac OS X/i.test(ua) ? "macOS" : /Windows/i.test(ua) ? "Windows" : /Linux/i.test(ua) ? "Linux" : "";
  const browser = /Edg\//.test(ua) ? "Edge" : /Firefox\//.test(ua) ? "Firefox" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "Browser";
  const phone = /Android|iPhone|iPad/i.test(ua);
  if ((window as unknown as { __TAURI__?: unknown }).__TAURI__) return { label: `Desktop app${os ? ` on ${os}` : ""}`, kind: "desktop" };
  return { label: os ? `${browser} on ${os}` : browser, kind: phone ? "phone" : "browser" };
}

/** A pairing link's parts: the daemon's address and the one-time code after `#code=`. */
export function parsePairingLink(text: string): { base: string; code: string } | null {
  try {
    const url = new URL(text.trim());
    const code = new URLSearchParams(url.hash.slice(1)).get("code") ?? url.searchParams.get("code");
    if (!code || !/^https?:$/.test(url.protocol)) return null;
    return { base: url.origin, code: code.trim() };
  } catch {
    return null;
  }
}

/** Pair with another daemon from its link; returns its address and the token it gave. */
export async function pairAt(link: string, label: string): Promise<{ url: string; token: string }> {
  const parsed = parsePairingLink(link);
  if (!parsed) throw new Error("That is not a pairing link. It looks like http://host:8737/pair#code=…");
  let response: Response;
  try {
    response = await fetch(`${parsed.base}/api/pair`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ code: parsed.code, label, kind: "machine" }),
    });
  } catch {
    throw new Error(`Cannot reach ${parsed.base}. Is it on this network, and is local network or Tailscale access enabled there?`);
  }
  const body = (await response.json().catch(() => null)) as { token?: string; error?: string } | null;
  if (!response.ok || !body?.token) throw new Error(body?.error ?? "That link was refused: it may be used or expired. Ask for a new one.");
  return { url: parsed.base, token: body.token };
}

/** Call another daemon with its own address and token (for gallery cards of other daemons). */
export async function callAt<T>(base: string, bearer: string | null, path: string): Promise<T> {
  const response = await fetch(base.replace(/\/+$/, "") + path, {
    headers: bearer ? { authorization: `Bearer ${bearer}` } : {},
  });
  if (!response.ok) throw new ApiError(response.status, `${response.status} ${response.statusText}`);
  return (await response.json()) as T;
}

/**
 * A failed endpoint alone does not imply an outage. The connection banner listens for
 * `taskmaster-connection` and probes `/api/health` until it answers again.
 */
let reachable = true;
export function daemonReachable(): boolean {
  return reachable;
}
function setReachable(next: boolean) {
  if (next === reachable) return;
  reachable = next;
  window.dispatchEvent(new CustomEvent("taskmaster-connection", { detail: next }));
}

// Concurrent request failures share one health check. A broken endpoint must
// never cause a reconnect, invalidate itself and start a new request loop.
let checkingHost = false;
async function checkReachability() {
  if (!reachable || checkingHost) return;
  checkingHost = true;
  try {
    await api.health();
  } catch {
    // The health request publishes the network error itself.
  } finally {
    checkingHost = false;
  }
}

export async function call<T>(method: "GET" | "POST" | "PATCH" | "DELETE", path: string, body?: unknown, timeoutMs?: number): Promise<T> {
  const headers: Record<string, string> = {};
  const bearer = token();
  if (bearer) headers.authorization = `Bearer ${bearer}`;
  if (body !== undefined) headers["content-type"] = "application/json";
  let response: Response;
  try {
    response = await fetch(server() + path, {
      method,
      signal: timeoutMs ? AbortSignal.timeout(timeoutMs) : undefined,
      headers,
      ...(method !== "GET" && body !== undefined && { body: JSON.stringify(body) }),
    });
  } catch {
    if (path === "/api/health") setReachable(false);
    else void checkReachability();
    throw new ApiError(0, `cannot reach the daemon${server() ? ` at ${server()}` : ""}`);
  }
  setReachable(true);
  const text = await response.text();
  const data = text ? JSON.parse(text) : null;
  if (!response.ok) {
    if (response.status === 401 && bearer) setToken(null);
    throw new ApiError(response.status, data?.error ?? `${response.status} ${response.statusText}`, data);
  }
  return data as T;
}

const enc = encodeURIComponent;

export interface BrowseEntry {
  name: string;
  path: string;
  dir: boolean;
  size: number;
  modified: number;
}
export interface BrowseFolder {
  /** Empty for the list of recent files. */
  path: string;
  parent: string | null;
  home: string;
  places: { id: string; name: string; path: string }[];
  entries: BrowseEntry[];
  cut: boolean;
}

export interface SearchHit {
  title: string;
  url: string;
  content: string;
  engine: string;
}

export interface DiffStat {
  added: number;
  removed: number;
  files: number;
}

export interface DiffStats {
  pages: Record<string, DiffStat>;
  total: DiffStat;
}

export interface LanguageStat {
  language: string;
  files: number;
  lines: number;
}

export interface ModuleCluster {
  name: string;
  files: number;
  lines: number;
  exports: number;
  tests: number;
}

export interface HubFile {
  path: string;
  imports_in: number;
  exports: number;
  lines: number;
}

export interface ChurnFile {
  path: string;
  touches: number;
}

export interface TestLink {
  module: string;
  test_files: string[];
}

export interface Atlas {
  head: string | null;
  generated_at: string;
  total_files: number;
  total_lines: number;
  languages: LanguageStat[];
  modules: ModuleCluster[];
  hubs: HubFile[];
  hotspots: ChurnFile[];
  test_map: TestLink[];
  conventions: string[];
}

export type CheckStatus = "ok" | "warn" | "fail";

export interface DoctorCheck {
  id: string;
  label: string;
  category: string;
  status: CheckStatus;
  detail: string;
  fix: string | null;
}

export interface DoctorReport {
  ok: boolean;
  summary: string;
  checks: DoctorCheck[];
  checked_at: string;
}

export interface Policy {
  protected_globs: string[];
  denied_globs: string[];
  allowed_fetch_hosts: string[];
  denied_fetch_hosts: string[];
  max_run_cost_usd: number | null;
  daily_budget_usd: number | null;
  require_cross_family_review: boolean;
  redact_patterns: string[];
}

export interface PolicyResponse {
  policy: Policy;
  source: string | null;
  toml: string;
}

export interface Checkpoint {
  sha: string;
  short_sha: string;
  kind: string;
  label: string;
  ref_name?: string;
  page?: string;
  model?: string;
  at?: string;
}

export interface ForkRunBody {
  id?: string;
  prompt?: string;
  plan?: Plan;
  yes?: boolean;
  parallel?: number;
  max_cost_usd?: number;
  note?: string;
  checkpoint_sha?: string;
  from_turn?: number;
  mode?: RunMode;
  workspace?: WorkspaceMode;
  hold?: boolean;
}

export interface PendingInteraction {
  id: string;
  run: string;
  kind: "question" | "secret" | string;
  prompt: string;
  options: string[];
  secret_name?: string | null;
}

export interface SwarmWorker {
  name: string;
  role: string;
  harness: string;
  model?: string;
  workspace: string;
  worktree_path?: string;
  branch?: string;
  merged?: boolean;
  diff_stat?: string;
  state: "working" | "waiting" | "done" | "failed" | "killed" | string;
  tokens: number;
  cost_usd?: number;
  summary?: string;
  started_at?: string;
  updated_at: string;
}

export interface SwarmBoard {
  title?: string;
  workers: Record<string, SwarmWorker>;
  posts: { seq: number; author: string; message: string; at: string }[];
}

export interface PrInfo {
  number?: number;
  title?: string;
  url?: string;
  state?: string;
  isDraft?: boolean;
  mergeable?: string;
  reviewDecision?: string;
  headRefName?: string;
  baseRefName?: string;
}

export interface MergeReadiness {
  state: "ready" | "blocked" | "unknown" | string;
  passing: number;
  failing: number;
  pending_or_unknown: number;
  reasons?: string[];
}

export interface PrPreparation {
  target_repo?: string;
  remote: string;
  base_branch: string;
  branch: string;
  destination_branch?: string;
  reviewed_head_sha: string;
  pushed_head_sha?: string | null;
  pushed_remote?: string | null;
  pushed_target_repo?: string | null;
  pushed_branch?: string | null;
  pr_url?: string | null;
  pr_base_branch?: string | null;
  pr_target_repo?: string | null;
  pr_remote?: string | null;
  pr_destination_branch?: string | null;
  title: string;
  body: string;
  draft: boolean;
  reviewed_at: string;
}

export interface PrPreparePayload {
  run_id: string;
  branch: string;
  remotes: string[];
  branches: string[];
  current_head_sha: string;
  suggested_remote?: string | null;
  suggested_target_repo?: string | null;
  suggested_base?: string | null;
  suggested_destination_branch?: string | null;
  default_title: string;
  default_body: string;
  prep?: PrPreparation | null;
  stale_head: boolean;
}

export interface PreviewControlState {
  run_id: string;
  mode: "agent" | "draining" | "user" | string;
  epoch: number;
  in_flight: number;
  taken_at?: string | null;
  rejected_stale_actions: number;
}

export interface PrHubItem {
  run_id: string;
  branch?: string | null;
  pr_url?: string | null;
  remote?: string | null;
  base_branch?: string | null;
  head_sha?: string | null;
  reviewed_head_sha?: string | null;
  stale_head: boolean;
  watching: boolean;
  failing_checks: number;
  merge_readiness: MergeReadiness;
  phase: string;
  title: string;
  updated_at?: string | null;
}

export interface MultiRepoEntry {
  id: string;
  name: string;
  repo_path: string;
  base_branch: string;
  base_sha?: string;
  branch: string;
  worktree_path: string;
  remote?: string | null;
  publish_target?: string | null;
  test_command?: string | null;
  preview_command?: string | null;
  status: "pending" | "ready" | "failed" | "cleaned" | "cleanup_blocked" | string;
  error?: string | null;
  blocked_reason?: string | null;
  dirty_files?: string[];
  created_worktree: boolean;
  created_branch: boolean;
}

export interface MultiRepoTask {
  id: string;
  title: string;
  status: "ready" | "partial_failure" | "cleaned" | string;
  created_at: string;
  repos: MultiRepoEntry[];
}

export interface PrStatusReport {
  pr_url?: string | null;
  branch?: string | null;
  pr?: PrInfo | null;
  checks: CiCheck[];
  merge_readiness?: MergeReadiness;
}

export interface RunBundle {
  format: string;
  exported_at: string;
  run: RunSummary;
  plan: Plan | null;
  events: RunEvent[];
  ledger: LedgerEntry[];
  changes: ChangeEntry[];
  transcript: AgentEntry[];
  checkpoints: Checkpoint[];
  cache_economics: {
    total_input_tokens: number;
    fresh_input_tokens: number;
    cached_read_tokens: number;
    cache_write_tokens: number;
    output_tokens: number;
    cache_hit_rate: number;
    total_cost_usd: number;
    by_role: Record<string, { calls: number; cost_usd: number; input: number; cache_read: number; cache_write: number; output: number; seconds: number }>;
  };
}

export interface MonthlySpendReport {
  current_month: string;
  current_month_usd: number;
  alert_threshold_usd?: number | null;
  alert_triggered: boolean;
  by_month: Record<string, number>;
  total_runs: number;
  total_calls: number;
}

export interface EgressEntry {
  at: string;
  run_id?: string | null;
  host: string;
  url: string;
  allowed: boolean;
  reason?: string | null;
}

export interface GcReport {
  removed_runs: string[];
  kept_runs: number;
  worktrees_pruned: boolean;
  bytes_freed: number;
}

export interface RemoteNode {
  id: string;
  name: string;
  url: string;
  kind: string;
  labels: string[];
  max_parallel: number;
  enabled: boolean;
  has_token: boolean;
}

export interface NodeHealth {
  id: string;
  reachable: boolean;
  latency_ms: number;
  version?: string | null;
  error?: string | null;
}

export interface McpOAuthConfig {
  authorization_url?: string;
  token_url?: string;
  client_id: string;
  has_client_secret?: boolean;
  scopes: string[];
}

export interface HostPressure {
  overall: "none" | "elevated" | "severe";
  memory: "none" | "elevated" | "severe";
  cpu: "none" | "elevated" | "severe";
  io: "none" | "elevated" | "severe";
  disk: "none" | "elevated" | "severe";
  memory_used_pct?: number | null;
  cpu_psi_avg60?: number | null;
  io_psi_avg60?: number | null;
  disk_free_bytes?: number | null;
  disk_total_bytes?: number | null;
  warning?: string | null;
}

export interface DiscoveredAgentMcp {
  name: string;
  source: string;
  transport: string;
  command?: string | null;
  args: string[];
  url?: string | null;
  env_keys: string[];
  already_added: boolean;
}

export type McpTransport = "stdio" | "http" | "sse";

export interface UserMcpServer {
  name: string;
  transport?: McpTransport;
  command: string;
  args: string[];
  url?: string | null;
  headers?: Record<string, string>;
  health?: string | null;
  oauth?: McpOAuthConfig | null;
  oauth_connected?: boolean;
  env: Record<string, string>;
  secret_env_keys: string[];
  roles: string[];
  enabled: boolean;
  require_approval: boolean;
  lazy?: boolean;
  pooled?: boolean;
  pinned_schema_hash?: string | null;
  description?: string | null;
}

export interface McpToolAnnotations {
  readOnlyHint?: boolean;
  destructiveHint?: boolean;
  idempotentHint?: boolean;
  openWorldHint?: boolean;
}

export interface McpToolInfo {
  name: string;
  description: string;
  inputSchema?: Record<string, unknown>;
  annotations?: McpToolAnnotations;
  _meta?: { ui?: { resourceUri?: string; csp?: Record<string, unknown> } };
}

export interface CuratedMcpPreset {
  id: string;
  title: string;
  category: string;
  description: string;
  transport: McpTransport;
  url?: string | null;
  command?: string | null;
  args: string[];
  oauth_supported: boolean;
  oauth_scopes: string[];
  secret_env_keys: string[];
  default_roles: string[];
  lazy_recommended: boolean;
  pooled_recommended: boolean;
  official: boolean;
  docs_url?: string | null;
}

export interface McpStarterPack {
  id: string;
  title: string;
  description: string;
  preset_ids: string[];
}

export interface RegistryServerEntry {
  id: string;
  name: string;
  title: string;
  description: string;
  version: string;
  transport: McpTransport;
  url?: string | null;
  command?: string | null;
  args: string[];
  env_keys: string[];
  website_url?: string | null;
  registry_type?: string | null;
}

export interface PendingElicitation {
  id: string;
  server: string;
  run_id?: string | null;
  mode: "form" | "url" | string;
  message: string;
  requestedSchema?: Record<string, unknown> | null;
  url?: string | null;
  resolved: boolean;
  action?: string | null;
  content?: unknown;
  created_at: number;
}

export interface RuleFileStatus {
  path: string;
  present: boolean;
  bytes: number;
  hash: string;
}

export interface RulesSyncStatus {
  files: RuleFileStatus[];
  in_sync: boolean;
  primary?: string | null;
}

export interface PrWatchState {
  run_id: string;
  enabled: boolean;
  failing_checks: number;
  synced_notes: number;
  last_checked_at?: string | null;
}

export interface InboxNotification {
  id: string;
  kind: string;
  title: string;
  detail: string;
  route?: string | null;
  created_at: string;
  read: boolean;
}

export interface NotificationConfig {
  desktop: boolean;
  webhook_url?: string | null;
  on_approval: boolean;
  on_limit: boolean;
  on_finish: boolean;
}

export interface ScheduledRun {
  id: string;
  name: string;
  kind?: "cron" | "once" | string;
  schedule: string;
  run_at?: string | null;
  prompt: string;
  enabled: boolean;
  auto_approve: boolean;
  max_cost_usd?: number | null;
  run_count?: number;
  last_run_at?: string | null;
  last_run_id?: string | null;
  last_status?: string | null;
  last_acknowledged_at?: string | null;
  last_acknowledged_note?: string | null;
  next_run_at?: string | null;
}

export interface ProviderUsageWindow {
  pct: number;
  remaining_pct?: number;
  resets_at?: string;
}

export interface ProviderUsageEntry {
  provider: string;
  window_5h?: ProviderUsageWindow;
  window_7d?: ProviderUsageWindow;
  remaining_usd?: number | null;
  limit_usd?: number | null;
  remaining_label?: string | null;
  plan?: string;
  note?: string;
  source: string;
  updated_at: string;
  warning: boolean;
}

export interface UsageProviderActivity {
  provider: string;
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  tokens: number;
  cost_usd: number;
  turns: number;
  top_model?: string | null;
  last_used_at?: string | null;
}

export interface UsageWindowActivity {
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  tokens: number;
  cost_usd: number;
  turns?: number;
  coding_runs: number;
  computer_sessions: number;
  providers: UsageProviderActivity[];
}

export interface ProviderUsageSnapshot {
  usage: ProviderUsageEntry[];
  oauth_polling: boolean;
  warning_threshold_pct: number;
  activity?: UsageWindowActivity & {
    windows?: Partial<Record<"5h" | "24h" | "7d" | "all", UsageWindowActivity>>;
  };
}

export interface FeedWatch {
  routine_id?: string;
  sources: { kind: "rss" | "url" | "mcp"; url?: string; connector?: string; tool?: string; query?: string }[];
  include?: string[];
  exclude?: string[];
  authors_allow?: string[];
  authors_block?: string[];
  max_age_hours?: number;
  thresholds?: { alert: number; digest: number };
  caps?: { source_calls: number; items_fetched: number; model_items: number; wall_secs: number };
  output: "draft" | "summary" | "page";
  digest_times?: string[];
  quiet_hours?: string;
  retention_days?: number;
  backoff?: { failures: number; paused_reason?: string; next_retry_at?: number };
}

export interface RoutineHistoryEntry {
  id: string;
  routine_id: string;
  name: string;
  kind: string;
  bot_id?: string | null;
  outcome: string;
  ran_at: number;
  session_id?: string | null;
  summary?: string | null;
}

/** What a new follow-up needs. */
export interface FollowUpSpec {
  who: string;
  about: string;
  where: string;
  until: string;
  until_unix?: number | null;
}

export interface ComputerRoutine {
  id: string;
  name: string;
  kind: "cron" | "once" | "webhook" | "watch" | "feed" | "follow_up" | string;
  schedule: string;
  run_at?: string | null;
  prompt: string;
  macro_name?: string | null;
  bot_id?: string | null;
  watch_path?: string | null;
  watch?: FeedWatch;
  follow_up?: FollowUp | null;
  webhook_token?: string | null;
  mode: "virtual" | "host" | "keep" | string;
  harness?: string | null;
  model?: string | null;
  parent_session_id?: string | null;
  chain_depth?: number;
  created_by: "user" | "agent" | string;
  enabled: boolean;
  notify: boolean;
  run_count: number;
  last_run_at?: string | null;
  last_run_id?: string | null;
  last_status?: string | null;
  last_acknowledged_at?: string | null;
  last_acknowledged_note?: string | null;
  next_run_at?: string | null;
  created_at?: string;
}

/** Someone the bot is waiting to hear from. It only reads, and ends with an answer or at `until`. */
export interface FollowUp {
  who: string;
  about?: string | null;
  where?: string | null;
  until?: string | number | null;
  until_unix?: number | null;
}

export interface ComputerSettings {
  default_harness: string;
  default_model: string;
  specialist_harness: string;
  specialist_model: string;
  default_mode: "virtual" | "host" | string;
  approval_mode: "confirm_sensitive" | "confirm_all_external" | "autonomous" | string;
  default_pptx_theme: string;
  allow_self_scheduling: boolean;
  max_chain_depth: number;
  default_routine_mode: "virtual" | "host" | string;
  routine_notifications: boolean;
  max_specialists: number;
  capture_settle_ms: number;
  strict_verification: boolean;
  allow_terminal?: boolean;
  screen_without_asking?: boolean;
  voice_send_enabled?: boolean;
  voice_milestone_narration?: boolean;
  voice_cloud_fallback?: boolean;
  voice_endpoint_ms?: number;
  voice_wake_word?: string;
  fast_chat_enabled?: boolean;
  fast_chat_fallback?: boolean;
  fast_chat_model?: string;
  checkins_enabled?: boolean;
  /** "08:30" */
  checkin_time?: string;
  /** "22:00-07:00" */
  checkin_quiet?: string;
  checkin_daily_limit?: number;
}

export interface SavedMacro {
  name: string;
  kind: "computer_act" | "browser_batch" | string;
  steps: number;
  description: string;
  updated_at: string;
}

export interface IssueParseResult {
  issue: {
    host?: string;
    owner?: string;
    repo?: string;
    number?: number;
    url?: string;
    title?: string;
    body?: string;
    labels?: string[];
    issue?: { host: string; owner: string; repo: string; number: number; url: string };
  };
  prompt?: string;
  closing_link: string;
}

export interface AttachmentMeta {
  id: string;
  name: string;
  mime: string;
  bytes: number;
  relative_path: string;
}

export interface CiCheck {
  name: string;
  state: string;
  detail?: string | null;
  url?: string | null;
}

export interface PrSyncReport {
  checks: CiCheck[];
  failing_checks: number;
  comments_synced: number;
  queued_notes: { target: string; text: string }[];
  deduplicated_notes?: number;
  merge_readiness?: MergeReadiness;
}

export interface StratifiedSlice {
  difficulty: string;
  language: string;
  models: ModelScore[];
  recommended?: string | null;
}

export interface EvalSuiteTask {
  id: string;
  category: string;
  language: string;
  difficulty: string;
  prompt: string;
  hidden_test_file: string;
}

export interface WebRolePolicy {
  search: boolean;
  fetch: boolean;
}

export interface WebRoleMatrix {
  planner: WebRolePolicy;
  worker: WebRolePolicy;
  reviewer: WebRolePolicy;
  verifier: WebRolePolicy;
}

export interface WebAccessSettings {
  enabled: boolean;
  provider: string;
  endpoint: string;
  roles: WebRoleMatrix;
  allowlist: string[];
  planner_max_searches: number;
  planner_max_fetches: number;
  max_fetch_bytes: number;
  cache_ttl_secs: number;
  cache_max_mb: number;
}

export interface WebCacheStats {
  dir: string;
  entries: number;
  bytes: number;
}

export interface WebAccessPayload {
  web_access: WebAccessSettings;
  has_api_key: boolean;
  providers_with_keys?: string[];
  vault_backend: string;
  derived_allowlist: string[];
  advisory_hosts: string[];
  providers: string[];
  cache: WebCacheStats;
}

export interface WebAccessUpdate {
  enabled?: boolean;
  provider?: string;
  endpoint?: string;
  api_key?: string;
  clear_api_key?: boolean;
  roles?: WebRoleMatrix;
  allowlist?: string[];
  planner_max_searches?: number;
  planner_max_fetches?: number;
  max_fetch_bytes?: number;
  cache_ttl_secs?: number;
  cache_max_mb?: number;
}

export interface WebActivityItem {
  at: string;
  agent: AgentTag;
  kind: "web_search" | "web_fetch" | "docs" | "advisories";
  provider?: string;
  query?: string;
  hits?: number;
  sources?: { title: string; url: string; engine?: string }[];
  url?: string;
  final_url?: string;
  host?: string;
  bytes?: number;
  cached?: boolean;
  package?: string;
  version?: string | null;
  ecosystem?: string;
  symbol?: string | null;
  source?: string;
  path?: string;
  count?: number;
  advisories?: { id: string; aliases?: string[]; summary?: string }[];
  injection_flagged?: boolean;
}

export function searchWeb(q: string, endpoint: string) {
  const params = new URLSearchParams({ q });
  if (endpoint) params.set("endpoint", endpoint);
  return call<{ endpoint: string; results: SearchHit[] }>("GET", `/api/search?${params}`);
}

export interface ChromeExtensionTab {
  id: number;
  window_id: number;
  title: string;
  url: string;
  active: boolean;
  status: string;
  incognito: boolean;
}

export interface ChromeExtensionConfig {
  enabled: boolean;
  paused: boolean;
  confirm_sensitive_actions: boolean;
  blocked_domains: string[];
  confirm_domains: string[];
}

export interface ChromeExtensionStatus {
  connected: boolean;
  enabled: boolean;
  paused: boolean;
  session_id: string | null;
  extension_version: string | null;
  browser_name: string | null;
  connected_at: string | null;
  last_seen_at: string | null;
  active_tab_id: number | null;
  tab_count: number;
  tabs: ChromeExtensionTab[];
  config: ChromeExtensionConfig;
  has_screenshot: boolean;
  last_screenshot_at: string | null;
}

export interface ChromeExtensionResponse {
  status: ChromeExtensionStatus;
  install_path: string | null;
}

export interface ChromeExtensionFrame {
  mime: string;
  data_base64: string;
  tab_id?: number | null;
  url?: string;
  title?: string;
  width?: number | null;
  height?: number | null;
  captured_at?: string;
}

export const api = {
  health: () => call<Health>("GET", "/api/health"),
  pair: (code: string, label?: string, kind?: DeviceKind) => call<{ token: string }>("POST", "/api/pair", { code, label: label ?? "", kind: kind ?? "" }),
  connect: () => call<ConnectView>("GET", "/api/connect"),
  setConnectNetwork: (mode: "local" | "lan" | "tailscale") => call<ConnectView>("POST", "/api/connect/network", { mode }),
  setAnywhere: (on: boolean) => call<ConnectView>("POST", "/api/connect/anywhere", { on }),
  createPairing: (body: { label?: string; kind?: DeviceKind; ttl_secs?: number }) => call<PairingOffer>("POST", "/api/pairing", body),
  /** The Android app this computer can hand out, if it has one. */
  phoneApp: () => call<{ app?: { version: string; code: number; size: number } }>("GET", "/api/phone/app").then((r) => r.app ?? null),
  devices: () => call<{ devices: Device[] }>("GET", "/api/devices").then((r) => r.devices),
  renameDevice: (id: string, label: string) => call<{ ok: boolean }>("POST", `/api/devices/${enc(id)}/rename`, { label }),
  setDeviceScopes: (id: string, scopes: string[]) =>
    call<{ ok: boolean; scopes: string[] }>("POST", `/api/devices/${enc(id)}/scopes`, { scopes }),
  revokeDevice: (id: string) => call<{ ok: boolean }>("POST", `/api/devices/${enc(id)}/revoke`, {}),
  mintAgent: (label: string, scopes?: string[]) =>
    call<{ token: string; id: string; mcp_url: string }>("POST", "/api/devices/agent", { label, scopes: scopes ?? [] }),
  extensionStatus: () => call<ChromeExtensionResponse>("GET", "/api/extension/status"),
  extensionConfig: (patch: Partial<ChromeExtensionConfig>) =>
    call<{ config: ChromeExtensionConfig; status: ChromeExtensionStatus }>("POST", "/api/extension/config", patch),
  extensionCommand: (method: string, params: Record<string, unknown> = {}, timeout_ms?: number) =>
    call<{ ok: boolean; result: unknown }>("POST", "/api/extension/command", { method, params, timeout_ms }),
  extensionScreen: (fresh = false) =>
    call<{ ok: boolean; frame: ChromeExtensionFrame; stale?: boolean; warning?: string }>(
      "GET",
      fresh ? "/api/extension/screen?fresh=1" : "/api/extension/screen",
    ),

  runs: () => call<{ runs: RunSummary[]; seq?: number }>("GET", "/api/runs").then((r) => r.runs),
  runsDelta: (since?: number) =>
    call<{ runs: RunSummary[]; seq?: number; all_ids?: string[]; delta?: boolean }>(
      "GET",
      since !== undefined ? `/api/runs?since=${since}` : "/api/runs",
    ),
  run: (id: string) => call<RunDetail>("GET", `/api/runs/${enc(id)}`),
  createRun: (body: NewRun) => call<{ id: string }>("POST", "/api/runs", body),
  createProject: (body: NewProject) => call<{ project: string; id?: string }>("POST", "/api/projects", body),
  events: (id: string, after = 0) =>
    call<{ next: number; events: RunEvent[] }>("GET", `/api/runs/${enc(id)}/events?after=${after}`),
  ledger: (id: string, after?: number) =>
    call<{ totals: Totals; entries: LedgerEntry[]; total_entries?: number; after?: number }>(
      "GET",
      after !== undefined ? `/api/runs/${enc(id)}/ledger?after=${after}` : `/api/runs/${enc(id)}/ledger`,
    ),
  changes: (id: string) => call<{ changes: ChangeEntry[] }>("GET", `/api/runs/${enc(id)}/changes`).then((r) => r.changes),
  attempts: (id: string, page: string) =>
    call<{ attempts: Attempt[] }>("GET", `/api/runs/${enc(id)}/attempts/${enc(page)}`).then((r) => r.attempts),
  screens: (id: string) => call<{ pages: string[] }>("GET", `/api/runs/${enc(id)}/screens`).then((r) => r.pages),
  /** A screenshot as an object URL. An <img> cannot send the token, so it is fetched. */
  screen: async (id: string, page: string) => {
    const bearer = token();
    const response = await fetch(`${server()}/api/runs/${enc(id)}/screens/${enc(page)}`, {
      headers: bearer ? { authorization: `Bearer ${bearer}` } : {},
    });
    if (!response.ok) throw new ApiError(response.status, "no screenshot");
    return URL.createObjectURL(await response.blob());
  },
  approve: (id: string, note?: string) => call("POST", `/api/runs/${enc(id)}/approve`, note ? { note } : {}),
  reject: (id: string, prompt?: string) => call("POST", `/api/runs/${enc(id)}/reject`, { prompt }),
  resume: (id: string, body?: { override_budget?: boolean }) =>
    call("POST", `/api/runs/${enc(id)}/resume`, body ?? {}),
  /** One commit that puts back every file a merged run changed. 409 says why it cannot. */
  undo: (id: string) => call<{ id: string; commit: string; files: number }>("POST", `/api/runs/${enc(id)}/undo`, {}),
  cancel: (id: string, mode?: CancelMode) =>
    call<{ id: string; mode: CancelMode }>("POST", `/api/runs/${enc(id)}/cancel`, mode ? { mode } : {}),
  deleteRun: (id: string) =>
    call<{ ok: boolean; deleted: string }>("DELETE", `/api/runs/${enc(id)}`),
  restartWorker: (id: string, page: string) =>
    call<{ ok: boolean; mode: "restarted" | "queued"; page: string }>("POST", `/api/runs/${enc(id)}/workers/${enc(page)}/restart`, {}),
  updatePlan: (id: string, plan: Plan) => call<RunDetail>("POST", `/api/runs/${enc(id)}/plan`, { plan }),
  checkpoints: (id: string) =>
    call<{ checkpoints: Checkpoint[]; turn_checkpoints?: TurnCheckpointInfo[] }>("GET", `/api/runs/${enc(id)}/checkpoints`),
  forkRun: (id: string, body?: ForkRunBody) =>
    call<{ id: string; forked_from: string }>("POST", `/api/runs/${enc(id)}/fork`, body ?? {}),
  bundle: (id: string) => call<RunBundle>("GET", `/api/runs/${enc(id)}/bundle`),

  atlas: (refresh = false) =>
    call<{ atlas: Atlas }>("GET", `/api/atlas${refresh ? "?refresh=1" : ""}`).then((r) => r.atlas),
  doctor: () => call<{ doctor: DoctorReport }>("GET", "/api/doctor").then((r) => r.doctor),
  policy: () => call<PolicyResponse>("GET", "/api/policy"),
  savePolicy: (policy: Policy, repoFile = false) =>
    call<{ ok: boolean } & PolicyResponse>("POST", "/api/policy", { policy, repo_file: repoFile }),

  /** The providers' model lists. The daemon answers from a recent list unless `fresh`. */
  providers: (harness?: string, fresh = false) => {
    const query = [harness ? `harness=${enc(harness)}` : "", fresh ? "fresh=1" : ""].filter(Boolean).join("&");
    return call<{ providers: Provider[] }>("GET", `/api/providers${query ? `?${query}` : ""}`, undefined, 30_000).then((r) => r.providers);
  },
  /** Provider 5-hour/7-day usage windows and cumulative token/cost activity. */
  providerUsage: () =>
    call<ProviderUsageSnapshot>("GET", "/api/providers/usage"),
  refreshProviderUsage: () =>
    call<ProviderUsageSnapshot>("POST", "/api/providers/usage/refresh", {}),
  setup: () =>
    call<{ providers: ProviderStatus[]; runtimes: RuntimeStatus[]; jobs: SetupJob[] }>(
      "GET",
      "/api/setup",
      undefined,
      30_000,
    ),
  setupFresh: () =>
    call<{ providers: ProviderStatus[]; runtimes: RuntimeStatus[]; jobs: SetupJob[] }>(
      "GET",
      "/api/setup?fresh=1",
      undefined,
      30_000,
    ),
  localLlms: () =>
    call<{ active_base_url: string; endpoints: { id: string; name: string; base_url: string }[] }>(
      "GET",
      "/api/setup/local-llms",
    ),
  setProviderKey: (id: string, api_key: string) =>
    call<{ ok: boolean; configured: boolean }>("POST", `/api/setup/providers/${enc(id)}/key`, { api_key }),
  setProviderEndpoint: (id: string, body: { base_url: string; api_key?: string }) =>
    call<{ ok: boolean; base_url: string; configured: boolean }>(
      "POST",
      `/api/setup/providers/${enc(id)}/endpoint`,
      body,
    ),
  checkUpdate: (params?: { repo?: string; prerelease?: boolean; auto?: boolean }) => {
    const q = new URLSearchParams();
    if (params?.repo?.trim()) q.set("repo", params.repo.trim());
    if (params?.prerelease) q.set("prerelease", "true");
    if (params?.auto) q.set("auto", "true");
    const qs = q.toString();
    return call<WebUpdateCheck>("GET", `/api/update/check${qs ? `?${qs}` : ""}`);
  },
  applyUpdate: (body?: { repo?: string; prerelease?: boolean }) =>
    call<{
      repo: string;
      updated_from: string;
      updated_to: string;
      bin_dir: string;
      restart_required: boolean;
      verified_sha256: boolean;
    }>("POST", "/api/update/apply", body ?? {}),
  /** The install under way on the computer, or null when there is none. */
  updateProgress: () =>
    call<{ progress: { downloaded: number; total: number | null } | null }>("GET", "/api/update/progress").then(
      (r) => r.progress,
    ),
  computerStatus: () => call<ComputerCapabilities>("GET", "/api/computer/status"),
  startDexter: () =>
    call<{ dexter: NonNullable<ComputerCapabilities["dexter"]> }>("POST", "/api/dexter/start", {}),
  stopDexter: () =>
    call<{ stopped: boolean; dexter: NonNullable<ComputerCapabilities["dexter"]> }>("POST", "/api/dexter/stop", {}),
  t3CodeStatus: () =>
    call<{
      t3_code: {
        installed: boolean;
        mcp_reachable: boolean;
        connection_error?: string;
        phone_login?: { mcp_url: string; phone_origin: string } | null;
        configured: boolean;
        endpoint: string;
        connector_version: string;
        t3_app_version?: string | null;
        mcp_server_version?: string | null;
        version_synced: boolean;
        discovered_tools: string[];
        projects: string[];
      };
    }>("GET", "/api/t3-code/status"),
  configureT3Phone: (mcp_url: string, phone_origin: string) =>
    call<{ ok: boolean }>("POST", "/api/t3-code/connect", { phone_login: { mcp_url, phone_origin } }),
  signInLocalT3: (desktop = false) =>
    call<{ authorize_url: string; login_id?: string; opened?: boolean }>("POST", "/api/t3-code/connect",
      { local_sign_in: true, ...(desktop ? { open_browser: true } : {}) }),
  waitForT3Login: (login_id: string) =>
    call<{ state: "connected" | "pending" | "expired" | "cancelled" | "failed" }>(
      "POST", "/api/t3-code/connect", { login_id }, 25000),
  connectT3Code: (body: { endpoint?: string; authorization?: string }) =>
    call<{ t3_code: Record<string, unknown> }>("POST", "/api/t3-code/connect", body),
  syncT3Code: () =>
    call<{ t3_code: Record<string, unknown> }>("POST", "/api/t3-code/sync", {}),
  setComputerUse: (enabled: boolean) =>
    call<ComputerCapabilities>("POST", "/api/computer/toggle", { enabled }),
  setComputerMode: (mode: "host" | "virtual") =>
    call<ComputerCapabilities>("POST", "/api/computer/mode", { mode }),
  stopVirtualDesktop: () =>
    call<ComputerCapabilities>("POST", "/api/computer/virtual/stop", {}),
  loginVirtualChrome: (url?: string, botId?: string) =>
    call<{ ok: boolean; message: string }>(
      "POST",
      "/api/computer/virtual/login",
      { ...(url ? { url } : {}), ...(botId ? { bot_id: botId } : {}) },
    ),
  computerWaylandConnect: () =>
    call<{ available: boolean; connected: boolean; width: number; height: number; has_saved_token: boolean }>(
      "POST",
      "/api/computer/wayland/connect",
      {},
    ),
  computerScreen: (opts?: { compact?: boolean; full?: boolean; since_hash?: string; watch?: boolean }) =>
    call<{ mime: string; data?: string; info: string; hash?: string; unchanged?: boolean }>(
      "POST",
      "/api/computer/screen",
      opts ?? {},
    ),
  computerAct: (body: Record<string, unknown>) =>
    call<{
      ok: boolean;
      result: string;
      screen?: {
        mime: string;
        data?: string;
        info: string;
        hash?: string;
        unchanged?: boolean;
      };
    }>("POST", "/api/computer/act", body),
  computerSessions: () =>
    call<{ sessions: ComputerSessionSummary[] }>("GET", "/api/computer/sessions"),
  clearComputerSessions: (botId?: string) =>
    call<{ ok: boolean }>(
      "DELETE",
      botId ? `/api/computer/sessions?bot_id=${enc(botId)}` : "/api/computer/sessions",
    ),
  deleteComputerSession: (id: string) =>
    call<{ ok: boolean; deleted: number }>("DELETE", `/api/computer/sessions/${enc(id)}`),
  startComputerSession: (body: {
    task: string;
    bot_id?: string;
    harness?: string;
    model?: string;
    parent_session_id?: string;
    attachments?: string[];
    client_id?: string;
  }) => call<ComputerSession>("POST", "/api/computer/sessions", body),
  computerSessionStreamUrl: (id: string) => {
    const t = token();
    const base = `${server()}/api/computer/sessions/${enc(id)}/stream`;
    return t ? `${base}?token=${enc(t)}` : base;
  },
  computerVoiceSpeakMeta: async (body: {
    text: string;
    voice?: string;
    bot_id?: string;
    cloud_fallback?: boolean;
  }): Promise<{ blob: Blob; engine: string | null; cloudFallback: boolean; synthMs: number }> => {
    const headers: Record<string, string> = { "content-type": "application/json" };
    const t = token();
    if (t) headers.authorization = `Bearer ${t}`;
    const res = await fetch(`${server()}/api/computer/voice/speak`, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
    });
    if (!res.ok) {
      throw new ApiError(res.status, `Voice synth failed (${res.status})`);
    }
    const engine = res.headers.get("x-tm-tts-engine");
    const cloudFallback = res.headers.get("x-tm-voice-fallback") === "cloud";
    const synthMs = Number(res.headers.get("x-tm-tts-ms") || 0) || 0;
    return { blob: await res.blob(), engine, cloudFallback, synthMs };
  },
  computerVoiceSpeak: async (body: { text: string; voice?: string; bot_id?: string }): Promise<Blob> => {
    const res = await api.computerVoiceSpeakMeta(body);
    return res.blob;
  },
  computerVoiceTranscribe: (body: {
    audio_base64: string;
    mime?: string;
    filename?: string;
    ground?: boolean;
    cloud_fallback?: boolean;
    pre_trimmed?: boolean;
  }) =>
    call<{
      ok: boolean;
      text: string;
      raw_text?: string;
      matched_paths?: string[];
      grounding_ms?: number;
      engine?: string | null;
      model?: string | null;
      vad_ms?: number;
      stt_ms?: number;
      cloud_fallback?: boolean;
      fallback: string | null;
    }>("POST", "/api/computer/voice/transcribe", body),
  bots: () => call<BotsListResponse>("GET", "/api/bots"),
  converseBot: (body: { prompt: string; harness?: string; model?: string }) =>
    call<{ ok: boolean; bot: Bot; card?: BotCard | null; session?: ComputerSession | null }>(
      "POST",
      "/api/bots/converse",
      body,
    ),
  botInbox: (offset = 0) =>
    call<{ bots: Pick<Bot, "id" | "name">[]; cards: BotCard[]; open_count: number; watch_runs: WatchRun[] }>(
      "GET", `/api/inbox/bots?offset=${offset}`, undefined, 15000,
    ),
  botCards: (botId: string, status?: string) =>
    call<{ cards: BotCard[] }>(
      "GET",
      `/api/bots/${enc(botId)}/cards${status ? `?status=${enc(status)}` : ""}`,
    ),
  answerBotCard: (
    botId: string,
    cardId: string,
    body: { choice?: string[]; text?: string; skipped?: boolean; via?: string; action?: string },
  ) =>
    call<{
      ok: boolean;
      card: BotCard;
      next_card?: BotCard | null;
      routine?: ComputerRoutine | null;
      noted?: { memory_id: string; text: string } | string | null;
    }>("POST", `/api/bots/${enc(botId)}/cards/${enc(cardId)}/answer`, body),
  sendBotDraftCard: (
    botId: string,
    cardId: string,
    body: {
      via: "tap" | "voice" | "typed";
      transcript?: string;
      via_push_to_talk?: boolean;
      ms_since_readback?: number;
      draft_changed_since_readback?: boolean;
      reviewed_payload: BotCard["payload"];
    },
  ) =>
    call<{ ok: boolean; card: BotCard; result: unknown }>(
      "POST",
      `/api/bots/${enc(botId)}/cards/${enc(cardId)}/send`,
      body,
    ),
  botPages: (botId: string) =>
    call<{ pages: BotPage[] }>("GET", `/api/bots/${enc(botId)}/pages`),
  botPage: (botId: string, pageId: string) =>
    call<{ page: BotPage }>("GET", `/api/bots/${enc(botId)}/pages/${enc(pageId)}`),
  botTasks: (botId: string) =>
    call<{ tasks: BotTask[] }>("GET", `/api/bots/${enc(botId)}/tasks`),
  botWatchRuns: (botId: string, routineId?: string) =>
    call<{ runs: WatchRun[] }>(
      "GET",
      `/api/bots/${enc(botId)}/watches/runs${routineId ? `?routine_id=${enc(routineId)}` : ""}`,
    ),
  saveBot: (body: BotUpsertPayload) =>
    call<{ ok: boolean; bot: Bot }>("POST", "/api/bots", body),
  updateBot: (id: string, body: BotUpsertPayload) =>
    call<{ ok: boolean; bot: Bot }>("POST", `/api/bots/${enc(id)}`, body),
  cloneBot: (id: string, name?: string) =>
    call<{ ok: boolean; bot: Bot }>("POST", `/api/bots/${enc(id)}/clone`, name ? { name } : {}),
  pinBot: (id: string, pinned?: boolean) =>
    call<{ ok: boolean; bot: Bot }>("POST", `/api/bots/${enc(id)}/pin`, pinned === undefined ? {} : { pinned }),
  setAfk: (id: string, on: boolean) =>
    call<{ ok: boolean; bot: Bot }>("POST", `/api/bots/${enc(id)}/afk`, { on }),
  resetBot: (id: string) =>
    call<{ ok: boolean; bot: Bot }>("POST", `/api/bots/${enc(id)}/reset`, {}),
  deleteBot: (id: string) =>
    call<{ ok: boolean; id: string }>("POST", `/api/bots/${enc(id)}/delete`, {}),
  /** `onPart` hears how much has left, from 0 to 1. Only XMLHttpRequest can tell. */
  uploadComputerFile: (body: { name: string; data_base64: string }, onPart?: (part: number) => void) =>
    new Promise<DocArtifact>((resolve, reject) => {
      const x = new XMLHttpRequest();
      x.open("POST", `${server()}/api/computer/files`);
      const bearer = token();
      if (bearer) x.setRequestHeader("authorization", `Bearer ${bearer}`);
      x.setRequestHeader("content-type", "application/json");
      x.upload.onprogress = (e) => { if (e.lengthComputable) onPart?.(e.loaded / e.total); };
      x.onerror = () => {
        void checkReachability();
        reject(new ApiError(0, "The file did not reach Taskmaster. Try again."));
      };
      x.onload = () => {
        let data: (DocArtifact & { error?: string }) | null = null;
        try { data = JSON.parse(x.responseText); } catch { /* No answer to read. The status says enough. */ }
        if (x.status >= 200 && x.status < 300 && data) return resolve(data);
        if (x.status === 401 && bearer) setToken(null);
        reject(new ApiError(x.status, data?.error ?? "The file could not be saved. Try again.", data));
      };
      x.send(JSON.stringify(body));
    }),
  /** A folder on the computer the daemon runs on. `recent:` lists the files used lately. */
  browse: (path: string, hidden = false) =>
    call<BrowseFolder>("GET", `/api/computer/browse?path=${enc(path)}&hidden=${hidden}`),
  /** A small picture of a file, or null when it has none. */
  browseThumb: async (path: string) => {
    const bearer = token();
    const response = await fetch(`${server()}/api/computer/browse/thumb?path=${enc(path)}`, {
      headers: bearer ? { authorization: `Bearer ${bearer}` } : {},
    });
    return response.ok ? response.blob() : null;
  },
  /** A small JSON file the person chose, read but not kept. */
  browseJson: (path: string) => call<unknown>("GET", `/api/computer/browse/json?path=${enc(path)}`),
  pickComputerFile: (path: string) => call<DocArtifact>("POST", "/api/computer/files/pick", { path }),
  computerDocs: () => call<{ docs: DocArtifact[] }>("GET", "/api/computer/docs"),
  openComputerDoc: (id: string) =>
    call<{ ok: boolean; path: string }>("POST", `/api/computer/docs/${enc(id)}/open`, {}),
  computerDocAssetUrl: (relPath: string) => {
    const t = token();
    const base = `${server()}${relPath.startsWith("/") ? relPath : `/${relPath}`}`;
    if (!t) return base;
    return `${base}${base.includes("?") ? "&" : "?"}token=${enc(t)}`;
  },
  getComputerSession: (id: string) =>
    call<ComputerSession>("GET", `/api/computer/sessions/${enc(id)}`, undefined, 15_000),
  getComputerSessionsBatch: (ids: string[]) =>
    call<{ sessions: ComputerSession[] }>("POST", "/api/computer/sessions/batch", { ids }, 15_000),
  resumeComputerSession: (id: string, note?: string, opts?: { handoff_id?: string; harness?: string; model?: string }) =>
    call<ComputerSession>("POST", `/api/computer/sessions/${enc(id)}/resume`, {
      note,
      handoff_id: opts?.handoff_id,
      ...(opts?.harness ? { harness: opts.harness } : {}),
      ...(opts?.model ? { model: opts.model } : {}),
    }),
  cancelComputerSession: (id: string) =>
    call<{ ok: boolean }>("POST", `/api/computer/sessions/${enc(id)}/cancel`, {}),
  /** Ask a running job a question; answered from its live state without interrupting it. */
  askComputerSession: (id: string, question: string, allowModel = true) =>
    call<{ aside: BotAside; session: ComputerSession | null }>(
      "POST",
      `/api/computer/sessions/${enc(id)}/ask`,
      { question, allow_model: allowModel },
    ),
  searchSaid: (q: string) => call<{ hits: SaidHit[] }>("GET", `/api/computer/search?q=${enc(q)}`).then((r) => r.hits),
  /** Talk to a bot while it works. It answers at once, passes a change to its work, or keeps something for after. */
  talkComputerSession: (id: string, text: string) =>
    call<{ kind: "talk" | "change" | "later"; say: string }>("POST", `/api/computer/sessions/${enc(id)}/talk`, { text }),
  /** Steer a running job; the instruction reaches the worker with its next step. */
  steerComputerSession: (id: string, text: string, clientId?: string) =>
    call<{ outcome: "queued" | "resumed" }>("POST", `/api/computer/sessions/${enc(id)}/steer`, { text, client_id: clientId }),
  computerLogs: (opts?: { limit?: number; session_id?: string; only_issues?: boolean; issue?: string }) => {
    const q = new URLSearchParams();
    if (opts?.limit) q.set("limit", String(opts.limit));
    if (opts?.session_id) q.set("session_id", opts.session_id);
    if (opts?.only_issues) q.set("only_issues", "true");
    if (opts?.issue) q.set("issue", opts.issue);
    const qs = q.toString();
    return call<ComputerLogsReport>("GET", `/api/computer/logs${qs ? `?${qs}` : ""}`);
  },
  clearComputerLogs: () => call<{ ok: boolean }>("DELETE", "/api/computer/logs"),
  exportComputerLogs: async (): Promise<string> => {
    const headers: Record<string, string> = {};
    const t = token();
    if (t) headers.Authorization = `Bearer ${t}`;
    const res = await fetch(`${server()}/api/computer/logs/export`, { headers });
    if (!res.ok) throw new Error(`Export failed (${res.status})`);
    return res.text();
  },
  startProviderJob: (id: string, action: SetupAction) => call<SetupJob>("POST", `/api/setup/providers/${enc(id)}/${action}`, {}),
  installRuntime: (id: string) => call<SetupJob>("POST", `/api/setup/runtimes/${enc(id)}/install`, {}),
  job: (id: string) => call<SetupJob>("GET", `/api/setup/jobs/${enc(id)}`),
  jobInput: (id: string, body: { text?: string; key?: TerminalKey }) => call("POST", `/api/setup/jobs/${enc(id)}/input`, body),
  cancelJob: (id: string) => call<SetupJob>("POST", `/api/setup/jobs/${enc(id)}/cancel`, {}),
  templates: () => call<{ templates: string[] }>("GET", "/api/templates").then((r) => r.templates),
  dictionary: (q: string) =>
    call<{ entries: DictionaryEntry[] }>("GET", `/api/dictionary?q=${enc(q)}`).then((r) => r.entries),
  entry: (key: string) => call<DictionaryEntry>("GET", `/api/dictionary/${enc(key)}`),
  errorography: () => call<Book>("GET", "/api/errorography"),
  scorecard: () => call<ModelScorecard>("GET", "/api/scorecard"),

  agents: (id: string, after = 0, opts?: { window?: "recent"; before?: number; stub?: boolean }) => {
    const params = new URLSearchParams();
    if (opts?.window) params.set("window", opts.window);
    else if (opts?.before !== undefined) params.set("before", String(opts.before));
    else params.set("after", String(after));
    if (opts?.stub) params.set("stub", "1");
    return call<{
      next: number;
      entries: AgentEntry[];
      window_start?: number;
      window_end?: number;
      has_older?: boolean;
      older_calls?: OlderCallSummary[];
    }>("GET", `/api/runs/${enc(id)}/agents?${params}`, undefined, 30_000);
  },
  /** A9: give seats of a run that is not working to another provider; the next agent gets a handoff. */
  switchRoles: (id: string, body: { roles?: Partial<Roles>; models?: Partial<Record<RoleName, string>> }) =>
    call<{ roles: Roles; models: Models; handoff: { to: Record<string, string> } | null }>("POST", `/api/runs/${enc(id)}/roles`, body),
  /** O5: the same request once per provider (2 or 3), each held on its branch. */
  createRace: (body: {
    prompt: string;
    template?: string;
    attachments?: StagedAttachmentInput[];
    goal?: string;
    goal_max_turns?: number;
    providers: string[];
    models?: Record<string, string>;
    mode?: RunMode;
    yes?: boolean;
    parallel?: number;
    max_cost_usd?: number;
    permission_mode?: PermissionMode;
    computer_use?: boolean;
  }) =>
    call<{ id: string; runs: { run: string; provider: string }[] }>("POST", "/api/races", body),
  race: (id: string) => call<RaceView>("GET", `/api/races/${enc(id)}`, undefined, 15_000),
  pickRace: (id: string, run: string) => call<RaceView>("POST", `/api/races/${enc(id)}/pick`, { run }, 30_000),
  setRunFlags: (
    id: string,
    flags: {
      pinned?: boolean;
      settled?: boolean;
      archived?: boolean;
      never_settle?: boolean;
      unread?: boolean;
      snoozed_until?: string | null;
      snooze_seconds?: number;
      unsnooze?: boolean;
    },
  ) =>
    call<{ flags: ServerRunFlags }>("POST", `/api/runs/${enc(id)}/flags`, flags).then((r) => r.flags),
  /** Words from the project's runs (A7): each hit names the run, the entry, the agent and the turn. */
  searchRuns: (q: string, limit = 20) =>
    call<{ hits: RunSearchHit[] }>("GET", `/api/search/runs?q=${encodeURIComponent(q)}&limit=${limit}`).then((r) => r.hits),
  agentEntry: (id: string, index: number) =>
    call<{ index: number; text: string | null; diff: string | null; entry: AgentEntry }>(
      "GET",
      `/api/runs/${enc(id)}/agents/${index}`,
    ),
  notes: (id: string) => call<{ notes: Note[] }>("GET", `/api/runs/${enc(id)}/notes`).then((r) => r.notes),
  addNote: (
    id: string,
    to: string,
    text: string,
    mode?: RunMode,
    queued?: boolean,
    opts?: { context?: FeedbackContextItem[]; client_id?: string },
  ) => {
    const body: Record<string, unknown> = { to, text };
    if (mode) body.mode = mode;
    if (queued) body.queued = true;
    if (opts?.context?.length) body.context = opts.context;
    if (opts?.client_id) body.client_id = opts.client_id;
    return call<Note>("POST", `/api/runs/${enc(id)}/notes`, body);
  },
  addNotesBatch: (
    id: string,
    payload: {
      notes?: { to: string; text: string; context?: FeedbackContextItem[]; client_id?: string }[];
      comments?: { file: string; line: number; text: string; to?: string }[];
      mode?: RunMode;
      queued?: boolean;
      client_id?: string;
    },
  ) => call<{ count: number; notes: Note[]; deduplicated?: boolean }>("POST", `/api/runs/${enc(id)}/notes/batch`, payload),
  checkFeedback: (id: string, context: FeedbackContextItem[]) =>
    call<FeedbackCheckResponse>("POST", `/api/runs/${enc(id)}/feedback/check`, { context }),
  editNote: (id: string, note: string, text?: string, queued?: boolean, context?: FeedbackContextItem[]) => {
    const body: Record<string, unknown> = {};
    if (text !== undefined) body.text = text;
    if (queued !== undefined) body.queued = queued;
    if (context !== undefined) body.context = context;
    return call<{ notes: Note[] }>("POST", `/api/runs/${enc(id)}/notes/${enc(note)}`, body);
  },
  promoteNote: (id: string, note: string) =>
    call<{ ok: boolean; notes: Note[] }>("POST", `/api/runs/${enc(id)}/notes/${enc(note)}/promote`, {}),
  reorderNote: (id: string, note: string, before_id: string | null) =>
    call<{ ok: boolean; notes: Note[] }>("POST", `/api/runs/${enc(id)}/notes/${enc(note)}/reorder`, { before_id }),
  swarm: (id: string) =>
    call<SwarmBoard>("GET", `/api/runs/${enc(id)}/swarm`),
  postSwarm: (
    id: string,
    body: {
      action: "title" | "post" | "add" | "merge" | "kill";
      title?: string;
      author?: string;
      message?: string;
      worker?: string;
      name?: string;
      brief?: string;
      harness?: string;
      model?: string;
      workspace?: "inherit" | "worktree";
      n?: number;
      tasks?: string[];
    },
  ) => call<SwarmBoard>("POST", `/api/runs/${enc(id)}/swarm`, body),
  interactions: (run?: string) =>
    call<{ interactions: PendingInteraction[] }>("GET", run ? `/api/interactions?run=${enc(run)}` : "/api/interactions").then(
      (r) => r.interactions,
    ),
  respondInteraction: (id: string, value: string) =>
    call<{ ok: boolean; id: string; kind: string; run?: string }>("POST", `/api/interactions/${enc(id)}`, { value }),
  rewind: (id: string, turn: number, revertFiles: boolean) =>
    call<{ ok: boolean; turn: number; message: string; reverted_files: boolean; dropped_entries: number }>(
      "POST",
      `/api/runs/${enc(id)}/rewind`,
      { turn, revert_files: revertFiles },
    ),
  terminal: (id: string, command: string) =>
    call<{ ok: boolean; code: number | null; output: string }>("POST", `/api/runs/${enc(id)}/terminal`, { command }),
  diff: (
    id: string,
    scope: "run" | "page" | "worker" | "turn",
    opts?: string | { page?: string; worker?: string; turn?: number },
  ) => {
    const qs = new URLSearchParams({ scope });
    if (typeof opts === "string" && opts) {
      qs.set(scope === "worker" ? "worker" : "page", opts);
    } else if (opts && typeof opts === "object") {
      if (opts.page) qs.set("page", opts.page);
      if (opts.worker) qs.set("worker", opts.worker);
      if (opts.turn !== undefined) qs.set("turn", String(opts.turn));
    }
    return call<DiffPayload>("GET", `/api/runs/${enc(id)}/diff?${qs.toString()}`);
  },
  diffStats: (id: string) => call<DiffStats>("GET", `/api/runs/${enc(id)}/diff-stats`),
  reviewTour: (id: string) => call<ReviewTour>("GET", `/api/runs/${enc(id)}/tour`),
  applyRunHunk: (id: string, body: { patch: string; action: "accept" | "revert"; path?: string }) =>
    call<{ ok: boolean; action: string; target?: string; commit?: string }>("POST", `/api/runs/${enc(id)}/hunk`, body),
  prPrepare: (id: string) => call<PrPreparePayload>("GET", `/api/runs/${enc(id)}/pr/prepare`),
  savePrPrepare: (
    id: string,
    body: {
      target_repo?: string;
      remote: string;
      base_branch: string;
      destination_branch?: string;
      title?: string;
      body?: string;
      draft?: boolean;
    },
  ) => call<{ prep: PrPreparation; stale_head: boolean }>("POST", `/api/runs/${enc(id)}/pr/prepare`, body),
  draftPr: (
    id: string,
    body?: {
      title?: string;
      body?: string;
      draft?: boolean;
      target_repo?: string;
      remote?: string;
      base_branch?: string;
      destination_branch?: string;
      expected_head_sha?: string;
      re_reviewed?: boolean;
    },
  ) =>
    call<{
      url: string;
      reused?: boolean;
      target_repo?: string;
      remote?: string;
      base_branch?: string;
      destination_branch?: string;
      head_sha?: string;
    }>(
      "POST",
      `/api/runs/${enc(id)}/pr`,
      body ?? {},
    ),
  openStackedPrs: (id: string, body?: { draft?: boolean; dry_run?: boolean }) =>
    call<{ ok: boolean; dry_run: boolean; layers: StackLayerPlan[] }>("POST", `/api/runs/${enc(id)}/pr/stack`, body ?? {}),
  proposeContract: (id: string, path: string, proposed_content: string) =>
    call<{ proposal: { compatible: boolean; breaking_changes?: string[]; summary?: string } }>(
      "POST",
      `/api/runs/${enc(id)}/contracts/propose`,
      { path, proposed_content },
    ),
  approvals: (run?: string) =>
    call<{ approvals: ToolApproval[]; mode: ApprovalMode; timeout_secs: number }>(
      "GET",
      run ? `/api/approvals?run=${enc(run)}` : "/api/approvals",
    ),
  approveTool: (id: string) => call<{ id: string; allowed: boolean }>("POST", `/api/approvals/${enc(id)}/approve`, {}),
  denyTool: (id: string) => call<{ id: string; allowed: boolean }>("POST", `/api/approvals/${enc(id)}/deny`, {}),
  /** Save role choices. Roles left out keep what was saved; an empty string forgets one. */
  setRoleDefaults: (body: { roles: Partial<Roles>; models?: Models }) => call<DaemonSettings>("POST", "/api/settings", body),
  setApprovals: (body: { approvals?: ApprovalMode; approval_timeout_secs?: number; approvals_master_answers?: boolean }) =>
    call<DaemonSettings>("POST", "/api/settings", body),
  setChecker: (enabled: boolean) => call<DaemonSettings>("POST", "/api/settings", { checker: enabled }),
  setCodeMode: (enabled: boolean) => call<DaemonSettings>("POST", "/api/settings", { code_mode: enabled }),
  setSandbox: (change: { shell?: boolean; package_indexes?: boolean }) => call<DaemonSettings>("POST", "/api/settings", { sandbox: change }),
  setTelemetry: (enabled: boolean) => call<DaemonSettings>("POST", "/api/settings", { telemetry: enabled }),
  setAgentTimeout: (secs: number) => call<DaemonSettings>("POST", "/api/settings", { agent_timeout_secs: secs }),
  setSettle: (body: { settle_after_merge_mins?: number; settle_idle_days?: number }) => call<DaemonSettings>("POST", "/api/settings", body),
  setLabs: (body: { labs_suggest_next?: boolean }) => call<DaemonSettings>("POST", "/api/settings", body),
  setUsagePolling: (enabled: boolean) => call<DaemonSettings>("POST", "/api/settings", { usage_oauth_polling: enabled }),
  logs: () => call<{ path: string | null; lines: string[] }>("GET", "/api/logs"),
  exportSettings: () => call<{ settings: Record<string, unknown>; note: string }>("GET", "/api/settings/export"),
  importSettings: (settings: unknown) => call<DaemonSettings>("POST", "/api/settings/import", { settings }),
  resetSettings: () => call<DaemonSettings>("POST", "/api/settings/reset", {}),
  preview: (id: string) => call<PreviewView>("GET", `/api/runs/${enc(id)}/preview`, undefined, 15_000),
  startPreview: (id: string) => call<PreviewView>("POST", `/api/runs/${enc(id)}/preview`, {}, 30_000),
  restartPreview: (id: string) => call<PreviewView>("POST", `/api/runs/${enc(id)}/preview/restart`, {}),
  stopPreview: (id: string) => call<PreviewView>("POST", `/api/runs/${enc(id)}/preview/stop`, {}),
  previewControl: (id: string) => call<PreviewControlState>("GET", `/api/runs/${enc(id)}/preview/control`),
  previewTakeover: (id: string) => call<PreviewControlState>("POST", `/api/runs/${enc(id)}/preview/takeover`, {}),
  previewReturnControl: (id: string) => call<PreviewControlState>("POST", `/api/runs/${enc(id)}/preview/return`, {}),
  prHub: () => call<{ items: PrHubItem[] }>("GET", "/api/prs/hub").then((r) => r.items),
  multiRepoTasks: () => call<{ tasks: MultiRepoTask[] }>("GET", "/api/multi-repo/tasks").then((r) => r.tasks),
  createMultiRepoTask: (body: {
    title: string;
    repos: { name?: string; repo_path: string; base_branch?: string; branch?: string; remote?: string; publish_target?: string }[];
  }) => call<{ task: MultiRepoTask }>("POST", "/api/multi-repo/tasks", body).then((r) => r.task),
  retryMultiRepoTask: (id: string) =>
    call<{ task: MultiRepoTask }>("POST", `/api/multi-repo/tasks/${enc(id)}/retry`, {}).then((r) => r.task),
  cleanupMultiRepoTask: (id: string) =>
    call<{ task: MultiRepoTask; removed_worktrees: number; removed_branches: number }>(
      "POST",
      `/api/multi-repo/tasks/${enc(id)}/cleanup`,
      {},
    ),
  multiRepoTaskDiff: (id: string, repoId: string) =>
    call<{
      repo_id: string;
      status: "clean" | "has_changes" | "missing_worktree" | "git_error" | string;
      diff: string;
      stat: string;
      untracked_files?: string[];
      error?: string | null;
    }>(
      "GET",
      `/api/multi-repo/tasks/${enc(id)}/diff?repo=${enc(repoId)}`,
    ),
  multiRepoPrPrepare: (taskId: string, repoId: string) =>
    call<PrPreparePayload>("GET", `/api/multi-repo/tasks/${enc(taskId)}/repos/${enc(repoId)}/pr/prepare`),
  saveMultiRepoPrPrepare: (
    taskId: string,
    repoId: string,
    body: {
      target_repo?: string;
      remote: string;
      base_branch: string;
      destination_branch?: string;
      title?: string;
      body?: string;
      draft?: boolean;
    },
  ) =>
    call<{ prep: PrPreparation; stale_head: boolean }>(
      "POST",
      `/api/multi-repo/tasks/${enc(taskId)}/repos/${enc(repoId)}/pr/prepare`,
      body,
    ),
  publishMultiRepoPr: (
    taskId: string,
    repoId: string,
    body?: {
      target_repo?: string;
      remote?: string;
      base_branch?: string;
      destination_branch?: string;
      expected_head_sha?: string;
      draft?: boolean;
    },
  ) =>
    call<{
      url: string;
      reused?: boolean;
      target_repo?: string;
      remote?: string;
      base_branch?: string;
      destination_branch?: string;
      head_sha?: string;
    }>("POST", `/api/multi-repo/tasks/${enc(taskId)}/repos/${enc(repoId)}/pr`, body ?? {}),
  projectServer: () => call<ServerView>("GET", "/api/server"),
  startProjectServer: (body?: { command?: string; port?: number }) => call<ServerView>("POST", "/api/server/start", body ?? {}),
  restartProjectServer: (body?: { command?: string; port?: number }) => call<ServerView>("POST", "/api/server/restart", body ?? {}),
  stopProjectServer: () => call<ServerView>("POST", "/api/server/stop", {}),
  serverProxyUrl: (route = "/") => {
    const t = token();
    const trimmed = route.trim() || "/";
    const [rawPath, rawSearch] = trimmed.split("?", 2);
    const normPath = rawPath!.startsWith("/") ? rawPath! : `/${rawPath}`;
    const params = new URLSearchParams(rawSearch ?? "");
    if (t) params.set("token", t);
    const qs = params.toString();
    return `${server()}/api/server/proxy${normPath}${qs ? `?${qs}` : ""}`;
  },
  ship: () =>
    call<{
      project: string;
      git: { branch: string | null; clean: boolean; dirty_count: number; remote: string | null };
      targets: Array<{
        id: string;
        ecosystem: string;
        name: string;
        version?: string | null;
        manifest: string;
        private: boolean;
        dry_run_command: string;
        publish_command: string;
        notes?: string | null;
      }>;
    }>("GET", "/api/ship"),
  shipDryRun: (target: string) =>
    call<{ ok: boolean; target: string; command: string; exit_code: number | null; duration_ms: number; output: string }>(
      "POST",
      "/api/ship/dry-run",
      { target },
    ),
  shipPublish: (target: string, otp?: string, allow_dirty = false) =>
    call<{ ok: boolean; target: string; command: string; exit_code: number | null; duration_ms: number; output: string }>(
      "POST",
      "/api/ship/publish",
      { target, ...(otp ? { otp } : {}), allow_dirty },
    ),
  previewProxyUrl: (id: string, route = "/") => {
    const t = token();
    const trimmed = route.trim() || "/";
    const [rawPath, rawSearch] = trimmed.split("?", 2);
    const normPath = rawPath!.startsWith("/") ? rawPath! : `/${rawPath}`;
    const params = new URLSearchParams(rawSearch ?? "");
    if (t) params.set("token", t);
    const qs = params.toString();
    return `${server()}/api/runs/${enc(id)}/preview/proxy${normPath}${qs ? `?${qs}` : ""}`;
  },
  previewCapture: (
    id: string,
    body: {
      selector: string;
      outer_html: string;
      styles: Record<string, string>;
      path: string;
      source_file?: string | null;
      text?: string | null;
      note?: string | null;
      region?: { x: number; y: number; width: number; height: number } | null;
      screenshot_data_url?: string | null;
    },
  ) => call<PreviewCapture>("POST", `/api/runs/${enc(id)}/preview/capture`, body),
  settings: () => call<DaemonSettings>("GET", "/api/settings"),
  editors: () => call<{ editors: EditorInfo[]; default: string }>("GET", "/api/editors"),
  open: (body: { path: string; run?: string; line?: number; column?: number; editor?: string; reveal?: boolean }) =>
    call<{ command: string; args: string[]; path: string }>("POST", "/api/open", body),
  paths: (paths: string[]) =>
    call<{ paths: Record<string, string | null>; project: string }>("POST", "/api/paths", { paths }),
  file: (path: string) =>
    call<{ path: string; full: string; content: string; truncated: boolean }>("GET", `/api/file?path=${enc(path)}`),
  saveFile: (path: string, content: string) =>
    call<{ ok: boolean; path: string; bytes: number }>("POST", "/api/file", { path, content }),
  files: () => call<{ files: string[] }>("GET", "/api/files").then((r) => r.files),
  grep: (q: string) => call<{ hits: GrepHit[]; truncated: boolean }>("GET", `/api/grep?q=${enc(q)}`),
  projects: () => call<{ projects: ProjectEntry[]; workspace: string }>("GET", "/api/projects"),
  openProject: (path: string) => call<{ project: string }>("POST", "/api/projects/open", { path }),
  projectConfig: () => call<ProjectConfigPayload>("GET", "/api/project-config"),
  trustProjectConfig: (hash?: string) => call<ProjectConfigPayload>("POST", "/api/project-config/trust", hash ? { hash } : {}),
  generateProjectConfig: (overwrite = false) => call<ProjectConfigPayload>("POST", "/api/project-config/generate", { overwrite }),
  projectExtras: () => call<{ extras: ProjectExtras; t3_json_available: boolean }>("GET", "/api/project-config/extras"),
  saveProjectExtras: (extras: ProjectExtras) => call<{ extras: ProjectExtras }>("POST", "/api/project-config/extras", extras),
  importT3Actions: () => call<{ extras: ProjectExtras; warnings?: string[] }>("POST", "/api/project-config/import-t3", {}),
  runProjectAction: (
    actionId: string,
    opts?: { run_id?: string; worker_id?: string; fallback_project_root?: boolean; approved_hash?: string },
  ) =>
    call<{ ok: boolean; exit_code: number | null; action: string; cwd?: string; stdout: string; stderr: string }>(
      "POST",
      `/api/project-config/actions/${enc(actionId)}/run`,
      opts ?? {},
    ),
  runActions: (
    runId: string,
    opts?: { worker_id?: string | null; repo_id?: string | null; fallback_project_root?: boolean },
  ) => {
    const qs = new URLSearchParams();
    if (opts?.worker_id) qs.set("worker_id", opts.worker_id);
    if (opts?.repo_id) qs.set("repo_id", opts.repo_id);
    if (opts?.fallback_project_root) qs.set("fallback_project_root", "true");
    const tail = qs.toString() ? `?${qs.toString()}` : "";
    return call<RunActionsPayload>("GET", `/api/runs/${enc(runId)}/actions${tail}`);
  },
  trustRunAction: (
    runId: string,
    actionId: string,
    hash: string,
    workerId?: string | null,
    repoId?: string | null,
  ) =>
    call<{ ok: boolean; action_id: string; hash: string; trusted: boolean }>(
      "POST",
      `/api/runs/${enc(runId)}/actions/${enc(actionId)}/trust`,
      { hash, worker_id: workerId ?? undefined, repo_id: repoId ?? undefined },
    ),
  startRunAction: (
    runId: string,
    actionId: string,
    opts?: { worker_id?: string | null; repo_id?: string | null; fallback_project_root?: boolean; approved_hash?: string },
  ) =>
    call<{ process: RunActionProcess }>(
      "POST",
      `/api/runs/${enc(runId)}/actions/${enc(actionId)}/run`,
      {
        worker_id: opts?.worker_id ?? undefined,
        repo_id: opts?.repo_id ?? undefined,
        fallback_project_root: opts?.fallback_project_root ?? false,
        approved_hash: opts?.approved_hash ?? undefined,
      },
    ),
  stopRunActionProcess: (runId: string, procId: string) =>
    call<{ process: RunActionProcess }>(
      "POST",
      `/api/runs/${enc(runId)}/actions/processes/${enc(procId)}/stop`,
      {},
    ),
  terminals: () => call<{ terminals: TerminalInfo[] }>("GET", "/api/terminals").then((r) => r.terminals),
  openTerminal: (
    cols: number,
    rows: number,
    opts?: { run_id?: string; worker_id?: string; repo_id?: string; fallback_project_root?: boolean; thread_id?: string },
  ) => {
    const body: Record<string, unknown> = { cols, rows };
    if (opts?.thread_id) body.thread_id = opts.thread_id;
    if (opts?.run_id) body.run_id = opts.run_id;
    if (opts?.worker_id) body.worker_id = opts.worker_id;
    if (opts?.repo_id) body.repo_id = opts.repo_id;
    if (opts?.fallback_project_root) body.fallback_project_root = true;
    return call<TerminalInfo>("POST", "/api/terminals", body);
  },
  terminalInput: (id: string, data: string) => call("POST", `/api/terminals/${enc(id)}/input`, { data }),
  resizeTerminal: (id: string, cols: number, rows: number) => call("POST", `/api/terminals/${enc(id)}/resize`, { cols, rows }),
  closeTerminal: (id: string) => call("POST", `/api/terminals/${enc(id)}/close`, {}),
  skills: () => call<{ skills: Skill[] }>("GET", "/api/skills").then((r) => r.skills),
  searchSkills: (q: string) => call<{ hits: SkillHit[] }>("GET", `/api/skills/search?q=${enc(q)}`).then((r) => r.hits),
  skillUpdates: () => call<{ updates: Record<string, string> }>("GET", "/api/skills/updates").then((r) => r.updates),
  installSkill: (repo: string, skill: string) => call<Skill>("POST", "/api/skills/install", { repo, skill }),
  enableSkill: (name: string, enabled: boolean) => call<Skill>("POST", `/api/skills/${enc(name)}/enable`, { enabled }),
  updateSkill: (name: string) => call<Skill>("POST", `/api/skills/${enc(name)}/update`, {}),
  removeSkill: (name: string) => call<{ removed: string }>("POST", `/api/skills/${enc(name)}/remove`, {}),
  importSkill: (name: string) => call<Skill>("POST", `/api/skills/${enc(name)}/import`, {}),
  importAllSkills: () => call<{ imported: string[]; count: number }>("POST", "/api/skills/import-all", {}),
  gh: () => call<GhStatus>("GET", "/api/gh"),
  ghPr: (n: number) => call<{ number: number; title: string; url: string; state: string }>("GET", `/api/gh/pr/${n}`),
  trackers: () => call<TrackerStatusPayload>("GET", "/api/integrations/trackers", undefined, 20_000),
  saveTracker: (body: { kind: "linear" | "jira"; api_key?: string; base_url?: string; email?: string; api_token?: string }) =>
    call<TrackerStatusPayload>("POST", "/api/integrations/trackers", body),
  deleteTracker: (kind: "linear" | "jira") =>
    call<TrackerStatusPayload>("DELETE", `/api/integrations/trackers/${enc(kind)}`),
  issues: (opts?: { tracker?: string; state?: string; q?: string; limit?: number }) => {
    const qs = new URLSearchParams();
    if (opts?.tracker) qs.set("tracker", opts.tracker);
    if (opts?.state) qs.set("state", opts.state);
    if (opts?.q) qs.set("q", opts.q);
    if (opts?.limit) qs.set("limit", String(opts.limit));
    const tail = qs.toString();
    return call<{ issues: IssueSummaryItem[] }>("GET", `/api/issues${tail ? `?${tail}` : ""}`, undefined, 20_000).then((r) => r.issues);
  },
  readIssue: (url: string) =>
    call<{ details: { issue: { key?: string; url: string; host: string }; title: string; body: string; labels: string[]; state?: string; assignee?: string; comments: { author: string; body: string; created_at?: string }[] }; prompt: string }>(
      "GET",
      `/api/issues/read?url=${enc(url)}`, undefined, 20_000,
    ),
  runLinks: (id: string) => call<RunLinksPayload>("GET", `/api/runs/${enc(id)}/links`),
  linkRunIssue: (id: string, url: string) => call<RunLinksPayload>("POST", `/api/runs/${enc(id)}/links/issue`, { url }),
  unlinkRunIssue: (id: string, url: string) => call<RunLinksPayload>("DELETE", `/api/runs/${enc(id)}/links/issue`, { url }),
  linkRunPr: (id: string, body: { url?: string; number?: number; title?: string; state?: string }) =>
    call<RunLinksPayload>("POST", `/api/runs/${enc(id)}/links/pr`, body),
  unlinkRunPr: (id: string, body: { url?: string; number?: number }) =>
    call<RunLinksPayload>("DELETE", `/api/runs/${enc(id)}/links/pr`, body),
  hosts: () => call<{ hosts: HostConnection[] }>("GET", "/api/hosts").then((r) => r.hosts),
  connectHost: (body: { kind: string; token: string; base?: string; user?: string }) => call<HostConnection>("POST", "/api/hosts", body),
  forgetHost: (id: string) => call<{ ok: boolean }>("DELETE", `/api/hosts/${enc(id)}`),
  createHostRepo: (id: string, body: { name: string; private?: boolean; push?: boolean }) =>
    call<{ clone_url: string | null; html_url: string; pushed: boolean }>("POST", `/api/hosts/${enc(id)}/repos`, body),
  git: () => call<GitState>("GET", "/api/git"),
  gitStatus: () => call<GitDetailedStatus>("GET", "/api/git/status"),
  gitBranches: () => call<{ branches: GitBranchInfo[] }>("GET", "/api/git/branches").then((r) => r.branches),
  gitCheckout: (branch: string, create = false) =>
    call<{ ok: boolean; status: GitDetailedStatus }>("POST", "/api/git/checkout", { branch, create }),
  gitDeleteBranch: (branch: string, force = false) =>
    call<{ ok: boolean; deleted: string }>("POST", "/api/git/branch/delete", { branch, force }),
  gitStage: (body: { paths?: string[]; all?: boolean }) =>
    call<{ ok: boolean; status: GitDetailedStatus }>("POST", "/api/git/stage", body),
  gitUnstage: (body: { paths?: string[]; all?: boolean }) =>
    call<{ ok: boolean; status: GitDetailedStatus }>("POST", "/api/git/unstage", body),
  gitDiscard: (paths: string[]) =>
    call<{ ok: boolean; status: GitDetailedStatus }>("POST", "/api/git/discard", { paths }),
  gitCommit: (message: string, amend = false) =>
    call<{ ok: boolean; commit: string; status: GitDetailedStatus }>("POST", "/api/git/commit", { message, amend }),
  gitStashes: () => call<{ stashes: GitStashEntry[] }>("GET", "/api/git/stash").then((r) => r.stashes),
  gitStashPush: (body?: { message?: string; include_untracked?: boolean }) =>
    call<{ ok: boolean; output: string; stashes: GitStashEntry[]; status: GitDetailedStatus }>("POST", "/api/git/stash", body ?? {}),
  gitStashApply: (index: number, pop = false) =>
    call<{ ok: boolean; stashes: GitStashEntry[]; status: GitDetailedStatus }>("POST", "/api/git/stash/apply", { index, pop }),
  gitStashDrop: (index: number) =>
    call<{ ok: boolean; stashes: GitStashEntry[] }>("POST", "/api/git/stash/drop", { index }),
  gitResolveConflict: (path: string, strategy: "ours" | "theirs" | "mark") =>
    call<{ ok: boolean; status: GitDetailedStatus }>("POST", "/api/git/conflicts/resolve", { path, strategy }),
  gitAbort: () =>
    call<{ ok: boolean; aborted: string; status: GitDetailedStatus }>("POST", "/api/git/abort", {}),
  gitWorkingDiff: (staged = false, path?: string) =>
    call<{ staged: boolean; diff: string }>(
      "GET",
      `/api/git/diff?staged=${staged ? "1" : "0"}${path ? `&path=${enc(path)}` : ""}`,
    ),
  gitHunk: (patch: string, action: "stage" | "unstage" | "discard") =>
    call<{ ok: boolean; status: GitDetailedStatus }>("POST", "/api/git/hunk", { patch, action }),
  setRemote: (body: { name: string; url: string }) => call<GitState>("POST", "/api/git/remote", body),
  pushGit: (body?: { remote?: string; branch?: string }) => call<{ remote: string; branch: string }>("POST", "/api/git/push", body ?? {}),
  cloneRepo: (body: { url: string; name?: string }) => call<{ path: string; name: string }>("POST", "/api/git/clone", body),

  reviews: () => call<{ reviews: ReviewSummary[] }>("GET", "/api/reviews", undefined, 20_000).then((r) => r.reviews),
  review: (id: string) => call<ReviewJob>("GET", `/api/reviews/${enc(id)}`, undefined, 20_000),
  reviewRun: (id: string, focus?: string) => call<{ id: string }>("POST", `/api/runs/${enc(id)}/review`, focus ? { focus } : {}),
  cancelReview: (id: string) => call<{ id: string }>("POST", `/api/reviews/${enc(id)}/cancel`, {}),
  createReview: (body: NewReview) => call<{ id: string }>("POST", "/api/reviews", body),

  // Phase 2-5 operations & workflow endpoints
  monthlySpend: (threshold?: number) =>
    call<{ spend: MonthlySpendReport }>("GET", `/api/metrics/spend${threshold != null ? `?threshold=${threshold}` : ""}`).then((r) => r.spend),
  hostPressure: () => call<{ pressure: HostPressure }>("GET", "/api/ops/pressure").then((r) => r.pressure),
  egressLog: (limit = 100) =>
    call<{ entries: EgressEntry[] }>("GET", `/api/egress?limit=${limit}`).then((r) => r.entries),
  runGc: (body?: { max_runs?: number; max_age_days?: number; prune_worktrees?: boolean }) =>
    call<{ gc: GcReport }>("POST", "/api/gc", body ?? {}).then((r) => r.gc),
  runners: () => call<{ runners: RemoteNode[] }>("GET", "/api/runners").then((r) => r.runners),
  upsertRunner: (body: { id?: string; name: string; url: string; labels?: string[]; max_parallel?: number; enabled?: boolean; token?: string }) =>
    call<{ runner: RemoteNode }>("POST", "/api/runners", body).then((r) => r.runner),
  removeRunner: (id: string) => call<{ removed: boolean }>("POST", `/api/runners/${enc(id)}/remove`, {}),
  probeRunner: (id: string) => call<{ health: NodeHealth }>("POST", `/api/runners/${enc(id)}/probe`, {}).then((r) => r.health),
  environments: () => call<{ environments: RemoteNode[] }>("GET", "/api/environments").then((r) => r.environments),
  upsertEnvironment: (body: { id?: string; name: string; url: string; labels?: string[]; max_parallel?: number; enabled?: boolean; token?: string }) =>
    call<{ environment: RemoteNode }>("POST", "/api/environments", body).then((r) => r.environment),
  removeEnvironment: (id: string) => call<{ removed: boolean }>("POST", `/api/environments/${enc(id)}/remove`, {}),
  mcpServers: () => call<{ servers: UserMcpServer[] }>("GET", "/api/mcp").then((r) => r.servers),
  upsertMcp: (body: {
    name: string;
    transport?: McpTransport;
    command?: string;
    args?: string[];
    url?: string;
    headers?: Record<string, string>;
    oauth?: McpOAuthConfig;
    oauth_client_secret?: string;
    env?: Record<string, string>;
    secret_env?: Record<string, string>;
    roles?: string[];
    enabled?: boolean;
    require_approval?: boolean;
    lazy?: boolean;
    pooled?: boolean;
    description?: string;
    pinned_schema_hash?: string;
  }) => call<{ server: UserMcpServer }>("POST", "/api/mcp", body).then((r) => r.server),
  discoverMcp: () => call<{ servers: DiscoveredAgentMcp[] }>("GET", "/api/mcp/discover").then((r) => r.servers),
  importMcp: (name: string, source?: string) =>
    call<{ server: UserMcpServer }>("POST", "/api/mcp/import", { name, source }).then((r) => r.server),
  mcpPresets: () => call<{ presets: CuratedMcpPreset[]; packs: McpStarterPack[] }>("GET", "/api/mcp/presets"),
  installMcpPreset: (body: { preset_id?: string; pack_id?: string; secret_env?: Record<string, string>; lazy?: boolean; pooled?: boolean }) =>
    call<{ installed: UserMcpServer[] }>("POST", "/api/mcp/preset", body).then((r) => r.installed),
  searchMcpRegistry: (q: string, cursor?: string) => {
    const p = new URLSearchParams();
    if (q) p.set("q", q);
    if (cursor) p.set("cursor", cursor);
    return call<{ query: string; servers: RegistryServerEntry[]; next_cursor?: string | null; note?: string | null }>(
      "GET",
      `/api/mcp/registry?${p.toString()}`,
    );
  },
  removeMcp: (name: string) => call<{ removed: boolean }>("POST", `/api/mcp/${enc(name)}/remove`, {}),
  probeMcp: (name: string) =>
    call<{
      server: string;
      health?: string;
      tools: McpToolInfo[];
      classes?: ToolClassEntry[];
      schema_hash?: string;
      rug_pull_changed?: boolean;
    }>("POST", `/api/mcp/${enc(name)}/probe`, {}),
  mcpToolClasses: (name: string) =>
    call<{ server: string; classes: ToolClassEntry[] }>(
      "GET",
      `/api/mcp/${enc(name)}/tools/classes`,
    ),
  setMcpToolClass: (
    name: string,
    body: { tool: string; class: "read" | "outbound"; schema_hash?: string },
  ) => call<{ ok: boolean; entry: ToolClassEntry }>("POST", `/api/mcp/${enc(name)}/tools/class`, body),
  pinMcpSchema: (name: string, schema_hash?: string) =>
    call<{ server?: UserMcpServer | null }>("POST", `/api/mcp/${enc(name)}/pin`, schema_hash ? { schema_hash } : {}),
  callMcpTool: (name: string, tool: string, argumentsObj: Record<string, unknown> = {}) =>
    call<{ server: string; result: unknown }>("POST", `/api/mcp/${enc(name)}/tools/call`, { tool, arguments: argumentsObj }),
  mcpResources: (name: string) =>
    call<{ server: string; resources: { uri: string; name: string; description: string; mimeType?: string }[] }>(
      "GET",
      `/api/mcp/${enc(name)}/resources`,
    ),
  readMcpResource: (name: string, uri: string) =>
    call<{ contents?: { uri: string; mimeType?: string; text?: string }[] }>(
      "POST",
      `/api/mcp/${enc(name)}/resources/read`,
      { uri },
    ),
  mcpPrompts: (name: string) =>
    call<{ server: string; prompts: { name: string; description: string; arguments?: unknown[] }[] }>(
      "GET",
      `/api/mcp/${enc(name)}/prompts`,
    ),
  getMcpPrompt: (name: string, promptName: string, args: Record<string, string> = {}) =>
    call<Record<string, unknown>>("POST", `/api/mcp/${enc(name)}/prompts/get`, { name: promptName, arguments: args }),
  mcpElicitations: (runId?: string) =>
    call<{ elicitations: PendingElicitation[] }>(
      "GET",
      runId ? `/api/mcp/elicitations?run_id=${enc(runId)}` : "/api/mcp/elicitations",
    ),
  respondMcpElicitation: (id: string, action: "accept" | "decline" | "cancel", content?: Record<string, unknown>) =>
    call<{ elicitation: PendingElicitation }>("POST", `/api/mcp/elicitations/${enc(id)}/respond`, { action, content }),
  rulesStatus: () => call<RulesSyncStatus>("GET", "/api/rules"),
  syncRules: (source?: string, targets?: string[]) =>
    call<{ written: string[]; status: RulesSyncStatus }>("POST", "/api/rules/sync", { source, targets }),
  contextPack: () => call<{ content: string; bytes: number; estimated_tokens: number }>("GET", "/api/rules/context-pack"),
  runOtel: (id: string) => call<Record<string, unknown>>("GET", `/api/runs/${enc(id)}/otel`),
  prWatch: (id: string) => call<{ watch: PrWatchState }>("GET", `/api/runs/${enc(id)}/pr/watch`),
  setPrWatch: (id: string, enabled: boolean, sync_now = false) =>
    call<{ watch: PrWatchState }>("POST", `/api/runs/${enc(id)}/pr/watch`, { enabled, sync_now }),
  startMcpOAuth: (name: string) =>
    call<{ authorize_url: string; state: string; redirect_uri: string }>("POST", `/api/mcp/${enc(name)}/oauth/start`, {}),
  disconnectMcpOAuth: (name: string) =>
    call<{ ok: boolean; server: string }>("POST", `/api/mcp/${enc(name)}/oauth/disconnect`, {}),
  notifications: () => call<{ notifications: NotificationConfig }>("GET", "/api/notifications").then((r) => r.notifications),
  updateNotifications: (cfg: NotificationConfig) =>
    call<{ notifications: NotificationConfig }>("POST", "/api/notifications", cfg).then((r) => r.notifications),
  testNotification: () => call<{ sent: boolean }>("POST", "/api/notifications/test", {}),
  notificationsFeed: () =>
    call<{ items: InboxNotification[]; unread: number }>("GET", "/api/notifications/feed"),
  markNotificationsRead: (id?: string) =>
    call<{ items: InboxNotification[]; unread: number }>("POST", "/api/notifications/read", { id }),
  clearNotificationsFeed: () =>
    call<{ items: InboxNotification[]; unread: number }>("POST", "/api/notifications/clear", {}),
  schedules: () => call<{ schedules: ScheduledRun[] }>("GET", "/api/schedules").then((r) => r.schedules),
  upsertSchedule: (body: { id?: string; name: string; kind?: string; schedule?: string; when?: string; prompt: string; enabled?: boolean; auto_approve?: boolean; max_cost_usd?: number }) =>
    call<{ schedule: ScheduledRun }>("POST", "/api/schedules", body).then((r) => r.schedule),
  toggleSchedule: (id: string, enabled: boolean) =>
    call<{ schedule: ScheduledRun }>("POST", `/api/schedules/${enc(id)}/toggle`, { enabled }).then((r) => r.schedule),
  removeSchedule: (id: string) => call<{ removed: boolean }>("POST", `/api/schedules/${enc(id)}/remove`, {}),
  runSchedule: (id: string) => call<{ run_id: string }>("POST", `/api/schedules/${enc(id)}/run`, {}),
  computerRoutines: () =>
    call<{ now_local?: string | null; routines: ComputerRoutine[] }>("GET", "/api/computer/routines"),
  computerRoutineHistory: () =>
    call<{ history: RoutineHistoryEntry[] }>("GET", "/api/computer/routines/history"),
  previewWatch: (watch: FeedWatch, botId?: string) =>
    call<{ scanned: number; failed: number; skipped: number; matches: { title: string; delivery: "alert" | "digest" }[] }>(
      "POST",
      botId && watch.sources.some((s) => s.kind === "mcp")
        ? `/api/computer/routines/preview?bot_id=${enc(botId)}`
        : "/api/computer/routines/preview",
      watch,
    ),
  upsertComputerRoutine: (body: {
    id?: string;
    name?: string;
    kind?: "cron" | "once" | "webhook" | "watch" | "feed" | "follow_up";
    schedule?: string;
    when?: string;
    delay_secs?: number;
    prompt: string;
    macro_name?: string;
    bot_id?: string;
    watch_path?: string;
    watch?: FeedWatch;
    follow_up?: FollowUpSpec;
    mode?: ComputerRoutine["mode"];
    harness?: string;
    model?: string;
    parent_session_id?: string;
    enabled?: boolean;
    notify?: boolean;
  }) => call<{ routine: ComputerRoutine }>("POST", "/api/computer/routines", body).then((r) => r.routine),
  toggleComputerRoutine: (id: string, enabled: boolean) =>
    call<{ routine: ComputerRoutine }>("POST", `/api/computer/routines/${enc(id)}/toggle`, { enabled }).then((r) => r.routine),
  removeComputerRoutine: (id: string) =>
    call<{ removed: boolean }>("POST", `/api/computer/routines/${enc(id)}/remove`, {}),
  runComputerRoutine: (id: string) =>
    call<{ routine: ComputerRoutine; session_id?: string | null }>("POST", `/api/computer/routines/${enc(id)}/run`, {}),
  relayComputerRoutine: (id: string, body?: { message?: string; acknowledge_only?: boolean }) =>
    call<{ routine: ComputerRoutine; session_id?: string | null }>("POST", `/api/computer/routines/${enc(id)}/relay`, body ?? {}),
  openComputerFile: (path: string) =>
    call<{ ok: boolean; path: string }>("POST", "/api/computer/open-file", { path }),
  clearCompletedRoutines: () =>
    call<{ removed: number }>("POST", "/api/computer/routines/clear-completed", {}),
  computerSettings: () =>
    call<{ settings: ComputerSettings }>("GET", "/api/computer/settings", undefined, 15_000).then((r) => r.settings),
  updateComputerSettings: (body: ComputerSettings) =>
    call<{ settings: ComputerSettings }>("POST", "/api/computer/settings", body, 20_000).then((r) => r.settings),
  computerMacros: () =>
    call<{ macros: SavedMacro[] }>("GET", "/api/computer/macros").then((r) => r.macros),
  runComputerMacro: (name: string, vars?: Record<string, string>) =>
    call<{ ok: boolean; result: unknown }>("POST", `/api/computer/macros/${enc(name)}/run`, vars ?? {}),
  removeComputerMacro: (name: string) =>
    call<{ removed: boolean }>("POST", `/api/computer/macros/${enc(name)}/remove`, {}),
  parseIssue: (url: string, fetch = false) =>
    call<IssueParseResult>("POST", "/api/issues/parse", { url, fetch }),
  attachments: (id: string) =>
    call<{ attachments: AttachmentMeta[] }>("GET", `/api/runs/${enc(id)}/attachments`).then((r) => r.attachments),
  addAttachment: (id: string, body: { name: string; mime?: string; data_base64: string }) =>
    call<{ attachment: AttachmentMeta }>("POST", `/api/runs/${enc(id)}/attachments`, body).then((r) => r.attachment),
  prStatus: (id: string, pr?: string) =>
    call<PrStatusReport>("GET", `/api/runs/${enc(id)}/pr/status${pr ? `?pr=${enc(pr)}` : ""}`),
  prSync: (id: string, body?: { pr?: string; checks?: CiCheck[]; comments?: { path: string; line?: number; author: string; body: string }[] }) =>
    call<{ sync: PrSyncReport }>("POST", `/api/runs/${enc(id)}/pr/sync`, body ?? {}).then((r) => r.sync),
  stratifiedScorecard: (difficulty?: string, language?: string) => {
    const params = new URLSearchParams();
    if (difficulty) params.set("difficulty", difficulty);
    if (language) params.set("language", language);
    const qs = params.toString();
    return call<{ slices: StratifiedSlice[]; auto_route?: ModelScore | null }>("GET", `/api/scorecard/stratified${qs ? `?${qs}` : ""}`);
  },
  evalSuite: () => call<{ tasks: EvalSuiteTask[] }>("GET", "/api/eval/suite").then((r) => r.tasks),

  // Phase 1 web access settings, cache management, and per-run web activity
  webAccess: () => call<WebAccessPayload>("GET", "/api/web-access"),
  updateWebAccess: (body: WebAccessUpdate) => call<WebAccessPayload>("POST", "/api/web-access", body),
  clearWebCache: () => call<{ removed: number; cache: WebCacheStats }>("POST", "/api/web-access/cache/clear", {}),
  runWebActivity: (id: string) =>
    call<{ items: WebActivityItem[] }>("GET", `/api/runs/${enc(id)}/web`).then((r) => r.items),

  rsiDraft: (body: { kind?: string; run?: string; review?: string; title?: string; error?: string; notes?: string; repo?: string }) =>
    call<RsiDraft>("POST", "/api/rsi/draft", body),
  rsiReport: (body: { repo?: string; title: string; body: string; labels?: string[]; consent: boolean }) =>
    call<RsiReportResponse>("POST", "/api/rsi/report", body),
  setRsi: (body: { ask_on_error?: boolean; repo?: string }) =>
    call<DaemonSettings>("POST", "/api/settings", { rsi: body }),

  // Cloud phone relay via Supabase
  supabase: () => call<SupabaseStatus>("GET", "/api/connect/supabase"),
  memories: (category?: string, q?: string) => {
    const qs = new URLSearchParams();
    if (category) qs.set("category", category);
    if (q) qs.set("q", q);
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return call<{ memories: UserMemory[] }>("GET", `/api/memories${suffix}`).then((r) => r.memories);
  },
  saveMemory: (body: { id?: string; category?: string; content: string; pinned?: boolean; importance?: number; bot_id?: string }) =>
    call<{ ok: boolean; memory: UserMemory }>("POST", "/api/memories", body),
  deleteMemory: (id: string) => call<{ ok: boolean; id: string }>("POST", `/api/memories/${enc(id)}/delete`, {}),
  supabaseMigration: () => call<{ sql: string }>("GET", "/api/connect/supabase/migration"),
  configureSupabase: (body: {
    url?: string;
    publishable_key?: string;
    secret_key?: string;
    clear_secret?: boolean;
    machine_name?: string;
    enabled?: boolean;
  }) => call<SupabaseStatus>("POST", "/api/connect/supabase", body),
  disconnectSupabase: (clear_secret = false) =>
    call<SupabaseStatus>("POST", "/api/connect/supabase/disconnect", { clear_secret }),
  syncSupabase: () => call<SupabaseStatus>("POST", "/api/connect/supabase/sync", {}),
  pairSupabase: (body: { label?: string; ttl_secs?: number }) =>
    call<SupabasePairResult>("POST", "/api/connect/supabase/pair", body),
  revokeSupabasePhone: (id: string) =>
    call<{ ok: boolean }>("POST", `/api/connect/supabase/phones/${enc(id)}/revoke`, {}),

  // Phase 4: Direct Owner Auth, Remote Runners, Preview Portals, Shares, Session Tree, Compaction, Hooks, Plugins, Evals, Open Errorography
  authStatus: () => call<OwnerAuthStatus>("GET", "/api/auth/status"),
  authSetup: (body: { username: string; password: string; label?: string; kind?: string; public_url?: string }) =>
    call<OwnerLoginGrant>("POST", "/api/auth/setup", body),
  authLogin: (body: { username: string; password: string; label?: string; kind?: string }) =>
    call<OwnerLoginGrant>("POST", "/api/auth/login", body),
  authLogout: () => call<{ ok: boolean; revoked: boolean }>("POST", "/api/auth/logout", {}),
  authChangePassword: (body: {
    current_password: string;
    new_password: string;
    new_username?: string;
    revoke_other_sessions?: boolean;
  }) => call<{ ok: boolean; status: OwnerAuthStatus }>("POST", "/api/auth/password", body),
  authSessions: () => call<{ sessions: OwnerSessionView[]; current_session_id?: string | null }>("GET", "/api/auth/sessions"),
  authRevokeSession: (id: string) => call<{ ok: boolean; id: string }>("POST", `/api/auth/sessions/${enc(id)}/revoke`, {}),
  authSetPublicUrl: (public_url: string | null) =>
    call<{ ok: boolean; public_url: string | null }>("POST", "/api/auth/public-url", { public_url }),

  sessionTree: (id: string) => call<SessionTreePayload>("GET", `/api/runs/${enc(id)}/tree`),
  compactRun: (id: string, body?: { keep_recent?: number; max_summary_chars?: number }) =>
    call<{ compaction: CompactionSnapshot }>("POST", `/api/runs/${enc(id)}/compact`, body ?? {}),
  handoffRun: (id: string, body: { roles?: Record<string, string>; models?: Record<string, string | null>; force_live?: boolean }) =>
    call<{ roles: Record<string, string>; models: Record<string, string | null>; handoff: Record<string, unknown> | null }>(
      "POST",
      `/api/runs/${enc(id)}/handoff`,
      body,
    ),

  createPreviewPortal: (id: string, body?: { label?: string; ttl_secs?: number }) =>
    call<{ portal: PreviewPortalView; token: string; path: string; url: string }>(
      "POST",
      `/api/runs/${enc(id)}/preview/portal`,
      body ?? {},
    ),
  listPreviewPortals: (id: string) =>
    call<{ portals: PreviewPortalView[] }>("GET", `/api/runs/${enc(id)}/preview/portals`).then((r) => r.portals),
  revokePreviewPortal: (runId: string, portalId: string) =>
    call<{ ok: boolean }>("POST", `/api/runs/${enc(runId)}/preview/portals/${enc(portalId)}/revoke`, {}),

  createShareLink: (id: string, body?: { title?: string; ttl_secs?: number; interactive?: boolean }) =>
    call<{ share: ShareMeta; path: string; url: string }>("POST", `/api/runs/${enc(id)}/share`, body ?? {}),
  listShares: () => call<{ shares: ShareMeta[] }>("GET", "/api/shares").then((r) => r.shares),
  revokeShare: (id: string) => call<{ ok: boolean }>("POST", `/api/shares/${enc(id)}/revoke`, {}),
  readPublicShare: (id: string, sig: string) =>
    call<{ meta: ShareMeta; bundle: Partial<RunBundle>; comments?: ShareCommentView[] }>("GET", `/api/share/${enc(id)}?sig=${enc(sig)}`, undefined, 15_000),
  postShareComment: (id: string, sig: string, body: { author: string; kind: "comment" | "prompt"; text: string }) =>
    call<{ comment: ShareCommentView; comments: ShareCommentView[] }>("POST", `/api/share/${enc(id)}/comments?sig=${enc(sig)}`, body, 30_000),

  linkRunRun: (id: string, body: { target_run: string; relation?: string; title?: string }) =>
    call<RunLinksPayload>("POST", `/api/runs/${enc(id)}/links/run`, body),
  unlinkRunRun: (id: string, target_run: string) =>
    call<RunLinksPayload>("DELETE", `/api/runs/${enc(id)}/links/run`, { target_run }),

  externalSessions: (limit = 40) =>
    call<{ sessions: ExternalSessionSummary[] }>("GET", `/api/history/external?limit=${limit}`).then((r) => r.sessions),
  importExternalSession: (body: { source: string; id: string }) =>
    call<{ ok: boolean; run_id: string }>("POST", "/api/history/import", body),

  nativeProviders: (probeLocal = true) =>
    call<{ providers: NativeProviderProfileView[] }>("GET", `/api/native-providers?probe_local=${probeLocal ? "1" : "0"}`, undefined, 15_000).then((r) => r.providers),
  upsertNativeProvider: (body: {
    id: string;
    name: string;
    kind: "open_ai_compat" | "anthropic" | "gemini";
    base_url: string;
    default_model: string;
    api_key?: string;
    local?: boolean;
    enabled?: boolean;
  }) => call<{ ok: boolean; id: string; has_key: boolean }>("POST", "/api/native-providers", body),
  deleteNativeProvider: (id: string) =>
    call<{ ok: boolean; deleted: string }>("POST", "/api/native-providers/delete", { id }),

  enrollRunner: (body?: { label?: string; labels?: string[]; max_parallel?: number; ttl_secs?: number }) =>
    call<{ enrollment: { id: string; token: string; expires_at: string }; hub_url: string; join_command: string }>(
      "POST",
      "/api/runners/enroll",
      body ?? {},
    ),
  enrolledRunners: () =>
    call<{ runners: EnrolledRunnerView[]; jobs: RemoteRunnerJob[] }>("GET", "/api/runners/enrolled"),
  revokeEnrolledRunner: (id: string) =>
    call<{ ok: boolean }>("POST", `/api/runners/enrolled/${enc(id)}/revoke`, {}),
  dispatchRunnerJob: (id: string, body: { prompt: string; kind?: string; run_id?: string }) =>
    call<{ job: RemoteRunnerJob }>("POST", `/api/runners/${enc(id)}/dispatch`, body),

  hooks: () => call<{ exists: boolean; trusted: boolean; hash: string | null; hooks: LifecycleHook[] }>("GET", "/api/hooks"),
  testHooks: (body: { event: string; tool?: string; target?: string }) =>
    call<{ blocked: boolean; outcomes: HookOutcome[] }>("POST", "/api/hooks/test", body),
  plugins: () => call<{ plugins: ClaudePluginView[] }>("GET", "/api/plugins").then((r) => r.plugins),
  importPlugin: (plugin_name: string) =>
    call<{ plugin: string; imported_skills: string[] }>("POST", "/api/plugins/import", { plugin_name }),

  evalRuns: () => call<{ runs: EvalRunSummary[] }>("GET", "/api/eval/runs").then((r) => r.runs),
  runEvalSuite: (body?: { suite_dir?: string; format?: string; command?: string; limit?: number }) =>
    call<{ run: EvalRunSummary }>("POST", "/api/eval/run", body ?? {}).then((r) => r.run),
  syncErrorography: (body?: { remote?: string; share_errorography?: boolean }) =>
    call<{ sync: { pulled: number; pushed: number; shared_enabled: boolean; remote: string | null } }>(
      "POST",
      "/api/errorography/sync",
      body ?? {},
    ),

  osWindows: () => call<{ windows: OsWindowInfo[] }>("GET", "/api/ops/snapshot/windows").then((r) => r.windows),
  osSnapshot: (body?: { mode?: string; window_id?: string; title_query?: string; attach_data_url?: boolean }) =>
    call<{ snapshot: OsSnapshotResult }>("POST", "/api/ops/snapshot", body ?? {}).then((r) => r.snapshot),
  processes: (q?: string, limit = 80) =>
    call<{ processes: ProcessEntryView[] }>(
      "GET",
      `/api/ops/processes?q=${enc(q ?? "")}&limit=${limit}`,
    ).then((r) => r.processes),
  signalProcess: (pid: number, signal: string) =>
    call<{ ok: boolean }>("POST", `/api/ops/processes/${pid}/signal`, { signal }),
  storageReport: () => call<{ storage: StorageReportView }>("GET", "/api/ops/storage").then((r) => r.storage),
  storageCleanup: (actions: string[]) =>
    call<{ cleanup: { pruned_worktrees: number; vacuumed_dbs: number; trimmed_logs: number; reclaimed_bytes: number } }>(
      "POST",
      "/api/ops/storage/cleanup",
      { actions },
    ).then((r) => r.cleanup),

  discoverHosts: () => call<{ hosts: DiscoveredHost[] }>("GET", "/api/hosts/discover").then((r) => r.hosts),
  voiceWarm: () => call<{ model: string | null }>("POST", "/api/voice/warm", undefined, 45_000),
  voiceStatus: () => call<{ voice: VoiceStatusView }>("GET", "/api/voice/status", undefined, 15_000).then((r) => r.voice),
  installLocalVoice: () =>
    call<{ install: VoiceInstallStatusView }>("POST", "/api/voice/install", undefined, 15_000).then((r) => r.install),
  routeVoiceTurn: (body: Record<string, unknown>) =>
    call<{ action: string; payload: string; spoken_prompt?: string | null; progress_only: boolean }>(
      "POST",
      "/api/voice/route",
      body,
    ),
  recordVoiceLatency: (body: VoiceLatencyRecordView) =>
    call<{ ok: boolean; latency: VoiceLatencySummaryView }>("POST", "/api/voice/latency", body),
  simulators: () => call<SimulatorListPayload>("GET", "/api/simulators"),
  simulatorOpen: (body: { platform: string; target: string }) =>
    call<{ ok: boolean }>("POST", "/api/simulators/open", body),
  simulatorClose: (body: { platform: string; device_id?: string }) =>
    call<{ ok: boolean }>("POST", "/api/simulators/close", body),
  simulatorScreenshot: (body: { platform: string; device_id?: string }) =>
    call<{ ok: boolean; path?: string; data_url?: string }>("POST", "/api/simulators/screenshot", body),
  simulatorAct: (body: { action: string; device_id?: string; x?: number; y?: number; text?: string; key?: string; url?: string }) =>
    call<{ ok: boolean }>("POST", "/api/simulators/act", body),

  previewRecord: (id: string, body: { action: "start" | "stop"; fps?: number }) =>
    call<{ ok: boolean; recording: boolean; path?: string; frames_dir?: string }>(
      "POST",
      `/api/runs/${enc(id)}/preview/record`,
      body,
    ),
  previewCookies: (id: string, cookies: unknown[]) =>
    call<{ ok: boolean; saved: number; cdp_injected: number }>(
      "POST",
      `/api/runs/${enc(id)}/preview/cookies`,
      { cookies },
    ),
  previewForwards: (id: string) =>
    call<{ forwards: SshForwardView[] }>("GET", `/api/runs/${enc(id)}/preview/forwards`).then((r) => r.forwards),
  startPreviewForward: (id: string, body: { host: string; local_port: number; remote_port: number }) =>
    call<{ forward: SshForwardView }>("POST", `/api/runs/${enc(id)}/preview/forwards`, body).then((r) => r.forward),
  stopPreviewForward: (id: string, fid: string) =>
    call<{ stopped: string }>("POST", `/api/runs/${enc(id)}/preview/forwards/${enc(fid)}/stop`, {}),

  workflows: () =>
    call<{ workflows: WorkflowDefView[]; logs: WorkflowExecutionView[]; supported_triggers?: string[] }>(
      "GET",
      "/api/workflows",
    ),
  upsertWorkflow: (body: Partial<WorkflowDefView> & { name: string; webhook_secret?: string }) =>
    call<{ workflow: WorkflowDefView; workflows: WorkflowDefView[] }>("POST", "/api/workflows", body),
  deleteWorkflow: (id: string) => call<{ ok: boolean; deleted?: string }>("DELETE", `/api/workflows/${enc(id)}`),
  triggerWorkflow: (id: string, payload?: Record<string, unknown>) =>
    call<{ execution: WorkflowExecutionView; deduplicated?: boolean }>("POST", `/api/workflows/${enc(id)}/trigger`, payload ?? {}),
  recoverWorkflowExecution: (execId: string, action: "retry" | "skip" | "cancel") =>
    call<{ execution: WorkflowExecutionView }>("POST", `/api/workflows/executions/${enc(execId)}/recover`, { action }),
  approveWorkflowExecution: (execId: string, decision: "approve" | "reject", note?: string) =>
    call<{ execution: WorkflowExecutionView }>("POST", `/api/workflows/executions/${enc(execId)}/approve`, {
      decision,
      note,
    }),

  credProxyRules: () => call<{ rules: CredRuleView[] }>("GET", "/api/ops/cred-proxy/rules").then((r) => r.rules),
  upsertCredProxyRule: (body: Partial<CredRuleView> & { host_pattern: string; secret_key: string }) =>
    call<{ rule: CredRuleView; rules: CredRuleView[] }>("POST", "/api/ops/cred-proxy/rules", body),
  deleteCredProxyRule: (id: string) =>
    call<{ ok: boolean }>("DELETE", `/api/ops/cred-proxy/rules/${enc(id)}`),

  pricingRules: () => call<{ rules: ModelPricingRuleView[] }>("GET", "/api/providers/pricing").then((r) => r.rules),
  upsertPricingRule: (body: Partial<ModelPricingRuleView> & { model_pattern: string }) =>
    call<{ rules: ModelPricingRuleView[] }>("POST", "/api/providers/pricing", body).then((r) => r.rules),
  deletePricingRule: (id: string) =>
    call<{ rules: ModelPricingRuleView[] }>("DELETE", `/api/providers/pricing/${enc(id)}`).then((r) => r.rules),
};

export interface RsiDraft {
  repo: string;
  title: string;
  body: string;
  labels: string[];
  github_url: string;
  can_post: boolean;
  via: string | null;
  account: string | null;
  ask_on_error: boolean;
  redacted_notes: string[];
}

export interface RsiReportResponse {
  ok: boolean;
  url: string;
  number: number | null;
  repo: string;
  via: string;
}

/**
 * Follow a run's log as it grows. The daemon sends every event after `after`, then one
 * `idle` with the phase when nothing is driving the run, and stops. A browser would
 * reconnect on its own, so the source is closed there; the caller opens a new one once
 * the run is moving again.
 */
export function follow(
  id: string,
  after: number,
  on: {
    event: (event: RunEvent, index: number) => void;
    agent?: (entry: AgentEntry) => void;
    idle: (phase: Phase) => void;
    lost: () => void;
  },
  agentsAfter = 0,
): () => void {
  const params = new URLSearchParams({ after: String(after), agents_after: String(agentsAfter) });
  const bearer = token();
  if (bearer) params.set("token", bearer);
  const source = new EventSource(`${server()}/api/runs/${enc(id)}/stream?${params}`);
  source.addEventListener("event", (message) => {
    const m = message as MessageEvent<string>;
    on.event(JSON.parse(m.data) as RunEvent, Number(m.lastEventId));
  });
  source.addEventListener("agent", (message) => {
    on.agent?.(JSON.parse((message as MessageEvent<string>).data) as AgentEntry);
  });
  source.addEventListener("idle", (message) => {
    source.close();
    on.idle((JSON.parse((message as MessageEvent<string>).data) as { phase: Phase }).phase);
  });
  source.onerror = () => {
    if (source.readyState === EventSource.CLOSED) on.lost();
  };
  return () => source.close();
}

/** Follow a setup job until it finishes. Each message is the whole job as it is now. */
export function followJob(id: string, on: (job: SetupJob) => void, lost: () => void): () => void {
  const params = new URLSearchParams();
  const bearer = token();
  if (bearer) params.set("token", bearer);
  const source = new EventSource(`${server()}/api/setup/jobs/${enc(id)}/stream?${params}`);
  source.addEventListener("job", (message) => {
    const job = JSON.parse((message as MessageEvent<string>).data) as SetupJob;
    on(job);
    if (job.state !== "running") source.close();
  });
  source.onerror = () => {
    if (source.readyState === EventSource.CLOSED) lost();
  };
  return () => source.close();
}

/** Follow a terminal's output from byte `from`. Bytes arrive decoded; `exit` ends it. */
export function followTerminal(
  id: string,
  from: number,
  on: { data: (bytes: Uint8Array, end: number) => void; exit: (code: number | null) => void; lost: () => void },
): () => void {
  const params = new URLSearchParams({ from: String(from) });
  const bearer = token();
  if (bearer) params.set("token", bearer);
  const source = new EventSource(`${server()}/api/terminals/${enc(id)}/stream?${params}`);
  source.addEventListener("data", (message) => {
    const { at, b64 } = JSON.parse((message as MessageEvent<string>).data) as { at: number; b64: string };
    const raw = atob(b64);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
    on.data(bytes, at + bytes.length);
  });
  source.addEventListener("exit", (message) => {
    source.close();
    on.exit((JSON.parse((message as MessageEvent<string>).data) as { code: number | null }).code);
  });
  source.onerror = () => {
    if (source.readyState === EventSource.CLOSED) on.lost();
  };
  return () => source.close();
}

/** Per-row throttled live command output stream (100ms frames, 16 KiB append then tail replace, P5). */
export function followCommandOutput(
  runId: string,
  toolId: string,
  on: { frame: (frame: CommandOutputFrame) => void; done?: () => void },
): () => void {
  const params = new URLSearchParams({ tool_id: toolId });
  const bearer = token();
  if (bearer) params.set("token", bearer);
  const source = new EventSource(`${server()}/api/runs/${enc(runId)}/output/stream?${params}`);
  source.addEventListener("output", (message) => {
    const frame = JSON.parse((message as MessageEvent<string>).data) as CommandOutputFrame;
    on.frame(frame);
  });
  source.addEventListener("done", () => {
    source.close();
    on.done?.();
  });
  source.onerror = () => {
    if (source.readyState === EventSource.CLOSED) on.done?.();
  };
  return () => source.close();
}

// Accounts. PLACEHOLDER: the sign-in service does not exist yet. The daemon's
// `.taskmaster/config.json` names it (`auth.issuer`) and `/api/health` passes that on as
// `sign_in`. The contract assumed here: this page sends the browser to
// `<sign_in>/authorize?redirect_uri=<this app>/signed-in`, and the service sends it back to
// `/signed-in#token=<jwt>`, a token signed with the secret the daemon shares (HS256, with
// `iss` set to the issuer, `sub` and `exp`). Change `signInUrl` when the service is built.

export function signInUrl(signIn: string): string {
  const back = `${window.location.origin}/signed-in`;
  return `${signIn.replace(/\/+$/, "")}/authorize?redirect_uri=${enc(back)}`;
}

/** The token a sign-in service handed back in the URL fragment, if any. */
export function tokenFromRedirect(): string | null {
  const hash = new URLSearchParams(window.location.hash.slice(1));
  return hash.get("token");
}

export interface VirtualDesktopStatus {
  available: boolean;
  xvfb_installed: boolean;
  wm: string | null;
  running: boolean;
  display: string | null;
  width: number;
  height: number;
  install_hint: string | null;
}

export interface ComputerCapabilities {
  enabled: boolean;
  /** Computer bots may use the desktop until computer_use is explicitly saved false. */
  bot_desktop?: boolean;
  mode: "host" | "virtual" | string;
  virtual_desktop: VirtualDesktopStatus;
  display: string | null;
  wayland: string | null;
  wayland_remote_connected: boolean;
  screenshot_backend: string | null;
  pointer_backend: string | null;
  keyboard_backend: string | null;
  window_backend: string | null;
  clipboard_backend: string | null;
  install_hint: string | null;
  chrome_extension_connected?: boolean;
  chrome_extension_paused?: boolean;
  chrome_extension_tabs?: number;
  dexter?: {
    installed: boolean;
    running: boolean;
    server_url: string;
    model: string;
    install_dir: string;
  };
}

export interface ComputerLimit {
  kind: "auth" | "rate_limit" | "quota" | "balance" | string;
  provider: string;
  sentence: string;
  reset?: string | null;
  retry_at_unix?: number | null;
  disposition?: "retryable" | "fatal_auth" | string | null;
}

export interface SessionNotice {
  at: number;
  text: string;
}

export interface ComputerSessionSummary {
  handoff?: ComputerSession["handoff"];
  verification?: ComputerVerification | null;
  id: string;
  bot_id?: string;
  bot_name?: string;
  bot_avatar?: string;
  origin?: "user" | "promise" | "bot" | "checkin" | string;
  title?: string | null;
  notices?: SessionNotice[];
  finished_at?: number | null;
  limit?: ComputerSession["limit"];
  task: string;
  harness: string;
  model: string | null;
  status: string;
  created_at: number;
  parent_session_id?: string | null;
  agent_count: number;
  step_count: number;
  error?: string | null;
  status_line?: string;
  latest_milestone?: string | null;
}

export interface ComputerVerification {
  verified: boolean;
  action_count: number;
  mutating_actions: number;
  typed_or_sent: boolean;
  post_action_screen: boolean;
  note: string;
  /** What the engine looked at after the work, at most 6. Missing from older daemons. */
  checked?: CheckedItem[] | null;
}

export interface CheckedItem {
  text: string;
  state: "confirmed" | "missing" | "unknown" | string;
}

export interface UiPreviewCard {
  id: string;
  title: string;
  html: string;
  height?: number;
  created_at: number;
}

export interface ComputerSession {
  id: string;
  bot_id?: string;
  bot_name?: string;
  bot_avatar?: string;
  origin?: "user" | "promise" | "bot" | "checkin" | string;
  title?: string | null;
  finished_at?: number | null;
  notices?: SessionNotice[];
  task: string;
  harness: string;
  model: string | null;
  status: string;
  created_at: number;
  parent_session_id: string | null;
  agents: {
    id: string;
    name: string;
    role: string;
    task: string;
    harness: string;
    model: string | null;
    status: string;
    activity: string[];
    report: string;
  }[];
  steps: {
    seq: number;
    ts: number;
    agent: string;
    tool: string;
    summary: string;
    ok: boolean;
    result_received?: boolean;
  }[];
  handoff: {
    id: string;
    agent_name: string;
    category: string;
    reason: string;
    instructions: string;
    options?: string[];
  } | null;
  latest_screen: {
    mime: string;
    data: string;
    info: string;
  } | null;
  final_reply: string;
  error: string | null;
  limit?: ComputerLimit | null;
  verification?: ComputerVerification | null;
  attachments?: DocArtifact[];
  artifacts?: DocArtifact[];
  ui_previews?: UiPreviewCard[];
  ack_line?: string | null;
  is_inline?: boolean;
  task_id?: string | null;
  stream_text?: string;
  stream_thought?: string;
  job?: BotJobState;
}

export interface BotMilestone {
  seq: number;
  ts: number;
  text: string;
  /** "progress" | "blocked" | "steer" | "done" | "failed" | "stopped" */
  kind: string;
}

export interface BotAside {
  ts: number;
  question: string;
  answer: string;
  /** "digest" | "model" */
  source: string;
}

export interface BotSteerNote {
  ts: number;
  text: string;
  /** "queued" | "delivered" | "restarted" | "resumed" */
  state: string;
}

export interface BotJobState {
  milestones: BotMilestone[];
  asides: BotAside[];
  steers: BotSteerNote[];
  /** AFK Mode: it goes on without asking. */
  afk?: boolean;
  /** Short messages it left while it worked. */
  said?: { ts: number; text: string }[];
  /** What it says about the goal. */
  goal?: { met: boolean; note?: string } | null;
  /** What the bot keeps for next time, from this turn. */
  learned?: { id: string; text: string }[];
  status_line?: string;
}

/** A place where the words someone looks for were said. */
export interface SaidHit {
  session_id: string;
  bot_id: string;
  at: number;
  by: "you" | "bot";
  snippet: string;
}

export interface DocArtifact {
  id: string;
  filename: string;
  kind: "pptx" | "docx" | "pdf" | "xlsx" | "text" | "file" | string;
  title: string;
  path: string;
  desktop_path?: string | null;
  size_bytes: number;
  page_count: number;
  source: "generated" | "edited" | "uploaded" | string;
  created_at: number;
  preview_urls: string[];
  download_url: string;
}

export interface ComputerStepLog {
  ts: string;
  session_id: string;
  agent: string;
  seq: number;
  tool: string;
  action: string;
  summary: string;
  input: Record<string, unknown>;
  ok: boolean;
  duration_ms: number;
  result_preview: string;
  issue_tag?: string | null;
}

export interface ComputerSessionLog {
  ts: string;
  session_id: string;
  task: string;
  mode: string;
  harness: string;
  model?: string | null;
  status: string;
  duration_ms: number;
  step_count: number;
  screen_count: number;
  act_count: number;
  read_file_count: number;
  error_count: number;
  ocr_miss_count: number;
  circuit_breaker_count: number;
  verified?: boolean | null;
  verification_note?: string | null;
  limit_kind?: string | null;
  error?: string | null;
  final_reply_preview: string;
  issues: string[];
  steps: ComputerStepLog[];
}

export interface ComputerLogStats {
  total_sessions: number;
  done_sessions: number;
  failed_sessions: number;
  cancelled_sessions: number;
  unverified_sessions: number;
  avg_duration_ms: number;
  avg_steps: number;
  total_steps: number;
  total_errors: number;
  total_ocr_misses: number;
  total_circuit_breakers: number;
  total_read_file_offloads: number;
  top_issues: { tag: string; count: number }[];
  top_errors: { message: string; count: number }[];
}

export interface ComputerLogsReport {
  path: string | null;
  stats: ComputerLogStats;
  sessions: ComputerSessionLog[];
}

export interface BotColors {
  primary: string;
  secondary: string;
  accent: string;
  eyes: string;
  bg: string;
  finish: "clay" | "glossy" | "metallic" | "marble" | string;
}

export interface ColorThemePreset {
  id: string;
  label: string;
  colors: BotColors;
}

export interface Bot {
  id: string;
  name: string;
  tagline: string;
  description: string;
  avatar: string;
  model_3d?: string;
  colors?: BotColors;
  category: "chad-pa" | "specialist" | "custom" | string;
  builtin: boolean;
  pinned: boolean;
  harness: string;
  model: string;
  backup_harness?: string;
  desktop_mode: "" | "virtual" | "host" | string;
  greeting: string;
  instructions: string;
  capabilities: string[];
  skills?: string[];
  custom_mcps?: string[];
  voice?: string;
  auto_speak?: boolean;
  /** AFK Mode: finish without asking, except for money and secrets. */
  afk?: boolean;
  starters: string[];
  onboarding?: BotOnboarding;
  created_at: string;
  updated_at: string;
}

export interface BotOnboarding {
  state: string;
  step: number;
  answers?: Record<string, unknown>;
  asked_at?: number | null;
}

export interface DraftAuditEntry {
  at: number;
  action: "created" | "edited" | "discarded" | "sent" | "send_blocked" | "expired" | string;
  via: "tap" | "voice" | "typed" | "system" | string;
  channel?: string;
  text?: string;
  transcript?: string | null;
}

export interface BotCard {
  id: string;
  bot_id: string;
  session_id?: string | null;
  kind: "question" | "draft" | "offer" | "result" | "connect" | "team" | string;
  created_at: number;
  status: "open" | "answered" | "expired" | "cancelled" | string;
  prompt: string;
  options: string[];
  multi: boolean;
  allow_custom: boolean;
  allow_skip: boolean;
  payload: Record<string, unknown>;
  answer?: unknown;
  answered_by?: string | null;
  answered_at?: number | null;
  audit_log?: DraftAuditEntry[];
}

export interface BotPage {
  id: string;
  bot_id: string;
  session_id?: string | null;
  title: string;
  markdown: string;
  summary: string;
  citations: string[];
  created_at: number;
}

export interface BotTask {
  id: string;
  bot_id: string;
  title: string;
  status: "working" | "waiting" | "done" | "failed" | "stopped" | string;
  session_id: string;
  body: string;
  created_at: number;
  updated_at: number;
  result_ref?: string | null;
}

export interface WatchRun {
  id: string;
  routine_id: string;
  bot_id: string;
  trigger: string;
  started_at: number;
  ended_at: number;
  sources: string[];
  calls: number;
  scanned: number;
  new_items: number;
  cheap_dropped: number;
  model_scored: number;
  kept_alert: number;
  kept_digest: number;
  outcome: "silent" | "alert" | "digest" | "failed" | "paused" | string;
  error?: string | null;
  fallback?: string | null;
}

export interface ToolClassEntry {
  server: string;
  tool: string;
  class: "read" | "outbound" | "unknown" | string;
  set_by: "preset" | "inferred" | "user" | "unknown" | string;
  schema_hash?: string | null;
}

export interface AvatarPreset {
  id: string;
  model_3d?: string;
  label: string;
  path: string;
  style: string;
  default_colors?: BotColors;
}

export interface BotCapabilityMeta {
  id: string;
  label: string;
  desc: string;
}

export interface BotsListResponse {
  bots: Bot[];
  avatars: AvatarPreset[];
  color_presets?: ColorThemePreset[];
  capabilities: BotCapabilityMeta[];
  default_bot_id: string;
}

export interface BotUpsertPayload {
  expected_custom_mcps?: string[];
  id?: string;
  name?: string;
  tagline?: string;
  description?: string;
  avatar?: string;
  model_3d?: string;
  colors?: Partial<BotColors>;
  category?: string;
  pinned?: boolean;
  harness?: string;
  model?: string;
  backup_harness?: string;
  desktop_mode?: string;
  greeting?: string;
  instructions?: string;
  capabilities?: string[];
  skills?: string[];
  custom_mcps?: string[];
  voice?: string;
  auto_speak?: boolean;
  starters?: string[];
  onboarding?: BotOnboarding;
}

export interface OwnerSessionView {
  id: string;
  username: string;
  label: string;
  kind: string;
  created_at: string;
  expires_at: string;
  last_seen_at?: string | null;
  active: boolean;
}

export interface OwnerAuthStatus {
  configured: boolean;
  password_login_enabled: boolean;
  username_hint: string | null;
  public_url: string | null;
  active_sessions: number;
  authenticated: boolean;
  can_setup: boolean;
  session?: { id: string; username: string; via_cookie: boolean; csrf_token: string } | null;
}

export interface OwnerLoginGrant {
  token: string;
  csrf_token: string;
  username: string;
  session: OwnerSessionView;
  public_url?: string | null;
}

export interface SessionTreeNode {
  id: string;
  parent_id?: string | null;
  root_id: string;
  fork_turn?: number | null;
  fork_checkpoint?: string | null;
  label: string;
  harness: string;
  model?: string | null;
  phase: string;
  created_at: string;
  compactions: number;
  has_handoff: boolean;
}

export interface CompactionSnapshot {
  id: string;
  turn_index: number;
  tokens_before: number;
  tokens_after: number;
  saved_tokens: number;
  summary: string;
  preserved_facts: string[];
  dropped_entries: number;
  created_at: string;
}

export interface SessionTreePayload {
  tree: {
    root_id: string;
    focus_id: string;
    nodes: SessionTreeNode[];
    ancestors: string[];
    children: Record<string, string[]>;
  };
  handoff: Record<string, unknown> | null;
  compactions: CompactionSnapshot[];
}

export interface PreviewPortalView {
  id: string;
  run_id: string;
  label: string;
  created_at: string;
  expires_at: string;
}

export interface ShareCommentView {
  id: string;
  author: string;
  kind: "comment" | "prompt";
  text: string;
  created_at: string;
}

export interface ExternalSessionSummary {
  source: string;
  id: string;
  title: string;
  project?: string | null;
  path: string;
  message_count: number;
  updated_at?: string | null;
  preview: string;
}

export interface NativeProviderProfileView {
  id: string;
  name: string;
  kind: "open_ai_compat" | "anthropic" | "gemini" | string;
  base_url: string;
  default_model: string;
  models: string[];
  local: boolean;
  enabled: boolean;
  has_key: boolean;
  preset?: boolean;
  local_models?: ModelChoice[];
}

export interface ShareMeta {
  id: string;
  run_id: string;
  title: string;
  created_at: string;
  expires_at: string;
  interactive?: boolean;
  signature: string;
}

export interface EnrolledRunnerView {
  id: string;
  name: string;
  labels: string[];
  max_parallel: number;
  os: string;
  arch: string;
  cpus: number;
  harnesses: string[];
  public_url?: string | null;
  enabled: boolean;
  online: boolean;
  active_jobs: number;
  load_avg: number;
  last_seen_at: string;
}

export interface RemoteRunnerJob {
  id: string;
  runner_id: string;
  run_id?: string | null;
  kind: string;
  prompt: string;
  status: string;
  created_at: string;
  finished_at?: string | null;
  exit_code?: number | null;
  output?: string | null;
  error?: string | null;
}

export interface HookOutcome {
  name: string;
  event: string;
  command: string;
  ok: boolean;
  blocked: boolean;
  fail_mode: string;
  exit_code?: number | null;
  stdout: string;
  stderr: string;
  duration_ms: number;
}

export interface ClaudePluginView {
  id: string;
  name: string;
  version: string;
  description: string;
  author?: string | null;
  root: string;
  place: string;
  skills: { name: string; description: string; path: string; allowed_tools: string[] }[];
  commands: { name: string; path: string }[];
  has_hooks: boolean;
  mcp_servers: string[];
}

export interface OsWindowInfo {
  id: string;
  desktop: string;
  pid: number;
  host: string;
  title: string;
}

export interface OsSnapshotResult {
  ok: boolean;
  mode: string;
  path?: string | null;
  relative?: string | null;
  bytes: number;
  window_title?: string | null;
  captured_at: string;
  data_url?: string | null;
  windows: OsWindowInfo[];
  note?: string | null;
}

export interface ProcessEntryView {
  pid: number;
  ppid: number;
  name: string;
  state: string;
  command: string;
  rss_kb: number;
  threads: number;
  read_bytes: number;
  write_bytes: number;
  related: boolean;
}

export interface StorageReportView {
  worktrees_bytes: number;
  runs_bytes: number;
  logs_bytes: number;
  db_bytes: number;
  snapshots_bytes: number;
  total_bytes: number;
  orphaned_worktrees: string[];
  items: { kind: string; name: string; path: string; bytes: number; orphaned: boolean }[];
}

export interface DiscoveredHost {
  source: "ssh" | "wsl";
  name: string;
  address: string;
  user?: string | null;
  port?: number | null;
}

export interface VoiceLatencyRecordView {
  ts_unix: number;
  device: string;
  vad_ms: number;
  stt_ms: number;
  grounding_ms: number;
  llm_first_sentence_ms: number;
  tts_first_audio_ms: number;
  total_ms: number;
  stt_engine?: string | null;
  tts_engine?: string | null;
  cloud_fallback: boolean;
}

export interface VoiceLatencySummaryView {
  count: number;
  p50_total_ms: number;
  p50_stt_ms: number;
  p50_tts_ms: number;
  p50_grounding_ms: number;
  last_turn?: VoiceLatencyRecordView | null;
}

export interface VoiceInstallStatusView {
  state: "idle" | "installing" | "ready" | "failed" | string;
  message?: string | null;
}

export interface VoiceStatusView {
  engine: string | null;
  model: string | null;
  models_dir: string;
  models: string[];
  ffmpeg: boolean;
  tts: string | null;
  ready: boolean;
  resident_running?: boolean;
  stt_engine?: string | null;
  stt_model?: string | null;
  /** Offline speech works, and a better engine can be installed. */
  stt_upgrade?: boolean;
  tts_engine?: string | null;
  tts_model?: string | null;
  vad_engine?: string | null;
  cuda?: boolean;
  cloud_fallback_configured?: boolean;
  latency?: VoiceLatencySummaryView;
  install?: VoiceInstallStatusView;
}

export interface SimulatorListPayload {
  devices: { platform: string; id: string; raw: string }[];
  available: { platform: string; name: string }[];
}

export interface SshForwardView {
  id: string;
  run: string;
  host: string;
  local_port: number;
  remote_port: number;
  pid: number;
}

export interface WorkflowStepView {
  id: string;
  name: string;
  kind: "run" | "shell" | "notify" | "approval" | string;
  command_or_prompt: string;
  condition?: string | null;
  auto_approve: boolean;
}

export interface WorkflowDefView {
  id: string;
  name: string;
  trigger: "manual" | "webhook" | "run_done" | "pr_opened" | "schedule" | string;
  enabled: boolean;
  version?: number;
  max_concurrency?: number | null;
  schedule_interval_secs?: number | null;
  next_run_at?: string | null;
  webhook_secret_hint?: string;
  steps: WorkflowStepView[];
  run_count: number;
  last_run_at?: string | null;
  last_status?: string | null;
}

export interface WorkflowStepRecordView {
  step_id: string;
  name: string;
  kind: "run" | "shell" | "notify" | "approval" | string;
  condition?: string | null;
  status:
    | "pending"
    | "running"
    | "waiting_child"
    | "waiting_approval"
    | "ok"
    | "failed"
    | "cancelled"
    | "blocked"
    | "skipped"
    | "uncertain"
    | string;
  child_run_id?: string | null;
  child_outcome?: string | null;
  exit_code?: number | null;
  error?: string | null;
  output?: unknown;
  approval_decision?: string | null;
  approval_note?: string | null;
  approved_at?: string | null;
  started_at?: string | null;
  finished_at?: string | null;
}

export interface WorkflowExecutionView {
  id: string;
  workflow_id: string;
  workflow_name?: string;
  definition_version?: number;
  checkpointed_steps?: number[];
  trigger: string;
  status?:
    | "running"
    | "waiting_child"
    | "waiting_approval"
    | "waiting_human_approval"
    | "needs_recovery"
    | "ok"
    | "failed"
    | "cancelled"
    | "blocked"
    | string;
  ok: boolean;
  started_at: string;
  finished_at: string;
  dedupe_key?: string | null;
  current_step?: number;
  steps?: WorkflowStepRecordView[];
  step_outputs: unknown[];
}

export interface CredRuleView {
  id: string;
  host_pattern: string;
  header_name: string;
  secret_key: string;
  scheme_prefix: string;
  enabled: boolean;
}

export interface ModelPricingRuleView {
  id: string;
  model_pattern: string;
  alias?: string | null;
  input_per_1m?: number | null;
  output_per_1m?: number | null;
  cache_read_per_1m?: number | null;
}

export interface EvalRunSummary {
  id: string;
  format: string;
  suite_path: string;
  total: number;
  passed: number;
  pass_rate: number;
  total_seconds: number;
  created_at: string;
}
