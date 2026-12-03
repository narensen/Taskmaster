import { Suspense, lazy, memo, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import * as Popover from "@radix-ui/react-popover";
import { useQuery } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Archive,
  ArchiveRestore,
  BarChart2,
  BookOpen,
  Bug,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronsUpDown,
  Circle,
  CircleAlert,
  CircleCheck,
  CircleDot,
  CircleX,
  Compass,
  Cpu,
  FolderGit2,
  FolderPlus,
  FolderTree,
  GitBranch,
  GitMerge,
  GitPullRequest,
  Hand,
  LayoutGrid,
  Monitor,
  Pin,
  PinOff,
  Play,
  Plug,
  Plus,
  Puzzle,
  Search,
  Settings,
  Square,
  Trash2,
  X,
  type LucideIcon,
} from "lucide-react";
import { api, setToken, token, tokenFromRedirect, type ComputerSession, type RunSummary } from "./api";
import { requestClone } from "./commands";
import { Link, match, navigate, usePath } from "./router";
import { Gallery } from "./pages/Gallery";
import { SignIn } from "./pages/SignIn";
import { ConfirmDialog, ContextMenu, Toasts, confirmDialog, emit, openMenu, toast, undoLatest, useOn, type Chip } from "./overlay";
import { openRunInEditor } from "./paths";
import type { PaletteState } from "./palette";
import { openProject } from "./openProject";
import { isRunUnread, markRunSeen, prefs, setPrefs, useMotion, usePrefs } from "./prefs";
import { MachineRuns } from "./shell/Machines";
import { RunsContext, flagsOf, migrateLocalFlags, ordered, setRunsReloader, toggleFlag, type Group } from "./runs";
import { phaseLabel, shortSpan, usd } from "./format";
import { readFile } from "./composer";
import { typing } from "./keys";
import { RunBar } from "./run/Meter";
import { TitleBar, type Crumb } from "./shell/TitleBar";
import { ConnectionBanner } from "./shell/Connection";
import { QuickTerminal } from "./lazy";
import { Tip, TipProvider } from "./components/Tip";
import { keys as qk, prefetchRun, prefetchSettings, useSettings } from "./query";
import { watchComputerHandoff, watchRuns } from "./notify";
import { MOD, isDesktop, isMac } from "./desktop";

const PaletteLazy = lazy(() => import("./palette").then((m) => ({ default: m.Palette })));
const ShortcutsLazy = lazy(() => import("./shell/Shortcuts").then((m) => ({ default: m.Shortcuts })));

export { typing };

type NavItem = { to: string; label: string; icon: LucideIcon; active?: (p: string) => boolean };

const PRIMARY_NAV: NavItem[] = [
  { to: "/", label: "Gallery", icon: LayoutGrid, active: (p) => p === "/" || p === "/runs" },
  { to: "/runs/new", label: "New run", icon: Plus },
  { to: "/computer", label: "Computer", icon: Monitor },
  { to: "/files", label: "Files", icon: FolderTree },
];

const WORKSPACE_NAV: NavItem[] = [
  { to: "/reviews", label: "Reviews", icon: GitPullRequest },
  { to: "/knowledge", label: "Knowledge", icon: Compass },
  { to: "/dictionary", label: "Dictionary", icon: BookOpen },
  { to: "/errorography", label: "Errorography", icon: Bug },
  { to: "/skills", label: "Skills", icon: Puzzle },
  { to: "/providers", label: "Providers", icon: Cpu },
  { to: "/connect", label: "Connect", icon: Plug },
];

