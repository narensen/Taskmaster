import test from "node:test";
import assert from "node:assert/strict";
import {
  canOneClickInstall,
  isChatOnlyModel,
  isLocalEngine,
  nextModelForEngineChange,
  partitionEngines,
} from "./enginesLogic.ts";

test("isChatOnlyModel only flags models with explicit capabilities lacking tools", () => {
  assert.equal(isChatOnlyModel({ capabilities: ["completion"] }), true);
  assert.equal(isChatOnlyModel({ capabilities: ["completion", "tools"] }), false);
  assert.equal(isChatOnlyModel({ capabilities: ["completion", "vision", "tools"] }), false);
  assert.equal(isChatOnlyModel({ capabilities: undefined }), false);
  assert.equal(isChatOnlyModel({ capabilities: [] }), false);
  assert.equal(isChatOnlyModel(null), false);
});

test("nextModelForEngineChange clears a model that belongs to another engine", () => {
  const catalog = new Map([
    [
      "claude",
      {
        id: "claude",
        name: "Claude Code",
        installed: true,
        install: "",
        login: "",
        models: [{ id: "claude-sonnet-4-6", name: "Sonnet", default: true }],
        error: null,
      },
    ],
    [
      "ollama",
      {
        id: "ollama",
        name: "Ollama (Local)",
        installed: true,
        install: "ollama serve",
        login: "",
        models: [{ id: "qwen3.5:4b", name: "qwen3.5:4b", default: true }],
        error: null,
      },
    ],
  ]);

  assert.equal(nextModelForEngineChange("claude-sonnet-4-6", "claude", "ollama", catalog), "");
  assert.equal(nextModelForEngineChange("qwen3.5:4b", "ollama", "", catalog), "");
  assert.equal(nextModelForEngineChange("qwen3.5:4b", "ollama", "ollama", catalog), "qwen3.5:4b");
});

test("partitionEngines puts reachable local servers in installed and unreachable ones in notInstalled", () => {
  const { installed, notInstalled } = partitionEngines(
    [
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
    [
      {
        id: "ollama",
        name: "Ollama (Local)",
        installed: true,
        install: "ollama serve",
        login: "",
        models: [{ id: "qwen3.5:4b", name: "qwen3.5:4b", default: true, capabilities: ["completion", "tools", "vision"] }],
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
    [],
    [],
    (id) => id,
  );

  assert.deepEqual(installed.map((e) => e.id), ["ollama"]);
  assert.equal(isLocalEngine(installed[0].id), true);
  assert.deepEqual(notInstalled.map((e) => e.id), ["vllm"]);
  assert.equal(notInstalled[0].catalog?.install, "vllm serve <model> --port 8000");
});

test("canOneClickInstall checks supported engines and respects explicit status.can_install", () => {
  for (const id of ["claude", "codex", "grok", "agy", "opencode", "ollama"]) {
    assert.equal(canOneClickInstall({ id }), true, `expected ${id} to support one-click install`);
  }
  for (const id of ["openrouter", "lmstudio", "vllm"]) {
    assert.equal(canOneClickInstall({ id }), false, `expected ${id} not to support one-click install`);
  }
  assert.equal(
    canOneClickInstall({
      id: "vllm",
      status: {
        id: "vllm",
        name: "vLLM",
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
    }),
    true,
  );
  assert.equal(
    canOneClickInstall({
      id: "claude",
      status: {
        id: "claude",
        name: "Claude Code",
        installed: false,
        path: null,
        version: null,
        signed_in: null,
        account: null,
        latest: null,
        update_available: null,
        can_install: false,
        missing_runtimes: [],
        notes: [],
      },
    }),
    false,
  );
});

test("partitionEngines attaches canInstall and activeJob on missing engines", () => {
  const runningJob = {
    id: "job-grok-1",
    kind: "provider",
    target: "grok",
    action: "install",
    state: "running",
    steps: [{ label: "Download Grok Build", command: "curl ...", state: "running" }],
    output: "Downloading...",
    prompt: { url: null, code: null },
    accepts_input: false,
    exit_code: null,
    error: null,
    started: "2026-12-30T00:00:00Z",
    finished: null,
  };

  const { installed, notInstalled } = partitionEngines(
    [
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
      {
        id: "lmstudio",
        name: "LM Studio",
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
    [],
    [],
    [runningJob],
    (id) => id,
  );

  assert.equal(installed.length, 0);
  const grok = notInstalled.find((e) => e.id === "grok");
  const lmstudio = notInstalled.find((e) => e.id === "lmstudio");
  assert.equal(grok?.canInstall, true);
  assert.equal(grok?.activeJob?.id, "job-grok-1");
  assert.equal(lmstudio?.canInstall, false);
  assert.equal(lmstudio?.activeJob, undefined);
});
