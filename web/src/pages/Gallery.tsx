// Home: a chatbox that starts a new project (or a clone), the open project's recent run
// cards in a strip, and a Show all popup for the rest. Bots live on their own pages.
// A new run in the open project starts from inside it (/runs/new), not here. Nothing here scans the disk.

import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  CheckCircle2,
  ChevronRight,
  CircleAlert,
  Coins,
  Link2,
  Paperclip,
  Pin,
  PinOff,
  Settings2,
  Shield,
  ShieldAlert,
  X,
} from "lucide-react";
import { api, callAt, type DoctorReport, type PermissionMode, type RunSummary, type WorkspaceMode } from "../api";
import { RoleDeck } from "../components/RoleDeck";
import { PagesPicker, resolvePages, type Pages } from "../components/PagesPicker";
import { ProviderPicker, WorkersPicker } from "../components/ProviderPicker";
import { SelectMenu } from "../components/SelectMenu";
import { StarterRecipes, type StarterRecipe } from "../components/StarterRecipes";
import { RunKanbanBoard } from "../components/RunKanbanBoard";
import { afterStart, problemWith, SEATS, seatChoice, suggestLineup, toRequest, useChoice, type Choice } from "../rolechoice";
import { prefetchRun, useProviders, useSettings } from "../query";
import { ProviderSetup, noneInstalled } from "../components/ProviderSetup";
import { runStarted } from "../notify";
import { Loading } from "../ui";
import { Link, navigate } from "../router";
import { ExternalLink } from "../paths";
import { approvalLabel, isUnpriced, phaseLabel, tokens, usd } from "../format";
import { isRunUnread, markRunSeen, motionOn, prefs, setPrefs, usePrefs } from "../prefs";
import { byRecent, flagsOf, ordered, toggleFlag, useRuns } from "../runs";
import { dropOnRun } from "../App";
import { consumeCloneRequest } from "../commands";
import { Composer, messageText, type ComposerHandle, type Message } from "../composer";
import { DictateButton } from "../components/DictateButton";
import { ModePicker, useRunMode } from "../components/ModePicker";
import {
  AttachmentStrip,
  ComputerAccessButton,
  GoalButton,
  PermissionPicker,
  WorkspacePicker,
  readStagedAttachments,
  type GoalChoice,
  type StagedAttachment,
} from "../components/RunOptions";
import { toast } from "../overlay";
import { openProject } from "../openProject";
import { Problem, useAction, useLoad } from "../ui";

const FILLER = new Set(["a", "an", "the", "with", "and", "for", "of", "to", "in", "on", "my", "our", "that", "which", "where", "build", "make", "create", "me", "please", "simple", "small", "tiny", "new", "using", "it", "is", "has", "have"]);

const BUDGET_PRESETS = [
  { label: "Unlimited", value: "" },
  { label: "$0.50", value: "0.5" },
  { label: "$2", value: "2" },
  { label: "$5", value: "5" },
  { label: "$15", value: "15" },
];

/** A folder name from a project's description: its first few telling words. */
export function folderName(prompt: string): string {
  const words = prompt
    .toLowerCase()
    .replace(/[^a-z0-9\s-]/g, " ")
    .split(/\s+/)
    .filter((w) => w && !FILLER.has(w))
    .slice(0, 3);
  const name = words.join("-").replace(/-+/g, "-").replace(/^-|-$/g, "").slice(0, 40);
  return name || `project-${Date.now().toString(36).slice(-5)}`;
}

