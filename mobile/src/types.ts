export type MachineRole = "laptop" | "oracle-vm" | "vmware" | "workstation";

export type TransportTier = "direct" | "realtime" | "relay" | "offline";

/** Where a computer can be found by its key: its relay for far away, its addresses for the same network. */
export interface PhoneRoad {
  id: string;
  relay?: string;
  near: string[];
}

export interface MachineProfile {
  id: string;
  name: string;
  /** The sample that lives in the app. It stands for no computer. */
  demo?: boolean;
  role: MachineRole;
  /** Direct LAN URL, e.g. http://192.168.1.42:8737 */
  directUrl?: string;
  /** Tailscale IPv4/MagicDNS URL, e.g. http://100.80.12.4:8737 */
  tailscaleUrl?: string;
  /** The phone's own road to this computer, from any network. */
  road?: PhoneRoad;
  /** How that road went when it was last looked at. */
  way?: "straight" | "relay";
  /** The name the cloud knows this computer by, when it came with a link for the phone's own road. */
  cloudId?: string;
  /** Bearer token minted via POST /api/pair */
  token?: string;
  /** Optional Supabase Cloud Relay settings for Tier 2/3 when outside LAN/Tailscale */
  supabaseUrl?: string;
  supabaseAnonKey?: string;
  supabaseMachineId?: string;
  /** Supabase Auth access token for the paired phone. Never a password. */
  supabasePhoneToken?: string;
  /** Rotating Supabase Auth refresh token. Never a password or API key. */
  supabaseRefreshToken?: string;
  /** ISO time when `supabasePhoneToken` should be refreshed. */
  supabaseTokenExpiresAt?: string;
  /** Selected repository path sent in X-Taskmaster-Project header */
  activeProject?: string;
  /** Cached probe metrics */
  tier: TransportTier;
  activeEndpoint?: string;
  latencyMs?: number;
  lastSeenAt?: string;
  online: boolean;
}

export interface ProjectSummary {
  name: string;
  path: string;
  current: boolean;
  opened?: boolean;
  active_runs?: number;
}

export interface PageStateSummary {
  id: string;
  route?: string | null;
  state: string;
  tier?: string;
  repairs?: number;
}

export interface BlockedAgent {
  id: string;
  call?: number;
  role?: string;
  page?: string;
  reason: string;
}

export interface SpendTotals {
  input?: number;
  output?: number;
  cache_read?: number;
  cost_usd?: number;
}

export interface BudgetGuard {
  active: boolean;
  sentence: string;
  kind?: string;
  spent_usd?: number;
  budget_usd?: number;
  estimate_usd?: number;
  spent_tokens?: number;
  budget_tokens?: number;
  estimate_tokens?: number;
}

export interface RunSummary {
  id: string;
  phase: string;
  state: "working" | "blocked" | "done" | "failed" | "stopped" | "idle" | string;
  needs_you: boolean;
  state_reason: string;
  blocked_agents?: BlockedAgent[];
  prompt_head?: string | null;
  mode?: string | null;
  workspace_mode?: string;
  branch?: string | null;
  pr_url?: string | null;
  started_at?: string | null;
  last_at?: string | null;
  active: boolean;
  cancelled?: boolean;
  cancelling?: boolean;
  budget_guard?: BudgetGuard | null;
  pending_approvals: number;
  error?: string | null;
  limit?: {
    provider?: string;
    kind?: string;
    reset?: string | null;
    raw?: string;
    retry_after_secs?: number | null;
    role?: string | null;
  } | null;
  pages?: PageStateSummary[];
  spent?: SpendTotals;
  flags?: {
    archived?: boolean;
    snoozed_until?: string | null;
    unread?: boolean;
  };
}

export interface IssueSummary {
  key: string;
  host: string;
  title: string;
  state: string;
  url: string;
  labels: string[];
}

