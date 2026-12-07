import { parseSseStream } from "./sse.js";
export class TaskmasterError extends Error {
    status;
    constructor(status, message) {
        super(message);
        this.status = status;
        this.name = "TaskmasterError";
    }
}
export class TaskmasterClient {
    baseUrl;
    token;
    project;
    csrfToken;
    fetchImpl;
    constructor(options) {
        this.baseUrl = options.baseUrl.replace(/\/+$/, "");
        this.token = options.token;
        this.project = options.project;
        this.csrfToken = options.csrfToken;
        this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    }
    setToken(token) {
        this.token = token;
    }
    setProject(project) {
        this.project = project;
    }
    headers(extra) {
        const out = {
            Accept: "application/json",
            ...extra,
        };
        if (this.token)
            out["Authorization"] = `Bearer ${this.token}`;
        if (this.project)
            out["X-Taskmaster-Project"] = this.project;
        if (this.csrfToken)
            out["X-TM-CSRF"] = this.csrfToken;
        return out;
    }
    async request(method, path, body) {
        const headers = this.headers(body !== undefined ? { "Content-Type": "application/json" } : undefined);
        const res = await this.fetchImpl(`${this.baseUrl}${path}`, {
            method,
            headers,
            body: body !== undefined ? JSON.stringify(body) : undefined,
        });
        const text = await res.text();
        let parsed = {};
        if (text) {
            try {
                parsed = JSON.parse(text);
            }
            catch {
                parsed = { raw: text };
            }
        }
        if (!res.ok) {
            const msg = typeof parsed.error === "string" ? parsed.error : `HTTP ${res.status}`;
            throw new TaskmasterError(res.status, msg);
        }
        return parsed;
    }
    // --- Auth & Direct Remote Control ---
    health() {
        return this.request("GET", "/api/health");
    }
    authStatus() {
        return this.request("GET", "/api/auth/status");
    }
    async setupOwner(username, password, options) {
        const res = await this.request("POST", "/api/auth/setup", {
            username,
            password,
            label: options?.label ?? "SDK Client",
            kind: "cli",
            public_url: options?.public_url,
        });
        this.token = res.token;
        this.csrfToken = res.csrf_token;
        return res;
    }
    async login(username, password, label = "SDK Client") {
        const res = await this.request("POST", "/api/auth/login", {
            username,
            password,
            label,
            kind: "cli",
        });
        this.token = res.token;
        this.csrfToken = res.csrf_token;
        return res;
    }
    async logout() {
        const res = await this.request("POST", "/api/auth/logout", {});
        this.token = undefined;
        this.csrfToken = undefined;
        return res;
    }
    setPublicUrl(publicUrl) {
        return this.request("POST", "/api/auth/public-url", {
            public_url: publicUrl,
        });
    }
    // --- Runs, Streaming, Session Tree, Handoff & Compaction ---
    listRuns() {
        return this.request("GET", "/api/runs");
    }
    startRun(body) {
        return this.request("POST", "/api/runs", body);
    }
    getRun(id) {
        return this.request("GET", `/api/runs/${encodeURIComponent(id)}`);
    }
    async *streamRun(id, opts) {
        const qs = new URLSearchParams();
        if (opts?.after !== undefined)
            qs.set("after", String(opts.after));
        if (this.project)
            qs.set("project", this.project);
        const suffix = qs.toString() ? `?${qs.toString()}` : "";
        const res = await this.fetchImpl(`${this.baseUrl}/api/runs/${encodeURIComponent(id)}/stream${suffix}`, {
            headers: this.headers({ Accept: "text/event-stream" }),
            signal: opts?.signal,
        });
        if (!res.ok) {
            throw new TaskmasterError(res.status, `Stream failed with HTTP ${res.status}`);
        }
        yield* parseSseStream(res, opts?.signal);
    }
    handoffRun(id, body) {
        return this.request("POST", `/api/runs/${encodeURIComponent(id)}/handoff`, body);
    }
    sessionTree(id) {
        return this.request("GET", `/api/runs/${encodeURIComponent(id)}/tree`);
    }
    compactRun(id, body) {
        return this.request("POST", `/api/runs/${encodeURIComponent(id)}/compact`, body ?? {});
    }
    // --- Preview Portals & Trajectory Shares ---
    createPreviewPortal(runId, body) {
        return this.request("POST", `/api/runs/${encodeURIComponent(runId)}/preview/portal`, body ?? {});
    }
    createShareLink(runId, body) {
        return this.request("POST", `/api/runs/${encodeURIComponent(runId)}/share`, body ?? {});
    }
    readPublicShare(shareId, sig) {
        return this.request("GET", `/api/share/${encodeURIComponent(shareId)}?sig=${encodeURIComponent(sig)}`);
    }
    // --- Self-Hosted Orbs Remote Runner Mesh ---
    enrollRunner(body) {
        return this.request("POST", "/api/runners/enroll", body ?? {});
    }
    listEnrolledRunners() {
        return this.request("GET", "/api/runners/enrolled");
    }
    dispatchRunnerJob(runnerId, body) {
        return this.request("POST", `/api/runners/${encodeURIComponent(runnerId)}/dispatch`, body);
    }
    // --- Hooks, Plugins, Streamable HTTP MCP Hub, Evals & Open Errorography ---
    listHooks() {
        return this.request("GET", "/api/hooks");
    }
    listPlugins() {
        return this.request("GET", "/api/plugins");
    }
    listMcpServers() {
        return this.request("GET", "/api/mcp");
    }
    probeMcpServer(name) {
        return this.request("POST", `/api/mcp/${encodeURIComponent(name)}/probe`, {});
    }
    runEvalSuite(body) {
        return this.request("POST", "/api/eval/run", body);
    }
    syncErrorography() {
        return this.request("POST", "/api/errorography/sync", {});
    }
}
