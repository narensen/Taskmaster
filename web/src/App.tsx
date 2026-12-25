import { Suspense, lazy, memo, useCallback, useContext, useEffect, useMemo, useRef, useState, type CSSProperties, type ComponentType } from "react";
import {
  Archive,
  ArchiveRestore,
  ChartNoAxesColumn,
  BookOpen,
  ChevronDown,
  ChevronRight,
  Circle,
  CircleAlert,
  CircleCheck,
  CircleDot,
  CircleX,
  Clock,
  Code2,
  Compass,
  Cpu,
  FolderTree,
  GitBranch,
  GitMerge,
  GitPullRequest,
  Hand,
  Inbox,
  LayoutGrid,
  Laptop,
  Pin,
  PinOff,
  Play,
  Plug,
  Plus,
  Search,
  Settings,
  Sparkles,
  Square,
  Trash2,
  X,
} from "lucide-react";
import { api, ApiError, setToken, token, tokenFromRedirect, type Bot as BotRecord, type ComputerSession, type RunSummary } from "./api";
import { Link, match, navigate, usePath, useSearch } from "./router";
import { Gallery } from "./pages/Gallery";
import { BootScreenLoader, RouteLoader } from "./components/LaunchLoader";
import { ConfirmDialog, ContextMenu, Toasts, confirmDialog, emit, openMenu, toast, undoLatest, useOn, type Chip } from "./overlay";
import { openRunInEditor } from "./paths";
import { useNarrow } from "./shell/useNarrow";
import { useDrawerSwipe } from "./shell/useDrawerSwipe";
import { RunInteractionPopup, useWaitingRunInteractions } from "./components/RunInteractionPopup";
import { BotAvatar, DEFAULT_MODEL_COLORS, TaskmasterMark } from "./components/BotAvatar";
import { applySavedCustomTheme } from "./components/ThemeEditorPanel";
import { applyLocaleDocument, type LocaleCode } from "./i18n";
import type { BotModel3D, BotMood } from "./components/BotScene3D";
import type { PaletteState } from "./palette";
import { openProject } from "./openProject";
import { isRunUnread, markRunSeen, prefs, setPrefs, useMotion, usePrefs } from "./prefs";
import { MachineRuns } from "./shell/Machines";
import { RunsContext, StudioContext, flagsOf, groupOf, isSnoozed, migrateLocalFlags, ordered, setRunUnread, setRunsReloader, snoozeRun, toggleFlag, useStudio, type Group, type StudioState } from "./runs";
import { phaseLabel, shortSpan, usd } from "./format";
import { readFile } from "./composer";
import { typing } from "./keys";
import { RunBar } from "./run/Meter";
import { TitleBar, type Crumb } from "./shell/TitleBar";
import type { VirtualRunListProps } from "./shell/VirtualRunList";
import { ConnectionBanner } from "./shell/Connection";
import { QuickTerminal } from "./lazy";
import { Tip, TipProvider } from "./components/Tip";
import { CustomSnoozeDialog } from "./components/CustomSnoozeDialog";
import { fetchComputerSessions, prefetchRun, prefetchSettings, useSettings } from "./query";
import { watchComputerHandoff, watchRuns } from "./notify";
import { MOD, isDesktop, isMac, toggleOrbWindow } from "./desktop";

const SignInLazy = lazy(() => import("./pages/SignIn").then((m) => ({ default: m.SignIn })));
const SharedRunLazy = lazy(() => import("./pages/SharedRun").then((m) => ({ default: m.SharedRun })));
const SplitWorkspaceLazy = lazy(() => import("./shell/SplitWorkspace").then((m) => ({ default: m.SplitWorkspace })));
const VirtualRunListLazy = lazy(() =>
  import("./shell/VirtualRunList").then((m) => ({
    default: m.VirtualRunList as ComponentType<VirtualRunListProps<SidebarListItem>>,
  })),
);
const PaletteLazy = lazy(() => import("./palette").then((m) => ({ default: m.Palette })));
const ShortcutsLazy = lazy(() => import("./shell/Shortcuts").then((m) => ({ default: m.Shortcuts })));
const OrbCompanionLazy = lazy(() => import("./pages/Orb").then((m) => ({ default: m.OrbCompanion })));

export { typing };

type NavItem = { to: string; label: string; icon: ComponentType<{ size: number; strokeWidth?: number }>; active?: (p: string) => boolean };

const botsActive = (path: string) => path === "/" || path === "/bots" || path.startsWith("/bots/");
const runsActive = (path: string) => path === "/runs" || path.startsWith("/runs/") || path.startsWith("/races/");

const BOT_DESTINATIONS: NavItem[] = [
  { to: "/", label: "Bots", icon: TaskmasterMark, active: botsActive },
  { to: "/routines", label: "Routines", icon: Clock },
  { to: "/research", label: "Research", icon: BookOpen },
  { to: "/inbox", label: "Inbox", icon: Inbox },
  { to: "/connectors", label: "Connectors", icon: Plug },
  { to: "/providers", label: "Models", icon: Cpu },
  { to: "/connect", label: "Devices", icon: Laptop },
];

const ADE_DESTINATIONS: NavItem[] = [
  { to: "/runs", label: "Runs", icon: LayoutGrid, active: runsActive },
  { to: "/swarm", label: "Swarm", icon: ChartNoAxesColumn },
  { to: "/reviews", label: "Reviews", icon: GitPullRequest },
  { to: "/files", label: "Files", icon: FolderTree },
  { to: "/knowledge", label: "Knowledge", icon: Compass, active: (p) => ["/knowledge", "/dictionary", "/errorography", "/skills"].includes(p) },
];

function isAdePath(path: string): boolean {
  return (
    path === "/runs" ||
    path.startsWith("/runs/") ||
    path.startsWith("/races/") ||
    path === "/reviews" ||
    path.startsWith("/reviews/") ||
    path === "/files" ||
    path.startsWith("/files/") ||
    path === "/swarm" ||
    path === "/knowledge" ||
    path === "/dictionary" ||
    path === "/errorography" ||
    path === "/skills"
  );
}

function Navigation({
  path,
  showBots,
  adeOpen,
  onToggleAde,
  onPick,
}: {
  path: string;
  showBots: boolean;
  adeOpen: boolean;
  onToggleAde: () => void;
  onPick: () => void;
}) {
  const inAde = isAdePath(path);
  return (
    <nav className="nav destinations" aria-label="Workspace">
      {BOT_DESTINATIONS.map(({ to, label, active, icon: Icon }) => {
        if (!showBots && (to === "/" || to === "/bots" || to === "/routines")) return null;
        const on = active ? active(path) : path === to || path.startsWith(to + "/");
        return (
          <Link
            key={to}
            to={to}
            className={on ? "on" : ""}
            aria-current={on ? "page" : undefined}
            onMouseEnter={() => preloadPath(to)}
            onFocus={() => preloadPath(to)}
            onClick={onPick}
          >
            <Icon size={16} strokeWidth={1.7} aria-hidden />
            {label}
          </Link>
        );
      })}
      <div className="nav-ade-group">
        <button
          type="button"
          className={`nav-ade-toggle ${inAde ? "on" : ""}`}
          aria-expanded={adeOpen}
          data-testid="nav-ade-studio-toggle"
          onClick={onToggleAde}
        >
          <Code2 size={16} strokeWidth={1.7} aria-hidden />
          <span className="grow">ADE Studio</span>
          {adeOpen ? <ChevronDown size={13} strokeWidth={1.7} aria-hidden /> : <ChevronRight size={13} strokeWidth={1.7} aria-hidden />}
        </button>
        {adeOpen && (
          <div className="nav-ade-items" data-testid="nav-ade-studio-items">
            {ADE_DESTINATIONS.map(({ to, label, active, icon: Icon }) => {
              const on = active ? active(path) : path === to || path.startsWith(to + "/");
              return (
                <Link
                  key={to}
                  to={to}
                  className={`nav-ade-link ${on ? "on" : ""}`}
                  aria-current={on ? "page" : undefined}
                  onMouseEnter={() => preloadPath(to)}
                  onFocus={() => preloadPath(to)}
                  onClick={onPick}
                >
                  <Icon size={15} strokeWidth={1.7} aria-hidden />
                  {label}
                </Link>
              );
            })}
          </div>
        )}
      </div>
    </nav>
  );
}