/** Files dropped on a run card wait here for that run's composer. */
const waiting = new Map<string, Chip[]>();
export function takeAttachments(run: string): Chip[] {
  const list = waiting.get(run) ?? [];
  waiting.delete(run);
  return list;
}
export async function dropOnRun(run: string, files: FileList) {
  const chips = await Promise.all([...files].map(readFile));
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
// the home screen draws. Once the app is idle the rest is fetched, so later switches do not wait.
const loaders = {
  dictionary: () => import("./pages/Dictionary"),
  errorography: () => import("./pages/Errorography"),
  knowledge: () => import("./pages/Knowledge"),
  newRun: () => import("./pages/NewRun"),
  computer: () => import("./pages/Computer"),
  reviews: () => import("./pages/Reviews"),
  run: () => import("./pages/RunView"),
  providers: () => import("./pages/Providers"),
  skills: () => import("./pages/Skills"),
  settings: () => import("./pages/Settings"),
  connect: () => import("./pages/Connect"),
  files: () => import("./pages/Files"),
  race: () => import("./pages/Race"),
};
const Dictionary = lazy(() => loaders.dictionary().then((m) => ({ default: m.Dictionary })));
const Errorography = lazy(() => loaders.errorography().then((m) => ({ default: m.Errorography })));
const Knowledge = lazy(() => loaders.knowledge().then((m) => ({ default: m.Knowledge })));
const NewRun = lazy(() => loaders.newRun().then((m) => ({ default: m.NewRun })));
const ComputerPage = lazy(() => loaders.computer().then((m) => ({ default: m.Computer })));
const Reviews = lazy(() => loaders.reviews().then((m) => ({ default: m.Reviews })));
const ReviewView = lazy(() => loaders.reviews().then((m) => ({ default: m.ReviewView })));
const RunView = lazy(() => loaders.run().then((m) => ({ default: m.RunView })));
const Providers = lazy(() => loaders.providers().then((m) => ({ default: m.Providers })));
const Skills = lazy(() => loaders.skills().then((m) => ({ default: m.Skills })));
const SettingsPage = lazy(() => loaders.settings().then((m) => ({ default: m.Settings })));
const ConnectPage = lazy(() => loaders.connect().then((m) => ({ default: m.Connect })));
const Files = lazy(() => loaders.files().then((m) => ({ default: m.Files })));
const RacePage = lazy(() => loaders.race().then((m) => ({ default: m.Race })));

function preloadSettingsPage() {
  void loaders.settings().catch(() => undefined);
  prefetchSettings();
}

function usePrefetchScreens() {
  useEffect(() => {
    const go = () => {
      void loaders.run().catch(() => undefined);
      void loaders.newRun().catch(() => undefined);
      void loaders.settings().catch(() => undefined);
      void loaders.computer().catch(() => undefined);
      prefetchSettings();
    };
    if ("requestIdleCallback" in window) {
      const handle = window.requestIdleCallback(go, { timeout: 2000 });
      return () => window.cancelIdleCallback(handle);
    }
    const handle = globalThis.setTimeout(go, 900);
    return () => globalThis.clearTimeout(handle);
  }, []);
}

function Page({ path }: { path: string }) {
  return (
    <Suspense fallback={<div className="page" aria-busy="true" />}>
      <Screen path={path} />
    </Suspense>
  );
}

function Screen({ path }: { path: string }) {
  let params: Record<string, string> | null;
  if (path === "/" || path === "/runs" || path === "/pair") return <Gallery />;
  if (path === "/runs/new") return <NewRun />;
  if (path === "/computer") return <ComputerPage />;
  if (path === "/files") return <Files />;
  if (path === "/knowledge") return <Knowledge />;
  if ((params = match(path, "/runs/:id"))) return <RunView key={params.id} id={params.id!} />;
  if (path === "/dictionary") return <Dictionary />;
  if (path === "/errorography") return <Errorography />;
  if (path === "/reviews") return <Reviews />;
  if ((params = match(path, "/reviews/:id"))) return <ReviewView id={params.id!} />;
  if ((params = match(path, "/races/:id"))) return <RacePage key={params.id} id={params.id!} />;
  if (path === "/providers") return <Providers />;
  if (path === "/skills") return <Skills />;
  if (path === "/settings") return <SettingsPage />;
  if (path === "/connect") return <ConnectPage />;
  return (
    <div className="page">
      <h1>Nothing here</h1>
      <p>
        <Link to="/">Back to the gallery</Link>
      </p>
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
  "/computer": "Computer",
  "/files": "Files",
  "/knowledge": "Knowledge Hub",
  "/dictionary": "Dictionary",
  "/errorography": "Errorography",
  "/reviews": "Reviews",
  "/providers": "Providers",
  "/skills": "Skills",
  "/settings": "Settings",
  "/connect": "Connect",
};

/** Project, then the run or page: parents dimmed, the current one in full ink. */
function crumbsFor(path: string, project: string): Crumb[] {
  const home: Crumb = { label: project, to: "/" };
  if (path === "/" || path === "/runs") return [home, { label: "Gallery" }];
  if (PAGE_NAMES[path]) return [home, { label: PAGE_NAMES[path]! }];
  if (path.startsWith("/runs/")) return [home, { label: "Runs", to: "/" }, { label: decodeURIComponent(path.slice("/runs/".length)) }];
  if (path.startsWith("/reviews/")) return [home, { label: "Reviews", to: "/reviews" }, { label: decodeURIComponent(path.slice("/reviews/".length)) }];
  if (path.startsWith("/races/")) return [home, { label: "Runs", to: "/" }, { label: `Race ${decodeURIComponent(path.slice("/races/".length))}` }];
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
      <span className="needs-pill" title={run.state_reason ?? "Needs your attention"}>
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
  const unread = !on && isRunUnread(run, p.seenRuns);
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
      if (on) navigate("/");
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
      <Link to={`/runs/${encodeURIComponent(run.id)}`} className="runrow-link" onClick={() => { markRunSeen(run); onPick(); }} aria-current={on ? "page" : undefined}>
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
        <button className="icon" title="Delete run" aria-label="Delete run" onClick={() => void removeRun()}>
          <Trash2 size={13} />
        </button>
      </span>
    </div>
  );
});

