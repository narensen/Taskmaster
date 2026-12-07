import type { AuthStatus, ClientOptions, CompactionSnapshot, EnrolledRunner, LoginResponse, PreviewPortalResponse, RunSummary, SessionTreeResponse, ShareLinkResponse, StreamEvent } from "./types.js";
export declare class TaskmasterError extends Error {
    readonly status: number;
    constructor(status: number, message: string);
}
export declare class TaskmasterClient {
    private baseUrl;
    private token?;
    private project?;
    private csrfToken?;
    private fetchImpl;
    constructor(options: ClientOptions);
    setToken(token: string | undefined): void;
    setProject(project: string | undefined): void;
    private headers;
    private request;
    health(): Promise<{
        ok: boolean;
        version: string;
        auth: Record<string, unknown>;
    }>;
    authStatus(): Promise<AuthStatus>;
    setupOwner(username: string, password: string, options?: {
        label?: string;
        public_url?: string;
    }): Promise<LoginResponse>;
    login(username: string, password: string, label?: string): Promise<LoginResponse>;
    logout(): Promise<{
        ok: boolean;
        revoked: boolean;
    }>;
    setPublicUrl(publicUrl: string | null): Promise<{
        ok: boolean;
        public_url: string | null;
    }>;
    listRuns(): Promise<{
        runs: RunSummary[];
    }>;
    startRun(body: {
        prompt?: string;
        mode?: "agent" | "plan";
        yes?: boolean;
        roles?: Record<string, string>;
        [k: string]: unknown;
    }): Promise<{
        id: string;
    }>;
    getRun(id: string): Promise<Record<string, unknown>>;
    streamRun(id: string, opts?: {
        after?: number;
        signal?: AbortSignal;
    }): AsyncGenerator<StreamEvent>;
    handoffRun(id: string, body: {
        roles?: Record<string, string>;
        models?: Record<string, string | null>;
        force_live?: boolean;
    }): Promise<Record<string, unknown>>;
    sessionTree(id: string): Promise<SessionTreeResponse>;
    compactRun(id: string, body?: {
        keep_recent?: number;
        max_summary_chars?: number;
    }): Promise<{
        compaction: CompactionSnapshot;
    }>;
    createPreviewPortal(runId: string, body?: {
        label?: string;
        ttl_secs?: number;
    }): Promise<PreviewPortalResponse>;
    createShareLink(runId: string, body?: {
        title?: string;
        ttl_secs?: number;
    }): Promise<ShareLinkResponse>;
    readPublicShare(shareId: string, sig: string): Promise<{
        meta: Record<string, unknown>;
        bundle: Record<string, unknown>;
    }>;
    enrollRunner(body?: {
        label?: string;
        labels?: string[];
        max_parallel?: number;
        ttl_secs?: number;
    }): Promise<{
        enrollment: Record<string, unknown>;
        hub_url: string;
        join_command: string;
    }>;
    listEnrolledRunners(): Promise<{
        runners: EnrolledRunner[];
        jobs: Record<string, unknown>[];
    }>;
    dispatchRunnerJob(runnerId: string, body: {
        prompt: string;
        kind?: string;
        run_id?: string;
        payload?: unknown;
    }): Promise<{
        job: Record<string, unknown>;
    }>;
    listHooks(): Promise<{
        exists: boolean;
        trusted: boolean;
        hooks: Record<string, unknown>[];
    }>;
    listPlugins(): Promise<{
        plugins: Record<string, unknown>[];
    }>;
    listMcpServers(): Promise<{
        servers: Record<string, unknown>[];
    }>;
    probeMcpServer(name: string): Promise<{
        server: string;
        tools: Record<string, unknown>[];
    }>;
    runEvalSuite(body: {
        suite_dir?: string;
        command?: string;
        format?: string;
    }): Promise<Record<string, unknown>>;
    syncErrorography(): Promise<Record<string, unknown>>;
}
