import type {
  ModelChoice,
  Provider,
  ProviderStatus,
  ProviderUsageEntry,
  SetupJob,
} from "../../api";

export const ENGINE_ORDER = [
  "claude",
  "grok",
  "agy",
  "codex",
  "opencode",
  "openrouter",
  "ollama",
  "lmstudio",
  "vllm",
] as const;

export const LOCAL_ENGINE_IDS = new Set(["ollama", "lmstudio", "vllm"]);

export const ONE_CLICK_ENGINE_IDS = new Set([
  "claude",
  "codex",
  "grok",
  "agy",
  "opencode",
  "ollama",
]);

export function isLocalEngine(id: string): boolean {
  return LOCAL_ENGINE_IDS.has(id);
}

export function canOneClickInstall(entry: Pick<EngineEntry, "id" | "status">): boolean {
  return entry.status?.can_install ?? ONE_CLICK_ENGINE_IDS.has(entry.id);
}

/**
 * True only when the server explicitly reported capabilities for this model and omitted "tools".
 * Never guesses when `capabilities` is absent or empty.
 */
export function isChatOnlyModel(model: Pick<ModelChoice, "capabilities"> | undefined | null): boolean {
  if (!model || !Array.isArray(model.capabilities) || model.capabilities.length === 0) {
    return false;
  }
  return !model.capabilities.some((c) => c.toLowerCase() === "tools");
}

/**
 * When a bot switches to `nextEngineId`, clear any saved model that does not belong to that engine.
 */
export function nextModelForEngineChange(
  currentModel: string,
  prevEngineId: string,
  nextEngineId: string,
  catalogById: Map<string, Provider>,
): string {
  const trimmed = currentModel.trim();
  if (!trimmed) return "";
  if (prevEngineId !== nextEngineId) {
    const nextModels = catalogById.get(nextEngineId)?.models ?? [];
    if (nextEngineId === "" || !nextModels.some((m) => m.id === trimmed)) {
      return "";
    }
  }
  return trimmed;
}

export interface EngineEntry {
  id: string;
  name: string;
  installed: boolean;
  local: boolean;
  canInstall: boolean;
  status?: ProviderStatus;
  catalog?: Provider;
  usage?: ProviderUsageEntry;
  activeJob?: SetupJob;
}

export function partitionEngines(
  statuses: ProviderStatus[],
  catalog: Provider[],
  usageList: ProviderUsageEntry[],
  jobs: SetupJob[],
  fallbackName: (id: string) => string,
): { installed: EngineEntry[]; notInstalled: EngineEntry[] } {
  const statusById = new Map(statuses.map((s) => [s.id, s]));
  const catalogById = new Map(catalog.map((p) => [p.id, p]));
  const usageById = new Map(usageList.map((u) => [u.provider, u]));
  const jobById = new Map(
    jobs.filter((j) => j.kind === "provider").map((j) => [j.target, j]),
  );

  const allIds = new Set([...statusById.keys(), ...catalogById.keys()]);
  const orderList: readonly string[] = ENGINE_ORDER;
  const orderedIds = [
    ...orderList.filter((id) => allIds.has(id)),
    ...[...allIds].filter((id) => !orderList.includes(id)),
  ];

  const installed: EngineEntry[] = [];
  const notInstalled: EngineEntry[] = [];

  for (const id of orderedIds) {
    const status = statusById.get(id);
    const cat = catalogById.get(id);
    const isInstalled = status?.installed ?? cat?.installed ?? false;
    const entry: EngineEntry = {
      id,
      name: status?.name || cat?.name || fallbackName(id),
      installed: isInstalled,
      local: isLocalEngine(id),
      canInstall: canOneClickInstall({ id, status }),
      status,
      catalog: cat,
      usage: usageById.get(id),
      activeJob: jobById.get(id),
    };
    if (isInstalled) installed.push(entry);
    else notInstalled.push(entry);
  }
  return { installed, notInstalled };
}