/** Files dropped on a run card wait here for that run's composer. */
const waiting = new Map<string, Chip[]>();
export function takeAttachments(run: string): Chip[] {
  const list = waiting.get(run) ?? [];
  waiting.delete(run);
  return list;
}
export async function dropOnRun(run: string, files: FileList) {
  const chips = (await Promise.all([...files].map(readFile))).filter((c): c is Chip => c !== null);
  waiting.set(run, [...(waiting.get(run) ?? []), ...chips]);
  navigate(`/runs/${encodeURIComponent(run)}`);
}

function useSignedIn(): boolean {
  const [signedIn, setSignedIn] = useState(() => {
    // Back from an account sign-in: keep the token and drop it from the address bar.
    const handed = tokenFromRedirect();
    if (handed) {
      setToken(handed);
      const back = window.location.pathname === "/signed-in" ? "/" : window.location.pathname + window.location.search;
      window.history.replaceState(null, "", back);
    }
    return token() !== null;
  });
  useEffect(() => {
    const update = () => setSignedIn(token() !== null);
    window.addEventListener("taskmaster-auth", update);
    window.addEventListener("storage", update);
    return () => {
      window.removeEventListener("taskmaster-auth", update);
      window.removeEventListener("storage", update);
    };
  }, []);
  return signedIn;
}

// Every screen but the gallery loads when first opened, so the first load carries only what
// the home screen draws. A small module cache avoids React's Suspense retry delay: once the
// chunk is loaded the route renders on the very next commit.
const loaders = {
  research: () => import("./pages/Research"),
  swarm: () => import("./pages/Swarm"),
  knowledge: () => import("./pages/Knowledge"),
  inbox: () => import("./pages/Inbox"),
  bots: () => import("./pages/Bots"),
  routines: () => import("./pages/Routines"),
  reviews: () => import("./pages/Reviews"),
  run: () => import("./pages/RunView"),
  subagent: () => import("./pages/SubagentView"),
  providers: () => import("./pages/Providers"),
  settings: () => import("./pages/Settings"),
  connectors: () => import("./pages/Connectors"),
  connect: () => import("./pages/Connect"),
  files: () => import("./pages/Files"),
  race: () => import("./pages/Race"),
};
type RouteComponent = ComponentType<Record<string, unknown>>;
const pageLoads: Record<string, () => Promise<void>> = {};
function lazyPage(key: string, loader: () => Promise<object>, pick: (module: Record<string, unknown>) => unknown): RouteComponent {
  let component: RouteComponent | null = null;
  let failure: unknown = null;
  let pending: Promise<void> | null = null;
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of listeners) listener();
    listeners.clear();
  };
  const load = () => {
    if (component) return Promise.resolve();
    if (pending) return pending;
    pending = loader()
      .then((module) => {
        component = pick(module as Record<string, unknown>) as RouteComponent;
        pending = null;
        notify();
      })
      .catch((err) => {
        pending = null;
        failure = err;
        notify();
        throw err;
      });
    return pending;
  };
  pageLoads[key] = load;
  return function LazyPage(props: Record<string, unknown>) {
    const [, bump] = useState(0);
    useEffect(() => {
      if (component) {
        bump((n) => n + 1);
        return;
      }
      const listener = () => bump((n) => n + 1);
      listeners.add(listener);
      void load().catch(() => undefined);
      return () => {
        listeners.delete(listener);
      };
    }, []);
    if (failure) throw failure;
    if (!component) {
      void load().catch(() => undefined);
      return <RouteLoader />;
    }
    const PageComponent = component;
    return <PageComponent {...props} />;
  };
}
const Research = lazyPage("research", loaders.research, (m) => m.Research);
const Swarm = lazyPage("swarm", loaders.swarm, (m) => m.Swarm);
const Knowledge = lazyPage("knowledge", loaders.knowledge, (m) => m.Knowledge);
const InboxPage = lazyPage("inbox", loaders.inbox, (m) => m.default);
const BotsPage = lazyPage("bots", loaders.bots, (m) => m.Bots);
const RoutinesPage = lazyPage("routines", loaders.routines, (m) => m.Routines);
const Reviews = lazyPage("reviews", loaders.reviews, (m) => m.Reviews);
const ReviewView = lazyPage("reviews", loaders.reviews, (m) => m.ReviewView);
const RunView = lazyPage("run", loaders.run, (m) => m.RunView);
const RunSubagentView = lazyPage("subagent", loaders.subagent, (m) => m.RunSubagentView);
const BotSubagentView = lazyPage("subagent", loaders.subagent, (m) => m.BotSubagentView);
const Providers = lazyPage("providers", loaders.providers, (m) => m.Providers);
const SettingsPage = lazyPage("settings", loaders.settings, (m) => m.Settings);
const ConnectorsPage = lazyPage("connectors", loaders.connectors, (m) => m.Connectors);
const ConnectPage = lazyPage("connect", loaders.connect, (m) => m.Connect);
const Files = lazyPage("files", loaders.files, (m) => m.Files);
const RacePage = lazyPage("race", loaders.race, (m) => m.Race);

function preloadSettingsPage() {
  void pageLoads.settings?.().catch(() => undefined);
  prefetchSettings();
}

const ROUTE_PRELOADS: Record<string, string> = {
  "/": "bots",
  "/bots": "bots",
  "/routines": "routines",
  "/research": "research",
  "/inbox": "inbox",
  "/connectors": "connectors",
  "/providers": "providers",
  "/connect": "connect",
  "/swarm": "swarm",
  "/reviews": "reviews",
  "/files": "files",
  "/knowledge": "knowledge",
  "/settings": "settings",
  "/studio/settings": "settings",
};

/** Warm a screen only when the pointer or keyboard focus shows intent to open it. */
function preloadPath(to: string) {
  const page = to.split("?")[0] ?? to;
  const key = ROUTE_PRELOADS[page];
  if (key) void pageLoads[key]?.().catch(() => undefined);
}

function Page({ path }: { path: string }) {
  return (
    <Suspense fallback={<RouteLoader />}>
      <Screen path={path} />
    </Suspense>
  );
}

function PhonePairPage() {
  const fragment = typeof window !== "undefined" ? window.location.hash : "";
  const params = new URLSearchParams(fragment.startsWith("#") ? fragment.slice(1) : fragment);
  const hasPayload = params.has("offer") || params.has("code") || params.has("url") || params.has("pair");
  const deepLink = `taskmaster://pair${fragment}`;
  const [copied, setCopied] = useState(false);

  return (
    <div className="page phone-pair-page" data-testid="phone-pair-page">
      <header className="page-head">
        <div className="grow">
          <h1>Phone pairing</h1>
          <p className="page-lede">
            {hasPayload
              ? "Open this link in the Taskmaster mobile app to pair with your laptop or Oracle ARM VM."
              : "Scan a pairing QR code from Devices on your computer to link your phone."}
          </p>
        </div>
      </header>
      <div className="phone-pair-card">
        <div className="row gap wrap">
          {hasPayload && (
            <a className="btn primary" href={deepLink} data-testid="phone-deeplink">
              Open in Taskmaster Mobile
            </a>
          )}
          {hasPayload && (
            <button
              type="button"
              onClick={() => {
                void navigator.clipboard?.writeText(window.location.href).then(() => {
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 2000);
                });
              }}
            >
              {copied ? "Copied link" : "Copy pairing link"}
            </button>
          )}
          <Link to="/connect" className="btn ghost">
            Manage devices
          </Link>
          <Link to="/" className="btn ghost">
            Continue in browser
          </Link>
        </div>
      </div>
    </div>
  );
}

function Screen({ path }: { path: string }) {
  let params: Record<string, string> | null;
  if (path === "/" || path === "/pair") return <BotsPage />;
  if (path === "/runs") return <Gallery />;
  if (path === "/phone") return <PhonePairPage />;
  if (path === "/runs/new") return <Gallery currentProject />;
  if (path === "/inbox") return <InboxPage />;
  if (path === "/bots") return <BotsPage />;
  if (path === "/routines") return <RoutinesPage />;
  if (path === "/files") return <Files />;
  if (path === "/research") return <Research />;
  if (path === "/swarm") return <Swarm />;
  if (path === "/knowledge") return <Knowledge />;
  if ((params = match(path, "/runs/:id/subagents/:subId"))) return <RunSubagentView key={`${params.id}:${params.subId}`} runId={params.id!} subId={params.subId!} />;
  if ((params = match(path, "/bots/subagents/:sessionId/:agentId"))) return <BotSubagentView key={`${params.sessionId}:${params.agentId}`} sessionId={params.sessionId!} agentId={params.agentId!} />;
  if ((params = match(path, "/runs/:id"))) return <RunView key={params.id} id={params.id!} />;
  if (path === "/dictionary") return <Knowledge initialTab="dictionary" />;
  if (path === "/errorography") return <Knowledge initialTab="mistakes" />;
  if (path === "/reviews") return <Reviews />;
  if ((params = match(path, "/reviews/:id"))) return <ReviewView id={params.id!} />;
  if ((params = match(path, "/races/:id"))) return <RacePage key={params.id} id={params.id!} />;
  if (path === "/providers") return <Providers />;
  if (path === "/skills") return <Knowledge initialTab="skills" />;
  if (path === "/settings" || path === "/studio/settings") return <SettingsPage />;
  if (path === "/connectors") return <ConnectorsPage />;
  if (path === "/connect") return <ConnectPage />;
  return (
    <div className="page missing-page">
      <h1>Page not found</h1>
      <p>The address may have changed. Search your workspace or return home to find a run.</p>
      <Link to="/runs">Back to Runs</Link>
    </div>
  );
}

