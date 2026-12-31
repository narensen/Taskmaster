import { mkdirSync } from "node:fs";
import { expect, lowContrast, test, type Page } from "./fixtures";
import { choose } from "./pick";

interface MockOptions {
  setup?: {
    providers: Record<string, unknown>[];
    runtimes?: Record<string, unknown>[];
    jobs?: Record<string, unknown>[];
  } | "error";
  providers?: Record<string, unknown>[] | "error";
  usage?: Record<string, unknown> | "error";
  computerSettings?: Record<string, unknown> | "error";
  mcpServers?: Record<string, unknown>[] | "error";
  mcpPresets?: { presets: Record<string, unknown>[]; packs: Record<string, unknown>[] };
  connect?: Record<string, unknown> | "error";
  devices?: Record<string, unknown>[] | "error";
  voiceStatus?: Record<string, unknown> | "error";
  memories?: Record<string, unknown>[] | "error";
  daemonSettings?: Record<string, unknown> | "error";
  logs?: { path: string | null; lines: string[] } | "error";
  doctor?: Record<string, unknown> | "error";
  updateCheck?: Record<string, unknown> | "error";
}

function defaultBots() {
  return [
    {
      id: "taskmaster-pa",
      name: "Taskmaster",
      tagline: "Your autonomous personal teammate",
      description: "Handles tasks across your computer and accounts.",
      avatar: "/icon.png",
      model_3d: "chad",
      category: "chad-pa",
      builtin: true,
      pinned: true,
      harness: "",
      model: "",
      desktop_mode: "",
      greeting: "What should I take off your plate?",
      instructions: "",
      capabilities: ["web", "memory", "docs", "computer", "browser"],
      custom_mcps: ["gmail"],
      auto_speak: false,
      starters: [],
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    },
    {
      id: "scout-bot",
      name: "Scout",
      tagline: "Watches feeds and compares research sources",
      description: "Research analyst",
      avatar: "",
      model_3d: "nova",
      colors: {
        primary: "#2563EB",
        secondary: "#0F2744",
        accent: "#2563EB",
        eyes: "#111116",
        bg: "transparent",
        finish: "glossy",
      },
      category: "custom",
      builtin: false,
      pinned: false,
      harness: "",
      model: "",
      desktop_mode: "",
      greeting: "What should I look into?",
      instructions: "Research and compare sources.",
      capabilities: ["web", "memory"],
      custom_mcps: [],
      auto_speak: true,
      starters: [],
      created_at: "2026-01-02T00:00:00Z",
      updated_at: "2026-01-02T00:00:00Z",
    },
  ];
}

function defaultComputerSettings(): Record<string, unknown> {
  return {
    default_harness: "claude",
    default_model: "claude-sonnet-4-6",
    specialist_harness: "",
    specialist_model: "",
    default_mode: "virtual",
    approval_mode: "confirm_sensitive",
    default_pptx_theme: "",
    allow_self_scheduling: true,
    max_chain_depth: 4,
    default_routine_mode: "virtual",
    routine_notifications: true,
    max_specialists: 4,
    timeout_secs: 600,
    stall_secs: 75,
    capture_settle_ms: 400,
    strict_verification: true,
    allow_terminal: true,
    voice_send_enabled: false,
    voice_milestone_narration: false,
    voice_cloud_fallback: true,
    voice_endpoint_ms: 800,
    voice_wake_word: "",
    checkins_enabled: false,
    checkin_time: "08:30",
    checkin_quiet: "22:00-07:00",
    checkin_daily_limit: 3,
  };
}

function defaultDaemonSettings(): Record<string, unknown> {
  return {
    project: "/tmp/demo-project",
    dictionary: "/tmp/demo-project/.taskmaster/dictionary.json",
    commons: "/tmp/demo-project/.taskmaster/commons",
    commons_remote: false,
    config: null,
    config_default: ".taskmaster/config.json",
    store: "sqlite",
    roles: { master: "claude", worker: "claude" },
    version: "3.0.0",
    approvals: { mode: "risky", timeout_secs: 300, master_answers: false },
    sandbox: { shell: true, package_indexes: true, available: true },
    telemetry: { enabled: false },
  };
}

