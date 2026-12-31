import type { AdminAsk } from "../ui/AdminCard";
import { call, server, token, type Provider } from "../../api";

export type Mode = "plan" | "ask" | "free" | "full";
export type ThreadState = "idle" | "working" | "asking" | "failed" | "stopped";
/** `by` is the thread whose agent said it; nobody when it was the person. */
export interface Said { text: string; files?: string[]; by?: string }
/** A question with choices. `free` lets one write something else, `secret` hides and forgets the answer. */
export interface Question { id: string; title: string; text: string; choices: { label: string; about: string }[]; several: boolean; free: boolean; secret: boolean }
export interface Answered { id: string; words: string[] }
/** What an engine can do beside answering messages. A screen offers only what is true here. */
export interface Offers { steer: boolean; questions: boolean; approvals: boolean; compact: boolean; fork: boolean }
export interface Limits { window_5h_pct?: number; reset_5h?: string; window_7d_pct?: number; reset_7d?: string }
export interface Command { name: string; about: string; hint: string; skill: boolean }
export interface EngineModel { id: string; name: string; about: string; efforts: string[]; default_effort: string | null; standard: boolean }
export interface Catalog { offers: Offers | null; commands: Command[]; models: EngineModel[] }
export interface Ask { questions?: Question[]; id: string; tool: string; command?: string | null; url?: string | null; paths?: string[]; /** What a tool of the person's own server gets. */ with?: unknown; at: string }

export interface CodeThread {
  id: string;
  title: string;
  project: string;
  cwd: string;
  branch?: string;
  base?: string;
  engine: string;
  model: string | null;
  effort: string | null;
  mode: Mode;
  state: ThreadState;
  turns: number;
  queue: Said[];
  pinned: boolean;
  done: boolean;
  unread: boolean;
  added: number;
  removed: number;
  tokens: number;
  pr?: string;
  /** How the pull request stood when it was last asked for. */
  pr_mark?: "open" | "going" | "ok" | "bad" | "merged" | "closed";
  /** Commands of the project that run in its terminals now. */
  runs?: number;
  made: string;
  changed: string;
  asks?: Ask[];
  /** Commands as administrator and secrets that wait for the person. */
  admin?: AdminAsk[];
  /** What the agent asked the person for and has not back yet. */
  waits?: string[];
  /** The thread that changes files in the same folder now. This one starts when it is done. */
  behind?: string;
  /** Files somebody else changed while the agent worked. */
  theirs?: string[];
  /** The thread whose agent asked for this one. */
  parent?: string;
  /** How full the engine's memory of the conversation is. */
  context?: { used: number; window: number | null };
  /** Turns the person took back, from the first to the last of each time. */
  cuts?: [number, number][];
  /** When it goes on by itself after a limit, in seconds since 1970. */
  later?: number;
  /** The first sentence of its last answer. */
  last?: string;
  /** Out of the way until then, in seconds since 1970. */
  sleeps?: number;
  /** While the engine is there. */
  offers?: Offers;
  limits?: Limits;
  /** Something that is not a message is going on. */
  doing?: string;
  /** Committing, pushing and opening a pull request, while it goes on and after it failed. */
  ship?: Shipping;
  /** Counts every change of the thread. */
  rev: number;
}

/** `theirs`: somebody else changed it while the agent worked, so it is not put back or committed. */
export interface Touched { path: string; added: number; removed: number; theirs?: boolean; status?: "added" | "changed" | "deleted" | "renamed"; was?: string; binary?: boolean }
export interface Place { path: string; names: [string, number][] }