function projectName(project: string | undefined): string {
  if (!project) return "Project";
  const parts = project.split(/[/\\]/).filter(Boolean);
  return parts[parts.length - 1] || project;
}

const PAGE_NAMES: Record<string, string> = {
  "/runs/new": "New run",
  "/inbox": "Inbox",
  "/bots": "Bots",
  "/routines": "Routines",
  "/files": "Files",
  "/research": "Research",
  "/swarm": "Swarm",
  "/knowledge": "Knowledge",
  "/dictionary": "Dictionary",
  "/errorography": "Mistakes",
  "/reviews": "Reviews",
  "/providers": "Models",
  "/skills": "Skills",
  "/settings": "Settings",
  "/studio/settings": "Settings",
  "/connect": "Devices",
  "/connectors": "Connectors",
  "/phone": "Phone pairing",
};

/** Project, then the run or page: parents dimmed, the current one in full ink. */
function crumbsFor(path: string, project: string): Crumb[] {
  const home: Crumb = { label: project, to: "/" };
  if (path === "/" || path === "/pair" || path === "/bots") return [{ label: "Bots" }];
  if (path === "/runs") return [{ label: "Runs" }];
  if (path === "/inbox") return [{ label: "Inbox" }];
  if (PAGE_NAMES[path]) return [home, { label: PAGE_NAMES[path]! }];
  if (path.startsWith("/bots/subagents/")) {
    return [{ label: "Bots", to: "/bots" }, { label: "Subagent" }];
  }
  const subMatch = match(path, "/runs/:id/subagents/:subId");
  if (subMatch) {
    return [
      home,
      { label: "Runs", to: "/runs" },
      { label: subMatch.id!, to: `/runs/${encodeURIComponent(subMatch.id!)}` },
      { label: "Subagent" },
    ];
  }
  if (path.startsWith("/runs/")) return [home, { label: "Runs", to: "/runs" }, { label: decodeURIComponent(path.slice("/runs/".length)) }];
  if (path.startsWith("/reviews/")) return [home, { label: "Reviews", to: "/reviews" }, { label: "Review" }];
  if (path.startsWith("/races/")) return [home, { label: "Runs", to: "/runs" }, { label: "Race" }];
  return [home, { label: "Not found" }];
}

/** First and last ledger timestamps, so Working can show elapsed time and Settled a relative time. */
function useClocks(ids: string[], runs: RunSummary[] = []) {
  const [clocks, setClocks] = useState<Record<string, { start: number; end: number }>>({});
  const fetched = useRef(new Set<string>());
  const stable = useRef<Record<string, { start: number; end: number }>>({});
  // A daemon that sends the timestamps with the list needs no ledger fetch per run.
  const listed = useMemo(() => {
    const out: Record<string, { start: number; end: number }> = {};
    for (const run of runs) {
      if (!("started_at" in run)) continue;
      const start = run.started_at ? Date.parse(run.started_at) : NaN;
      const end = run.last_at ? Date.parse(run.last_at) : NaN;
      if (!Number.isNaN(start) && !Number.isNaN(end)) {
        const prev = stable.current[run.id];
        if (prev && prev.start === start && prev.end === end) {
          out[run.id] = prev;
        } else {
          const next = { start, end };
          stable.current[run.id] = next;
          out[run.id] = next;
        }
      }
      fetched.current.add(run.id);
    }
    return out;
  }, [runs]);
  const key = ids.join("|");
  useEffect(() => {
    let cancel = false;
    for (const id of key ? key.split("|") : []) {
      if (fetched.current.has(id)) continue;
      fetched.current.add(id);
      api
        .ledger(id)
        .then((ledger) => {
          const stamps = ledger.entries.map((e) => Date.parse(e.at)).filter((n) => !Number.isNaN(n));
          if (cancel || !stamps.length) return;
          setClocks((c) => (c[id] ? c : { ...c, [id]: { start: Math.min(...stamps), end: Math.max(...stamps) } }));
        })
        .catch(() => {
          fetched.current.delete(id);
        });
    }
    return () => {
      cancel = true;
    };
  }, [key]);
  return useMemo(() => ({ ...clocks, ...listed }), [clocks, listed]);
}

function RunMark({ run, group }: { run: RunSummary; group: Group }) {
  if (group === "Working") return <CircleDot size={13} />;
  if (group === "Needs you") return <CircleAlert size={13} />;
  if (group === "Snoozed") return <Clock size={13} />;
  if (run.phase === "failed") return <CircleX size={13} />;
  if (run.merged && run.merge_commit) return <GitMerge size={13} />;
  if (run.phase === "done") return <CircleCheck size={13} />;
  if (group === "Pinned") return <Pin size={13} />;
  if (group === "Archived") return <Archive size={13} />;
  return <Circle size={13} />;
}

/** A long run list is drawn a screenful at a time. */
const VIRTUAL_AFTER = 60;

/** A run's clock in the sidebar. Only this text ticks, so the list around it stays still. */
function Stamp({ run, group, clock }: { run: RunSummary; group: Group; clock?: { start: number; end: number } }) {
  const working = group === "Working";
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!working) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [working]);
  if (group === "Needs you") {
    return (
      <span className="strong" title={run.state_reason ?? "Needs your attention"}>
        Needs you
      </span>
    );
  }
  const when = working && clock ? shortSpan(now - clock.start) : !working && clock ? shortSpan(now - clock.end) : null;
  return <span>{working ? (when ? `Working ${when}` : phaseLabel(run).toLowerCase()) : (when ?? phaseLabel(run).toLowerCase())}</span>;
}