async function mockSettingsApi(page: Page, opts: MockOptions = {}) {
  const bots = defaultBots();
  let compSettings =
    opts.computerSettings === "error"
      ? null
      : { ...defaultComputerSettings(), ...opts.computerSettings };
  let daemonSettings =
    opts.daemonSettings === "error"
      ? null
      : { ...defaultDaemonSettings(), ...opts.daemonSettings };

  const resetSoon = new Date(Date.now() + 2 * 3600_000).toISOString();
  let setupMode = opts.setup ?? {
    providers: [
      {
        id: "claude",
        name: "Claude Code",
        installed: true,
        path: "/usr/local/bin/claude",
        version: "1.0.20",
        signed_in: true,
        account: "alex@example.com",
        latest: "1.0.20",
        update_available: false,
        missing_runtimes: [],
        notes: [],
      },
      {
        id: "codex",
        name: "Codex",
        installed: true,
        path: "/usr/local/bin/codex",
        version: "0.9.0",
        signed_in: false,
        account: null,
        latest: "0.9.0",
        update_available: false,
        missing_runtimes: [],
        notes: [],
      },
      {
        id: "grok",
        name: "Grok Build",
        installed: false,
        path: null,
        version: null,
        signed_in: null,
        account: null,
        latest: null,
        update_available: null,
        missing_runtimes: [],
        notes: [],
      },
    ],
    runtimes: [],
    jobs: [],
  };

  let providersMode = opts.providers ?? [
    {
      id: "claude",
      name: "Claude Code",
      installed: true,
      install: "npm install -g @anthropic-ai/claude-code",
      login: "claude login",
      models: [
        { id: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", default: true },
        { id: "claude-opus-4-6", name: "Claude Opus 4.6", default: false },
      ],
      error: null,
    },
    {
      id: "codex",
      name: "Codex",
      installed: true,
      install: "npm install -g @openai/codex",
      login: "codex login",
      models: [{ id: "gpt-5.4", name: "GPT-5.4", default: true }],
      error: null,
    },
    {
      id: "grok",
      name: "Grok Build",
      installed: false,
      install: "curl -fsSL https://grok.example/install.sh | sh",
      login: "grok login",
      models: [],
      error: null,
    },
  ];

  const usageMode = opts.usage ?? {
    usage: [
      {
        provider: "claude",
        window_5h: { pct: 68, remaining_pct: 32, resets_at: resetSoon },
        source: "oauth",
        updated_at: new Date().toISOString(),
        warning: false,
      },
    ],
    oauth_polling: true,
    warning_threshold_pct: 80,
  };

  let mcpServersMode: Record<string, unknown>[] | "error" =
    opts.mcpServers ?? [
      {
        name: "gmail",
        transport: "http",
        command: "",
        args: [],
        url: "https://mail.example/mcp",
        health: "ok",
        oauth: { authorize_url: "https://mail.example/auth" },
        oauth_connected: true,
        env: {},
        secret_env_keys: [],
        roles: ["worker"],
        enabled: true,
        require_approval: true,
        description: "Read and draft email messages.",
      },
      {
        name: "google-calendar",
        transport: "http",
        command: "",
        args: [],
        url: "https://cal.example/mcp",
        health: "needs sign-in",
        oauth: { authorize_url: "https://cal.example/auth" },
        oauth_connected: false,
        env: {},
        secret_env_keys: [],
        roles: ["worker"],
        enabled: true,
        require_approval: true,
        description: "Check upcoming meetings and free time.",
      },
    ];

  const mcpPresets = opts.mcpPresets ?? {
    presets: [
      {
        id: "gmail",
        title: "Gmail",
        category: "Communication",
        description: "Read and draft email messages.",
        transport: "http",
        args: [],
        oauth_supported: true,
        oauth_scopes: [],
        secret_env_keys: [],
        default_roles: ["worker"],
        lazy_recommended: true,
        pooled_recommended: false,
        official: true,
      },
      {
        id: "google-calendar",
        title: "Google Calendar",
        category: "Productivity",
        description: "Check upcoming meetings and free time.",
        transport: "http",
        args: [],
        oauth_supported: true,
        oauth_scopes: [],
        secret_env_keys: [],
        default_roles: ["worker"],
        lazy_recommended: true,
        pooled_recommended: false,
        official: true,
      },
      {
        id: "notion",
        title: "Notion",
        category: "Docs",
        description: "Search and update your workspace notes.",
        transport: "http",
        args: [],
        oauth_supported: true,
        oauth_scopes: [],
        secret_env_keys: [],
        default_roles: ["worker"],
        lazy_recommended: true,
        pooled_recommended: false,
        official: true,
      },
    ],
    packs: [],
  };

  let connectMode = opts.connect ?? {
    version: "3.0.0",
    bind: "127.0.0.1:8737",
    only_this_computer: false,
    network_mode: "lan",
    can_disconnect: true,
    routes: [
      { kind: "this-computer", address: "127.0.0.1:8737", url: "http://127.0.0.1:8737/" },
      { kind: "local-network", address: "192.168.1.42:8737", url: "http://192.168.1.42:8737/" },
    ],
    tailscale: { running: false, ip: null, dns: null },
    mcp_url: "http://127.0.0.1:8737/mcp",
    project: "/tmp/demo-project",
    kinds: ["phone", "browser", "desktop", "machine"],
  };

  let devicesMode: Record<string, unknown>[] | "error" =
    opts.devices ?? [
      {
        id: "dev-this",
        label: "Linux Browser",
        kind: "browser",
        created: new Date(Date.now() - 86_400_000).toISOString(),
        last_seen: new Date().toISOString(),
        current: true,
      },
      {
        id: "dev-phone",
        label: "Alex’s iPhone",
        kind: "phone",
        created: new Date(Date.now() - 3 * 3600_000).toISOString(),
        last_seen: new Date(Date.now() - 600_000).toISOString(),
        current: false,
      },
    ];

  let voiceStatusMode = opts.voiceStatus ?? {
    engine: "faster-whisper",
    model: "small.en",
    models_dir: "/tmp/models",
    models: ["small.en"],
    ffmpeg: true,
    tts: "kokoro",
    ready: true,
    stt_engine: "faster-whisper",
    tts_engine: "kokoro",
    cloud_fallback_configured: false,
    install: { state: "ready" },
  };

  let memoriesMode: Record<string, unknown>[] | "error" =
    opts.memories ?? [
      {
        id: "mem-1",
        category: "identity",
        content: "I work in Pacific time (UTC-8).",
        pinned: true,
        importance: 5,
        source: "user",
        created_at: "2026-01-01T10:00:00Z",
        updated_at: "2026-01-01T10:00:00Z",
      },
      {
        id: "mem-2",
        category: "preference",
        content: "Keep weekly summaries to three bullet points.",
        pinned: false,
        importance: 3,
        source: "user",
        created_at: "2026-01-02T10:00:00Z",
        updated_at: "2026-01-02T10:00:00Z",
      },
      {
        id: "mem-3",
        category: "contact",
        content: "Priya leads design reviews on Thursdays.",
        pinned: false,
        importance: 3,
        source: "user",
        created_at: "2026-01-03T10:00:00Z",
        updated_at: "2026-01-03T10:00:00Z",
      },
    ];

  const logsMode = opts.logs ?? {
    path: "/tmp/taskmaster/daemon.log",
    lines: [
      "2026-12-25 12:00:01 INFO Taskmaster ready on 127.0.0.1:8737",
      "2026-12-25 12:04:18 INFO Routine check finished cleanly",
    ],
  };

  const doctorMode = opts.doctor ?? {
    ok: true,
    summary: "All checks passed",
    checked_at: new Date().toISOString(),
    checks: [
      { id: "git", label: "Git workspace", category: "system", status: "ok", detail: "Repository ready.", fix: null },
      { id: "storage", label: "Local storage", category: "system", status: "ok", detail: "42 MB used.", fix: null },
    ],
  };

  const updateCheckMode = opts.updateCheck ?? {
    repo: "narensen/Taskmaster",
    current_version: "3.0.0",
    latest_version: "3.0.0",
    tag: "v3.0.0",
    update_available: false,
    prerelease: false,
    release_url: "https://github.com/narensen/Taskmaster/releases/tag/v3.0.0",
    published_at: "2026-12-20T00:00:00Z",
    notes: "",
    asset_name: null,
    asset_url: null,
    sha256sums_url: null,
  };

  const calls: string[] = [];

  // Shell bootstrap mocks
  await page.route("**/api/bots", (route) =>
    route.fulfill({ json: { bots, avatars: [], capabilities: [], default_bot_id: "taskmaster-pa" } }),
  );
  await page.route("**/api/bots/*", (route) => {
    const req = route.request();
    const match = /\/api\/bots\/([^/?]+)$/.exec(new URL(req.url()).pathname);
    if (req.method() === "POST" || req.method() === "PATCH") {
      const id = match?.[1];
      const patch = req.postDataJSON() as Record<string, unknown>;
      const bot = bots.find((b) => b.id === id);
      if (bot) Object.assign(bot, patch);
      calls.push(`bot:update:${id}`);
      return route.fulfill({ json: { ok: true, bot: bot ?? bots[0] } });
    }
    return route.fulfill({ json: { cards: [], pages: [] } });
  });
  await page.route("**/api/inbox/bots*", (route) =>
    route.fulfill({ json: { bots: [], cards: [], open_count: 0, watch_runs: [] } }),
  );
  await page.route("**/api/computer/sessions*", (route) => route.fulfill({ json: { sessions: [] } }));
  await page.route("**/api/computer/routines*", (route) => route.fulfill({ json: { routines: [] } }));
  await page.route("**/api/computer/status", (route) =>
    route.fulfill({ json: { enabled: true, mode: "virtual" } }),
  );

  // Engines APIs
  const pendingJobs = new Map<
    string,
    {
      action: "install" | "update";
      target: string;
      donePayload: Record<string, unknown>;
      resolve?: () => void;
      promise: Promise<void>;
    }
  >();

  const fulfillSetup = (route: Parameters<Parameters<Page["route"]>[1]>[0]) => {
    const search = new URL(route.request().url()).search;
    calls.push("GET /api/setup");
    if (search) calls.push(`GET /api/setup${search}`);
    if (setupMode === "error") return route.fulfill({ status: 500, json: { error: "setup failed" } });
    return route.fulfill({ json: setupMode });
  };
  await page.route("**/api/setup?*", fulfillSetup);
  await page.route("**/api/setup", fulfillSetup);

  await page.route("**/api/setup/providers/*/install", (route) => {
    const id = /\/providers\/([^/]+)\/install/.exec(new URL(route.request().url()).pathname)?.[1] ?? "grok";
    calls.push(`POST /api/setup/providers/${id}/install`);
    const jobId = `job-install-${id}`;
    let resolveFn: (() => void) | undefined;
    const promise = new Promise<void>((res) => {
      resolveFn = res;
    });
    const baseJob = {
      id: jobId,
      kind: "provider",
      target: id,
      action: "install",
      state: "running",
      steps: [{ label: `Install ${id}`, command: `install ${id}`, state: "running" }],
      output: `Installing ${id}...`,
      prompt: { url: null, code: null },
      accepts_input: false,
      exit_code: null,
      error: null,
      started: new Date().toISOString(),
      finished: null,
    };
    const donePayload = {
      ...baseJob,
      state: "done",
      steps: [{ label: `Install ${id}`, command: `install ${id}`, state: "done" }],
      output: `Installing ${id}...\nDone.`,
      exit_code: 0,
      finished: new Date().toISOString(),
    };
    pendingJobs.set(jobId, { action: "install", target: id, donePayload, resolve: resolveFn, promise });
    return route.fulfill({ json: baseJob });
  });

  await page.route("**/api/setup/providers/*/update", (route) => {
    const id = /\/providers\/([^/]+)\/update/.exec(new URL(route.request().url()).pathname)?.[1] ?? "claude";
    calls.push(`POST /api/setup/providers/${id}/update`);
    const jobId = `job-update-${id}`;
    let resolveFn: (() => void) | undefined;
    const promise = new Promise<void>((res) => {
      resolveFn = res;
    });
    const baseJob = {
      id: jobId,
      kind: "provider",
      target: id,
      action: "update",
      state: "running",
      steps: [{ label: `Update ${id}`, command: `update ${id}`, state: "running" }],
      output: `Updating ${id}...`,
      prompt: { url: null, code: null },
      accepts_input: false,
      exit_code: null,
      error: null,
      started: new Date().toISOString(),
      finished: null,
    };
    const donePayload = {
      ...baseJob,
      state: "done",
      steps: [{ label: `Update ${id}`, command: `update ${id}`, state: "done" }],
      output: `Updating ${id}...\nUpdated.`,
      exit_code: 0,
      finished: new Date().toISOString(),
    };
    pendingJobs.set(jobId, { action: "update", target: id, donePayload, resolve: resolveFn, promise });
    return route.fulfill({ json: baseJob });
  });

  await page.route("**/api/setup/providers/*/login", (route) => {
    const id = /\/providers\/([^/]+)\/login/.exec(new URL(route.request().url()).pathname)?.[1] ?? "codex";
    calls.push(`POST /api/setup/providers/${id}/login`);
    return route.fulfill({
      json: {
        id: `job-${id}`,
        kind: "provider",
        target: id,
        action: "login",
        state: "running",
        steps: [{ label: "Sign in", command: `${id} login`, state: "running" }],
        output: "Enter code ABCD-1234 at https://auth.example/device",
        prompt: { url: "https://auth.example/device", code: "ABCD-1234" },
        accepts_input: false,
        exit_code: null,
        error: null,
        started: new Date().toISOString(),
        finished: null,
      },
    });
  });
  await page.route("**/api/setup/jobs/*/stream*", async (route) => {
    const jobId = /\/jobs\/([^/]+)\/stream/.exec(new URL(route.request().url()).pathname)?.[1] ?? "";
    const pending = pendingJobs.get(jobId);
    if (pending) {
      await pending.promise;
      if (pending.action === "install") {
        if (setupMode !== "error") {
          const entry = setupMode.providers.find((p) => p.id === pending.target);
          if (entry) {
            entry.installed = true;
            entry.signed_in = false;
            entry.version = "1.0.0";
          }
        }
        if (providersMode !== "error") {
          const cat = providersMode.find((p) => p.id === pending.target);
          if (cat) cat.installed = true;
        }
      } else if (pending.action === "update") {
        if (setupMode !== "error") {
          const entry = setupMode.providers.find((p) => p.id === pending.target);
          if (entry) {
            entry.update_available = false;
            entry.version = String(entry.latest ?? "1.0.21");
          }
        }
      }
      pendingJobs.delete(jobId);
      return route.fulfill({
        status: 200,
        contentType: "text/event-stream",
        body: `event: job\ndata: ${JSON.stringify(pending.donePayload)}\n\n`,
      });
    }
    return route.fulfill({ status: 200, contentType: "text/event-stream", body: ": keepalive\n\n" });
  });
  await page.route("**/api/setup/jobs/*/cancel", (route) =>
    route.fulfill({ json: { id: "job-codex", kind: "provider", target: "codex", action: "login", state: "cancelled", steps: [], output: "", prompt: { url: null, code: null }, accepts_input: false, exit_code: null, error: null, started: "", finished: null } }),
  );
  await page.route("**/api/providers/usage*", (route) => {
    if (usageMode === "error") return route.fulfill({ status: 500, json: { error: "usage failed" } });
    return route.fulfill({ json: usageMode });
  });
  await page.route("**/api/providers?*", (route) => {
    const search = new URL(route.request().url()).search;
    calls.push("GET /api/providers");
    if (search) calls.push(`GET /api/providers${search}`);
    if (providersMode === "error") return route.fulfill({ status: 500, json: { error: "providers failed" } });
    return route.fulfill({ json: { providers: providersMode } });
  });
  await page.route("**/api/providers", (route) => {
    calls.push("GET /api/providers");
    if (providersMode === "error") return route.fulfill({ status: 500, json: { error: "providers failed" } });
    return route.fulfill({ json: { providers: providersMode } });
  });

  // Computer settings (Engines default model + Voice)
  await page.route("**/api/computer/settings", (route) => {
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as Record<string, unknown>;
      compSettings = { ...(compSettings ?? defaultComputerSettings()), ...body };
      calls.push("POST /api/computer/settings");
      return route.fulfill({ json: { settings: compSettings } });
    }
    calls.push("GET /api/computer/settings");
    if (!compSettings) return route.fulfill({ status: 500, json: { error: "computer settings failed" } });
    return route.fulfill({ json: { settings: compSettings } });
  });

  // Connections (MCP) APIs
  await page.route("**/api/mcp/presets", (route) => route.fulfill({ json: mcpPresets }));
  await page.route("**/api/mcp/preset", (route) => {
    const body = route.request().postDataJSON() as { preset_id?: string };
    const preset = mcpPresets.presets.find((p) => p.id === body.preset_id);
    const added = {
      name: body.preset_id ?? "notion",
      transport: "http",
      command: "",
      args: [],
      url: "https://notion.example/mcp",
      health: "needs sign-in",
      oauth: { authorize_url: "https://notion.example/auth" },
      oauth_connected: false,
      env: {},
      secret_env_keys: [],
      roles: ["worker"],
      enabled: true,
      require_approval: true,
      description: String(preset?.description ?? ""),
    };
    if (Array.isArray(mcpServersMode)) mcpServersMode.push(added);
    calls.push(`POST /api/mcp/preset:${added.name}`);
    return route.fulfill({ json: { installed: [added] } });
  });
  await page.route("**/api/mcp/*/oauth/disconnect", (route) => {
    const name = /\/mcp\/([^/]+)\/oauth\/disconnect/.exec(new URL(route.request().url()).pathname)?.[1];
    if (Array.isArray(mcpServersMode)) {
      const target = mcpServersMode.find((s) => s.name === name);
      if (target) {
        target.oauth_connected = false;
        target.health = "needs sign-in";
      }
    }
    calls.push(`POST /api/mcp/${name}/oauth/disconnect`);
    return route.fulfill({ json: { ok: true, server: name } });
  });
  await page.route("**/api/mcp/*/remove", (route) => {
    const name = /\/mcp\/([^/]+)\/remove/.exec(new URL(route.request().url()).pathname)?.[1];
    if (Array.isArray(mcpServersMode)) {
      mcpServersMode = mcpServersMode.filter((s) => s.name !== name);
    }
    calls.push(`POST /api/mcp/${name}/remove`);
    return route.fulfill({ json: { removed: true } });
  });
  await page.route("**/api/mcp", (route) => {
    calls.push("GET /api/mcp");
    if (mcpServersMode === "error") return route.fulfill({ status: 500, json: { error: "mcp failed" } });
    return route.fulfill({ json: { servers: mcpServersMode } });
  });

  // Devices APIs
  await page.route("**/api/connect", (route) => {
    calls.push("GET /api/connect");
    if (connectMode === "error") return route.fulfill({ status: 500, json: { error: "connect failed" } });
    return route.fulfill({ json: connectMode });
  });
  await page.route("**/api/pairing", (route) => {
    const body = route.request().postDataJSON() as { label?: string; kind?: string };
    calls.push("POST /api/pairing");
    return route.fulfill({
      json: {
        code: "PAIR-7842",
        label: body.label || "Phone",
        kind: body.kind || "phone",
        expires_at: new Date(Date.now() + 600_000).toISOString(),
        links: [
          { kind: "this-computer", address: "127.0.0.1:8737", url: "http://127.0.0.1:8737/pair#code=PAIR-7842" },
          { kind: "local-network", address: "192.168.1.42:8737", url: "http://192.168.1.42:8737/pair#code=PAIR-7842" },
        ],
      },
    });
  });
  await page.route("**/api/devices/*/revoke", (route) => {
    const id = /\/devices\/([^/]+)\/revoke/.exec(new URL(route.request().url()).pathname)?.[1];
    if (Array.isArray(devicesMode)) {
      devicesMode = devicesMode.filter((d) => d.id !== id);
    }
    calls.push(`POST /api/devices/${id}/revoke`);
    return route.fulfill({ json: { ok: true } });
  });
  await page.route("**/api/devices", (route) => {
    calls.push("GET /api/devices");
    if (devicesMode === "error") return route.fulfill({ status: 500, json: { error: "devices failed" } });
    return route.fulfill({ json: { devices: devicesMode } });
  });

  // Voice APIs
  await page.route("**/api/voice/status", (route) => {
    calls.push("GET /api/voice/status");
    if (voiceStatusMode === "error") return route.fulfill({ status: 500, json: { error: "voice failed" } });
    return route.fulfill({ json: { voice: voiceStatusMode } });
  });
  await page.route("**/api/voice/install", (route) => {
    calls.push("POST /api/voice/install");
    return route.fulfill({ json: { install: { state: "installing", message: "Installing offline voice" } } });
  });

  // Memory APIs
  await page.route("**/api/memories/*/delete", (route) => {
    const id = /\/memories\/([^/]+)\/delete/.exec(new URL(route.request().url()).pathname)?.[1];
    if (Array.isArray(memoriesMode)) {
      memoriesMode = memoriesMode.filter((m) => m.id !== id);
    }
    calls.push(`POST /api/memories/${id}/delete`);
    return route.fulfill({ json: { ok: true, id } });
  });
  await page.route("**/api/memories*", (route) => {
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as Record<string, unknown>;
      const now = new Date().toISOString();
      const id = String(body.id ?? `mem-new-${Date.now()}`);
      const item = {
        id,
        category: String(body.category ?? "preference"),
        content: String(body.content ?? ""),
        pinned: Boolean(body.pinned),
        importance: Number(body.importance ?? 3),
        source: "user",
        created_at: now,
        updated_at: now,
      };
      if (Array.isArray(memoriesMode)) {
        const idx = memoriesMode.findIndex((m) => m.id === id);
        if (idx >= 0) memoriesMode[idx] = item;
        else memoriesMode.unshift(item);
      }
      calls.push(`POST /api/memories:${id}`);
      return route.fulfill({ json: { ok: true, memory: item } });
    }
    calls.push("GET /api/memories");
    if (memoriesMode === "error") return route.fulfill({ status: 500, json: { error: "memories failed" } });
    return route.fulfill({ json: { memories: memoriesMode } });
  });

  // Advanced APIs
  await page.route("**/api/settings/export", (route) => {
    calls.push("GET /api/settings/export");
    return route.fulfill({
      json: {
        settings: { approvals: { mode: "risky" }, sandbox: { shell: true, package_indexes: true } },
        note: "Tokens were left out.",
      },
    });
  });
  await page.route("**/api/settings", (route) => {
    if (route.request().method() === "POST") {
      const body = route.request().postDataJSON() as Record<string, unknown>;
      const base = daemonSettings ?? defaultDaemonSettings();
      if (body.approvals && typeof body.approvals === "string") {
        base.approvals = { ...(base.approvals as Record<string, unknown>), mode: body.approvals };
      }
      if (body.sandbox && typeof body.sandbox === "object") {
        base.sandbox = { ...(base.sandbox as Record<string, unknown>), ...(body.sandbox as Record<string, unknown>) };
      }
      daemonSettings = base;
      calls.push("POST /api/settings");
      return route.fulfill({ json: daemonSettings });
    }
    calls.push("GET /api/settings");
    if (!daemonSettings) return route.fulfill({ status: 500, json: { error: "settings failed" } });
    return route.fulfill({ json: daemonSettings });
  });
  await page.route("**/api/logs", (route) => {
    calls.push("GET /api/logs");
    if (logsMode === "error") return route.fulfill({ status: 500, json: { error: "logs failed" } });
    return route.fulfill({ json: logsMode });
  });
  await page.route("**/api/doctor", (route) => {
    calls.push("GET /api/doctor");
    if (doctorMode === "error") return route.fulfill({ status: 500, json: { error: "doctor failed" } });
    return route.fulfill({ json: { doctor: doctorMode } });
  });
  await page.route("**/api/update/check*", (route) => {
    calls.push("GET /api/update/check");
    if (updateCheckMode === "error") return route.fulfill({ status: 500, json: { error: "update failed" } });
    return route.fulfill({ json: updateCheckMode });
  });

  return {
    calls,
    finishJob: (target: string, action: "install" | "update" = "install") => {
      pendingJobs.get(`job-${action}-${target}`)?.resolve?.();
    },
    recoverEngines: () => {
      setupMode = { providers: [], runtimes: [], jobs: [] };
      providersMode = [];
    },
    recoverConnections: () => {
      mcpServersMode = [];
    },
    recoverDevices: () => {
      connectMode = {
        version: "3.0.0",
        bind: "127.0.0.1:8737",
        only_this_computer: true,
        network_mode: "local",
        routes: [{ kind: "this-computer", address: "127.0.0.1:8737", url: "http://127.0.0.1:8737/" }],
        tailscale: { running: false, ip: null, dns: null },
        mcp_url: "http://127.0.0.1:8737/mcp",
        project: "/tmp/demo-project",
        kinds: ["phone", "browser"],
      };
      devicesMode = [];
    },
    recoverVoice: () => {
      compSettings = defaultComputerSettings();
      voiceStatusMode = {
        engine: null,
        model: null,
        models_dir: "/tmp/models",
        models: [],
        ffmpeg: false,
        tts: null,
        ready: false,
        cloud_fallback_configured: false,
      };
    },
    recoverMemory: () => {
      memoriesMode = [];
    },
    recoverAdvanced: () => {
      daemonSettings = defaultDaemonSettings();
    },
  };
}