/** One line of a thread's log. Which fields are there depends on `kind`. */
export interface Entry {
  n: number;
  at: string;
  turn: number;
  kind: "person" | "text" | "thought" | "tool" | "places" | "end" | "restored" | "helper" | "steps" | "asked" | "compacted" | "rewound" | "split" | "nothing" | "moved" | "shipped";
  /** The step whose subagent this comes from. */
  under?: string;
  /** Said while the agent worked. `sent` is false until it has it. */
  mid?: boolean;
  sent?: boolean;
  steps?: ({ text: string; state: "waiting" | "doing" | "done" })[];
  questions?: { title: string; text: string; said: string[] }[];
  until?: number;
  text?: string;
  engine?: string;
  model?: string | null;
  used?: string;
  mode?: Mode;
  /** Names of attached files for a person's message, changed files for the end of a turn. */
  files?: string[] | Touched[] | boolean;
  id?: string;
  /** Of a person's message that another agent wrote: its thread, and what that was called. */
  by?: string;
  from?: string;
  title?: string;
  branch?: string | null;
  name?: string;
  input?: Record<string, unknown> | unknown[] | string | null;
  /** Unset while it runs. */
  ok?: boolean;
  refused?: boolean;
  out?: string;
  diff?: string;
  /** There is more of `out` or `diff` than was sent. */
  more?: boolean;
  places?: Place[];
  secs?: number;
  tokens?: { input: number; output: number; cached: number };
  limit?: { engine: string; kind: "quota" | "rate_limit" | "auth" | "balance"; reset: string | null; after: number | null; when?: number | null; text: string };
  state?: ThreadState;
  commit?: string | null;
  url?: string | null;
  to?: number;
  undo?: boolean;
  kept?: string[];
}

export interface TreeItem { name: string; dir: boolean; ignored: boolean }
/** `text` is null when there is nothing to read, and `why` says it. `mark` is what a change is written over. */
export interface FileRead { text: string | null; why: string | null; mark: string; size: number }
export interface Project { path: string; name: string; git: boolean; branch: string | null }
export interface Overview { projects: Project[]; threads: CodeThread[] }
export interface Diffed { files: Touched[]; patch: string; cut: boolean; why: string | null; mark?: string }
/** Which changes to look at: one message, the thread, what is not committed, all a branch adds, or one commit. */
export type Scope = { of: "thread" | "loose" | "branch" } | { of: "turn"; turn: number } | { of: "commit"; rev: string };
export interface CommitLine { id: string; short: string; title: string; body: string; who: string; at: string; ours: boolean; pushed: boolean; added: number; removed: number }
export interface Branch { name: string; remote: boolean; at: string; title: string; open_in: string | null; /** The branch on the server that a local one follows. */ up?: string | null }
export interface Branches { now: string | null; main: string | null; items: Branch[] }
export type ShipStep = "commit" | "push" | "pull";
export interface Shipping { step: ShipStep; steps: ShipStep[]; state: "going" | "done" | "failed" | "stopped"; lines: string; error: string | null; url: string | null; commit: string | null; since: string }
export interface Ship { commit: boolean; push: boolean; pull: boolean; message: string; paths: string[]; title: string; body: string; draft: boolean }
export interface Check { name: string; state: "ok" | "bad" | "going" | "skipped"; url: string | null; secs: number | null; job: string | null }
export interface Remark { id: string; who: string; at: string; text: string; path: string | null; line: number | null; url: string; resolved: boolean; outdated: boolean; bot: boolean; thread: string | null }
/** A command of the project. One from a file of the repository runs only after the person saw it. */
export interface Action { id: string; name: string; command: string; kind: "finite" | "long_lived"; source: string; hash: string; trusted: boolean; run_on_worktree_create: boolean; preview_url?: string; auto_open_preview: boolean }
export interface Shell { id: string; started: string; alive: boolean; code: number | null; kind: "shell" | "finite" | "long_lived"; action_id: string | null; action_name: string | null; command: string | null; ready_url: string | null; auto_open_preview: boolean }
export interface Runs { actions: Action[]; terminals: Shell[] }
export type MergeHow = "squash" | "merge" | "rebase";
export interface Pull {
  url: string; number: number; title: string; body: string; state: "open" | "draft" | "merged" | "closed";
  base: string; head: string; sha: string; mergeable: "yes" | "conflicts" | "unknown"; review: "approved" | "changes" | "wanted" | null;
  /** Why it cannot be merged yet. */
  blocked: string | null; behind: boolean; methods: MergeHow[]; checks: Check[]; comments: Remark[]; watch: boolean;
}
export interface PullAnswer { pull: Pull | null; why: string | null }
export interface GitState {
  git: boolean;
  branch?: string | null;
  base?: string | null;
  changed?: string[];
  ahead?: number | null;
  behind?: number | null;
  unpushed?: number | null;
  remote?: string | null;
  pr?: string | null;
}
/** A pull request that is open on the server. */
export interface OpenPull { number: number; title: string; who: string; head: string; base: string; at: string; draft: boolean; checks: "ok" | "bad" | "going" | null }
export interface NewThread { project: string; text: string; files: string[]; engine: string; model: string | null; effort: string | null; mode: Mode; own_branch: boolean; from?: string | null; fetch?: boolean; /** Work on the branch of this open pull request. */ pull?: number }
type Change = Partial<Pick<CodeThread, "title" | "engine" | "model" | "effort" | "mode" | "pinned" | "done" | "unread">> & { sleeps?: number | null };

