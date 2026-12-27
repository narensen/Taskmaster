import test from "node:test";
import assert from "node:assert/strict";
import {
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