test("desktop Settings shows the section list beside the open section with zero legacy shell exits or jargon", async ({
  openFixture,
  page,
}) => {
  await mockSettingsApi(page);
  await openFixture("/settings");

  await expect(page.getByTestId("settings-nav")).toBeVisible();
  await expect(page.getByTestId("settings-engines")).toBeVisible();

  // No external arrows or links leaving the shell inside the Settings nav list.
  await expect(page.locator('[data-testid="settings-nav"] a')).toHaveCount(0);

  // Confirm no legacy stylesheet is loaded.
  const hasLegacyCss = await page.evaluate(() =>
    Array.from(document.querySelectorAll('link[rel="stylesheet"]')).some((el) =>
      (el as HTMLLinkElement).href.includes("legacyEntry"),
    ),
  );
  expect(hasLegacyCss).toBe(false);

  // Check every section renders inside the shell without jargon.
  const sections = ["engines", "connections", "devices", "voice", "check-ins", "memory", "appearance", "advanced"] as const;
  for (const id of sections) {
    await page.getByTestId(`settings-nav-${id}`).click();
    await expect(page).toHaveURL(new RegExp(`/settings/${id}$`));
    await expect(page.getByTestId(`settings-${id}`)).toBeVisible();
    const visibleText = await page.getByTestId("settings-detail").innerText();
    expect(visibleText).not.toMatch(/\bharness\b/i);
    expect(visibleText).not.toMatch(/\bMCP\b/);
    expect(visibleText).not.toMatch(/\bprovider id\b/i);
  }
});