const RunRow = memo(function RunRow({
  run,
  group,
  i,
  on,
  clock,
  onPick,
}: {
  run: RunSummary;
  group: Group;
  i: number;
  on: boolean;
  clock?: { start: number; end: number };
  onPick: () => void;
}) {
  const p = usePrefs();
  const { reload } = useContext(RunsContext);
  const flags = flagsOf(run);
  const snoozed = isSnoozed(flags);
  const [snoozeOpen, setSnoozeOpen] = useState(false);
  const unread = !on && (!!flags.unread || isRunUnread(run, p.seenRuns));
  const removeRun = async () => {
    const ok = await confirmDialog({
      title: `Delete ${run.id}?`,
      body: "This permanently removes the run history, logs, and checkpoints from Taskmaster.",
      confirmLabel: "Delete run",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.deleteRun(run.id);
      if (on) navigate("/runs");
      reload();
      toast(`Deleted ${run.id}`);
    } catch (err) {
      toast("Could not delete run", err instanceof Error ? err.message : String(err));
    }
  };
  const menu = (x: number, y: number) =>
    openMenu(x, y, [
      { label: "Open in VS Code", run: () => void openRunInEditor(run.id, "vscode") },
      { label: flags.pinned ? "Unpin" : "Pin", run: () => toggleFlag(run, "pinned") },
      { label: snoozed ? "Wake / manage snooze…" : "Snooze until…", run: () => setSnoozeOpen(true) },
      { label: flags.unread ? "Mark read" : "Mark unread", run: () => void setRunUnread(run.id, !flags.unread) },
      { label: flags.settled ? "Unsettle" : "Settle", run: () => toggleFlag(run, "settled") },
      { label: flags.archived ? "Unarchive" : "Archive", run: () => toggleFlag(run, "archived") },
      {
        label: flags.never_settle ? "Let Taskmaster settle it" : "Never settle on its own",
        run: () => toggleFlag(run, "never_settle"),
      },
      { label: "Delete run", run: () => void removeRun() },
    ]);
  const icoClass =
    group === "Working"
      ? "working"
      : group === "Needs you"
        ? "ask"
        : run.phase === "failed"
          ? "failed"
          : run.merged && run.merge_commit
            ? "merged"
            : run.phase === "done"
              ? "done"
              : group === "Pinned"
                ? "pinned"
                : "";
  return (
    <div
      className={`runrow ${on ? "on" : ""} ${group === "Needs you" ? "ask" : ""} ${group === "Settled" ? "settled" : ""} ${unread ? "unread" : ""}`}
      data-unread={unread ? "true" : undefined}
      data-run-state={run.state}
      title={flags.settled && flags.settled_reason ? `Settled by Taskmaster: ${flags.settled_reason}` : run.state_reason}
      onDragOver={(e) => e.dataTransfer.types.includes("Files") && e.preventDefault()}
      onDrop={(e) => {
        if (e.dataTransfer.files.length) {
          e.preventDefault();
          void dropOnRun(run.id, e.dataTransfer.files);
        }
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        menu(e.clientX, e.clientY);
      }}
      onMouseEnter={() => prefetchRun(run.id)}
      onFocus={() => prefetchRun(run.id)}
    >
      <Link
        to={`/runs/${encodeURIComponent(run.id)}`}
        className="runrow-link"
        onClick={() => {
          markRunSeen(run);
          if (flags.unread) void setRunUnread(run.id, false);
          onPick();
        }}
        aria-current={on ? "page" : undefined}
      >
        <span className={`run-ico ${icoClass}`} title={run.state_reason} aria-hidden>
          <RunMark run={run} group={group} />
        </span>
        <span className="run-copy">
          <span className="clip run-title">{run.id}</span>
          {run.branch && !(run.merged && run.merge_commit) && (
            <span className="run-branch clip">
              <GitBranch size={11} />
              {run.branch}
            </span>
          )}
        </span>
        <span className={`runrow-phase ${group === "Working" ? "elapsed" : ""}`}>
          {run.spent.cost_usd >= 0.01 && <span className="runrow-cost mono">{usd(run.spent.cost_usd)}</span>}
          {i < 9 && <kbd>{i + 1}</kbd>}
          <Stamp run={run} group={group} clock={clock} />
        </span>
      </Link>
      <span className="runrow-actions">
        <button className="icon" title={flags.pinned ? "Unpin" : "Pin"} aria-label={flags.pinned ? "Unpin" : "Pin"} onClick={() => toggleFlag(run, "pinned")}>
          {flags.pinned ? <PinOff size={13} /> : <Pin size={13} />}
        </button>
        <button className="icon" title={flags.settled ? "Unsettle" : "Settle"} aria-label={flags.settled ? "Unsettle" : "Settle"} onClick={() => toggleFlag(run, "settled")}>
          {flags.settled ? <CircleCheck size={13} /> : <Circle size={13} />}
        </button>
        <button className="icon" title={flags.archived ? "Unarchive" : "Archive"} aria-label={flags.archived ? "Unarchive" : "Archive"} onClick={() => toggleFlag(run, "archived")}>
          {flags.archived ? <ArchiveRestore size={13} /> : <Archive size={13} />}
        </button>
        <button className="icon" title={snoozed ? "Wake / manage snooze" : "Snooze"} aria-label={snoozed ? "Wake or manage snooze" : "Snooze"} onClick={() => setSnoozeOpen(true)}>
          <Clock size={13} />
        </button>
        <button className="icon" title="Delete run" aria-label="Delete run" onClick={() => void removeRun()}>
          <Trash2 size={13} />
        </button>
      </span>
      <CustomSnoozeDialog
        open={snoozeOpen}
        runId={run.id}
        currentUntil={flags.snoozed_until}
        onClose={() => setSnoozeOpen(false)}
        onSnooze={async (opts) => {
          await snoozeRun(run.id, opts);
          toast(`Snoozed ${run.id}`);
        }}
        onUnsnooze={async () => {
          await snoozeRun(run.id, { unsnooze: true });
          toast(`Woke ${run.id}`);
        }}
      />
    </div>
  );
});

type SidebarListItem = { kind: "head"; group: Group } | { kind: "run"; run: RunSummary; group: Group; i: number };

const RunList = memo(function RunList({
  runs,
  path,
  onPick,
  botsSection,
}: {
  runs: RunSummary[];
  path: string;
  onPick: () => void;
  botsSection?: React.ReactNode;
}) {
  const p = usePrefs();
  const list = useMemo(() => ordered(runs, p.showArchived), [runs, p.showArchived]);
  const clockIds = useMemo(() => {
    if (list.length > VIRTUAL_AFTER) return [];
    const active = list.filter((x) => x.group === "Working").map((x) => x.run.id);
    const recent = list.slice(0, 12).map((x) => x.run.id);
    return [...new Set([...active, ...recent])];
  }, [list]);
  const clocks = useClocks(clockIds, runs);
  const [folded, setFolded] = useState<Partial<Record<Group, boolean>>>({});
  const scroller = useRef<HTMLDivElement>(null);
  const counts = new Map<Group, number>();
  for (const item of list) counts.set(item.group, (counts.get(item.group) ?? 0) + 1);

  // Rows and group heads in one flat list, folded groups left out.
  const items: SidebarListItem[] = [];
  let last: Group | null = null;
  list.forEach(({ run, group }, i) => {
    if (group !== last) items.push({ kind: "head", group });
    last = group;
    if (!folded[group]) items.push({ kind: "run", run, group, i });
  });
  const isOn = (run: RunSummary) => path === `/runs/${encodeURIComponent(run.id)}` || path === `/runs/${run.id}`;
  const head = (group: Group) => (
    <button type="button" className="group-head" aria-expanded={!folded[group]} onClick={() => setFolded((f) => ({ ...f, [group]: !f[group] }))}>
      <span>{group}</span>
      <span className="group-count">
        {counts.get(group)}
        <ChevronDown size={12} className={folded[group] ? "chev closed" : "chev"} />
      </span>
    </button>
  );

  const renderFlatRows = () => (
    <ul>
      {items.map((item) => (
        <li key={item.kind === "head" ? `h:${item.group}` : item.run.id}>
          {item.kind === "head" ? head(item.group) : <RunRow run={item.run} group={item.group} i={item.i} on={isOn(item.run)} clock={clocks[item.run.id]} onPick={onPick} />}
        </li>
      ))}
    </ul>
  );

  return (
    <div className="runlist" ref={scroller}>
      {list.length === 0 ? (
        <div className="runlist-empty">Runs you start show up here.</div>
      ) : list.length > VIRTUAL_AFTER ? (
        <Suspense fallback={renderFlatRows()}>
          <VirtualRunListLazy
            items={items}
            scrollerRef={scroller}
            estimateSize={(i) => (items[i]?.kind === "head" ? 30 : 40)}
            getKey={(item) => (item.kind === "head" ? `h:${item.group}` : item.run.id)}
            renderItem={(item) =>
              item.kind === "head" ? head(item.group) : <RunRow run={item.run} group={item.group} i={item.i} on={isOn(item.run)} clock={clocks[item.run.id]} onPick={onPick} />
            }
          />
        </Suspense>
      ) : (
        renderFlatRows()
      )}
      <MachineRuns signedIn />
      <label className="check small">
        <input type="checkbox" checked={p.showArchived} onChange={(e) => setPrefs({ showArchived: e.target.checked })} />
        Show archived
      </label>
      {botsSection}
    </div>
  );
});

/** Open the project this browser had open last, once, if the daemon started on another. */
function useLastProject(project: string | undefined) {
  const done = useRef(false);
  useEffect(() => {
    if (!project || done.current) return;
    done.current = true;
    const last = prefs().lastProject;
    if (last && last !== project) {
      void api
        .projects()
        .then((r) => {
          const hit = r.projects.find((x) => x.path === last);
          if (hit) openProject(hit.path, hit.name, "restore");
          else setPrefs({ lastProject: project });
        })
        .catch(() => undefined);
    } else setPrefs({ lastProject: project });
  }, [project]);
}

/**
 * Poll `/api/runs?since=<seq>` with structural sharing by run id: unchanged rows keep their exact
 * object reference so memoized sidebar rows never re-render while another run is active (P9).
 */
function useRuns(signedIn: boolean) {
  const [data, setData] = useState<RunSummary[]>([]);
  const [status, setStatus] = useState<"pending" | "ready" | "error">("pending");
  const generation = useRef(0);
  const seqRef = useRef<number | undefined>(undefined);
  const byId = useRef<Map<string, { raw: string; run: RunSummary }>>(new Map());
  const orderRef = useRef<string[]>([]);

  const fetchRuns = useCallback(
    async (full = false) => {
      if (!signedIn) {
        seqRef.current = undefined;
        byId.current.clear();
        orderRef.current = [];
        setData((prev) => (prev.length === 0 ? prev : []));
        return;
      }
      const current = generation.current;
      try {
        const res = await api.runsDelta(full ? undefined : seqRef.current);
        if (generation.current !== current) return;
        setStatus("ready");
        if (typeof res.seq === "number") seqRef.current = res.seq;
        let changed = false;

        if (res.delta && res.all_ids) {
          for (const run of res.runs) {
            const raw = JSON.stringify(run);
            const prev = byId.current.get(run.id);
            if (!prev || prev.raw !== raw) {
              byId.current.set(run.id, { raw, run });
              changed = true;
            }
          }
          const alive = new Set(res.all_ids);
          for (const id of byId.current.keys()) {
            if (!alive.has(id)) {
              byId.current.delete(id);
              changed = true;
            }
          }
          // If an id in all_ids isn't cached yet (e.g. switched project), fall back to a full sync.
          const missing = res.all_ids.some((id) => !byId.current.has(id));
          if (missing) {
            seqRef.current = undefined;
            await fetchRuns(true);
            return;
          }
          const sameOrder =
            res.all_ids.length === orderRef.current.length &&
            res.all_ids.every((id, i) => orderRef.current[i] === id);
          if (!changed && sameOrder) return;
          orderRef.current = res.all_ids;
          setData(res.all_ids.map((id) => byId.current.get(id)!.run));
        } else {
          const nextIds: string[] = [];
          const nextMap = new Map<string, { raw: string; run: RunSummary }>();
          const nextList: RunSummary[] = [];
          for (const run of res.runs) {
            nextIds.push(run.id);
            const raw = JSON.stringify(run);
            const prev = byId.current.get(run.id);
            if (prev && prev.raw === raw) {
              nextMap.set(run.id, prev);
              nextList.push(prev.run);
            } else {
              const entry = { raw, run };
              nextMap.set(run.id, entry);
              nextList.push(run);
              changed = true;
            }
          }
          const sameOrder =
            nextIds.length === orderRef.current.length &&
            nextIds.every((id, i) => orderRef.current[i] === id);
          byId.current = nextMap;
          if (!changed && sameOrder) return;
          orderRef.current = nextIds;
          setData(nextList);
        }
      } catch {
        if (generation.current === current) setStatus("error");
      }
    },
    [signedIn],
  );

  const hasActive = useMemo(() => data.some((r) => r.active), [data]);

  useEffect(() => {
    const reset = () => {
      generation.current++;
      seqRef.current = undefined;
      byId.current.clear();
      orderRef.current = [];
      setData([]);
      setStatus("pending");
      void fetchRuns(true);
    };
    reset();
    window.addEventListener("taskmaster-project-changed", reset);
    return () => {
      generation.current++;
      window.removeEventListener("taskmaster-project-changed", reset);
    };
  }, [signedIn, fetchRuns]);

  useEffect(() => {
    if (!signedIn) return;
    const intervalMs = hasActive ? 2500 : 10000;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void fetchRuns(false);
    }, intervalMs);
    const onVis = () => {
      if (document.visibilityState === "visible") void fetchRuns(false);
    };
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [signedIn, hasActive, fetchRuns]);

  const reload = useCallback(() => fetchRuns(true), [fetchRuns]);
  // A8: flags live on the daemon. A toggle reloads the list, and this browser's flags from
  // before move up once the runs they name are listed.
  useEffect(() => setRunsReloader(reload), [reload]);
  useEffect(() => {
    if (data.length) migrateLocalFlags(data);
  }, [data]);
  return { data, status, reload };
}

