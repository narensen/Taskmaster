export interface ClientOptions {
    baseUrl: string;
    token?: string;
    project?: string;
    csrfToken?: string;
    fetchImpl?: typeof fetch;
}
export interface AuthStatus {
    configured: boolean;
    password_login_enabled: boolean;
    username_hint: string | null;
    public_url: string | null;
    active_sessions: number;
    authenticated: boolean;
    can_setup: boolean;
}
export interface LoginResponse {
    token: string;
    csrf_token: string;
    username: string;
    session: {
        id: string;
        username: string;
        label: string;
        kind: string;
        created_at: string;
        expires_at: string;
        active: boolean;
    };
}
export interface RunSummary {
    id: string;
    phase: string;
    prompt?: string;
    branch?: string;
    active?: boolean;
    [key: string]: unknown;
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
export interface SessionTreeResponse {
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
export interface ShareLinkResponse {
    share: {
        id: string;
        run_id: string;
        title: string;
        created_at: string;
        expires_at: string;
        signature: string;
    };
    path: string;
    url: string;
}
export interface PreviewPortalResponse {
    portal: {
        id: string;
        run_id: string;
        label: string;
        created_at: string;
        expires_at: string;
    };
    token: string;
    path: string;
    url: string;
}
export interface EnrolledRunner {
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
export interface StreamEvent {
    event: string;
    id?: string;
    data: unknown;
}