export interface RunDetail extends RunSummary {
  report?: {
    checks?: Array<{ name: string; status: string; duration_ms?: number | null }>;
  } | null;
  prompt?: string | null;
  plan?: {
    pages?: Array<{ id: string; route: string; owned_glob: string; brief?: string; done?: string }>;
  } | null;
  roles?: Record<string, string>;
  models?: Record<string, string | null>;
}

export interface AgentEntry {
  index?: number;
  body_index?: number;
  body_omitted?: boolean;
  diff?: string;
  at?: string;
  kind: string;
  agent?: {
    id?: string;
    role?: string;
    page?: string;
  };
  text?: string;
  tool?: string;
  command?: string;
  output?: string;
  ok?: boolean;
  reason?: string;
}

export interface ApprovalItem {
  id: string;
  run: string;
  tool: string;
  reason?: string;
  command?: string;
  paths?: string[];
  agent?: {
    id?: string;
    role?: string;
    page?: string;
  };
}

export interface PreviewStatus {
  available: boolean;
  state?: "starting" | "running" | "failed" | "stopped" | string;
  port?: number;
  url?: string;
  output?: string;
  reason?: string | null;
}

export interface DiffLine {
  kind: "context" | "add" | "del" | "meta";
  text: string;
  oldLine?: number;
  newLine?: number;
}

export interface DiffHunk {
  header: string;
  oldStart: number;
  newStart: number;
  lines: DiffLine[];
}

export type FlowLayer = "Contracts" | "Core" | "UI" | "Tests" | "Config";

export interface DiffFileCard {
  path: string;
  oldPath?: string;
  additions: number;
  deletions: number;
  layer: FlowLayer;
  riskTag?: string;
  hunks: DiffHunk[];
}

export interface DesignAnnotation {
  selector: string;
  tag: string;
  text: string;
  rect: { x: number; y: number; width: number; height: number };
  classes: string[];
}

export interface AcpAgentInfo {
  id: string;
  name: string;
  binary: string;
  installed: boolean;
  preset: boolean;
  enabled: boolean;
  description: string;
}

export interface NativeProviderInfo {
  id: string;
  name: string;
  kind: string;
  base_url: string;
  default_model: string;
  local: boolean;
  enabled: boolean;
  has_key: boolean;
  preset: boolean;
}

export interface ConnectorStatus {
  name: string;
  health: string;
}

export interface BotProvider {
  id: string;
  name: string;
  installed: boolean;
  models: { id: string; name: string; default?: boolean }[];
}

export interface BotSummary {
  harness?: string;
  model?: string | null;
  custom_mcps?: string[];
  connectors?: ConnectorStatus[];
  id: string;
  name: string;
  /** AFK Mode: it finishes without asking, except for payments and secrets. */
  afk?: boolean;
  tagline?: string;
  avatar?: string;
  voice?: string;
  auto_speak?: boolean;
  pinned?: boolean;
  model_3d?: string;
  colors?: { primary?: string; secondary?: string };
  description?: string;
}

export interface BotMilestone {
  seq: number;
  ts: number;
  text: string;
  kind: string;
}

export interface BotAside {
  ts: number;
  question: string;
  answer: string;
  source: string;
}

export interface BotSteerNote {
  ts: number;
  text: string;
  state: string;
}

export interface BotJobState {
  milestones: BotMilestone[];
  asides: BotAside[];
  steers: BotSteerNote[];
  status_line?: string;
  /** What the bot kept from being put right in this turn. */
  learned?: { id: string; text: string }[];
  afk?: boolean;
  /** What the bot told the person on the way. */
  said?: { ts: number; text: string }[];
  goal?: { met: boolean; note: string } | null;
}

/** Where words were said in a bot's chat. */
export interface ChatHit {
  session_id: string;
  bot_id: string;
  at: number;
  by: "you" | "bot";
  snippet: string;
}