let cachedSideBots: BotRecord[] = [];
let cachedLiveByBot = new Map<string, string>();

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined") return true;
  if (document.querySelector(".shell.no-motion")) return true;
  return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
}

function SideBots({
  path,
  search,
  signedIn,
  onPick,
  flat,
}: {
  path: string;
  search: string;
  signedIn: boolean;
  onPick: () => void;
  /** Small roster avatars stay flat outside the Bots screen so other screens skip Three.js. */
  flat?: boolean;
}) {
  const [bots, setBots] = useState<BotRecord[]>(() => cachedSideBots);
  const [liveByBot, setLiveByBot] = useState<Map<string, string>>(() => cachedLiveByBot);
  const [newlyAddedIds, setNewlyAddedIds] = useState<Set<string>>(() => new Set());
  const listRef = useRef<HTMLDivElement>(null);
  const seenIdsRef = useRef<Set<string>>(new Set(cachedSideBots.map((b) => b.id)));
  const activeBotId = useMemo(() => {
    if (path !== "/bots") return null;
    return new URLSearchParams(search).get("bot")?.trim() || null;
  }, [path, search]);

  const load = useCallback((force = false) => {
    if (!signedIn) return;
    void api.bots().then(
      (res) => {
        const hadExisting = seenIdsRef.current.size > 0;
        const added: string[] = [];
        for (const b of res.bots) {
          if (hadExisting && !seenIdsRef.current.has(b.id)) {
            added.push(b.id);
          }
          seenIdsRef.current.add(b.id);
        }
        cachedSideBots = res.bots;
        setBots(res.bots);
        if (added.length > 0) {
          setNewlyAddedIds(new Set(added));
        }
      },
      () => {},
    );
    void fetchComputerSessions(force).then(
      (res) => {
        const next = new Map<string, string>();
        for (const s of res.sessions) {
          if (s.status === "needs_human" || s.status === "running") {
            const bid = s.bot_id || "taskmaster-pa";
            if (!next.has(bid) || s.status === "needs_human") {
              next.set(bid, s.status);
            }
          }
        }
        cachedLiveByBot = next;
        setLiveByBot(next);
      },
      () => {},
    );
  }, [signedIn]);

  useEffect(() => {
    load(false);
    const onChanged = () => load(true);
    window.addEventListener("taskmaster-bots-changed", onChanged);
    window.addEventListener("taskmaster-reconnected", onChanged);
    return () => {
      window.removeEventListener("taskmaster-bots-changed", onChanged);
      window.removeEventListener("taskmaster-reconnected", onChanged);
    };
  }, [load]);

  useEffect(() => {
    if (newlyAddedIds.size === 0) return;
    const addedList = [...newlyAddedIds];
    const latestId = addedList[addedList.length - 1];
    if (latestId) {
      const row = listRef.current?.querySelector<HTMLElement>(`[data-bot-id="${CSS.escape(latestId)}"]`);
      if (row) {
        row.scrollIntoView({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "nearest" });
      }
    }
    const timer = window.setTimeout(() => setNewlyAddedIds(new Set()), 360);
    return () => window.clearTimeout(timer);
  }, [newlyAddedIds]);

  useEffect(() => {
    if (!activeBotId || !listRef.current) return;
    const row = listRef.current.querySelector<HTMLElement>(`[data-bot-id="${CSS.escape(activeBotId)}"]`);
    if (row) {
      row.scrollIntoView({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "nearest" });
    }
  }, [activeBotId, bots.length]);

  return (
    <section
      className="side-bots is-focused"
      aria-label="Bots"
      data-testid="bot-roster-rail"
    >
      <div className="side-bots-head">
        <Link to="/bots" className="side-bots-title" onClick={onPick} title="All bots">
          <span>Bots</span>
          {bots.length > 0 && <span className="side-bots-count">{bots.length}</span>}
        </Link>
        <Tip label="New bot" keys="">
          <button
            type="button"
            className="side-bots-add"
            aria-label="Create new bot"
            data-testid="roster-new-bot-btn"
            onClick={() => {
              onPick();
              navigate("/bots?new=1");
            }}
          >
            <Plus size={13} strokeWidth={2} aria-hidden />
          </button>
        </Tip>
      </div>
      <div className="side-bots-list" ref={listRef}>
        {bots.map((b, index) => {
          const picked = activeBotId === b.id;
          const isNew = newlyAddedIds.has(b.id);
          const bm = (b.model_3d || "lumi") as BotModel3D;
          const bc = b.colors ?? DEFAULT_MODEL_COLORS[bm] ?? DEFAULT_MODEL_COLORS.lumi;
          const st = liveByBot.get(b.id);
          return (
            <button
              key={b.id}
              type="button"
              className={`side-bot-row ${picked ? "on" : ""} ${isNew ? "is-entering" : ""}`}
              style={{ "--bot-i": index } as CSSProperties}
              aria-current={picked ? "true" : undefined}
              data-bot-id={b.id}
              data-testid={`bot-roster-${b.id}`}
              onClick={() => {
                onPick();
                navigate(`/bots?bot=${encodeURIComponent(b.id)}`);
              }}
              title={b.name}
            >
              <BotAvatar
                avatar={b.avatar}
                model3d={b.model_3d}
                colors={{ ...bc, bg: "transparent" }}
                name={b.name}
                size={28}
                isMainPa={b.id === "taskmaster-pa"}
                flat={flat}
                interactive={!flat}
                mood={st === "needs_human" ? "listening" : st === "running" ? "thinking" : "idle"}
              />
              <span className="side-bot-row-name clip">{b.name}</span>
              {st && (
                <span
                  className={`comp-dot ${st === "needs_human" ? "comp-dot-needs_human" : "comp-dot-running"}`}
                  aria-label={st === "needs_human" ? "Needs you" : "Working"}
                />
              )}
            </button>
          );
        })}
      </div>
    </section>
  );
}