test("Engines: lists installed and missing engines, chooses default model, starts sign-in, and handles empty/error", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page);
  await openFixture("/settings/engines");

  const claudeRow = page.getByTestId("engine-row-claude");
  await expect(claudeRow).toContainText("Claude Code");
  await expect(claudeRow).toContainText("Signed in as alex@example.com");
  await expect(claudeRow).toContainText("Default model: Claude Sonnet 4.6");
  await expect(page.getByTestId("engine-limit-claude")).toContainText("32% of your 5-hour limit left; resets");

  // Choose model action
  await page.getByTestId("engine-action-claude").click();
  await choose(page.locator("#engine-model-claude"), "claude-opus-4-6");
  await page.getByTestId("engine-model-form-claude").getByRole("button", { name: "Save" }).click();
  await expect(claudeRow).toContainText("Default model: Claude Opus 4.6");
  expect(apiState.calls).toContain("POST /api/computer/settings");

  // Sign in action on signed-out engine
  await page.getByTestId("engine-action-codex").click();
  await expect(page.getByTestId("engine-job-codex")).toContainText("ABCD-1234");
  expect(apiState.calls).toContain("POST /api/setup/providers/codex/login");

  // Not installed group with install command to copy
  await expect(page.getByTestId("engines-not-installed")).toContainText("Grok Build");
  await expect(page.getByTestId("engine-missing-grok")).toContainText("curl -fsSL https://grok.example/install.sh | sh");
  await expect(page.getByTestId("engine-copy-grok")).toBeVisible();
});

test("Engines: one-click install moves missing engine to Installed and one-click update updates installed engine", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page, {
    setup: {
      providers: [
        {
          id: "claude",
          name: "Claude Code",
          installed: true,
          path: "/usr/local/bin/claude",
          version: "1.0.20",
          signed_in: true,
          account: "alex@example.com",
          latest: "1.0.21",
          update_available: true,
          can_install: true,
          missing_runtimes: [],
          notes: [],
        },
        {
          id: "grok",
          name: "Grok Build",
          installed: false,
          path: null,
          version: null,
          signed_in: null,
          account: null,
          latest: null,
          update_available: null,
          can_install: true,
          missing_runtimes: [],
          notes: [],
        },
      ],
      runtimes: [],
      jobs: [],
    },
  });
  await openFixture("/settings/engines");

  // 1. One-click install on missing engine
  await page.getByTestId("engine-install-grok").click();
  await expect(page.getByTestId("engine-job-grok")).toBeVisible();
  await expect(page.getByTestId("engine-job-grok")).toContainText("Installing Grok Build…");
  await expect(page.getByTestId("engine-job-grok")).toContainText("Install grok");
  expect(apiState.calls).toContain("POST /api/setup/providers/grok/install");

  apiState.finishJob("grok", "install");
  await expect(page.getByTestId("engines-installed-list")).toContainText("Grok Build");
  await expect(page.getByTestId("engine-row-grok")).toBeVisible();
  expect(apiState.calls).toContain("GET /api/setup?fresh=1");
  expect(apiState.calls).toContain("GET /api/providers?fresh=1");

  // 2. One-click update on installed engine with update_available: true
  await expect(page.getByTestId("engine-update-claude")).toBeVisible();
  await page.getByTestId("engine-update-claude").click();
  await expect(page.getByTestId("engine-job-claude")).toBeVisible();
  await expect(page.getByTestId("engine-job-claude")).toContainText("Updating Claude Code…");
  expect(apiState.calls).toContain("POST /api/setup/providers/claude/update");

  apiState.finishJob("claude", "update");
  await expect(page.getByTestId("engine-update-claude")).toHaveCount(0);
});

test("Engines: empty and error states with Retry recovery", async ({ openFixture, page }) => {
  const apiState = await mockSettingsApi(page, { setup: "error", providers: "error" });
  await openFixture("/settings/engines");

  await expect(page.getByTestId("section-error")).toContainText("Couldn’t load AI engines");
  apiState.recoverEngines();
  await page.getByTestId("section-error").getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("section-empty")).toContainText("No AI engines reported.");
});

test("Connections: plain status, bot access toggle, in-place disconnect confirm, add preset, and empty/error", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page);
  await openFixture("/settings/connections");

  await expect(page.getByTestId("connection-status-gmail")).toHaveText("Connected");
  await expect(page.getByTestId("connection-status-google-calendar")).toHaveText("Needs sign-in");

  // Toggle bot access
  await page.getByTestId("connection-bots-btn-gmail").click();
  await page.getByTestId("connection-grant-gmail-scout-bot").check();
  expect(apiState.calls).toContain("bot:update:scout-bot");

  // Disconnect with in-place confirm (not a modal dialog)
  await page.getByTestId("connection-disconnect-gmail").click();
  await expect(page.locator('[role="dialog"]')).toHaveCount(0);
  await page.getByTestId("connection-confirm-gmail").getByRole("button", { name: "Confirm disconnect" }).click();
  expect(apiState.calls).toContain("POST /api/mcp/gmail/oauth/disconnect");
  await expect(page.getByTestId("connection-status-gmail")).toHaveText("Needs sign-in");

  // Connect a preset
  await page.getByTestId("connection-add-notion").click();
  await expect(page.getByTestId("connection-row-notion")).toBeVisible();
});

test("Connections: empty and error states with Retry recovery", async ({ openFixture, page }) => {
  const apiState = await mockSettingsApi(page, { mcpServers: "error" });
  await openFixture("/settings/connections");

  await expect(page.getByTestId("section-error")).toContainText("Couldn’t load your connections.");
  apiState.recoverConnections();
  await page.getByTestId("section-error").getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("section-empty")).toContainText("Nothing connected yet.");
});

