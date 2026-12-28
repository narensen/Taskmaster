import type { BotSummary, ComputerSessionSummary, MachineProfile, MobileRoutineSummary } from "../types";
import type { TaskmasterClient } from "./client";

/**
 * A computer that is not there: sample bots and chats kept in the app, for a look around before pairing.
 * It never opens a connection. Everything it answers says that it is a sample.
 */
export const DEMO: MachineProfile = { id: "demo", name: "Sample computer", role: "laptop", tier: "direct", online: true, demo: true };

const NOT_HERE = "This is a sample. Pair your computer to use it for real.";
const now = () => Date.now() / 1000;

const bots: BotSummary[] = [
  { id: "taskmaster-pa", name: "Taskmaster", tagline: "Your main assistant" },
  { id: "scout-bot", name: "Scout", tagline: "Finds things out", avatar: "scout-bot" },
  { id: "coder-bot", name: "Coder", tagline: "Builds and fixes code", avatar: "coder-bot" },
  { id: "studio-bot", name: "Studio", tagline: "Pictures and layouts", avatar: "studio-bot" },
  { id: "routine-bot", name: "Routine", tagline: "Does things on time", avatar: "routine-bot" },
];

interface Live { task: string; from: number; bot: string; stopped?: number }

function past(id: string, bot: string, ago: number, task: string, final_reply: string, steps: string[] = [], extra: Partial<ComputerSessionSummary> = {}): ComputerSessionSummary {
  const at = now() - ago;
  return {
    id, bot_id: bot, bot_name: bots.find((b) => b.id === bot)?.name, task, title: task, status: "done", created_at: at, finished_at: at + 90, origin: "user",
    step_count: steps.length, final_reply,
    job: { asides: [], steers: [], milestones: steps.map((text, seq) => ({ seq, ts: at + seq * 20, text, kind: "step" })) },
    ...extra,
  };
}

const steps = ["Read what you asked for", "Looked at the sample files", "Wrote the answer down"];
const STEP_S = 2.2;