function SideFooter({ path, onPick, showBots }: { path: string; onPick: () => void; showBots: boolean }) {
  const studio = useStudio();
  const targetBot = studio.waitingComputer?.bot_id || "taskmaster-pa";
  return (
    <div className="side-foot">
      {showBots && (
        <Link
          to={`/bots?bot=${encodeURIComponent(targetBot)}`}
          className={`side-bot-status side-foot-status mood-${studio.mood}`}
          onClick={onPick}
          title={`Status — ${studio.statusLabel}`}
        >
          <span className={`side-status-dot mood-${studio.mood}`} aria-hidden="true" />
          <span className={`side-bot-mood mood-${studio.mood}`}>{studio.statusLabel}</span>
        </Link>
      )}
      <div className="side-foot-icons">
        <div className="side-foot-icon-group">
          {showBots && (
            <Tip label="Floating orb" keys="">
              <button
                type="button"
                className={`side-foot-ico-btn ${path === "/orb" ? "on" : ""}`}
                aria-label="Toggle floating orb"
                onClick={() => {
                  onPick();
                  if (isDesktop()) {
                    void toggleOrbWindow().then(
                      (opened) => {
                        if (opened === null) navigate("/orb");
                      },
                      () => navigate("/orb"),
                    );
                  } else {
                    navigate("/orb");
                  }
                }}
              >
                <Sparkles size={15} strokeWidth={1.6} />
              </button>
            </Tip>
          )}
          <Tip label="Settings" keys={`${MOD} ,`}>
            <Link
              to="/studio/settings"
              className={`side-foot-ico-btn ${path === "/studio/settings" ? "on" : ""}`}
              aria-label="Settings"
              aria-current={path === "/studio/settings" ? "page" : undefined}
              onMouseEnter={preloadSettingsPage}
              onFocus={preloadSettingsPage}
              onClick={onPick}
            >
              <Settings size={15} strokeWidth={1.6} />
            </Link>
          </Tip>
        </div>
      </div>
    </div>
  );
}

