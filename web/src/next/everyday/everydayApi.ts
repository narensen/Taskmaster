import { call, type Bot, type ComputerSession } from "../../api";

export interface FileCount { total: number; undoable: number; undone: number }
export interface Job {
  id: string; kind: "job" | "own"; bot_id?: string; bot_name?: string; title: string; status: string; origin: string;
  at: number; finished_at?: number | null; error?: string | null; steps: number; files: FileCount;
  checked: { state: "confirmed" | "missing" | "unknown"; text: string }[];
}
export interface FileChange { id: string; what: "made" | "changed" | "moved" | "unpacked"; path: string; from?: string | null; stuck?: string | null; undone: boolean; at: number }
export interface JobDetail { id: string; files: FileChange[]; commands: string[]; reply?: string | null }
export interface SortGroup { name: string; count: number; bytes: number; samples: string[] }
export interface First { fresh: boolean; plan: { folder: string; count: number; groups: SortGroup[] } | null }
export interface LocalModel { running: boolean; models: string[]; suggested: string; fetching: { model: string; done: number; total: number; state: "" | "fetching" | "ready" | "failed"; error: string } }
export interface Watching { id: string; bot_id: string; started: number; count: number; done: boolean; last: string[]; apps: boolean; browser: boolean }
export interface Recipe { id: string; bot_id: string; name: string; steps: string[]; inputs: { name: string; example: string }[]; made_at: number; runs: number; last_run_at?: number | null }
export interface SharedBot { name: string; tagline: string; instructions: string; greeting: string; shape: string; color: string; starters: string[]; can: string[]; shown: { name: string; steps: string[]; inputs: string[] }[] }

const enc = encodeURIComponent;

export const everyday = {
  jobs: (before?: number, bot?: string) => call<{ jobs: Job[]; more: boolean }>("GET", `/api/computer/activity?${before ? `before=${before}&` : ""}${bot ? `bot=${enc(bot)}` : ""}`),
  job: (id: string) => call<JobDetail>("GET", `/api/computer/activity/${enc(id)}`),
  undo: (id: string, change?: string) => call<{ back: number; left: string[]; files: FileCount }>("POST", `/api/computer/activity/${enc(id)}/undo`, change ? { change } : {}, 120_000),
  first: () => call<First>("GET", "/api/computer/first"),
  sort: (folder: string, groups: string[]) => call<{ id: string; moved: number }>("POST", "/api/computer/first/sort", { folder, groups }, 120_000),
  localModel: () => call<LocalModel>("GET", "/api/setup/local-model"),
  fetchLocalModel: () => call<unknown>("POST", "/api/setup/local-model", {}),
  watching: () => call<{ watching: Watching | null }>("GET", "/api/computer/demo"),
  show: (botId: string) => call<{ watching: Watching }>("POST", "/api/computer/demo/start", { bot_id: botId }),
  note: (text: string) => call<{ ok: boolean }>("POST", "/api/computer/demo/note", { text }),
  cancelShow: () => call<unknown>("POST", "/api/computer/demo/cancel", {}),
  // The bot's own engine writes it down, which takes a moment.
  finishShow: () => call<{ recipe: Recipe; seen: string[]; by_model: boolean }>("POST", "/api/computer/demo/finish", {}, 100_000),
  recipes: (botId: string) => call<{ recipes: Recipe[] }>("GET", `/api/computer/recipes?bot=${enc(botId)}`),
  saveRecipe: (recipe: Partial<Recipe>) => call<{ recipe: Recipe }>("POST", "/api/computer/recipes", recipe),
  removeRecipe: (id: string) => call<unknown>("DELETE", `/api/computer/recipes/${enc(id)}`),
  runRecipe: (id: string, inputs: Record<string, string>) => call<ComputerSession>("POST", `/api/computer/recipes/${enc(id)}/run`, { inputs }),
  shareBot: (id: string, bare: boolean) => call<{ link: string; bot: SharedBot; personal: string[] }>("GET", `/api/bots/${enc(id)}/share?bare=${bare}`),
  lookAtBot: (link: string) => call<{ bot: SharedBot }>("POST", "/api/bots/import", { link }),
  addBot: (link: string) => call<{ bot: Bot }>("POST", "/api/bots/import", { link, add: true }),
};

export const problem = (e: unknown, otherwise: string) => (e instanceof Error && e.message ? e.message : otherwise);