export function demoClient(machine: MachineProfile): TaskmasterClient {
  const sessions: ComputerSessionSummary[] = [
    past("demo-ask", "coder-bot", 240, "Tidy up the garden shop page", "", ["Opened the project", "Fixed the menu on small screens"], {
      status: "needs_human", final_reply: undefined, finished_at: null,
      handoff: { id: "demo-handoff", category: "decision", reason: "Which green should the buttons have?", instructions: "Both read well on the page. Pick the one you like.", options: ["Fern", "Sage"] },
    }),
    past("demo-trains", "scout-bot", 1500, "Compare the ways to travel from Lisbon to Porto",
      "**The fast train is the easiest.** It takes about three hours, from centre to centre.\n\n| Way | Time | Good for |\n|---|---|---|\n| Fast train | about 3 h | Comfort |\n| Bus | about 3½ h | Price |\n| Car | about 3 h | Stops on the way |\n\nBook the train a few weeks ahead for the lower fares.",
      ["Looked up trains", "Looked up buses", "Compared both"]),
    past("demo-plan", "taskmaster-pa", 5400, "Plan my week around three focus blocks",
      "Your week has room for all three:\n\n1. **Tuesday, 9 to 11**: writing\n2. **Wednesday, 14 to 16**: the shop page with Coder\n3. **Friday, 9 to 11**: review\n\nI kept Monday free, as you asked."),
    past("demo-poster", "studio-bot", 90000, "Three ideas for a spring market poster",
      "1. **Paper flowers** in coral and mint, with the date in the middle.\n2. **A market stall from above**, every fruit in its own square.\n3. **One big sunflower** that turns into a map."),
    past("demo-digest", "routine-bot", 32000, "Morning digest", "Three things for today:\n\n- The market opens at 10.\n- Two parcels arrive before noon.\n- Rain from 16:00, so take the early walk.", [], { origin: "routine" }),
  ];
  const routines: MobileRoutineSummary[] = [
    { id: "demo-r1", name: "Morning digest", kind: "cron", schedule: "0 8 * * *", bot_id: "routine-bot", enabled: true, run_count: 12, last_status: "done" },
    { id: "demo-r2", name: "Check the shop page", kind: "cron", schedule: "0 18 * * 5", bot_id: "coder-bot", enabled: false, run_count: 3, last_status: "done" },
  ];
  const live = new Map<string, Live>();
  let made = 0;

  /** Where a started turn is by now. It works for a few seconds and then answers. */
  function whole(id: string): ComputerSessionSummary {
    const s = sessions.find((x) => x.id === id);
    if (!s) throw new Error("This chat is not in the sample.");
    const run = live.get(id);
    if (!run) return s;
    const at = (run.stopped ?? now()) - run.from;
    const milestones = steps.slice(0, Math.floor(at / STEP_S)).map((text, seq) => ({ seq, ts: run.from + (seq + 1) * STEP_S, text, kind: "step" }));
    const over = at >= STEP_S * (steps.length + 0.5);
    const name = bots.find((b) => b.id === run.bot)?.name ?? "The bot";
    return {
      ...s,
      status: run.stopped ? "cancelled" : over ? "done" : "running",
      finished_at: run.stopped ?? (over ? run.from + STEP_S * (steps.length + 0.5) : null),
      step_count: milestones.length,
      job: { asides: [], steers: [], milestones, status_line: over || run.stopped ? undefined : steps[milestones.length] ?? "Almost done" },
      ...(over && !run.stopped && { final_reply: `This is a sample answer, written by the app and not by an AI.\n\nWith your own computer paired, **${name}** would do this there, show you each step, and ask before anything risky.` }),
    };
  }
  function start(bot: string, task: string, parent?: string | null) {
    const id = `demo-new-${++made}`;
    live.set(id, { task, bot, from: now() });
    sessions.unshift({ id, bot_id: bot, bot_name: bots.find((b) => b.id === bot)?.name, task, title: task, status: "running", created_at: now(), origin: "user", parent_session_id: parent ?? null });
    return whole(id);
  }
  function settle(id: string) {
    const s = sessions.find((x) => x.id === id);
    if (s) Object.assign(s, { status: "done", handoff: null, finished_at: now(), final_reply: "Thank you. The sample ends here: on your computer the bot would go on with your answer." });
    return whole(id);
  }

  const answers: Record<string, (...args: never[]) => unknown> = {
    refreshTier: async () => machine,
    appOffer: async () => null,
    workspace: async () => ({ name: machine.name, project: "", online: true, current: true, seen: Date.now(), synced: Date.now(), route: "direct", bots, sessions: sessions.map((s) => whole(s.id)) }),
    listBots: async () => bots,
    listComputerSessions: async () => sessions.map((s) => whole(s.id)),
    getComputerSession: async (id: string) => whole(id),
    startComputerSession: async (input: { task: string; bot_id?: string; parent_session_id?: string }) => start(input.bot_id ?? "taskmaster-pa", input.task, input.parent_session_id),
    cancelComputerSession: async (id: string) => {
      const run = live.get(id);
      if (run) run.stopped ??= now();
      return { ok: true };
    },
    resumeComputerSession: async (id: string) => settle(id),
    talkComputerSession: async () => ({ kind: "talk", say: "This is a sample, so I only pretend to work." }),
    askComputerSession: async () => ({ aside: { ts: now(), question: "How is it going?", answer: "This is a sample. It is done in a few seconds.", source: "sample" } }),
    searchChats: async (words: string) => sessions
      .filter((s) => (s.final_reply ?? "").toLowerCase().includes(words.toLowerCase()))
      .map((s) => ({ session_id: s.id, bot_id: s.bot_id, by: "bot", snippet: (s.final_reply ?? "").replace(/[*|#\n-]+/g, " ").slice(0, 90), at: s.created_at })),
    listRoutines: async () => routines,
    toggleRoutine: async (id: string, enabled: boolean) => {
      const at = routines.findIndex((r) => r.id === id);
      if (at >= 0) routines[at] = { ...routines[at]!, enabled };
      return { ok: true };
    },
    botProviders: async () => [],
    listRuns: async () => [],
    listApprovals: async () => [],
    listProjects: async () => ({ projects: [], workspace: "" }),
    listFiles: async () => [],
    listIssues: async () => [],
    listAcpAgents: async () => [],
    listNativeProviders: async () => [],
    getDexterStatus: async () => null,
    subscribeBotMessages: () => ({ close() {} }),
    subscribeRunStream: () => ({ close() {} }),
    subscribeDesktop: (_: never, stop: () => void) => {
      const timer = setTimeout(stop, 0);
      return { close: () => clearTimeout(timer) };
    },
    captureComputerScreen: async () => ({ source: "desktop", mime: "image/svg+xml", data: btoa(SCREEN), hash: null, title: "Sample" }),
    previewProxyUrl: () => null,
    duplexEndpoint: () => null,
  };
  return new Proxy({} as TaskmasterClient, {
    get(_, name) {
      if (name === "profile") return machine;
      if (name === "transportMeta") return { tier: "direct" };
      if (typeof name !== "string" || name === "then") return undefined;
      return answers[name] ?? (() => Promise.reject(new Error(NOT_HERE)));
    },
  });
}

/** What the bot's own computer shows. */
const SCREEN = `<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="800" viewBox="0 0 1280 800" font-family="sans-serif">
<defs><linearGradient id="s" x1="0" y1="0" x2="1" y2="1"><stop stop-color="#6d3fd1"/><stop offset="1" stop-color="#f08a5d"/></linearGradient></defs>
<rect width="1280" height="800" fill="url(#s)"/><rect x="150" y="80" width="980" height="620" rx="18" fill="#fff"/><path d="M150 98a18 18 0 0 1 18-18h944a18 18 0 0 1 18 18v38H150Z" fill="#efeaf6"/>
<circle cx="180" cy="108" r="8" fill="#f2716b"/><circle cx="206" cy="108" r="8" fill="#f5bf4f"/><circle cx="232" cy="108" r="8" fill="#61c554"/><rect x="270" y="94" width="700" height="28" rx="14" fill="#fff"/><text x="292" y="114" font-size="16" fill="#6b6480">garden-shop.example</text>
<text x="210" y="230" font-size="52" font-weight="700" fill="#2b2740">Garden shop</text><text x="210" y="275" font-size="24" fill="#6b6480">A sample page. Nothing here is real.</text>
<rect x="210" y="320" width="260" height="240" rx="20" fill="#dff3e4"/><rect x="510" y="320" width="260" height="240" rx="20" fill="#fde7d8"/><rect x="810" y="320" width="260" height="240" rx="20" fill="#e6e0fb"/>
<circle cx="340" cy="430" r="56" fill="#4f9d69"/><circle cx="640" cy="430" r="56" fill="#f08a5d"/><circle cx="940" cy="430" r="56" fill="#8a6fe0"/>
<rect x="210" y="600" width="180" height="52" rx="26" fill="#4f9d69"/><text x="300" y="633" font-size="20" text-anchor="middle" fill="#fff">Shop now</text></svg>`;
