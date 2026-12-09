export type MachineRole = "laptop" | "oracle-vm" | "workstation";

export type TransportTier = "direct" | "realtime" | "relay" | "offline";

export interface MachineProfile {
  id: string;
  name: string;
  role: MachineRole;
  /** Direct LAN URL, e.g. http://192.168.1.42:8737 */
  directUrl?: string;
  /** Tailscale IPv4/MagicDNS URL, e.g. http://100.80.12.4:8737 */
  tailscaleUrl?: string;
  /** Bearer token minted via POST /api/pair */
  token?: string;
  /** Optional Supabase Cloud Relay settings for Tier 2/3 when outside LAN/Tailscale */
  supabaseUrl?: string;
  supabaseAnonKey?: string;
  supabaseMachineId?: string;
  supabasePhoneToken?: string;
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
  pending_approvals: number;
  error?: string | null;
  limit?: {
    provider?: string;
    kind?: string;
    reset_at?: string | null;
    message?: string;
  } | null;
  pages?: PageStateSummary[];
  spent?: SpendTotals;
  flags?: {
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
  prompt?: string | null;
  plan?: {
    pages?: Array<{ id: string; route: string; owned_glob: string }>;
  } | null;
  roles?: Record<string, string>;
  models?: Record<string, string | null>;
}

export interface AgentEntry {
  index?: number;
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