const RunList = memo(function RunList({ runs, path, onPick }: { runs: RunSummary[]; path: string; onPick: () => void }) {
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
  type Item = { kind: "head"; group: Group } | { kind: "run"; run: RunSummary; group: Group; i: number };
  const items: Item[] = [];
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

  const virtual = useVirtualizer({
    count: items.length,
    getScrollElement: () => scroller.current,
    estimateSize: (i) => (items[i]?.kind === "head" ? 30 : 40),
    overscan: 10,
    enabled: list.length > VIRTUAL_AFTER,
  });

  return (
    <div className="runlist" ref={scroller}>
      {list.length === 0 ? (
        <div className="runlist-empty">Runs you start show up here.</div>
      ) : list.length > VIRTUAL_AFTER ? (
        <div style={{ height: virtual.getTotalSize(), position: "relative" }}>
          {virtual.getVirtualItems().map((v) => {
            const item = items[v.index]!;
            return (
              <div key={item.kind === "head" ? `h:${item.group}` : item.run.id} ref={virtual.measureElement} data-index={v.index} className="vrow" style={{ transform: `translateY(${v.start}px)` }}>
                {item.kind === "head" ? head(item.group) : <RunRow run={item.run} group={item.group} i={item.i} on={isOn(item.run)} clock={clocks[item.run.id]} onPick={onPick} />}
              </div>
            );
          })}
        </div>
      ) : (
        <ul>
          {items.map((item) => (
            <li key={item.kind === "head" ? `h:${item.group}` : item.run.id}>
              {item.kind === "head" ? head(item.group) : <RunRow run={item.run} group={item.group} i={item.i} on={isOn(item.run)} clock={clocks[item.run.id]} onPick={onPick} />}
            </li>
          ))}
        </ul>
      )}
      <MachineRuns signedIn />
      <label className="check small">
        <input type="checkbox" checked={p.showArchived} onChange={(e) => setPrefs({ showArchived: e.target.checked })} />
        Show archived
      </label>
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
          if (hit) openProject(hit.path, hit.name);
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
      try {
        const res = await api.runsDelta(full ? undefined : seqRef.current);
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
          for (const id of [...byId.current.keys()]) {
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
        // Connection banner handles offline state; next tick retries.
      }
    },
    [signedIn],
  );

  const hasActive = useMemo(() => data.some((r) => r.active), [data]);

  useEffect(() => {
    seqRef.current = undefined;
    void fetchRuns(true);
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
  return { data, reload };
}

const UsageMeter = memo(function UsageMeter({ signedIn }: { signedIn: boolean }) {
  const [items, setItems] = useState<
    {
      provider: string;
      window_5h?: { pct: number; resets_at?: string };
      window_7d?: { pct: number; resets_at?: string };
      warning: boolean;
    }[]
  >([]);

  useEffect(() => {
    if (!signedIn) return;
    let alive = true;
    const load = () => {
      if (document.visibilityState !== "visible") return;
      api
        .providerUsage()
        .then((res) => {
          if (alive) setItems(res.usage ?? []);
        })
        .catch(() => {});
    };
    const initial = window.setTimeout(load, 1200);
    const interval = window.setInterval(load, 30_000);
    return () => {
      alive = false;
      window.clearTimeout(initial);
      window.clearInterval(interval);
    };
  }, [signedIn]);

  if (!items.length) return null;
  return (
    <div className="usage-meter" aria-label="Provider usage">
      {items.map((u) => {
        const w5 = u.window_5h ? `${Math.round(u.window_5h.pct)}%` : null;
        const w7 = u.window_7d ? `${Math.round(u.window_7d.pct)}%` : null;
        const tip = [
          u.window_5h ? `5h: ${Math.round(u.window_5h.pct)}%${u.window_5h.resets_at ? ` (resets ${u.window_5h.resets_at})` : ""}` : null,
          u.window_7d ? `7d: ${Math.round(u.window_7d.pct)}%${u.window_7d.resets_at ? ` (resets ${u.window_7d.resets_at})` : ""}` : null,
          u.warning ? "Near limit (Auto routes away)" : null,
        ]
          .filter(Boolean)
          .join(" · ");
        return (
          <div key={u.provider} className={`usage-pill ${u.warning ? "warn" : ""}`} title={tip} data-warning={u.warning ? "true" : undefined}>
            <span className="usage-name">{u.provider}</span>
            <span className="usage-vals mono">
              {w5 && <span>5h {w5}</span>}
              {w7 && <span>7d {w7}</span>}
            </span>
          </div>
        );
      })}
    </div>
  );
});

function projectGlyph(name: string): string {
  const clean = name.trim();
  const ch = clean.charAt(0).toUpperCase();
  return /[A-Z0-9]/.test(ch) ? ch : "P";
}

function SideFooter({
  project,
  projectPath,
  path,
  onPick,
}: {
  project: string;
  projectPath: string | undefined;
  path: string;
  onPick: () => void;
}) {
  const [open, setOpen] = useState(false);
  const projects = useQuery({
    queryKey: qk.projects,
    queryFn: api.projects,
    staleTime: 30_000,
    enabled: open,
  });

  const switchProject = (targetPath: string, targetName: string, current: boolean) => {
    setOpen(false);
    onPick();
    if (current) {
      navigate("/");
    } else {
      openProject(targetPath, targetName);
    }
  };

  return (
    <div className="side-foot">
      <Popover.Root open={open} onOpenChange={setOpen} modal={false}>
        <Popover.Trigger asChild>
          <button
            type="button"
            className={`side-proj-btn ${open ? "on" : ""}`}
            aria-label={`Project: ${project}. Switch project`}
            title={projectPath ?? project}
            data-testid="project-switcher"
          >
            <span className="side-proj-ico" aria-hidden>
              {projectGlyph(project)}
            </span>
            <span className="side-proj-name clip">{project}</span>
            <ChevronsUpDown size={12} className="side-proj-chev" aria-hidden />
          </button>
        </Popover.Trigger>
        {open && (
          <Popover.Portal>
            <Popover.Content asChild side="top" align="start" sideOffset={8} collisionPadding={12} sticky="always">
              <div className="pop side-proj-pop" role="dialog" aria-label="Switch project">
                <div className="pop-label row between">
                  <span>Projects</span>
                  {projects.data && <span className="mono">{projects.data.projects.length}</span>}
                </div>
                <div className="side-proj-list" role="listbox" aria-label="Workspace projects">
                  {projects.isPending && !projects.data ? (
                    <div className="side-proj-empty small muted">Loading workspace…</div>
                  ) : (projects.data?.projects ?? []).length === 0 ? (
                    <div className="side-proj-empty small muted">No git repositories found in workspace.</div>
                  ) : (
                    (projects.data?.projects ?? []).map((proj) => (
                      <button
                        key={proj.path}
                        type="button"
                        role="option"
                        aria-selected={proj.current}
                        className={`pop-item side-proj-item ${proj.current ? "is-current" : ""}`}
                        onClick={() => switchProject(proj.path, proj.name, proj.current)}
                        title={proj.path}
                      >
                        <span className="side-proj-ico small" aria-hidden>
                          {projectGlyph(proj.name)}
                        </span>
                        <span className="side-proj-meta">
                          <span className="side-proj-item-name clip">{proj.name}</span>
                          <span className="side-proj-item-path clip mono">{proj.path}</span>
                        </span>
                        {proj.current && <Check size={13} className="side-proj-check" aria-hidden />}
                      </button>
                    ))
                  )}
                </div>
                <div className="side-proj-foot">
                  <button
                    type="button"
                    className="pop-item"
                    onClick={() => {
                      setOpen(false);
                      onPick();
                      navigate("/");
                    }}
                  >
                    <FolderPlus size={13} aria-hidden />
                    <span>New project</span>
                  </button>
                  <button
                    type="button"
                    className="pop-item"
                    onClick={() => {
                      setOpen(false);
                      onPick();
                      requestClone();
                    }}
                  >
                    <FolderGit2 size={13} aria-hidden />
                    <span>Clone repository</span>
                  </button>
                </div>
              </div>
            </Popover.Content>
          </Popover.Portal>
        )}
      </Popover.Root>

      <div className="side-foot-icons">
        <div className="side-foot-icon-group">
          <Tip label="Settings" keys={`${MOD} ,`}>
            <Link
              to="/settings"
              className={`side-foot-ico-btn ${path === "/settings" || path.startsWith("/settings/") ? "on" : ""}`}
              aria-label="Settings"
              aria-current={path === "/settings" || path.startsWith("/settings/") ? "page" : undefined}
              onMouseEnter={preloadSettingsPage}
              onFocus={preloadSettingsPage}
              onClick={onPick}
            >
              <Settings size={15} strokeWidth={1.6} />
            </Link>
          </Tip>
          <Tip label="Connect & source control">
            <Link
              to="/connect"
              className={`side-foot-ico-btn ${path === "/connect" ? "on" : ""}`}
              aria-label="Connect"
              aria-current={path === "/connect" ? "page" : undefined}
              onClick={onPick}
            >
              <GitBranch size={15} strokeWidth={1.6} />
            </Link>
          </Tip>
          <Tip label="Files" keys={`${MOD} ⇧ E`}>
            <Link
              to="/files"
              className={`side-foot-ico-btn ${path === "/files" ? "on" : ""}`}
              aria-label="Files"
              aria-current={path === "/files" ? "page" : undefined}
              onClick={onPick}
            >
              <FolderTree size={15} strokeWidth={1.6} />
            </Link>
          </Tip>
          <Tip label="Scorecard & operations">
            <Link
              to="/settings?tab=operations"
              className="side-foot-ico-btn"
              aria-label="Scorecard and operations"
              onMouseEnter={preloadSettingsPage}
              onClick={onPick}
            >
              <BarChart2 size={15} strokeWidth={1.6} />
            </Link>
          </Tip>
        </div>
        <Tip label="New run" keys="N">
          <Link
            to="/runs/new"
            className={`side-foot-circle ${path === "/runs/new" ? "on" : ""}`}
            aria-label="Start new run"
            onClick={onPick}
          >
            <Plus size={14} strokeWidth={1.8} />
          </Link>
        </Tip>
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
    const poll = () => {
      if (document.visibilityState !== "visible") return;
      api
        .computerSessions()
        .then((res) => {
          if (!alive) return;
          const hit = res.sessions.find((s) => s.status === "needs_human");
          if (!hit) {
            loadedId.current = null;
            setWaiting(null);
            watchComputerHandoff(null);
            return;
          }
          if (loadedId.current === hit.id) return;
          loadedId.current = hit.id;
          void api
            .getComputerSession(hit.id)
            .then((full) => {
              if (!alive) return;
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
              loadedId.current = null;
            });
        })
        .catch(() => {});
    };
    const initial = window.setTimeout(poll, 1800);
    const interval = window.setInterval(poll, 3500);
    const onVis = () => {
      if (document.visibilityState === "visible") poll();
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

  const submitReply = async (text?: string) => {
    const note = text !== undefined ? text : reply.trim();
    setBusy(true);
    try {
      await api.resumeComputerSession(session.id, note || undefined);
      setReply("");
      onResolved();
      toast("Reply sent to Computer");
    } catch (err) {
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
          <span className="strong small">Computer asks</span>
          <span className="comp-handoff-pill mono">{ho.category.replace(/_/g, " ")}</span>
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
        {session.latest_screen && (
          <button
            type="button"
            className="comp-global-popup-shot"
            onClick={() => navigate("/computer")}
            title="Open Computer view"
          >
            <img
              src={`data:${session.latest_screen.mime};base64,${session.latest_screen.data}`}
              alt="Current desktop context"
            />
          </button>
        )}
      </div>

      {ho.options && ho.options.length > 0 && (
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
          void submitReply();
        }}
      >
        <input
          value={reply}
          onChange={(e) => setReply(e.target.value)}
          placeholder="Reply or tell Computer what to do…"
          disabled={busy}
        />
        <div className="row between gap wrap">
          <div className="row gap">
            <button type="button" className="ghost small" onClick={() => navigate("/computer")}>
              Open Computer
            </button>
            <button type="button" className="ghost small" disabled={busy} onClick={() => void stop()}>
              <Square size={10} /> Stop
            </button>
          </div>
          <button type="submit" className="primary small" disabled={busy}>
            <Play size={11} /> {busy ? "Sending…" : "Done"}
          </button>
        </div>
      </form>
    </aside>
  );
}

export function App() {
  const path = usePath();
  const signedIn = useSignedIn();
  const p = usePrefs();
  const motionOn = useMotion();
  const [palette, setPalette] = useState<PaletteState | null>(null);
  const [drawer, setDrawer] = useState(false);
  const closeDrawer = useCallback(() => setDrawer(false), []);
  const onWorkspaceRoute = WORKSPACE_NAV.some((item) => path === item.to || path.startsWith(item.to + "/"));
  const [workspaceOpen, setWorkspaceOpen] = useState(onWorkspaceRoute);
  useEffect(() => {
    if (onWorkspaceRoute) setWorkspaceOpen(true);
  }, [onWorkspaceRoute]);
  const [term, setTerm] = useState(false);
  const [termMounted, setTermMounted] = useState(false);
  const [keys, setKeys] = useState(false);
  const runs = useRuns(signedIn);
  const settings = useSettings();
  const { waiting: waitingComputer, clearWaiting: clearWaitingComputer } = useWaitingComputerSession(signedIn);
  const [dismissedHandoffId, setDismissedHandoffId] = useState<string | null>(null);
  usePrefetchScreens();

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

  // Keep the app layout locked at 1:1 scale — prevent accidental browser/webview zoom.
  useEffect(() => {
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || e.metaKey) e.preventDefault();
    };
    const onZoomKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && (e.key === "+" || e.key === "=" || e.key === "-" || e.key === "_" || e.key === "0")) {
        e.preventDefault();
      }
    };
    const onGesture = (e: Event) => e.preventDefault();
    window.addEventListener("wheel", onWheel, { passive: false, capture: true });
    window.addEventListener("keydown", onZoomKey, true);
    window.addEventListener("gesturestart", onGesture, { passive: false });
    window.addEventListener("gesturechange", onGesture, { passive: false });
    return () => {
      window.removeEventListener("wheel", onWheel, true);
      window.removeEventListener("keydown", onZoomKey, true);
      window.removeEventListener("gesturestart", onGesture);
      window.removeEventListener("gesturechange", onGesture);
    };
  }, []);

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
        navigate("/settings");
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

  const runsState = useMemo(() => ({ runs: runs.data ?? [], reload: () => void runs.reload() }), [runs.data, runs.reload]);
  const project = projectName(settings.data?.project);
  const crumbs = crumbsFor(path, project);

  if (!signedIn) return <SignIn />;

  return (
    <TipProvider>
      <RunsContext.Provider value={runsState}>
        <div className={`shell theme-${p.theme} density-${p.density} ${motionOn ? "" : "no-motion"} ${term ? "term-open" : ""} ${isDesktop() && isMac ? "desktop-mac" : ""}`}>
          <TitleBar
            crumbs={crumbs}
            onPalette={() => setPalette({ open: true, mode: "all" })}
            onTerminal={toggleTerm}
            onMenu={() => setDrawer(!drawer)}
            terminalOpen={term}
            extra={/^\/runs\/(?!new$)[^/]+/.test(path) ? <RunBar /> : null}
          />
          <aside className={`side ${drawer ? "open" : ""}`} aria-label="Main">
            <Link to="/" className="brand side-brand" onClick={() => setDrawer(false)}>
              <img src="/icon.png" alt="" width={16} height={16} />
              <span>Taskmaster</span>
            </Link>
            <div className="side-search">
              <button className="palette-hint" onClick={() => setPalette({ open: true, mode: "all" })}>
                <Search size={13} strokeWidth={1.7} />
                <span>Search</span>
                <kbd>{MOD} K</kbd>
              </button>
            </div>
            <nav className="nav">
              {PRIMARY_NAV.map((item) => {
                const on = item.active ? item.active(path) : path === item.to || path.startsWith(item.to + "/");
                const Icon = item.icon;
                return (
                  <Link key={item.to} to={item.to} className={on ? "on" : ""} aria-current={on ? "page" : undefined} onClick={() => setDrawer(false)}>
                    <Icon size={14} strokeWidth={1.65} />
                    <span>{item.label}</span>
                    {item.to === "/computer" && waitingComputer?.handoff && <span className="nav-alert-dot" aria-label="Needs your input" />}
                  </Link>
                );
              })}
              <button
                type="button"
                className="nav-section-toggle"
                aria-expanded={workspaceOpen}
                onClick={() => setWorkspaceOpen((v) => !v)}
              >
                {workspaceOpen ? <ChevronDown size={11} strokeWidth={1.8} /> : <ChevronRight size={11} strokeWidth={1.8} />}
                <span>Workspace</span>
              </button>
              {workspaceOpen && (
                <div className="nav-sub">
                  {WORKSPACE_NAV.map((item) => {
                    const on = path === item.to || path.startsWith(item.to + "/");
                    const Icon = item.icon;
                    return (
                      <Link key={item.to} to={item.to} className={on ? "on" : ""} aria-current={on ? "page" : undefined} onClick={() => setDrawer(false)}>
                        <Icon size={13.5} strokeWidth={1.6} />
                        <span>{item.label}</span>
                      </Link>
                    );
                  })}
                </div>
              )}
            </nav>
            <RunList runs={runs.data} path={path} onPick={closeDrawer} />
            <UsageMeter signedIn={signedIn} />
            <SideFooter project={project} projectPath={settings.data?.project} path={path} onPick={closeDrawer} />
          </aside>
          {drawer && <div className="drawer-back" onClick={() => setDrawer(false)} />}
          <main className="main">
            <ConnectionBanner />
            <div key={path} className="route">
              <Page path={path} />
            </div>
          </main>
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
          {waitingComputer?.handoff && path !== "/computer" && dismissedHandoffId !== waitingComputer.handoff.id && (
            <ComputerInterventionPopup
              session={waitingComputer}
              onResolved={clearWaitingComputer}
              onDismiss={setDismissedHandoffId}
            />
          )}
          <Toasts theme={p.theme} />
        </div>
      </RunsContext.Provider>
    </TipProvider>
  );
}