/** A name the View Transitions API accepts for a run, shared by its card and its page. */
export function morphName(id: string): string {
  return `run-${id.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
}

const shots = new Map<string, string | null>();
const prompts = new Map<string, string | null>();

/** True once `el` has come within a screen of the viewport, so off-screen cards fetch nothing. */
function useSeen(el: RefObject<HTMLElement | null>): boolean {
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const node = el.current;
    if (seen || !node) return;
    if (typeof IntersectionObserver === "undefined") {
      setSeen(true);
      return;
    }
    const io = new IntersectionObserver((hits) => hits.some((h) => h.isIntersecting) && setSeen(true), { rootMargin: "400px" });
    io.observe(node);
    return () => io.disconnect();
  }, [el, seen]);
  return seen;
}

function useShot(run: RunSummary, visible: boolean): { shot: string | null | undefined; prompt: string | null | undefined } {
  const key = `${run.id}:${run.pages.length}:${run.phase}`;
  const [shot, setShot] = useState<string | null | undefined>(shots.get(key));
  // A daemon that sends the first line with the list saves a request per card.
  const listed = "prompt_head" in run;
  const [fetched, setPrompt] = useState<string | null | undefined>(prompts.get(run.id));
  const prompt = listed ? (run.prompt_head ?? null) : fetched;
  useEffect(() => {
    let stale = false;
    if (!visible) return;
    if (!shots.has(key)) {
      api
        .screens(run.id)
        .then(async (pages) => {
          const last = pages[pages.length - 1];
          const url = last ? await api.screen(run.id, last) : null;
          shots.set(key, url);
          if (!stale) setShot(url);
        })
        .catch(() => !stale && setShot(null));
    }
    if (!listed && !prompts.has(run.id)) {
      api
        .run(run.id)
        .then((detail) => {
          const first = detail.prompt?.split("\n").find((l) => l.trim()) ?? null;
          prompts.set(run.id, first);
          if (!stale) setPrompt(first);
        })
        .catch(() => !stale && setPrompt(null));
    }
    return () => {
      stale = true;
    };
  }, [key, run.id, listed, visible]);
  return { shot, prompt };
}

function RunCard({ run, folder }: { run: RunSummary; group?: string; index?: number; folder: string | null }) {
  const card = useRef<HTMLElement>(null);
  const { shot, prompt } = useShot(run, useSeen(card));
  const p = usePrefs();
  const flags = flagsOf(run);
  const unread = isRunUnread(run, p.seenRuns);
  const needsYou = !!run.needs_you || (run.pending_approvals ?? 0) > 0 || run.phase === "awaiting_approval";
  return (
    <article
      ref={card}
      className={`card gallery-card ${unread ? "unread" : ""} ${needsYou ? "needs-you" : ""}`}
      data-unread={unread ? "true" : undefined}
      data-run-state={run.state}
      title={run.state_reason}
      onMouseEnter={() => prefetchRun(run.id)}
      onFocus={() => prefetchRun(run.id)}
      onDragOver={(e) => e.dataTransfer.types.includes("Files") && e.preventDefault()}
      onDrop={(e) => {
        if (e.dataTransfer.files.length) {
          e.preventDefault();
          void dropOnRun(run.id, e.dataTransfer.files);
        }
      }}
    >
      <Link morph to={`/runs/${encodeURIComponent(run.id)}`} onClick={() => markRunSeen(run)} className="frame-link" aria-label={`Open ${run.id}`} style={{ viewTransitionName: morphName(run.id) } as React.CSSProperties}>
        {shot ? (
          <img className="frame shot" src={shot} alt={`Latest page of ${run.id}`} loading="lazy" decoding="async" />
        ) : (
          <div className="frame typed" data-testid="typed-frame">
            <div className="typed-line">{folder || run.id}</div>
            {prompt && <div className="typed-sub clip">{prompt}</div>}
            <div className="typed-phase" title={run.state_reason}>
              {needsYou ? "Needs you" : phaseLabel(run)}
            </div>
          </div>
        )}
      </Link>
      <div className="card-foot">
        <div className="grow">
          <Link morph to={`/runs/${encodeURIComponent(run.id)}`} onClick={() => markRunSeen(run)} className="card-title clip">
            {run.id}
            {needsYou && (
              <span className="needs-pill" title={run.state_reason ?? "Needs your attention"} style={{ marginLeft: 6 }}>
                <CircleAlert size={11} strokeWidth={2} aria-hidden />
                Needs you
              </span>
            )}
          </Link>
          <div className="card-meta clip" title={run.state_reason}>
            {needsYou ? "Needs you" : phaseLabel(run)} · {run.pages.length} page{run.pages.length === 1 ? "" : "s"} · {isUnpriced(run.spent) ? `${tokens(run.spent.tokens)} tokens` : usd(run.spent.cost_usd)}
          </div>
        </div>
        <div className="card-actions">
          <button className="icon" title={flags.pinned ? "Unpin" : "Pin"} onClick={() => toggleFlag(run, "pinned")}>
            {flags.pinned ? <PinOff size={14} aria-hidden /> : <Pin size={14} aria-hidden />}
            <span className="sr-only">{flags.pinned ? "unpin" : "pin"}</span>
          </button>
          <button className="icon" title={flags.archived ? "Unarchive" : "Archive"} onClick={() => toggleFlag(run, "archived")}>
            {flags.archived ? <ArchiveRestore size={14} aria-hidden /> : <Archive size={14} aria-hidden />}
            <span className="sr-only">{flags.archived ? "unarchive" : "archive"}</span>
          </button>
        </div>
      </div>
    </article>
  );
}

function DaemonCard({ url, token, pinned }: { url: string; token: string | null; pinned: boolean; index?: number }) {
  const state = useLoad(() => callAt<{ runs: RunSummary[] }>(url, token, "/api/runs"), [url, token], 15000);
  return (
    <article className="card gallery-card">
      <div className="frame typed">
        <div className="typed-line">{url}</div>
        <div className="typed-phase">
          {state.error ? "not reachable with the saved token" : state.data ? `${state.data.runs.length} runs` : <span className="skeleton">…</span>}
        </div>
      </div>
      <div className="card-foot">
        <div className="grow">
          <ExternalLink href={url}>{url.replace(/^https?:\/\//, "")}</ExternalLink>
          <div className="muted small">another daemon</div>
        </div>
        <button
          className="icon"
          onClick={() => setPrefs((p) => ({ daemons: p.daemons.map((d) => (d.url === url ? { ...d, pinned: !d.pinned } : d)) }))}
        >
          {pinned ? <PinOff size={14} aria-hidden /> : <Pin size={14} aria-hidden />}
          <span className="sr-only">{pinned ? "unpin" : "pin"}</span>
        </button>
      </div>
    </article>
  );
}

function useFocusTrap(ref: RefObject<HTMLElement | null>, active: boolean, onClose: () => void) {
  useEffect(() => {
    if (!active || !ref.current) return;
    const root = ref.current;
    const sel = "a[href], button:not([disabled]), input, textarea, select, [tabindex]:not([tabindex='-1'])";
    const list = () => [...root.querySelectorAll<HTMLElement>(sel)].filter((el) => el.tabIndex !== -1 && !el.closest("[disabled]"));
    const previously = document.activeElement as HTMLElement | null;
    list()[0]?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
        return;
      }
      if (e.key !== "Tab") return;
      const items = list();
      const first = items[0];
      const last = items[items.length - 1];
      if (!first || !last) return;
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      previously?.focus();
    };
  }, [active, onClose, ref]);
}

function scrollStrip(el: HTMLElement | null, dir: 1 | -1) {
  if (!el) return;
  const card = el.querySelector<HTMLElement>(".gallery-card");
  const gap = 16;
  const w = card ? card.offsetWidth + gap : Math.max(200, el.clientWidth * 0.7);
  el.scrollBy({ left: dir * w, behavior: motionOn() ? "smooth" : "auto" });
}

function ShowAll({
  open,
  onClose,
  list,
  daemons,
  archived,
  folder,
}: {
  open: boolean;
  onClose: () => void;
  list: { run: RunSummary; group: string }[];
  daemons: { url: string; token: string | null; pinned: boolean }[];
  archived: number;
  folder: string | null;
}) {
  const p = usePrefs();
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const [q, setQ] = useState("");
  useFocusTrap(box, open, onClose);
  useEffect(() => {
    if (open) setQ("");
  }, [open]);
  const query = q.trim().toLowerCase();
  const runs = query
    ? list.filter(({ run, group }) => {
        const prompt = prompts.get(run.id) ?? "";
        return run.id.toLowerCase().includes(query) || group.toLowerCase().includes(query) || prompt.toLowerCase().includes(query);
      })
    : list;
  const others = query ? daemons.filter((d) => d.url.toLowerCase().includes(query)) : daemons;
  if (!open) return null;
  return (
    <div className="showall-back" onMouseDown={onClose}>
      <div
        ref={box}
        className="showall-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="show-all-dialog"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="showall-head">
          <h2 id={titleId}>All runs</h2>
          <input
            data-testid="show-all-search"
            type="search"
            value={q}
            onChange={(e) => setQ(e.target.value)}
            placeholder="Search runs"
            aria-label="Search runs"
          />
          <button type="button" className="icon" aria-label="Close" onClick={onClose}>
            <X size={16} />
          </button>
        </div>
        <div className="showall-body">
          {runs.length === 0 && others.length === 0 ? (
            <div className="muted" style={{ padding: "12px 4px" }}>
              Nothing matches “{q}”.
            </div>
          ) : (
            <div className="gallery">
              {runs.map(({ run, group }, i) => (
                <RunCard key={run.id} run={run} group={group} index={i} folder={folder} />
              ))}
              {others.map((d, i) => (
                <DaemonCard key={d.url} {...d} index={i} />
              ))}
            </div>
          )}
        </div>
        {archived > 0 || p.showArchived ? (
          <div className="showall-foot">
            <label className="check">
              <input type="checkbox" checked={p.showArchived} onChange={(e) => setPrefs({ showArchived: e.target.checked })} />
              Show archived ({archived})
            </label>
          </div>
        ) : null}
      </div>
    </div>
  );
}

function shortWorkspacePrefix(dir: string | null | undefined): string {
  if (!dir) return "folder/";
  const clean = dir.replace(/\/+$/, "");
  const homeMatch = clean.match(/^\/(?:home|Users)\/[^/]+(\/.*)?$/);
  const display = homeMatch ? `~${homeMatch[1] ?? ""}` : clean;
  if (display.length <= 28) return `${display}/`;
  const parts = display.split("/").filter(Boolean);
  if (parts.length >= 2) return `…/${parts.slice(-2).join("/")}/`;
  return `${display.slice(-24)}/`;
}

export function Gallery() {
  const { runs } = useRuns();
  const p = usePrefs();
  const settings = useSettings();
  const providers = useProviders();
  const list = byRecent(ordered(runs, p.showArchived));
  const needsRuns = useMemo(() => list.filter((x) => x.group === "Needs you"), [list]);
  const archived = ordered(runs, true).filter((x) => x.group === "Archived").length;
  const daemons = [...p.daemons].sort((a, b) => Number(b.pinned) - Number(a.pinned));
  const project = settings.data?.project;
  const name = project ? project.split(/[/\\]/).filter(Boolean).pop() ?? project : null;
  const workspace = settings.data?.workspace?.replace(/[/\\]$/, "") ?? null;
  const access = approvalLabel(settings.data?.approvals?.mode);
  const { choice, setSeat, applyChoice, missing, fresh } = useChoice(settings.data);
  const [remember, setRemember] = useState(false);
  const [rolesOpen, setRolesOpen] = useState(false);
  const rolesPopRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!rolesOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".prov-pop, .select-pop")) {
        setRolesOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [rolesOpen]);
  const max = settings.data?.machine?.max_parallel ?? null;
  const [pages, setPagesState] = useState<Pages | null>(() => prefs().parallel);
  const setPages = (v: Pages) => {
    setPagesState(v);
    setPrefs({ parallel: v });
  };
  const masterPick = seatChoice(choice, "master");
  const workerPick = seatChoice(choice, "worker");
  const providerList = providers.data ?? [];
  // First run with no coding CLI: a setup panel takes the place of the role picker.
  const firstRun = noneInstalled(providers.data);

  const strip = useRef<HTMLDivElement>(null);
  const showAllBtn = useRef<HTMLButtonElement>(null);
  const composer = useRef<ComposerHandle>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const [allOpen, setAllOpen] = useState(false);
  const [mode, setMode] = useState<"new" | "clone">("new");
  const [runMode, setRunMode] = useRunMode();
  const [workspaceMode, setWorkspaceMode] = useState<WorkspaceMode>("worktree");
  const [holdBranch, setHoldBranch] = useState(false);
  const [stagedFiles, setStagedFiles] = useState<StagedAttachment[]>([]);
  const [permission, setPermission] = useState<PermissionMode | null>(null);
  const [goal, setGoal] = useState<GoalChoice | null>(null);
  const [computerAccess, setComputerAccess] = useState<boolean>(() => Boolean(settings.data?.computer_use));
  const computerTouched = useRef(false);
  useEffect(() => {
    if (!computerTouched.current && settings.data?.computer_use !== undefined) {
      setComputerAccess(Boolean(settings.data.computer_use));
    }
  }, [settings.data?.computer_use]);
  const [newName, setNewName] = useState("");
  const [cloneUrl, setCloneUrl] = useState("");
  const [cloneName, setCloneName] = useState("");
  const [issueOpen, setIssueOpen] = useState(false);
  const [issueUrl, setIssueUrl] = useState("");
  const [importingIssue, setImportingIssue] = useState(false);
  const [budgetCap, setBudgetCap] = useState("");
  const [selectedTemplate, setSelectedTemplate] = useState("");
  const [autoApprove, setAutoApprove] = useState(false);

  const autoFillDefaults = (list: typeof providerList) => {
    const suggested = suggestLineup(list);
    if (!suggested) return false;
    const next: Choice = {
      master: suggested.master.pick,
      mid: suggested.mid.pick,
      worker: suggested.worker.pick,
      reviewer: suggested.checker.pick,
      verifier: suggested.checker.pick,
    };
    applyChoice(next);
    if (pages == null) setPages(Math.min(2, max ?? 2));
    return true;
  };

  const applyRecipe = (recipe: StarterRecipe) => {
    setMode("new");
    setSelectedTemplate((cur) => (cur === recipe.template ? "" : recipe.template));
    if (recipe.mode) setRunMode(recipe.mode);
    composer.current?.setText(recipe.prompt);
    composer.current?.focus();
    if (missing.length > 0 || pages == null) {
      autoFillDefaults(providerList);
    }
  };
  const doctor = useLoad(api.doctor, []);
  const doctorReport: DoctorReport | null = doctor.data ?? null;
  const doctorTone = useMemo(() => {
    if (!doctorReport) return "muted";
    if (!doctorReport.ok) return "rose";
    if (doctorReport.checks.some((c) => c.status === "warn")) return "amber";
    return "emerald";
  }, [doctorReport]);
  const budgetOptions = useMemo(() => {
    const base = BUDGET_PRESETS.map((b) => ({ value: b.value, label: b.label }));
    if (budgetCap && !base.some((b) => b.value === budgetCap)) {
      base.push({ value: budgetCap, label: `$${budgetCap}` });
    }
    return base;
  }, [budgetCap]);
  const importIssue = async () => {
    const raw = issueUrl.trim();
    if (!raw) return;
    setImportingIssue(true);
    try {
      let res;
      try {
        res = await api.parseIssue(raw, true);
      } catch {
        res = await api.parseIssue(raw, false);
      }
      const nextPrompt =
        res.prompt ??
        `Resolve issue ${res.closing_link}\n\nAdd a regression test that reproduces the issue before verifying the fix.`;
      composer.current?.setText(nextPrompt);
      setIssueOpen(false);
      setIssueUrl("");
      toast("Issue imported", res.closing_link, 2500);
    } catch (err) {
      toast("Invalid issue URL", err instanceof Error ? err.message : String(err));
    } finally {
      setImportingIssue(false);
    }
  };
  const action = useAction();
  const cloneAction = useAction();

  useEffect(() => {
    composer.current?.focus();
  }, []);

  useEffect(() => {
    const open = () => {
      consumeCloneRequest();
      setMode("clone");
    };
    if (consumeCloneRequest()) setMode("clone");
    window.addEventListener("taskmaster-clone", open);
    return () => window.removeEventListener("taskmaster-clone", open);
  }, []);

  const onStripKey = (e: ReactKeyboardEvent) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    scrollStrip(strip.current, e.key === "ArrowRight" ? 1 : -1);
  };

  const submit = (message?: Message) => {
    const m = message ?? composer.current?.read();
    if (!m) return;
    const prompt = messageText(m);
    void action.run("create", async () => {
      if (!prompt) throw new Error("Write what to build first.");
      if (runMode === "agent") {
        const wProblem = problemWith(providerList, workerPick);
        if (!workerPick || wProblem) {
          setRolesOpen(true);
          throw new Error(workerPick ? `Agent: ${wProblem}` : "Choose a provider for the agent.");
        }
      } else {
        if (missing.length) {
          setRolesOpen(true);
          throw new Error(`Choose a provider for ${missing.map((x) => SEATS.find((y) => y.id === x)!.label.toLowerCase()).join(", ")}.`);
        }
        for (const seat of SEATS) {
          const problem = problemWith(providerList, seatChoice(choice, seat.id));
          if (problem) {
            setRolesOpen(true);
            throw new Error(`${seat.label}: ${problem}`);
          }
        }
        if (pages == null) {
          setRolesOpen(true);
          throw new Error("Choose how many pages to run at once.");
        }
      }
      const { roles, models: chosen } = toRequest(choice);
      const parallel = runMode === "agent" ? 1 : resolvePages(pages!, max ?? 32);
      const parsedCap = budgetCap.trim() ? Number(budgetCap.trim()) : undefined;
      const max_cost_usd = parsedCap && Number.isFinite(parsedCap) && parsedCap > 0 ? parsedCap : undefined;
      // The folder is named for the description unless a name was given; a taken name gets a number.
      const typed = newName.trim();
      const base = typed || folderName(prompt);
      let created: { project: string; id?: string } | null = null;
      for (let n = 1; n <= 6 && !created; n++) {
        const name = n === 1 ? base : `${base}-${n}`;
        try {
          created = await api.createProject({
            name,
            prompt,
            roles,
            models: chosen,
            parallel,
            yes: runMode === "agent" ? true : autoApprove,
            max_cost_usd,
            template: selectedTemplate || undefined,
            mode: runMode,
            permission_mode: permission ?? undefined,
            goal: goal?.condition,
            goal_max_turns: goal?.maxTurns,
            computer_use: computerAccess,
            workspace: workspaceMode,
            hold: workspaceMode === "worktree" ? holdBranch : false,
            attachments: stagedFiles.map((f) => ({ name: f.name, mime: f.mime, data_base64: f.data_base64 })),
          });
        } catch (err) {
          const taken = err instanceof Error && /already exists/.test(err.message);
          if (!taken || typed) throw err;
        }
      }
      if (!created) throw new Error(`Folders named ${base} already exist. Give the project a name.`);
      if (!created.id) throw new Error("The project was created, but the first run did not start.");
      setStagedFiles([]);
      setSelectedTemplate("");
      void afterStart(choice, settings.data, true);
      runStarted(created.id);
      composer.current?.clear();
      setNewName("");
      navigate(`/runs/${encodeURIComponent(created.id)}`);
    });
  };

  const clone = () => {
    void cloneAction.run("clone", async () => {
      const url = cloneUrl.trim();
      if (!url) throw new Error("Paste a git address first.");
      const made = await api.cloneRepo({ url, name: cloneName.trim() || undefined });
      setCloneUrl("");
      setCloneName("");
      openProject(made.path, made.name);
    });
  };

  return (
    <div className="page wide gallery-page">
      <div className="home-above">
        <div className="home-mode-bar">
          <div className="home-mode" role="tablist" aria-label="Choose workspace action">
            <button
              type="button"
              role="tab"
              data-testid="project-mode-new"
              className={mode === "new" ? "on" : ""}
              aria-selected={mode === "new"}
              onClick={() => setMode("new")}
            >
              New project
            </button>
            <button
              type="button"
              role="tab"
              data-testid="project-mode-clone"
              className={mode === "clone" ? "on" : ""}
              aria-selected={mode === "clone"}
              onClick={() => setMode("clone")}
            >
              Clone
            </button>
            {project && (
              <>
                <span className="home-mode-sep" aria-hidden />
                <Link
                  to="/runs/new"
                  className="home-mode-link"
                  data-testid="project-mode-this"
                  title={`Start a run inside ${name}`}
                >
                  New run in {name}
                  <ChevronRight size={12} aria-hidden />
                </Link>
              </>
            )}
          </div>
        </div>
        <h1 data-testid="home-heading">
          {mode === "clone" ? "Clone a repository" : "Start a new project"}
        </h1>
        {mode === "clone" && (
          <form
            className="home-clone"
            data-testid="clone-form"
            onSubmit={(e) => {
              e.preventDefault();
              clone();
            }}
          >
            <input
              aria-label="Git address"
              placeholder="https://…, git@…, or a folder"
              value={cloneUrl}
              onChange={(e) => setCloneUrl(e.target.value)}
              spellCheck={false}
              autoComplete="off"
            />
            <input
              aria-label="Folder name"
              placeholder="folder name, optional"
              value={cloneName}
              onChange={(e) => setCloneName(e.target.value)}
              spellCheck={false}
              autoComplete="off"
            />
            <button type="submit" className="small primary" disabled={cloneAction.busy !== null}>
              {cloneAction.busy ? "Cloning…" : "Clone"}
            </button>
            <Problem error={cloneAction.error} />
          </form>
        )}
      </div>
      <div className="home-composer" hidden={mode === "clone"}>
        <Composer
          ref={composer}
          bus
          placeholder="Describe a new project… (@ files, $ skills, / commands)"
          onSend={(m) => submit(m)}
          footer={
              <div className="composer-foot-unified">
                <div className="composer-group composer-models">
                  <input
                    ref={fileRef}
                    type="file"
                    multiple
                    className="sr-only"
                    aria-hidden
                    tabIndex={-1}
                    onChange={async (e) => {
                      const next = await readStagedAttachments(e.target.files, (title, detail) => toast(title, detail));
                      if (next.length > 0) setStagedFiles((prev) => [...prev, ...next]);
                      e.target.value = "";
                    }}
                  />
                  <ModePicker value={runMode} onChange={setRunMode} />
                  <span className="composer-pill-sep" aria-hidden />
                  {runMode === "agent" ? (
                    <ProviderPicker
                      label="Direct agent provider"
                      variant="pill"
                      prefix="Agent"
                      side="bottom"
                      providers={providerList}
                      loading={providers.isLoading}
                      value={workerPick}
                      onChange={(pick) => setSeat("worker", pick)}
                      onMoreRoles={() => setRolesOpen((v) => !v)}
                      testId="gallery-agent-picker"
                    />
                  ) : (
                    <>
                      <ProviderPicker
                        label="Quick master model"
                        variant="pill"
                        prefix="Master"
                        side="bottom"
                        providers={providerList}
                        loading={providers.isLoading}
                        value={masterPick}
                        onChange={(pick) => setSeat("master", pick)}
                        onMoreRoles={() => setRolesOpen((v) => !v)}
                        testId="gallery-master-picker"
                      />
                      <WorkersPicker
                        providers={providerList}
                        loading={providers.isLoading}
                        value={workerPick}
                        onChange={(pick) => setSeat("worker", pick)}
                        pages={pages}
                        onPages={setPages}
                        max={max}
                        side="bottom"
                        onMoreRoles={() => setRolesOpen((v) => !v)}
                      />
                    </>
                  )}
                  <WorkspacePicker
                    value={workspaceMode}
                    onChange={setWorkspaceMode}
                    hold={holdBranch}
                    onHold={setHoldBranch}
                    side="bottom"
                  />
                  <ComputerAccessButton
                    value={computerAccess}
                    onChange={(next) => {
                      computerTouched.current = true;
                      setComputerAccess(next);
                    }}
                  />
                  <PermissionPicker value={permission} onChange={setPermission} side="bottom" />
                  <GoalButton value={goal} onChange={setGoal} side="bottom" />
                </div>
                <div className="composer-group composer-end-actions">
                  <DictateButton composer={composer} testId="gallery-dictate-btn" />
                  <button
                    type="button"
                    className="comp-icon-btn attach-btn"
                    aria-label="Attach files"
                    title="Attach files"
                    onClick={() => fileRef.current?.click()}
                  >
                    <Paperclip size={14} />
                  </button>
                  <button
                    type="button"
                    className={`comp-icon-btn ${issueOpen ? "is-active" : ""}`}
                    data-testid="gallery-issue-btn"
                    aria-label="Import issue URL"
                    title="Import a GitHub or GitLab issue URL"
                    aria-expanded={issueOpen}
                    onClick={() => setIssueOpen((v) => !v)}
                  >
                    <Link2 size={14} />
                  </button>
                  <button
                    type="button"
                    className="send-btn"
                    aria-label="Create the project"
                    disabled={action.busy !== null}
                    onClick={() => submit()}
                  >
                    {action.busy ? <span className="spin" aria-hidden /> : <ArrowUp size={15} />}
                  </button>
                </div>
              </div>
          }
        />
        <AttachmentStrip
          files={stagedFiles}
          onRemove={(idx) => setStagedFiles((prev) => prev.filter((_, i) => i !== idx))}
          testId="gallery-staged-attachments"
        />
        {issueOpen && (
          <form
            className="ask-issue-bar"
            data-testid="gallery-issue-bar"
            onSubmit={(e) => {
              e.preventDefault();
              void importIssue();
            }}
          >
            <input
              className="grow mono"
              placeholder="Paste GitHub or GitLab issue URL (e.g. https://github.com/org/repo/issues/42)"
              value={issueUrl}
              onChange={(e) => setIssueUrl(e.target.value)}
              autoFocus
            />
            <button type="submit" className="small primary" disabled={importingIssue || !issueUrl.trim()}>
              {importingIssue ? "Importing…" : "Import"}
            </button>
            <button type="button" className="icon" onClick={() => setIssueOpen(false)} aria-label="Close issue import">
              <X size={14} />
            </button>
          </form>
        )}
        {mode === "new" && (
          <div className="home-meta">
            <label className="home-meta-left home-inline-folder">
              <span className="mono muted home-folder-prefix" title={workspace ?? undefined} data-testid="new-project-folder">
                {shortWorkspacePrefix(workspace)}
                {newName.trim() ? <span className="sr-only">{newName.trim()}</span> : null}
              </span>
              <input
                data-testid="new-project-name"
                className="home-folder-input mono"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                placeholder="auto-named-from-prompt"
                aria-label="Folder name"
                spellCheck={false}
                autoComplete="off"
              />
            </label>
            <div className="home-meta-right">
              <button
                type="button"
                className={`home-options-btn ${rolesOpen ? "on" : ""}`}
                data-testid="gallery-options-btn"
                aria-expanded={rolesOpen}
                onClick={() => setRolesOpen((v) => !v)}
              >
                <Settings2 size={11} aria-hidden />
                <span>
                  Options
                  {budgetCap ? ` · $${budgetCap}` : ""}
                  {autoApprove && runMode !== "agent" ? " · Auto" : ""}
                </span>
              </button>
              <span className="home-meta-access">
                <Shield size={11} aria-hidden />
                {access}
              </span>
            </div>
          </div>
        )}
        <Problem error={action.error} />
        {mode === "new" &&
          !firstRun &&
          !rolesOpen &&
          (runMode === "agent" ? missing.includes("worker") : missing.length > 0 || pages == null) && (
          <p className="home-choose">
            <button type="button" className="link" onClick={() => setRolesOpen(true)}>
              {missing.length ? "Choose providers" : "Choose pages at once"}
            </button>
            {runMode !== "agent" && missing.length > 0 && pages == null
              ? " and how many pages to run at once"
              : missing.length > 0
                ? " for each role, then you only do this once"
                : ""}
            {providerList.some((pr) => pr.installed) && (
              <>
                {" · "}
                <button
                  type="button"
                  className="link strong"
                  data-testid="home-auto-pick"
                  onClick={() => {
                    if (autoFillDefaults(providerList)) {
                      toast("Balanced lineup selected", "Every role is set and ready to run.", 2200);
                    }
                  }}
                >
                  Auto-pick best lineup
                </button>
              </>
            )}
            .
          </p>
        )}
        {mode === "new" && !firstRun && (
          <StarterRecipes activeTemplate={selectedTemplate} onPick={applyRecipe} />
        )}
      </div>
      <div className="home-below">
        {firstRun && (
          <ProviderSetup
            providers={providerList}
            checking={providers.isFetching}
            onConfigured={(freshProviders) => {
              autoFillDefaults(freshProviders);
            }}
          />
        )}
        <div className="roles-pop-anchor">
          {rolesOpen && (
            <div ref={rolesPopRef} className="home-roles ask-advanced roles-popup" role="dialog" aria-label="Roles and pages">
              <div className="row between">
                <h2 className="section-title">Roles and pages</h2>
                <button type="button" className="icon" aria-label="Close roles" onClick={() => setRolesOpen(false)}>
                  <X size={14} />
                </button>
              </div>
              <RoleDeck
                choice={choice}
                providers={providerList}
                loading={providers.isLoading}
                onSeat={setSeat}
                remember={remember}
                onRemember={setRemember}
                fresh={fresh}
                missing={missing}
              />
              <PagesPicker value={pages} onChange={setPages} max={max} />
              <div className="home-run-extras">
                <SelectMenu
                  ariaLabel="Run budget cap"
                  title="Maximum USD spend cap for this run"
                  variant="pill"
                  side="top"
                  icon={<Coins size={12} />}
                  prefix="Cap: "
                  value={budgetCap}
                  options={budgetOptions}
                  onChange={setBudgetCap}
                  testId="gallery-budget-select"
                />
                {runMode !== "agent" && (
                  <label
                    className={`auto-approve-switch ${autoApprove ? "on" : ""}`}
                    title="Build without asking me to approve the plan"
                  >
                    <input
                      type="checkbox"
                      className="auto-approve-input"
                      data-testid="gallery-auto-approve"
                      aria-label="Auto-approve plan"
                      checked={autoApprove}
                      onChange={(e) => setAutoApprove(e.target.checked)}
                    />
                    <span className="auto-approve-track" aria-hidden>
                      <span className="auto-approve-thumb" />
                    </span>
                    <span className="auto-approve-label">Auto-approve plan</span>
                  </label>
                )}
                {doctorReport && (
                  <span className={`home-doctor-status tone-${doctorTone}`} data-testid="gallery-doctor-status">
                    {doctorTone === "emerald" ? (
                      <CheckCircle2 size={12} aria-hidden />
                    ) : doctorTone === "rose" ? (
                      <ShieldAlert size={12} aria-hidden />
                    ) : (
                      <AlertTriangle size={12} aria-hidden />
                    )}
                    <span>{doctorReport.summary}</span>
                  </span>
                )}
              </div>
            </div>
          )}
        </div>
      {needsRuns.length > 0 && (
        <section className="home-needs-rail" aria-label="Needs you" data-testid="home-needs-rail">
          <div className="home-needs-head">
            <h2>
              <CircleAlert size={15} aria-hidden />
              Needs you
            </h2>
            <span className="needs-pill">
              {needsRuns.length}
            </span>
          </div>
          <div className="home-needs-strip">
            {needsRuns.map(({ run, group }, i) => (
              <RunCard key={`need:${run.id}`} run={run} group={group} index={i} folder={name} />
            ))}
          </div>
        </section>
      )}
      {!settings.data && runs.length === 0 && <Loading rows={2} tall label="Loading the gallery" />}
      {settings.data && list.length === 0 && (
        <section className="home-empty home-empty-springboard" aria-label="No runs yet">
          <p>
            {name ? (
              <>
                No runs in <strong>{name}</strong> yet. <Link to="/runs/new">Start one inside it</Link>, pick a recipe above, or describe a new project.
              </>
            ) : (
              "No projects yet. Pick a recipe above or describe what you want to build."
            )}
          </p>
          <div className="home-empty-actions">
            {name && (
              <Link to="/runs/new" className="button small">
                Start run in {name}
              </Link>
            )}
            {mode !== "clone" && (
              <button type="button" className="ghost small" onClick={() => setMode("clone")}>
                Import from Git
              </button>
            )}
          </div>
        </section>
      )}
      {list.length > 0 && (
        <section className="home-recent" aria-label="Recent runs">
          <div className="home-recent-head">
            <h2>Recent runs{name ? <> in <span className="mono">{name}</span></> : null}</h2>
            <div className="home-recent-actions">
              <div className="seg seg-compact" role="tablist" aria-label="Runs layout" data-testid="home-view-toggle">
                <button
                  type="button"
                  role="tab"
                  aria-selected={p.homeView !== "board"}
                  className={p.homeView !== "board" ? "on" : ""}
                  onClick={() => setPrefs({ homeView: "strip" })}
                  data-testid="home-view-strip"
                >
                  Strip
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={p.homeView === "board"}
                  className={p.homeView === "board" ? "on" : ""}
                  onClick={() => setPrefs({ homeView: "board" })}
                  data-testid="home-view-board"
                >
                  Board
                </button>
              </div>
              {p.homeView !== "board" && (
                <>
                  <button type="button" className="icon" aria-label="Previous runs" onClick={() => scrollStrip(strip.current, -1)}>
                    <ArrowLeft size={16} />
                  </button>
                  <button type="button" className="icon" aria-label="Next runs" onClick={() => scrollStrip(strip.current, 1)}>
                    <ArrowRight size={16} />
                  </button>
                </>
              )}
              <button ref={showAllBtn} type="button" className="ghost small" data-testid="show-all" onClick={() => setAllOpen(true)}>
                Show all
                <ChevronRight size={14} aria-hidden />
              </button>
            </div>
          </div>
          {p.homeView === "board" ? (
            <RunKanbanBoard list={list} folder={name} />
          ) : (
            <div
              ref={strip}
              className="home-strip"
              data-testid="run-strip"
              tabIndex={0}
              aria-label="Recently used runs"
              onKeyDown={onStripKey}
            >
              {list.map(({ run, group }, i) => (
                <RunCard key={run.id} run={run} group={group} index={i} folder={name} />
              ))}
              {daemons.map((d, i) => (
                <DaemonCard key={d.url} {...d} index={list.length + i} />
              ))}
            </div>
          )}
        </section>
      )}

      {archived > 0 || p.showArchived ? (
        <div className="row gap wrap small gallery-foot">
          <label className="check">
            <input type="checkbox" checked={p.showArchived} onChange={(e) => setPrefs({ showArchived: e.target.checked })} />
            Show archived ({archived})
          </label>
        </div>
      ) : null}
      </div>

      <ShowAll open={allOpen} onClose={() => setAllOpen(false)} list={list} daemons={daemons} archived={archived} folder={name} />
    </div>
  );
}