test("Devices: turning on access from anywhere gives the phone its own link, and a browser never gets it", async ({
  openFixture,
  page,
}) => {
  const view = (on: boolean, phones = 0) => ({
    version: "3.0.0", bind: "127.0.0.1:8737", only_this_computer: true, network_mode: "local",
    routes: [{ kind: "this-computer", address: "127.0.0.1:8737", url: "http://127.0.0.1:8737/" }],
    anywhere: { available: true, on, far: on, phones },
    tailscale: { running: false, ip: null, dns: null }, mcp_url: "http://127.0.0.1:8737/mcp", project: "/tmp/demo-project", kinds: ["phone", "browser"],
  });
  await mockSettingsApi(page, { connect: view(false) });
  const asked: boolean[] = [];
  await page.route("**/api/connect/anywhere", (route) => {
    const { on } = route.request().postDataJSON() as { on: boolean };
    asked.push(on);
    return route.fulfill({ json: view(on) });
  });
  const own = "taskmaster://pair#link=" + "ab".repeat(32) + "&relay=https%3A%2F%2Frelay.example&near=192.168.1.42%3A44154&code=PAIR-7842";
  await page.route("**/api/pairing", (route) => route.fulfill({ json: {
    code: "PAIR-7842", label: "Phone", kind: "phone", expires_at: new Date(Date.now() + 600_000).toISOString(),
    links: [
      { kind: "anywhere", address: "any network", url: own },
      { kind: "this-computer", address: "127.0.0.1:8737", url: "http://127.0.0.1:8737/pair#code=PAIR-7842" },
    ],
  } }));
  await openFixture("/settings/devices");
  const toggle = page.getByRole("switch", { name: "Reach this computer from anywhere" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("anywhere-row")).toContainText("Ready. Create a pairing link");
  await page.getByTestId("pair-create-btn").click();
  await expect(page.getByTestId("pair-offer-url")).toHaveText(own);
  await expect(page.getByTestId("pair-offer")).toContainText("Scan it with the Taskmaster app");
  if (process.env.TM_SHOT) await page.screenshot({ path: process.env.TM_SHOT });

  await page.getByRole("radio", { name: "Browser", exact: true }).click();
  await page.getByTestId("pair-create-btn").click();
  await expect(page.getByTestId("pair-offer-url")).toHaveText("http://127.0.0.1:8737/pair#code=PAIR-7842");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await expect(page.getByTestId("pair-offer")).toHaveCount(0);
  expect(asked).toEqual([true, false]);
});

test("Devices: one code installs the phone app and then connects it", async ({ page, openFixture }) => {
  await mockSettingsApi(page, { connect: {
    version: "3.0.0", bind: "0.0.0.0:8737", only_this_computer: false, network_mode: "lan",
    routes: [
      { kind: "this-computer", address: "127.0.0.1:8737", url: "http://127.0.0.1:8737/" },
      { kind: "local-network", address: "192.168.1.42:8737", url: "http://192.168.1.42:8737/" },
    ],
    tailscale: { running: false, ip: null, dns: null }, mcp_url: "http://127.0.0.1:8737/mcp", project: "/tmp/demo-project", kinds: ["phone", "browser"],
  } });
  let app: object = {};
  await page.route("**/api/phone/app", (route) => route.fulfill({ json: app }));
  await openFixture("/settings/devices");
  await expect(page.getByTestId("pair-form")).toBeVisible();
  await expect(page.getByTestId("get-app-btn"), "nothing to hand out").toHaveCount(0);
  app = { app: { code: 18, version: "2.17.0", size: 53_877_780 } };
  await page.reload();
  await page.getByTestId("get-app-btn").click();
  await expect(page.getByTestId("get-app-url")).toHaveText("http://192.168.1.42:8737/get#code=PAIR-7842");
  await expect(page.getByTestId("get-app")).toContainText("Version 2.17.0 · 54 MB");
  if (process.env.TM_SHOT) await page.screenshot({ path: process.env.TM_SHOT });
});

test("Devices: pairs with QR and code, removes paired device with in-place confirm, and handles empty/error", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page);
  await openFixture("/settings/devices");

  await page.getByTestId("pair-label-input").fill("Pixel 9");
  await page.getByTestId("pair-create-btn").click();
  await expect(page.getByTestId("pair-offer")).toBeVisible();
  await expect(page.getByTestId("qr-code")).toBeVisible();
  await expect(page.getByTestId("pair-offer-code")).toHaveText("PAIR-7842");

  // Remove device with in-place confirm
  await page.getByTestId("device-remove-dev-phone").click();
  await expect(page.locator('[role="dialog"]')).toHaveCount(0);
  await page.getByTestId("device-confirm-dev-phone").getByRole("button", { name: "Confirm remove" }).click();
  expect(apiState.calls).toContain("POST /api/devices/dev-phone/revoke");
  await expect(page.getByTestId("device-row-dev-phone")).toHaveCount(0);
});

test("Devices: empty and error states with Retry recovery", async ({ openFixture, page }) => {
  const apiState = await mockSettingsApi(page, { connect: "error", devices: "error" });
  await openFixture("/settings/devices");

  await expect(page.getByTestId("section-error")).toContainText("Couldn’t load paired devices.");
  apiState.recoverDevices();
  await page.getByTestId("section-error").getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("section-empty")).toContainText("No devices paired yet.");
});

test("Voice: updates dictation, spoken replies, wake word, and handles empty/error", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page);
  await openFixture("/settings/voice");

  await expect(page.getByTestId("voice-offline-status")).toContainText("Ready on this computer");

  // Toggle milestone narration & bot spoken replies
  await page.getByTestId("voice-milestones-switch").click();
  await expect(page.getByTestId("voice-milestones-switch")).toHaveAttribute("aria-checked", "true");
  expect(apiState.calls).toContain("POST /api/computer/settings");

  // Save wake word
  await page.getByTestId("voice-wake-input").fill("Hey Taskmaster");
  await page.getByTestId("voice-wake-save").click();
  await expect(page.getByTestId("voice-wake-clear")).toBeVisible();

  // Bot auto-speak toggle
  await page.getByTestId("voice-bot-speak-taskmaster-pa").getByRole("switch").click();
  expect(apiState.calls).toContain("bot:update:taskmaster-pa");
});

test("Voice: offers the better listener, and shows how far its download is", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  const voice = { engine: "faster-whisper", model: "small.en", models_dir: "", models: [], ffmpeg: true, tts: "kokoro", ready: true, stt_engine: "faster-whisper", tts_engine: "kokoro", stt_upgrade: true, install: { state: "idle" } as Record<string, string> };
  await page.route("**/api/voice/status", (r) => r.fulfill({ json: { voice } }));
  await page.route("**/api/voice/install", (r) => {
    voice.install = { state: "installing", message: "Downloading speech recognition (528 MB)…" };
    return r.fulfill({ json: { install: voice.install } });
  });
  await openFixture("/settings/voice");
  const row = page.getByTestId("voice-offline-status");
  await expect(row).toContainText("half as many mistakes");
  await page.getByTestId("voice-install-btn").click();
  await expect(row).toContainText("Downloading speech recognition");
  await expect(page.getByTestId("voice-install-btn")).toHaveCount(0);
  Object.assign(voice, { stt_engine: "cohere-transcribe", stt_upgrade: false, install: { state: "ready" } });
  await expect(row).toContainText("with Cohere Transcribe 2 Nano", { timeout: 6000 });
});

test("Voice: empty offline state and error state with Retry recovery", async ({ openFixture, page }) => {
  const apiState = await mockSettingsApi(page, { computerSettings: "error", voiceStatus: "error" });
  await openFixture("/settings/voice");

  await expect(page.getByTestId("section-error")).toContainText("Couldn’t load voice settings.");
  apiState.recoverVoice();
  await page.getByTestId("section-error").getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("section-empty")).toContainText("Offline voice isn’t installed yet.");
  await expect(page.getByTestId("voice-install-btn")).toBeVisible();
});

test("Memory: grouped plainly, search, edit in place, delete with in-place confirm and undo", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page);
  await openFixture("/settings/memory");

  await expect(page.getByTestId("memory-group-identity")).toContainText("About you");
  await expect(page.getByTestId("memory-group-preference")).toContainText("Preferences");
  await expect(page.getByTestId("memory-group-contact")).toContainText("People and contacts");

  // Search filters client-side
  await page.getByTestId("memory-search-input").fill("Priya");
  await expect(page.getByTestId("memory-row-mem-3")).toBeVisible();
  await expect(page.getByTestId("memory-row-mem-1")).toHaveCount(0);
  await page.getByTestId("memory-search-input").fill("");

  // Edit in place
  await page.getByTestId("memory-edit-mem-2").click();
  await page.locator("#mem-text-mem-2").fill("Keep weekly summaries to five bullet points.");
  await page.getByTestId("memory-edit-form-mem-2").getByRole("button", { name: "Save" }).click();
  await expect(page.getByTestId("memory-row-mem-2")).toContainText("five bullet points");

  // Delete with in-place confirm + Undo
  await page.getByTestId("memory-delete-mem-3").click();
  await page.getByTestId("memory-confirm-mem-3").getByRole("button", { name: "Confirm delete" }).click();
  expect(apiState.calls).toContain("POST /api/memories/mem-3/delete");
  await expect(page.getByTestId("memory-row-mem-3")).toHaveCount(0);
  await expect(page.getByTestId("memory-undo-bar")).toBeVisible();

  await page.getByTestId("memory-undo-btn").click();
  await expect(page.getByTestId("memory-group-contact")).toContainText("Priya leads design reviews");
});

test("Memory: empty and error states with Retry recovery", async ({ openFixture, page }) => {
  const apiState = await mockSettingsApi(page, { memories: "error" });
  await openFixture("/settings/memory");

  await expect(page.getByTestId("section-error")).toContainText("Couldn’t load saved memory.");
  apiState.recoverMemory();
  await page.getByTestId("section-error").getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("section-empty")).toContainText("Nothing remembered yet.");
});

const NEWER = {
  repo: "narensen/Taskmaster",
  current_version: "3.0.0",
  latest_version: "3.1.0",
  tag: "v3.1.0",
  update_available: true,
  prerelease: false,
  release_url: "",
  published_at: null,
  notes: "",
  asset_name: "taskmaster.tar.gz",
  asset_url: "https://example.com/taskmaster.tar.gz",
  sha256sums_url: null,
};