const enc = encodeURIComponent;
const at = (id: string, rest = "") => `/api/code/threads/${enc(id)}${rest}`;
// Git over the network, or a merge with hooks, takes its time.
const SLOW = 180_000;

export const code = {
  overview: () => call<Overview>("GET", "/api/code"),
  providers: () => call<{ providers: Provider[] }>("GET", "/api/providers", undefined, 30_000).then((r) => r.providers),
  addProject: (path: string) => call<{ path: string }>("POST", "/api/code/projects", { path }),
  dropProject: (path: string) => call<unknown>("DELETE", `/api/code/projects?path=${enc(path)}`),
  mention: (root: string, q: string) => call<{ places: Place[] }>("GET", `/api/code/find?root=${enc(root)}&q=${enc(q)}`).then((r) => r.places),
  about: (root: string, q: string) => call<{ places: Place[]; ms: number }>("GET", `/api/code/find?root=${enc(root)}&q=${enc(q)}&about=1`),
  search: (q: string) => call<{ found: { id: string; title: string; n: number; near: string }[] }>("GET", `/api/code/search?q=${enc(q)}`).then((r) => r.found),
  start: (thread: NewThread) => call<{ thread: CodeThread }>("POST", "/api/code/threads", thread, SLOW).then((r) => r.thread),
  change: (id: string, change: Change) => call<{ thread: CodeThread }>("PATCH", at(id), change).then((r) => r.thread),
  remove: (id: string, sure: boolean) => call<unknown>("DELETE", at(id, sure ? "?sure=1" : "")),
  older: (id: string, before: number) => call<{ from: number; entries: Entry[] }>("GET", at(id, `/log?before=${before}`)),
  entry: (id: string, n: number) => call<{ entry: Entry }>("GET", at(id, `/entries/${n}`)).then((r) => r.entry),
  say: (id: string, said: Said, now = false) => call<{ thread: CodeThread }>("POST", at(id, "/say"), { ...said, now }).then((r) => r.thread),
  stop: (id: string) => call<unknown>("POST", at(id, "/stop"), {}),
  answer: (id: string, ask: string, answer: { yes?: boolean; all?: boolean; always?: boolean; why?: string; said?: Answered[] }) => call<unknown>("POST", at(id, `/asks/${enc(ask)}`), answer),
  compact: (id: string) => call<unknown>("POST", at(id, "/compact"), {}, SLOW),
  rewind: (id: string, turn: number, files: boolean) => call<{ said: Said; kept: string[] }>("POST", at(id, "/rewind"), { turn, files }, SLOW).then((r) => r.said),
  unwind: (id: string) => call<unknown>("POST", at(id, "/rewind"), { undo: true }, SLOW),
  split: (id: string, turn: number) => call<{ thread: CodeThread }>("POST", at(id, "/split"), { turn }, SLOW).then((r) => r.thread),
  later: (id: string, on: boolean) => call<unknown>("POST", at(id, "/later"), { on }),
  engine: (engine: string, root: string) => call<Catalog>("GET", `/api/code/engine?engine=${enc(engine)}&root=${enc(root)}`, undefined, 60_000),
  unqueue: (id: string, i: number) => call<{ said: Said }>("DELETE", at(id, `/queue/${i}`)).then((r) => r.said),
  arrange: (id: string, i: number, to: number, was: string) => call<unknown>("POST", at(id, `/queue/${i}`), { to, was }),
  diff: (id: string, scope: Scope, how: { path?: string; space?: boolean; around?: number } = {}) => call<Diffed>("GET", at(id, `/diff?${new URLSearchParams({
    ...(scope.of === "turn" ? { turn: String(scope.turn) } : scope.of === "thread" ? {} : { of: scope.of }), ...(scope.of === "commit" ? { rev: scope.rev } : {}),
    ...(how.path ? { path: how.path } : {}), ...(how.space ? { space: "1" } : {}), ...(how.around ? { around: String(how.around) } : {}),
  })}`), undefined, SLOW),
  commits: (id: string, before?: string) => call<{ commits: CommitLine[]; more: boolean }>("GET", at(id, `/commits${before ? `?before=${enc(before)}` : ""}`)),
  branches: (id: string) => call<Branches>("GET", at(id, "/branches"), undefined, 60_000),
  pullsOf: (root: string) => call<{ items: OpenPull[]; why: string | null }>("GET", `/api/code/pulls?root=${enc(root)}`, undefined, 60_000),
  branchesOf: (root: string) => call<Branches>("GET", `/api/code/branches?root=${enc(root)}`, undefined, 60_000),
  branch: (id: string, name: string, create: boolean, from: string | null = null) => call<{ branch: string }>("POST", at(id, "/branch"), { name, create, from }, SLOW),
  ownBranch: (id: string) => call<{ thread: CodeThread }>("POST", at(id, "/own-branch"), { name: null }, SLOW).then((r) => r.thread),
  ship: (id: string, what: Ship) => call<unknown>("POST", at(id, "/ship"), what),
  look: (id: string, url: string) => call<{ url: string; origin: string }>("POST", at(id, "/look"), { url }),
  unship: (id: string) => call<unknown>("DELETE", at(id, "/ship")),
  words: (id: string, what: "commit" | "pull", paths: string[]) => call<{ title: string; body: string; plain?: boolean }>("POST", at(id, "/words"), { for: what, paths }, SLOW),
  runs: (id: string) => call<Runs>("GET", at(id, "/actions")),
  keepAction: (id: string, own: { id?: string; name: string; command: string; long: boolean; setup: boolean }) => call<{ id: string }>("POST", at(id, "/actions"), own),
  dropAction: (id: string, action: string) => call<unknown>("DELETE", at(id, `/actions/${enc(action)}`)),
  runAction: (id: string, action: string, hash: string) => call<{ terminal: Shell }>("POST", at(id, `/actions/${enc(action)}`), { hash }, 60_000).then((r) => r.terminal),
  pull: (id: string) => call<PullAnswer>("GET", at(id, "/pull"), undefined, 60_000),
  pullLog: (id: string, job: string) => call<{ text: string; cut: boolean }>("GET", at(id, `/pull/log?job=${enc(job)}`), undefined, SLOW),
  pullMerge: (id: string, how: MergeHow, sha: string, when_ready: boolean) => call<PullAnswer>("POST", at(id, "/pull/merge"), { how, sha, when_ready }, SLOW),
  pullReady: (id: string) => call<PullAnswer>("POST", at(id, "/pull/ready"), {}, SLOW),
  pullReply: (id: string, thread: string, text: string, resolve: boolean) => call<PullAnswer>("POST", at(id, "/pull/reply"), { thread, text, resolve }, SLOW),
  pullWatch: (id: string, on: boolean) => call<unknown>("POST", at(id, "/pull/watch"), { on }),
  restore: (id: string, turn: number, undo: boolean) => call<{ kept: string[] }>("POST", at(id, "/restore"), { turn, undo }, SLOW).then((r) => r.kept),
  tree: (id: string, path: string) => call<{ items: TreeItem[]; cut: boolean }>("GET", at(id, `/tree?path=${enc(path)}`)),
  file: (id: string, path: string) => call<FileRead>("GET", at(id, `/file?path=${enc(path)}`)),
  saveFile: (id: string, path: string, text: string, was: string) => call<{ mark: string }>("POST", at(id, "/file"), { path, text, was }).then((r) => r.mark),
  git: (id: string) => call<GitState>("GET", at(id, "/git")),
  merge: (id: string) => call<unknown>("POST", at(id, "/merge"), {}, SLOW),
  update: (id: string) => call<{ clean: boolean }>("POST", at(id, "/update"), {}, SLOW).then((r) => r.clean),
  attach: (name: string, data: string) => call<{ path: string }>("POST", "/api/code/attach", { name, data }, SLOW).then((r) => r.path),
};

/** The list alone, or a thread and the list on one connection. A browser allows only a few of them. */
export function streamUrl(id: string | null): string {
  const params = new URLSearchParams();
  const bearer = token();
  if (bearer) params.set("token", bearer);
  if (id) params.set("list", "1");
  return `${server()}${id ? at(id, "/stream") : "/api/code/events"}?${params}`;
}

const TAKES_EFFORT = new Set(["claude", "codex", "grok", "openrouter"]);
export const takesEffort = (engine: string) => TAKES_EFFORT.has(engine);