export interface ComputerSessionSummary {
  status_line?: string;
  latest_milestone?: string | null;
  harness?: string;
  model?: string | null;
  id: string;
  bot_id?: string;
  bot_name?: string;
  task: string;
  status: "running" | "needs_human" | "paused" | "done" | "failed" | "cancelled" | string;
  created_at: number;
  parent_session_id?: string | null;
  /** "user", or what started the work instead. */
  origin?: string;
  step_count?: number;
  title?: string | null;
  finished_at?: number | null;
  final_reply?: string;
  error?: string | null;
  handoff?: {
    id: string;
    category: string;
    reason: string;
    instructions: string;
    options?: string[];
  } | null;
  job?: BotJobState;
}

export interface BotInbox {
  bots: BotSummary[];
  cards: BotCard[];
  open_count: number;
  watch_runs: Array<{
    id: string; bot_id: string; routine_id: string; outcome: string;
    scanned: number; new_items: number; ended_at: number;
  }>;
  relay?: boolean;
}

export interface MobileRoutineSummary {
  id: string;
  name: string;
  kind: "cron" | "once" | "webhook" | "watch" | "feed" | string;
  schedule: string;
  bot_id?: string | null;
  enabled: boolean;
  run_count: number;
  last_run_at?: string | null;
  last_status?: string | null;
  next_run_at?: string | null;
  watch_summary?: {
    source_count: number;
    output: string;
    digest_times?: string[];
    quiet_hours?: string | null;
    paused?: boolean;
  } | null;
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

export interface BotMessageRow {
  message_key: string;
  seq: number;
  bot_id: string;
  session_id: string;
  role: "user" | "assistant" | "aside" | "steer" | "milestone" | "handoff" | "system" | string;
  text: string;
  via?: string;
  created_at?: string;
}

export interface ChromeExtensionStatusSummary {
  connected: boolean;
  enabled: boolean;
  paused: boolean;
  browser_name?: string | null;
  tab_count: number;
  active_tab_id?: number | null;
  tabs?: Array<{ id: number; title: string; url: string; active: boolean }>;
}

export interface VirtualDesktopStatusSummary {
  available: boolean;
  xvfb_installed: boolean;
  wm: string | null;
  running: boolean;
  display: string | null;
  width: number;
  height: number;
  install_hint: string | null;
}

export interface ComputerStatusSummary {
  enabled: boolean;
  bot_desktop: boolean;
  mode: "host" | "virtual" | string;
  display_scale: number;
  virtual_desktop: VirtualDesktopStatusSummary | null;
  display: string | null;
  wayland: string | null;
  wayland_remote_connected: boolean;
  screenshot_backend: string | null;
  pointer_backend: string | null;
  keyboard_backend: string | null;
  window_backend: string | null;
  clipboard_backend: string | null;
  install_hint: string | null;
  chrome_extension_connected: boolean;
  chrome_extension_paused: boolean;
  chrome_extension_tabs: number;
  chrome_extension?: ChromeExtensionStatusSummary | null;
  dexter?: DexterStatusSummary | null;
}

export interface ComputerScreenSnapshot {
  direct?: boolean;
  source: "desktop" | "chrome";
  mime: string;
  data?: string | null;
  hash?: string | null;
  url?: string | null;
  title?: string | null;
  unchanged?: boolean;
  stale?: boolean;
}

export interface DexterStatusSummary {
  installed: boolean;
  running: boolean;
  server_url: string;
  model: string;
  install_dir: string;
}

export interface T3CodeStatusSummary {
  installed: boolean;
  mcp_reachable: boolean;
  connection_error?: string;
  configured: boolean;
  endpoint: string;
  connector_version?: string;
  t3_app_version?: string | null;
  mcp_server_version?: string | null;
  protocol_version?: string | null;
  version_synced?: boolean;
  discovered_tools?: string[];
  binary_path?: string | null;
  projects: string[];
}

export interface T3ThreadSummary {
  id: string;
  title: string;
  status: string;
  link?: string | null;
  updated_at?: string | null;
}

export interface T3PromptResult {
  ok: boolean;
  mode: "mcp" | "mcp_send" | "clipboard_handoff" | string;
  crafted_prompt: string;
  thread_id?: string | null;
  link?: string | null;
  note?: string | null;
}