test("Advanced: an update shows its download progress, then the reason it failed", async ({ openFixture, page }) => {
  await mockSettingsApi(page, { updateCheck: NEWER });
  let progress: { downloaded: number; total: number | null } | null = { downloaded: 0, total: null };
  let polls = 0;
  await page.route("**/api/update/progress", (route) => {
    polls += 1;
    return route.fulfill({ json: { progress } });
  });
  let fail = () => {};
  const failed = new Promise<void>((resolve) => (fail = resolve));
  await page.route("**/api/update/apply", async (route) => {
    await failed;
    await route.fulfill({ status: 502, json: { error: "SHA-256 mismatch for `taskmaster.tar.gz`" } });
  });
  await openFixture("/settings/advanced");

  const status = page.getByTestId("advanced-update-status");
  const bar = page.getByTestId("advanced-update-progress");
  await page.getByTestId("advanced-update-check").click();
  await expect(page.getByText("Taskmaster 3.0.0", { exact: true })).toBeVisible();
  await expect(status).toHaveText("Update available: 3.1.0.");
  await expect(bar).toHaveCount(0);

  await page.getByTestId("advanced-update-install").click();
  await expect(status).toHaveText("Starting the download…");
  progress = { downloaded: 12_000_000, total: 48_000_000 };
  await expect(status).toHaveText("Downloading: 12 MB of 48 MB (25%).");
  await expect(bar).toHaveJSProperty("position", 0.25);
  progress = { downloaded: 48_000_000, total: 48_000_000 };
  await expect(status).toHaveText("Downloaded. Checking and installing…");

  fail();
  await expect(status).toHaveText("The update was not installed.");
  await expect(page.getByTestId("section-error")).toContainText(
    "Couldn’t install the update. SHA-256 mismatch for `taskmaster.tar.gz`.",
  );
  await expect(bar).toHaveCount(0);
  // Nothing keeps asking once the install is over.
  const after = polls;
  await page.waitForTimeout(1200);
  expect(polls).toBe(after);
});

test("Advanced: a failed update check says why", async ({ openFixture, page }) => {
  await mockSettingsApi(page, { updateCheck: "error" });
  await openFixture("/settings/advanced");
  await page.getByTestId("advanced-update-check").click();
  await expect(page.getByTestId("section-error")).toContainText("Couldn’t check for updates. Update failed.");
  await expect(page.getByTestId("advanced-update-check")).toBeEnabled();
});

test("Advanced: the desktop app reports its own download and its own errors", async ({ openFixture, page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>;
    w.__TAURI__ = {
      core: {
        invoke: async (command: string) => {
          if (command === "app_version") return "3.0.0";
          if (command === "check_update") return { version: "3.1.0", current: "3.0.0", date: null, notes: null };
          if (command === "install_update") return new Promise((_, reject) => (w.__failInstall = reject));
          throw new Error(`unknown ${command}`);
        },
      },
      event: {
        listen: async (name: string, cb: unknown) => {
          if (name === "update-progress") w.__progress = cb;
          return () => delete w.__progress;
        },
      },
    };
  });
  await mockSettingsApi(page);
  await openFixture("/settings/advanced");
  await page.getByTestId("advanced-update-check").click();
  await page.getByTestId("advanced-update-install").click();
  const status = page.getByTestId("advanced-update-status");
  await expect(status).toHaveText("Starting the download…");
  await page.evaluate(() =>
    (window as unknown as { __progress: (e: unknown) => void }).__progress({
      payload: { downloaded: 30_000_000, total: 60_000_000 },
    }),
  );
  await expect(status).toHaveText("Downloading: 30 MB of 60 MB (50%).");
  // The shell rejects with a plain string.
  await page.evaluate(() => (window as unknown as { __failInstall: (e: string) => void }).__failInstall("signature mismatch"));
  await expect(page.getByTestId("section-error")).toContainText("Couldn’t install the update. Signature mismatch.");
  expect(await page.evaluate(() => "__progress" in window)).toBe(false);
});

test("Advanced: automatic desktop updates surface in the rail, dismiss cleanly, and persist auto-update", async ({
  openFixture,
  page,
}) => {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>;
    const calls: string[] = [];
    w.__updateCalls = calls;
    w.__TAURI__ = {
      core: {
        invoke: async (command: string, args?: Record<string, unknown>) => {
          calls.push(command);
          if (command === "app_version") return "4.0.0";
          if (command === "get_pending_update") return null;
          if (command === "get_auto_update") return localStorage.getItem("__test_auto_update") !== "0";
          if (command === "set_auto_update") {
            const enabled = Boolean(args?.enabled);
            localStorage.setItem("__test_auto_update", enabled ? "1" : "0");
            return enabled;
          }
          if (command === "install_update") {
            return new Promise((_, reject) => {
              w.__failRailInstall = reject;
            });
          }
          throw new Error(`unknown ${command}`);
        },
      },
      event: {
        listen: async (name: string, cb: unknown) => {
          if (name === "update-available") w.__onUpdateAvailable = cb;
          if (name === "update-progress") w.__onUpdateProgress = cb;
          return () => {};
        },
      },
    };
  });
  await mockSettingsApi(page);
  await openFixture("/");

  // Quiet initially when no update is pending.
  await expect(page.getByTestId("rail-update-card")).toHaveCount(0);

  // Desktop background updater emits a pre-downloaded ready release.
  await page.waitForFunction(() => "__onUpdateAvailable" in window);
  await page.evaluate(() =>
    (window as unknown as { __onUpdateAvailable: (e: unknown) => void }).__onUpdateAvailable({
      payload: { version: "4.1.0", current: "4.0.0", date: null, notes: "Faster updates.", ready: true },
    }),
  );

  const card = page.getByTestId("rail-update-card");
  await expect(card).toBeVisible();
  await expect(card).toContainText("Update ready");
  await expect(card).toContainText("v4.1.0");
  await expect(page.getByTestId("rail-update-install")).toHaveText("Restart to update");

  // Dismissing hides the rail card for 4.1.0 and leaves a subtle dot on Settings.
  await page.getByTestId("rail-update-dismiss").click();
  await expect(card).toHaveCount(0);
  await expect(page.getByTestId("rail-settings-update-dot")).toBeVisible();

  // Opening Settings -> Advanced shows the synced ready update and auto-update toggle.
  await page.getByTestId("rail-settings").click();
  await page.getByTestId("settings-nav-advanced").click();
  await expect(page.getByTestId("advanced-update-status")).toHaveText("Update ready to install: 4.1.0.");
  await expect(page.getByTestId("advanced-update-install")).toHaveText("Restart to update");

  const autoSwitch = page.getByTestId("advanced-auto-update-switch");
  await expect(autoSwitch).toHaveAttribute("aria-checked", "true");
  await autoSwitch.click();
  await expect(autoSwitch).toHaveAttribute("aria-checked", "false");
  const calls = await page.evaluate(() => (window as unknown as { __updateCalls: string[] }).__updateCalls);
  expect(calls).toContain("set_auto_update");

  // Preference persists across reload.
  await page.reload();
  await expect(page.getByTestId("advanced-auto-update-switch")).toHaveAttribute("aria-checked", "false");

  // A newer release (4.2.0) re-surfaces the rail card even though 4.1.0 was dismissed.
  await page.evaluate(() =>
    (window as unknown as { __onUpdateAvailable: (e: unknown) => void }).__onUpdateAvailable({
      payload: { version: "4.2.0", current: "4.0.0", date: null, notes: null, ready: false },
    }),
  );
  await expect(card).toBeVisible();
  await expect(card).toContainText("v4.2.0");
  await expect(page.getByTestId("rail-update-install")).toHaveText("Update & restart");

  // Clicking install from the rail reports errors cleanly in the rail with a retry button.
  await page.getByTestId("rail-update-install").click();
  await page.evaluate(() => (window as unknown as { __failRailInstall: (e: string) => void }).__failRailInstall("network lost"));
  await expect(page.getByTestId("rail-update-error")).toContainText("Couldn’t install the update. Network lost.");
  await expect(page.getByTestId("rail-update-retry")).toBeVisible();
});

test("Advanced: browser automatic update check finds a new release quietly and installs from the rail", async ({
  openFixture,
  page,
}) => {
  const autoUrls: string[] = [];
  await mockSettingsApi(page, { updateCheck: NEWER });
  await page.route("**/api/update/check*", (route) => {
    autoUrls.push(route.request().url());
    return route.fulfill({ json: NEWER });
  });
  await page.route("**/api/update/progress", (route) =>
    route.fulfill({ json: { progress: { downloaded: 24_000_000, total: 48_000_000 } } }),
  );
  await page.route("**/api/update/apply", (route) =>
    route.fulfill({
      json: {
        repo: "narensen/Taskmaster",
        updated_from: "3.0.0",
        updated_to: "3.1.0",
        bin_dir: "/usr/local/bin",
        restart_required: true,
        verified_sha256: true,
      },
    }),
  );

  await page.clock.install();
  await openFixture("/");
  await expect(page.getByTestId("next-shell")).toBeVisible();
  // No network call during boot.
  expect(autoUrls).toHaveLength(0);

  // Fast-forward past the quiet 15 s startup delay, then resume normal timers.
  await page.clock.fastForward(16_000);
  await expect.poll(() => autoUrls.some((u) => u.includes("auto=true"))).toBe(true);

  const card = page.getByTestId("rail-update-card");
  await expect(card).toBeVisible();
  await expect(card).toContainText("Update available");
  await expect(card).toContainText("v3.1.0");

  await page.getByTestId("rail-update-install").click();
  await expect(card).toContainText("Update installed");
  await expect(card).toContainText("Restart Taskmaster to finish applying.");
});