function useWaitingComputerSession(signedIn: boolean): {
  waiting: ComputerSession | null;
  clearWaiting: () => void;
} {
  const [waiting, setWaiting] = useState<ComputerSession | null>(null);
  const loadedId = useRef<string | null>(null);

  useEffect(() => {
    if (!signedIn) {
      setWaiting(null);
      loadedId.current = null;
      return;
    }
    let alive = true;
    const poll = (force = false) => {
      if (document.visibilityState !== "visible") return;
      fetchComputerSessions(force)
        .then((res) => {
          if (!alive) return;
          const hit = res.sessions.find((s) => s.status === "needs_human");
          if (!hit) {
            loadedId.current = null;
            setWaiting(null);
            watchComputerHandoff(null);
            return;
          }
          const key = JSON.stringify([hit.id, hit.handoff?.id]);
          if (loadedId.current === key) return;
          loadedId.current = key;
          setWaiting(null);
          void api
            .getComputerSession(hit.id)
            .then((full) => {
              if (!alive || loadedId.current !== key) return;
              if (full.status !== "needs_human" || !full.handoff) {
                loadedId.current = null;
                setWaiting(null);
                watchComputerHandoff(null);
                return;
              }
              setWaiting(full);
              watchComputerHandoff(full);
            })
            .catch(() => {
              if (loadedId.current === key) loadedId.current = null;
            });
        })
        .catch(() => {});
    };
    const initial = window.setTimeout(() => poll(false), 600);
    const interval = window.setInterval(() => {
      if (!document.hidden) poll(true);
    }, 6000);
    const onVis = () => {
      if (document.visibilityState === "visible") poll(true);
    };
    document.addEventListener("visibilitychange", onVis);
    return () => {
      alive = false;
      window.clearTimeout(initial);
      window.clearInterval(interval);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [signedIn]);

  const clearWaiting = useCallback(() => {
    loadedId.current = null;
    setWaiting(null);
    watchComputerHandoff(null);
  }, []);

  return { waiting, clearWaiting };
}

function ComputerInterventionPopup({
  session,
  onResolved,
  onDismiss,
}: {
  session: ComputerSession;
  onResolved: () => void;
  onDismiss: (handoffId: string) => void;
}) {
  const ho = session.handoff;
  const [reply, setReply] = useState("");
  const [busy, setBusy] = useState(false);

  if (!ho) return null;
  const secret = ho.category === "secret";
  const returning = ho.category === "blocked" && !ho.options?.length;
  const canReply = !secret && !returning && !ho.options?.length;
  const openBot = () => navigate(`/bots?bot=${encodeURIComponent(session.bot_id || "taskmaster-pa")}&session=${encodeURIComponent(session.id)}`);

  const submitReply = async (text?: string) => {
    if (busy || secret || !ho.id) return;
    const note = text ?? reply.trim();
    setBusy(true);
    try {
      await api.resumeComputerSession(session.id, note || undefined, { handoff_id: ho.id });
      setReply("");
      onResolved();
      toast(returning ? "Control returned to bot" : "Reply sent");
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) onResolved();
      toast("Could not resume Computer", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const stop = async () => {
    setBusy(true);
    try {
      await api.cancelComputerSession(session.id);
      onResolved();
      toast("Computer session stopped");
    } catch (err) {
      toast("Could not stop session", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <aside
      className="comp-global-popup"
      role="dialog"
      aria-label="Computer needs your input"
      data-testid="computer-handoff-popup"
    >
      <div className="comp-global-popup-head">
        <div className="row gap small">
          <Hand size={14} aria-hidden />
          <span className="strong small">{session.bot_name || "Taskmaster"} asks</span>
          <span className="muted small mono">{ho.category.replace(/_/g, " ")}</span>
        </div>
        <button
          type="button"
          className="icon"
          aria-label="Dismiss popup"
          onClick={() => onDismiss(ho.id)}
        >
          <X size={13} />
        </button>
      </div>

      <div className="comp-global-popup-body">
        <div className="strong small">{ho.reason}</div>
        <div className="muted small">{ho.instructions}</div>
        {secret && <p>Enter secrets on your computer in the bot conversation.</p>}
        {!secret && session.latest_screen && (
          <button
            type="button"
            className="comp-global-popup-shot"
            onClick={openBot}
            title="Open Bot"
          >
            <img
              src={`data:${session.latest_screen.mime};base64,${session.latest_screen.data}`}
              alt="Current desktop context"
            />
          </button>
        )}
      </div>

      {!secret && ho.options && ho.options.length > 0 && (
        <div className="comp-handoff-options">
          {ho.options.map((opt) => (
            <button
              key={opt}
              type="button"
              className="small comp-handoff-opt"
              disabled={busy}
              onClick={() => void submitReply(opt)}
            >
              {opt}
            </button>
          ))}
        </div>
      )}

      <form
        className="comp-global-popup-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (canReply || returning) void submitReply();
        }}
      >
        {canReply && <input
          aria-label="Reply to bot"
          value={reply}
          onChange={(e) => setReply(e.target.value)}
          placeholder="Reply or tell your bot what to do…"
          disabled={busy}
        />}
        <div className="row between gap wrap">
          <div className="row gap">
            <button
              type="button"
              className="ghost small"
              onClick={openBot}
            >
              Open Bot
            </button>
            <button type="button" className="ghost small" disabled={busy} onClick={() => void stop()}>
              <Square size={10} /> Stop
            </button>
          </div>
          {(canReply || returning) && <button type="submit" className="primary small" disabled={busy}>
            <Play size={11} /> {busy ? "Sending…" : returning ? "Return control to bot" : "Done"}
          </button>}
        </div>
      </form>
    </aside>
  );
}

export function App() {
  const path = usePath();
  const search = useSearch();
  const signedIn = useSignedIn();
  const p = usePrefs();
  const motionOn = useMotion();
  const [palette, setPalette] = useState<PaletteState | null>(null);
  const [drawer, setDrawer] = useState(false);
  const closeDrawer = useCallback(() => setDrawer(false), []);
  const narrow = useNarrow();
  const sidebar = useRef<HTMLElement>(null);
  const backdrop = useRef<HTMLDivElement>(null);
  useDrawerSwipe({
    open: drawer,
    enabled: narrow,
    motion: motionOn,
    panelRef: sidebar,
    backdropRef: backdrop,
    onClose: closeDrawer,
  });
  useEffect(() => {
    if (!narrow) closeDrawer();
  }, [narrow, closeDrawer]);
  useEffect(() => {
    if (!drawer) return;
    const opener = document.activeElement;
    const panel = sidebar.current!;
    panel.querySelector<HTMLElement>("button[aria-label='Close navigation']")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeDrawer();
      if (e.key !== "Tab" || !panel.contains(e.target as Node)) return;
      const buttons = Array.from(panel.querySelectorAll<HTMLElement>("a[href],button:not(:disabled),input"))
        .filter((item) => item.getClientRects().length && item.tabIndex >= 0);
      const start = buttons[0], end = buttons.at(-1);
      if (e.target === (e.shiftKey ? start : end)) {
        e.preventDefault();
        (e.shiftKey ? end : start)?.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      if (opener instanceof HTMLElement) opener.focus({ preventScroll: true });
    };
  }, [drawer, closeDrawer]);
  useEffect(() => {
    applySavedCustomTheme();
  }, []);
  useEffect(() => {
    applyLocaleDocument((p.locale ?? "en") as LocaleCode);
  }, [p.locale]);
  const [term, setTerm] = useState(false);
  const [termMounted, setTermMounted] = useState(false);
  const [keys, setKeys] = useState(false);
  const runs = useRuns(signedIn);
  const settings = useSettings();
  const { waiting: waitingComputer, clearWaiting: clearWaitingComputer } = useWaitingComputerSession(signedIn);
  const [dismissedHandoffId, setDismissedHandoffId] = useState<string | null>(null);
  const { interactions: waitingInteractions, refreshInteractions } = useWaitingRunInteractions(signedIn, runs.data);
  const [dismissedInteractionIds, setDismissedInteractionIds] = useState<Set<string>>(() => new Set());

  useEffect(() => {
    const dark = signedIn && p.theme === "dark";
    document.documentElement.classList.toggle("theme-dark", dark);
    const scale = p.fontScale ?? 14;
    document.documentElement.style.fontSize = `${scale}px`;
    document.documentElement.classList.toggle("finish-gold", signedIn && !dark && p.lightFinish === "gold");
    document.documentElement.classList.toggle("surface-slate", dark && p.surfaceTone === "slate");
    const color = dark ? getComputedStyle(document.documentElement).getPropertyValue("--bg").trim() : "#ffffff";
    document.querySelector('meta[name="theme-color"]')?.setAttribute("content", color);
  }, [p.theme, p.lightFinish, p.surfaceTone, p.fontScale, signedIn]);

  useEffect(() => {
    if (signedIn && path === "/signed-in") navigate("/", true);
    // A pairing link opened in a browser that is already signed in: leave the link unused,
    // so another device can still take it.
    if (signedIn && path === "/pair") {
      const had = new URLSearchParams(window.location.hash.slice(1)).has("code");
      // After this render's effects, so the router is already listening on a first load.
      window.setTimeout(() => navigate("/", true), 0);
      if (had) toast("Already paired", "This browser is signed in. The link was not used, so another device can still open it.", 6000);
    }
  }, [signedIn, path]);

  useEffect(() => {
    if (runs.data) watchRuns(runs.data);
  }, [runs.data]);

  useLastProject(signedIn ? settings.data?.project : undefined);

  const toggleTerm = useCallback(() => {
    setTermMounted(true);
    setTerm((t) => !t);
  }, []);
  useOn("terminal-toggle", toggleTerm);
  useOn("shortcuts", () => setKeys(true));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const k = e.key.toLowerCase();
      if (mod && !e.shiftKey && k === "z") {
        // An Undo on screen wins, even inside the composer.
        if (undoLatest()) {
          e.preventDefault();
          e.stopPropagation();
        }
        return;
      }
      if (mod && k === "k") {
        e.preventDefault();
        setPalette((s) => (s ? null : { open: true, mode: "all" }));
        return;
      }
      // Command-J on a Mac, Ctrl-J elsewhere; it works from inside the terminal too.
      if (mod && !e.shiftKey && k === "j") {
        e.preventDefault();
        toggleTerm();
        return;
      }
      if (mod && k === ",") {
        e.preventDefault();
        navigate("/studio/settings");
        return;
      }
      if (mod && e.shiftKey && k === "e") {
        e.preventDefault();
        if (path.startsWith("/runs/") && path !== "/runs/new") emit("files-toggle", null);
        else navigate("/files");
        return;
      }
      if (typing(e.target)) return;
      if (e.key === "/" && !mod) {
        e.preventDefault();
        setPalette({ open: true, mode: "slash" });
        return;
      }
      if (e.key === "?" && !mod) {
        e.preventDefault();
        setKeys(true);
        return;
      }
      if (k === "n" && !mod && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        navigate("/runs/new");
        return;
      }
      const list = ordered(runs.data ?? [], prefs().showArchived);
      if (e.altKey && !mod && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        const here = list.findIndex((x) => path === `/runs/${encodeURIComponent(x.run.id)}`);
        const next = list[here < 0 ? 0 : Math.max(0, Math.min(list.length - 1, here + (e.key === "ArrowDown" ? 1 : -1)))]?.run;
        if (next) {
          e.preventDefault();
          navigate(`/runs/${encodeURIComponent(next.id)}`);
        }
        return;
      }
      if (mod && /^[1-9]$/.test(e.key)) {
        const run = list[Number(e.key) - 1]?.run;
        if (run) {
          e.preventDefault();
          navigate(`/runs/${encodeURIComponent(run.id)}`);
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [runs.data, path, toggleTerm]);

  const runsState = useMemo(() => ({ runs: runs.data, status: runs.status, reload: runs.reload }), [runs.data, runs.status, runs.reload]);
  const studioState = useMemo<StudioState>(() => {
    const list = runs.data ?? [];
    const needsYouCount = list.filter((r) => groupOf(r) === "Needs you").length;
    const workingCount = list.filter((r) => groupOf(r) === "Working").length;
    const latestUnread = ordered(list, prefs().showArchived).find((x) => isRunUnread(x.run, p.seenRuns))?.run;

    let mood: BotMood = "idle";
    let statusLabel = "Ready";
    if (waitingComputer?.handoff || needsYouCount > 0) {
      mood = "listening";
      statusLabel = "Needs you";
    } else if (workingCount > 0) {
      mood = "thinking";
      statusLabel = `${workingCount} working`;
    } else if (latestUnread?.phase === "failed") {
      mood = "error";
      statusLabel = "Check error";
    } else if (latestUnread?.phase === "done") {
      mood = "done";
      statusLabel = "Done";
    }
    return { mood, statusLabel, waitingComputer, clearWaitingComputer };
  }, [runs.data, p.seenRuns, waitingComputer, clearWaitingComputer]);
  const [splitPath, setSplitPath] = useState<string | null>(null);

  const toggleSplit = useCallback(() => {
    if (!narrow) setSplitPath((cur) => (cur ? null : path === "/files" ? "/reviews" : "/files"));
  }, [path, narrow]);

  useEffect(() => {
    const onSplitKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.shiftKey && (e.key === "\\" || e.key === "|")) {
        e.preventDefault();
        toggleSplit();
      }
    };
    window.addEventListener("keydown", onSplitKey);
    return () => window.removeEventListener("keydown", onSplitKey);
  }, [toggleSplit]);

  const project = projectName(settings.data?.project);
  const crumbs = crumbsFor(path, project);
  const inAdeStudio = isAdePath(path);
  const adeOpen = Boolean(p.showCoding) || inAdeStudio;
  const showGit = inAdeStudio && path !== "/runs";
  const showBots = p.showBots !== false;
  const quickActive = showBots ? path === "/routines" : runsActive(path);
  const devicesActive = path === "/connect" || path.startsWith("/connect/");
  const toggleAdeStudio = () => {
    if (adeOpen) {
      setPrefs({ showCoding: false });
      if (inAdeStudio) {
        closeDrawer();
        navigate("/");
      }
    } else {
      setPrefs({ showCoding: true });
      if (!inAdeStudio) {
        closeDrawer();
        navigate("/runs");
      }
    }
  };
  const shareId = /^\/share\/([^/]+)$/.exec(path)?.[1];
  if (shareId) {
    return (
      <Suspense fallback={<BootScreenLoader label="Opening shared run…" />}>
        <SharedRunLazy id={decodeURIComponent(shareId)} />
      </Suspense>
    );
  }
  if (!signedIn) {
    return (
      <Suspense fallback={<BootScreenLoader label="Connecting to studio…" />}>
        <SignInLazy />
      </Suspense>
    );
  }
  if (path === "/orb") {
    return (
      <Suspense fallback={null}>
        <OrbCompanionLazy />
      </Suspense>
    );
  }

  return (
    <TipProvider>
      <StudioContext.Provider value={studioState}>
        <RunsContext.Provider value={runsState}>
          <div className={`shell theme-${p.theme} ${p.theme === "light" && p.lightFinish === "gold" ? "finish-gold" : ""} surface-${p.surfaceTone ?? "obsidian"} mode-${p.workspaceMode ?? "studio"} density-${p.density} ${motionOn ? "" : "no-motion"} ${term ? "term-open" : ""} ${isDesktop() && isMac ? "desktop-mac" : ""}`}>
            <TitleBar
              crumbs={crumbs}
              onPalette={() => setPalette({ open: true, mode: "all" })}
              onTerminal={toggleTerm}
              onMenu={() => setDrawer(!drawer)}
              terminalOpen={term}
              narrow={narrow}
              menuOpen={drawer}
              splitOpen={splitPath !== null}
              onToggleSplit={narrow || !inAdeStudio ? undefined : toggleSplit}
              showGit={showGit}
              extra={/^\/runs\/(?!new$)[^/]+/.test(path) ? <RunBar /> : null}
            />
            <aside ref={sidebar} inert={narrow && !drawer} className={`side ${drawer ? "open" : ""} ${!inAdeStudio ? "side-no-gallery" : ""}`} aria-label="Main">
              <div className="side-brand-row">
                <Link to="/" className="brand side-brand" onClick={() => setDrawer(false)}>
                  <BotAvatar
                    model3d="chad"
                    colors={DEFAULT_MODEL_COLORS.chad}
                    name="Taskmaster"
                    size={26}
                    isMainPa
                    flat
                    interactive
                    mood={studioState.mood}
                    className="side-brand-mark"
                  />
                  <span>Taskmaster</span>
                </Link>
                {narrow && <button type="button" className="icon" aria-label="Close navigation" onClick={closeDrawer}><X size={18} /></button>}
                {inAdeStudio ? (
                  <Tip label="New run" keys="N">
                    <Link
                      to="/runs/new"
                      className={`side-new-run-btn ${path === "/runs/new" ? "on" : ""}`}
                      aria-label="New run"
                      onClick={() => setDrawer(false)}
                    >
                      <Plus size={14} strokeWidth={2} aria-hidden />
                    </Link>
                  </Tip>
                ) : (
                  <Tip label="New bot" keys="">
                    <Link
                      to="/bots?new=1"
                      className="side-new-run-btn"
                      aria-label="New bot"
                      onClick={() => setDrawer(false)}
                    >
                      <Plus size={14} strokeWidth={2} aria-hidden />
                    </Link>
                  </Tip>
                )}
              </div>
              <div className="side-search">
                <button className="palette-hint" onClick={() => setPalette({ open: true, mode: "all" })}>
                  <Search size={13} strokeWidth={1.7} />
                  <span>Search</span>
                  <kbd>{MOD} K</kbd>
                </button>
              </div>
              <Navigation
                path={path}
                showBots={showBots}
                adeOpen={adeOpen}
                onToggleAde={toggleAdeStudio}
                onPick={closeDrawer}
              />
              {showBots && !inAdeStudio && <SideBots path={path} search={search} signedIn={signedIn} onPick={closeDrawer} flat={path !== "/" && path !== "/bots" && !path.startsWith("/bots/")} />}
              {inAdeStudio && <RunList runs={runs.data} path={path} onPick={closeDrawer} />}
              <SideFooter path={path} onPick={closeDrawer} showBots={showBots} />
            </aside>
            {narrow && <div ref={backdrop} className={`drawer-back ${drawer ? "open" : ""}`} onClick={() => setDrawer(false)} aria-hidden="true" />}
            <main className="main" inert={drawer}>
              <ConnectionBanner />
              {splitPath && !narrow ? (
                <Suspense fallback={<RouteLoader label="Opening split pane…" />}>
                  <SplitWorkspaceLazy
                    path={path}
                    splitPath={splitPath}
                    setSplitPath={setSplitPath}
                    runs={runs.data}
                    renderPage={(targetPath) => <Page path={targetPath} />}
                  />
                </Suspense>
              ) : (
                <div key={path === "/runs/new" || path === "/runs" ? "/" : path} className="route">
                  <Page path={path} />
                </div>
              )}
            </main>
            <nav inert={drawer} className="mobile-bottom-bar" aria-label="Quick navigation">
              <Link
                to="/"
                aria-current={botsActive(path) ? "page" : undefined}
                className={`mbar-item ${botsActive(path) ? "on" : ""}`}
                onClick={closeDrawer}
              >
                <TaskmasterMark size={20} />
                <span>Bots</span>
                {waitingComputer?.handoff && <span className="nav-alert-dot" aria-label="Needs your input" />}
              </Link>
              <Link to={showBots ? "/routines" : "/runs"} aria-current={quickActive ? "page" : undefined}
                className={`mbar-item ${quickActive ? "on" : ""}`} onClick={closeDrawer}>
                {showBots ? <Clock size={17} /> : <LayoutGrid size={17} />}
                <span>{showBots ? "Routines" : "Runs"}</span>
              </Link>
              <Link to="/inbox" className={`mbar-item ${path === "/inbox" ? "on" : ""}`}
                aria-current={path === "/inbox" ? "page" : undefined} onClick={closeDrawer}>
                <Inbox size={17} />
                <span>Inbox</span>
              </Link>
              <Link
                to="/connect"
                aria-current={devicesActive ? "page" : undefined}
                className={`mbar-item ${devicesActive ? "on" : ""}`}
                onClick={closeDrawer}
              >
                <Laptop size={16} strokeWidth={1.7} />
                <span>Devices</span>
              </Link>
              <button
                type="button"
                className="mbar-item"
                onClick={() => {
                  closeDrawer();
                  setPalette({ open: true, mode: "all" });
                }}
              >
                <Search size={16} strokeWidth={1.7} />
                <span>Search</span>
              </button>
            </nav>
            {termMounted && <QuickTerminal open={term} onClose={() => setTerm(false)} />}
            {palette && (
              <Suspense fallback={null}>
                <PaletteLazy state={palette} onClose={() => setPalette(null)} />
              </Suspense>
            )}
            {keys && (
              <Suspense fallback={null}>
                <ShortcutsLazy open={keys} onOpenChange={setKeys} />
              </Suspense>
            )}
            <ContextMenu />
            <ConfirmDialog />
            {waitingComputer?.handoff &&
              !(path === "/bots" && new URLSearchParams(search).get("bot") === (waitingComputer.bot_id || "taskmaster-pa")) &&
              dismissedHandoffId !== waitingComputer.handoff.id && (
              <ComputerInterventionPopup
                key={waitingComputer.handoff.id}
                session={waitingComputer}
                onResolved={clearWaitingComputer}
                onDismiss={setDismissedHandoffId}
              />
            )}
            {(() => {
              const runMatch = path.match(/^\/runs\/([^/?#]+)/);
              const currentRunId = runMatch ? decodeURIComponent(runMatch[1]!) : undefined;
              const candidate =
                waitingInteractions.find((it) => !dismissedInteractionIds.has(it.id) && it.kind === "secret") ??
                waitingInteractions.find((it) => !dismissedInteractionIds.has(it.id) && it.run !== currentRunId);
              if (!candidate) return null;
              return (
                <RunInteractionPopup
                  key={candidate.id}
                  item={candidate}
                  currentRunId={currentRunId}
                  onResolved={() => refreshInteractions()}
                  onDismiss={(dismissId) =>
                    setDismissedInteractionIds((prev) => {
                      const next = new Set(prev);
                      next.add(dismissId);
                      return next;
                    })
                  }
                />
              );
            })()}
            <Toasts theme={p.theme} />
          </div>
        </RunsContext.Provider>
      </StudioContext.Provider>
    </TipProvider>
  );
}