test("Advanced: approvals, sandbox, export, logs, diagnostics, updates, and More in Studio link", async ({
  openFixture,
  page,
}) => {
  const apiState = await mockSettingsApi(page);
  await openFixture("/settings/advanced");

  // Approvals radio change
  await page.getByTestId("advanced-approvals").getByRole("radio", { name: "Always ask" }).click();
  await expect(page.getByTestId("advanced-approvals").getByRole("radio", { name: "Always ask" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  expect(apiState.calls).toContain("POST /api/settings");

  // Sandbox toggle
  await page.getByTestId("advanced-sandbox-shell").click();
  await expect(page.getByTestId("advanced-sandbox-shell")).toHaveAttribute("aria-checked", "false");

  // Export
  await page.getByTestId("advanced-export-btn").click();
  await expect(page.getByTestId("advanced-transfer-note")).toContainText("Tokens and passwords were left out");

  // Logs & diagnostics
  await page.getByTestId("advanced-logs-toggle").click();
  await expect(page.getByTestId("advanced-logs-view")).toContainText("Routine check finished cleanly");
  await page.getByTestId("advanced-doctor-btn").click();
  await expect(page.getByTestId("advanced-doctor-report")).toContainText("Git workspace");

  // Updates
  await page.getByTestId("advanced-update-check").click();
  await expect(page.getByTestId("advanced-update-status")).toContainText("Up to date");

  // Single link to Studio at the end
  const studioLink = page.getByTestId("advanced-more-studio");
  await expect(studioLink).toHaveText("More in Studio");
  await expect(studioLink).toHaveAttribute("href", "/studio/settings?tab=operations");
});

test("Advanced: empty and error states with Retry recovery", async ({ openFixture, page }) => {
  const apiState = await mockSettingsApi(page, { daemonSettings: "error" });
  await openFixture("/settings/advanced");

  await expect(page.getByTestId("section-error")).toContainText("Couldn’t load advanced settings.");
  await expect(page.getByTestId("advanced-more-studio")).toBeVisible();

  apiState.recoverAdvanced();
  await page.getByTestId("section-error").getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("advanced-approvals")).toBeVisible();
});

test("Phone layout (390 px): separate list and section screens, working Back and browser Back, 44 px targets, zero overflow", async ({
  openFixture,
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockSettingsApi(page);
  await openFixture("/settings");

  // List screen only; detail pane hidden
  await expect(page.getByTestId("settings-nav")).toBeVisible();
  await expect(page.getByTestId("settings-detail")).toBeHidden();
  const listOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(listOverflow).toBe(0);

  // Check 44px touch targets on the section list
  const navBox = await page.getByTestId("settings-nav-engines").boundingBox();
  expect(navBox!.height).toBeGreaterThanOrEqual(44);

  // Tap Engines -> opens section screen; list hidden; Back button returns to /settings
  await page.getByTestId("settings-nav-engines").click();
  await expect(page).toHaveURL(/\/settings\/engines$/);
  await expect(page.getByTestId("settings-engines")).toBeVisible();
  await expect(page.getByTestId("settings-nav")).toBeHidden();

  const backBtn = page.getByTestId("settings-section-back");
  await expect(backBtn).toBeVisible();
  const backBox = await backBtn.boundingBox();
  expect(Math.round(backBox!.width)).toBeGreaterThanOrEqual(44);
  expect(Math.round(backBox!.height)).toBeGreaterThanOrEqual(44);

  await backBtn.click();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByTestId("settings-nav")).toBeVisible();

  // Open Memory then use browser Back -> returns to /settings list screen
  await page.getByTestId("settings-nav-memory").click();
  await expect(page.getByTestId("settings-memory")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByTestId("settings-nav")).toBeVisible();

  // Every section fits 390px with zero horizontal overflow
  for (const id of ["engines", "connections", "devices", "voice", "check-ins", "memory", "appearance", "advanced"] as const) {
    await page.getByTestId(`settings-nav-${id}`).click();
    await expect(page.getByTestId(`settings-${id}`)).toBeVisible();
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow, `${id} horizontal overflow at 390px`).toBe(0);
    await page.getByTestId("settings-section-back").click();
  }
});

test("Every Settings section meets WCAG AA contrast in both light and dark themes", async ({
  openFixture,
  page,
}) => {
  await mockSettingsApi(page);
  const sections = ["engines", "connections", "devices", "voice", "check-ins", "memory", "appearance", "advanced"] as const;

  for (const theme of ["light", "dark"] as const) {
    await page.addInitScript((t) => {
      localStorage.setItem("taskmaster.next.theme", t);
    }, theme);
    await openFixture("/settings/engines");
    for (const id of sections) {
      await page.getByTestId(`settings-nav-${id}`).click();
      await expect(page.getByTestId(`settings-${id}`)).toBeVisible();
      expect(await lowContrast(page), `settings/${id} (${theme})`).toEqual([]);
    }
  }
});

if (process.env.TM_SETTINGS_SHOTS === "1") {
  test("capture screenshots of every Settings section at 1440x900 and 390x844 in light and dark themes", async ({
    openFixture,
    page,
  }) => {
    test.setTimeout(120_000);
    const outDir = "/tmp/tm-settings-shots";
    mkdirSync(outDir, { recursive: true });
    await mockSettingsApi(page);

    const sections = [
      "engines",
      "connections",
      "devices",
      "voice",
      "check-ins",
      "memory",
      "appearance",
      "advanced",
    ] as const;

    for (const theme of ["light", "dark"] as const) {
      await page.addInitScript((t) => {
        localStorage.setItem("taskmaster.next.theme", t);
      }, theme);

      // Desktop 1440x900
      await page.setViewportSize({ width: 1440, height: 900 });
      await openFixture("/settings/engines");
      await page.evaluate(() => document.fonts.ready);

      for (const id of sections) {
        await page.getByTestId(`settings-nav-${id}`).click();
        await expect(page.getByTestId(`settings-${id}`)).toBeVisible();
        if (id === "devices") {
          await page.getByTestId("pair-create-btn").click();
          await expect(page.getByTestId("pair-offer")).toBeVisible();
        }
        await page.waitForTimeout(100);
        await page.screenshot({ path: `${outDir}/desktop-${theme}-${id}.png` });
      }

      // Phone 390x844
      await page.setViewportSize({ width: 390, height: 844 });
      await openFixture("/settings");
      await page.evaluate(() => document.fonts.ready);
      await expect(page.getByTestId("settings-nav")).toBeVisible();
      await page.waitForTimeout(100);
      await page.screenshot({ path: `${outDir}/phone-${theme}-list.png` });

      for (const id of sections) {
        await page.getByTestId(`settings-nav-${id}`).click();
        await expect(page.getByTestId(`settings-${id}`)).toBeVisible();
        if (id === "devices") {
          await page.getByTestId("pair-create-btn").click();
          await expect(page.getByTestId("pair-offer")).toBeVisible();
        }
        await page.waitForTimeout(100);
        await page.screenshot({ path: `${outDir}/phone-${theme}-${id}.png` });
        await page.getByTestId("settings-section-back").click();
        await expect(page.getByTestId("settings-nav")).toBeVisible();
      }
    }
  });
}

test("Engines: quick replies on this computer turn on with a model and stay on", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  await page.route("**/api/native-providers*", (route) =>
    route.fulfill({
      json: {
        providers: [
          {
            id: "ollama",
            local_models: [
              { id: "qwen3.5:4b", name: "qwen3.5:4b", default: true },
              { id: "llama3.2:3b", name: "llama3.2:3b", default: false },
            ],
          },
        ],
      },
    }),
  );
  await openFixture("/settings/engines");
  const toggle = page.getByTestId("quick-replies-switch");
  await expect(toggle).not.toBeChecked();
  const [saved] = await Promise.all([
    page.waitForRequest((r) => r.url().endsWith("/api/computer/settings") && r.method() === "POST"),
    toggle.click(),
  ]);
  // The bot's own engine stays behind it, so work never lands on the small model alone.
  expect(saved.postDataJSON()).toMatchObject({ fast_chat_enabled: true, fast_chat_fallback: true });
  // A save reads the settings first, so the reload has to wait for its answer.
  await Promise.all([
    page.waitForResponse((r) => r.url().endsWith("/api/computer/settings") && (r.request().postData() ?? "").includes("llama3.2:3b")),
    choose(page.locator("#quick-replies-model"), "llama3.2:3b"),
  ]);
  await page.reload();
  await expect(toggle).toBeChecked();
  await expect(page.locator("#quick-replies-model")).toHaveAttribute("data-value", "llama3.2:3b");
});

test("Check-ins: the switch, time, quiet hours and daily limit are saved and stay", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  const saves: Record<string, unknown>[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/computer/settings") && r.method() === "POST") saves.push(r.postDataJSON() as Record<string, unknown>);
  });
  await openFixture("/settings/check-ins");
  const toggle = page.getByTestId("checkins-switch");
  await expect(toggle).not.toBeChecked();
  await expect(page.getByLabel("Catch-up time")).toHaveCount(0);

  await toggle.focus();
  await page.keyboard.press("Space");
  await expect(toggle).toBeChecked();
  await page.getByLabel("Catch-up time").fill("07:45");
  await page.keyboard.press("Enter");
  await page.getByLabel("Quiet from").fill("21:30");
  await page.getByLabel("Quiet until").fill("06:15");
  await page.getByLabel("Quiet until").blur();
  await choose(page.getByLabel("Most messages a day"), "5");
  await expect.poll(() => saves.at(-1)).toMatchObject({
    checkins_enabled: true, checkin_time: "07:45", checkin_quiet: "21:30-06:15", checkin_daily_limit: 5,
    // Everything else goes back as it came.
    voice_endpoint_ms: 800, strict_verification: true,
  });

  await page.reload();
  await expect(toggle).toBeChecked();
  await expect(page.getByLabel("Catch-up time")).toHaveValue("07:45");
  await expect(page.getByLabel("Quiet from")).toHaveValue("21:30");
  await expect(page.getByLabel("Quiet until")).toHaveValue("06:15");
  await expect(page.getByLabel("Most messages a day")).toHaveAttribute("data-value", "5");
});

test("Check-ins: an impossible quiet time is not saved, and a failed save goes back", async ({ openFixture, page }) => {
  const state = await mockSettingsApi(page, { computerSettings: { checkins_enabled: true, checkin_quiet: "nonsense" } });
  await openFixture("/settings/check-ins");
  await expect(page.getByLabel("Quiet from")).toHaveValue("22:00");
  await page.getByLabel("Quiet until").fill("22:00");
  await page.getByLabel("Quiet until").blur();
  await expect(page.getByTestId("section-error")).toContainText("different start and end");
  expect(state.calls).not.toContain("POST /api/computer/settings");

  await page.route("**/api/computer/settings", (route) =>
    route.request().method() === "POST" ? route.fulfill({ status: 500, json: { error: "disk" } }) : route.fallback(),
  );
  await page.getByTestId("checkins-switch").click();
  await expect(page.getByTestId("section-error")).toContainText("Couldn’t save that");
  await expect(page.getByTestId("checkins-switch")).toBeChecked();
});

test("Check-ins: a daemon without them says so, and a failed load can be retried", async ({ openFixture, page }) => {
  await mockSettingsApi(page, {
    computerSettings: { checkins_enabled: undefined, checkin_time: undefined, checkin_quiet: undefined, checkin_daily_limit: undefined },
  });
  await openFixture("/settings/check-ins");
  await expect(page.getByTestId("checkins-unavailable")).toBeVisible();
  await expect(page.getByTestId("checkins-switch")).toHaveCount(0);

  await page.route("**/api/computer/settings", (route) => route.fulfill({ status: 500, json: { error: "down" } }));
  await page.reload();
  await expect(page.getByTestId("section-error")).toBeVisible();
  await page.unroute("**/api/computer/settings");
  await page.route("**/api/computer/settings", (route) => route.fulfill({ json: { settings: defaultComputerSettings() } }));
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByTestId("checkins-switch")).toBeVisible();
});

test("Engines: renders progressively while /api/setup is slow, and supports local models + bot picker", async ({
  openFixture,
  page,
}) => {
  const botPatches: Record<string, unknown>[] = [];
  await mockSettingsApi(page, {
    providers: [
      {
        id: "claude",
        name: "Claude Code",
        installed: true,
        install: "curl -fsSL https://claude.ai/install.sh | bash",
        login: "claude auth login",
        models: [{ id: "claude-sonnet-4-6", name: "Claude Sonnet 4.6", default: true }],
        error: null,
      },
      {
        id: "ollama",
        name: "Ollama (Local)",
        installed: true,
        install: "ollama serve",
        login: "",
        models: [
          {
            id: "qwen3.5:4b",
            name: "qwen3.5:4b",
            default: true,
            capabilities: ["completion", "vision", "tools"],
          },
          {
            id: "deepseek-coder:6.7b",
            name: "deepseek-coder:6.7b",
            default: false,
            capabilities: ["completion"],
          },
        ],
        error: null,
      },
      {
        id: "vllm",
        name: "vLLM (Local)",
        installed: false,
        install: "vllm serve <model> --port 8000",
        login: "",
        models: [],
        error: null,
      },
    ],
  });

  // Delay /api/setup by 1.5s to prove EnginesSection renders immediately from /api/providers.
  let releaseSetup!: () => void;
  const setupGate = new Promise<void>((resolve) => {
    releaseSetup = resolve;
  });
  await page.route("**/api/setup", async (route) => {
    await setupGate;
    await route.fulfill({
      json: {
        providers: [
          {
            id: "claude",
            name: "Claude Code",
            installed: true,
            path: "/usr/local/bin/claude",
            version: "2.0.0",
            signed_in: true,
            account: "alex@example.com",
            latest: "2.0.0",
            update_available: false,
            missing_runtimes: [],
            notes: [],
          },
          {
            id: "ollama",
            name: "Ollama (Local)",
            installed: true,
            path: null,
            version: "0.40.26",
            signed_in: true,
            account: "Local (http://127.0.0.1:11434)",
            latest: null,
            update_available: null,
            missing_runtimes: [],
            notes: [],
          },
          {
            id: "vllm",
            name: "vLLM (Local)",
            installed: false,
            path: null,
            version: null,
            signed_in: null,
            account: null,
            latest: null,
            update_available: null,
            missing_runtimes: [],
            notes: [],
          },
        ],
        runtimes: [],
        jobs: [],
      },
    });
  });

  await page.route("**/api/bots/*", async (route) => {
    if (route.request().method() === "POST") {
      botPatches.push(route.request().postDataJSON() as Record<string, unknown>);
    }
    await route.fallback();
  });

  await openFixture("/settings/engines");

  // Page renders immediately while /api/setup is still pending!
  await expect(page.getByTestId("settings-engines")).toBeVisible();
  await expect(page.getByTestId("engine-row-ollama")).toBeVisible();
  await expect(page.getByTestId("engine-missing-vllm")).toContainText("vllm serve");

  // Release /api/setup and verify status fills in cleanly.
  releaseSetup();
  await expect(page.getByTestId("engine-row-ollama")).toContainText("Local (http://127.0.0.1:11434)");

  // Bots group: pick Ollama, select chat-only model, verify note, and pick a backup engine.
  await expect(page.getByTestId("engines-bots")).toBeVisible();
  await expect(page.getByTestId("bot-engine-select-scout-bot")).toHaveCount(0);
  await page.getByTestId("bot-engine-toggle-scout-bot").click();
  await choose(page.getByTestId("bot-engine-select-scout-bot"), "ollama");
  await expect.poll(() => botPatches.some((p) => p.harness === "ollama" && p.model === "")).toBe(true);

  await choose(page.getByTestId("bot-model-select-scout-bot"), "deepseek-coder:6.7b");
  await expect(page.getByTestId("bot-model-chat-only-scout-bot")).toContainText(
    "Chat only, cannot use the computer",
  );

  await choose(page.getByTestId("bot-backup-select-scout-bot"), "claude");
  await expect.poll(() => botPatches.some((p) => p.backup_harness === "claude")).toBe(true);
});

test("Bot menu reaches Settings -> Engines for that bot", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  await openFixture("/");
  await page.getByTestId("room-menu-btn").click();
  await page.getByTestId("bot-menu-engine").click();
  await expect(page.getByTestId("settings-engines")).toBeVisible();
  await expect(page.getByTestId("bot-engine-row-taskmaster-pa")).toBeVisible();
  await expect(page.getByTestId("bot-engine-select-taskmaster-pa")).toBeVisible();
});

test("Engines opens when the service leaves lists out of its replies", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  await page.route("**/api/setup*", (route) => route.fulfill({ json: {} }));
  await page.route("**/api/providers/usage*", (route) => route.fulfill({ json: {} }));
  await openFixture("/settings/engines");
  await expect(page.getByTestId("engine-row-claude")).toBeVisible();
});

test("A settings page that breaks leaves the rest of Settings usable", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  await page.route("**/api/memories*", (route) => route.fulfill({ json: { memories: [{ id: 1, content: null }, null] } }));
  await openFixture("/settings/memory");
  await expect(page.getByTestId("section-error")).toContainText("Memory");
  await page.getByTestId("settings-nav-engines").click();
  await expect(page.getByTestId("settings-engines")).toBeVisible();
});

test("Changing quick replies keeps an engine picked on the same page", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  let stored: Record<string, unknown> = { default_harness: "claude", default_model: "", fast_chat_enabled: false };
  await page.route("**/api/computer/settings", (route) => {
    if (route.request().method() !== "GET") stored = route.request().postDataJSON() as Record<string, unknown>;
    return route.fulfill({ json: { settings: stored } });
  });
  // No sign-in status, so Codex offers its models.
  await page.route("**/api/setup*", (route) => route.fulfill({ json: {} }));
  // The switch stays off on a machine with no local model, such as the one that runs CI.
  await page.route("**/api/native-providers*", (route) =>
    route.fulfill({ json: { providers: [{ id: "ollama", local_models: [{ id: "qwen3.5:4b", name: "qwen3.5:4b", default: true }] }] } }),
  );
  await openFixture("/settings/engines");
  await page.getByTestId("engine-action-codex").click();
  await page.getByTestId("engine-model-form-codex").getByRole("button", { name: "Save" }).click();
  await expect.poll(() => stored.default_harness).toBe("codex");
  await page.getByTestId("quick-replies-switch").click();
  await expect.poll(() => stored.fast_chat_enabled).toBe(true);
  expect(stored.default_harness).toBe("codex");
});

test("A bot's menu opens that bot's own browser for signing in", async ({ openFixture, page }) => {
  await mockSettingsApi(page);
  let body: unknown = null;
  await page.route("**/api/computer/virtual/login", (route) => {
    body = route.request().postDataJSON();
    return route.fulfill({ json: { ok: true, message: "" } });
  });
  await openFixture("/bot/scout-bot");
  await page.getByTestId("room-menu-btn").click();
  await page.getByTestId("bot-menu-signin").click();
  await page.getByTestId("bot-signin-open").click();
  await expect.poll(() => body).toEqual({ bot_id: "scout-bot" });
});

if (process.env.CHECK_SHOTS) {
  test("pictures of Check-ins", async ({ openFixture, page }) => {
    await mockSettingsApi(page, { computerSettings: { checkins_enabled: true } });
    await openFixture("/settings/check-ins");
    await expect(page.getByTestId("checkins-switch")).toBeChecked();
    for (const [size, width, height] of [["desktop", 1360, 860], ["phone", 390, 844]] as const) {
      await page.setViewportSize({ width, height });
      for (const colorScheme of ["light", "dark"] as const) {
        await page.emulateMedia({ colorScheme });
        await page.waitForTimeout(350);
        await page.screenshot({ path: `${process.env.CHECK_SHOTS}/check-ins-${size}-${colorScheme}.png` });
      }
    }
  });
}
