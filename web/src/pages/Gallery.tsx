// Home: a chatbox that starts a new project (or a clone), the open project's recent run
// cards in a strip, and a Show all popup for the rest. A new run in the open project starts
// from inside it (/runs/new), not here. Nothing here scans the disk.

import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import { Archive, ArchiveRestore, ArrowLeft, ArrowRight, ArrowUp, Bot as BotIcon, ChevronRight, CircleAlert, Paperclip, Pin, PinOff, Shield, X } from "lucide-react";
import { api, callAt, type Bot, type PermissionMode, type RunSummary } from "../api";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "../components/BotAvatar";
import type { BotModel3D } from "../components/BotScene3D";
import { RoleDeck } from "../components/RoleDeck";
import { PagesPicker, resolvePages, type Pages } from "../components/PagesPicker";
import { ProviderPicker, WorkersPicker } from "../components/ProviderPicker";
import { afterStart, problemWith, SEATS, seatChoice, toRequest, useChoice } from "../rolechoice";
import { prefetchRun, useProviders, useSettings } from "../query";
import { ProviderSetup, noneInstalled } from "../components/ProviderSetup";
import { runStarted } from "../notify";
import { Loading } from "../ui";
import { Link, navigate } from "../router";
import { ExternalLink } from "../paths";
import { approvalLabel, isUnpriced, phaseLabel, tokens, usd } from "../format";
import { isRunUnread, markRunSeen, motionOn, prefs, setPrefs, usePrefs } from "../prefs";
import { byRecent, flagsOf, ordered, toggleFlag, useRuns, useStudio } from "../runs";
import { dropOnRun } from "../App";
import { consumeCloneRequest } from "../commands";
import { Composer, messageText, type ComposerHandle, type Message } from "../composer";
import { ModePicker, useRunMode } from "../components/ModePicker";
import { ComputerAccessButton, GoalButton, PermissionPicker, type GoalChoice } from "../components/RunOptions";
import { openProject } from "../openProject";
import { Problem, useAction, useLoad } from "../ui";

const FILLER = new Set(["a", "an", "the", "with", "and", "for", "of", "to", "in", "on", "my", "our", "that", "which", "where", "build", "make", "create", "me", "please", "simple", "small", "tiny", "new", "using", "it", "is", "has", "have"]);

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
          <img className="frame shot" src={shot} alt={`Latest page of ${run.id}`} />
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

export function Gallery() {
  const { runs } = useRuns();
  const studio = useStudio();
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
  const { choice, setSeat, missing, fresh } = useChoice(settings.data);
  const [remember, setRemember] = useState(false);
  const [rolesOpen, setRolesOpen] = useState(false);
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
  const [mode, setMode] = useState<"new" | "bot" | "clone">("new");
  const [botList, setBotList] = useState<Bot[] | null>(null);
  const [selectedBotId, setSelectedBotId] = useState<string>("taskmaster-pa");
  const [runMode, setRunMode] = useRunMode();
  const [permission, setPermission] = useState<PermissionMode | null>(null);
  const [goal, setGoal] = useState<GoalChoice | null>(null);
  const [computerAccess, setComputerAccess] = useState<boolean>(() => Boolean(settings.data?.computer_use));
  const computerTouched = useRef(false);
  useEffect(() => {
    if (!computerTouched.current && settings.data?.computer_use !== undefined) {
      setComputerAccess(Boolean(settings.data.computer_use));
    }
  }, [settings.data?.computer_use]);
  useEffect(() => {
    if (mode !== "bot" || botList !== null) return;
    let alive = true;
    api
      .bots()
      .then((res) => {
        if (!alive) return;
        setBotList(res.bots);
        if (res.default_bot_id && !res.bots.some((b) => b.id === selectedBotId)) {
          setSelectedBotId(res.default_bot_id);
        }
      })
      .catch(() => {
        if (alive) setBotList([]);
      });
    return () => {
      alive = false;
    };
  }, [mode, botList, selectedBotId]);
  const [newName, setNewName] = useState("");
  const [cloneUrl, setCloneUrl] = useState("");
  const [cloneName, setCloneName] = useState("");
  const action = useAction();
  const cloneAction = useAction();
  const activeBot = useMemo(() => {
    const hit = botList?.find((b) => b.id === selectedBotId);
    const model = (hit?.model_3d || "chad") as BotModel3D;
    const baseColors = hit?.colors ?? DEFAULT_MODEL_COLORS[model] ?? DEFAULT_MODEL_COLORS.chad;
    return {
      id: hit?.id ?? "taskmaster-pa",
      name: hit?.name ?? "Taskmaster",
      tagline: hit?.tagline ?? "Everyone's Personal Assistant",
      model,
      colors: { ...baseColors, bg: "transparent" },
      glow: baseColors.primary || DEFAULT_MODEL_COLORS.chad.primary,
    };
  }, [botList, selectedBotId]);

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
    if (mode === "bot") {
      void action.run("bot", async () => {
        if (!prompt) throw new Error("Write what to ask the bot first.");
        const session = await api.startComputerSession({
          task: prompt,
          bot_id: activeBot.id,
        });
        composer.current?.clear();
        navigate(`/computer?bot=${encodeURIComponent(activeBot.id)}&session=${encodeURIComponent(session.id)}`);
      });
      return;
    }
    void action.run("create", async () => {
      if (!prompt) throw new Error("Write what to build first.");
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
      const { roles, models: chosen } = toRequest(choice);
      const parallel = resolvePages(pages, max ?? 32);
      // The folder is named for the description unless a name was given; a taken name gets a number.
      const typed = newName.trim();
      const base = typed || folderName(prompt);
      let created: { project: string; id?: string } | null = null;
      for (let n = 1; n <= 6 && !created; n++) {
        const name = n === 1 ? base : `${base}-${n}`;
        try {
          created = await api.createProject({ name, prompt, roles, models: chosen, parallel, mode: runMode, permission_mode: permission ?? undefined, goal: goal?.condition, goal_max_turns: goal?.maxTurns, computer_use: computerAccess });
        } catch (err) {
          const taken = err instanceof Error && /already exists/.test(err.message);
          if (!taken || typed) throw err;
        }
      }
      if (!created) throw new Error(`Folders named ${base} already exist. Give the project a name.`);
      if (!created.id) throw new Error("The project was created, but the first run did not start.");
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
        <div
          className={`studio-hero mood-${studio.mood}`}
          style={{ "--bot-glow": activeBot.glow } as React.CSSProperties}
        >
          <div className="studio-hero-bot">
            <BotAvatar
              model3d={activeBot.model}
              colors={activeBot.colors}
              name={activeBot.name}
              size={76}
              isMainPa={activeBot.id === "taskmaster-pa"}
              mood={studio.mood}
            />
          </div>
          <div className="studio-hero-status">
            <span className={`studio-hero-dot mood-${studio.mood}`} aria-hidden />
            <span className="small muted">
              {activeBot.name} · {studio.statusLabel}
            </span>
          </div>
        </div>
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
            data-testid="home-mode-bot"
            className={mode === "bot" ? "on" : ""}
            aria-selected={mode === "bot"}
            onClick={() => setMode("bot")}
          >
            Ask a bot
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
            <Link to="/runs/new" className="home-mode-link" data-testid="project-mode-this" title={`Start a run inside ${name}`}>
              New run in {name}
              <ChevronRight size={12} aria-hidden />
            </Link>
          )}
        </div>
        <h1 data-testid="home-heading">
          {mode === "clone" ? "Clone a repository" : mode === "bot" ? `Ask ${activeBot.name}` : "Start a new project"}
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
          placeholder={
            mode === "bot"
              ? `Ask ${activeBot.name} anything…`
              : "Describe a new project… (@ files, $ skills, / commands)"
          }
          onSend={(m) => submit(m)}
          footer={
            mode === "bot" ? (
              <div className="composer-foot-unified">
                <div className="composer-group composer-models">
                  <span className="home-bot-picker" aria-label="Select bot">
                    <BotIcon size={13} aria-hidden />
                    <select
                      aria-label="Bot"
                      value={activeBot.id}
                      onChange={(e) => setSelectedBotId(e.target.value)}
                    >
                      {(botList && botList.length > 0
                        ? botList
                        : [{ id: "taskmaster-pa", name: "Taskmaster" }]
                      ).map((b) => (
                        <option key={b.id} value={b.id}>
                          {b.name}
                        </option>
                      ))}
                    </select>
                  </span>
                  {name && <span className="home-bot-proj-tag mono small muted">in {name}</span>}
                </div>
                <div className="composer-group composer-end-actions">
                  <button
                    type="button"
                    className="send-btn"
                    aria-label="Ask bot"
                    disabled={action.busy !== null}
                    onClick={() => submit()}
                  >
                    {action.busy ? <span className="spin" aria-hidden /> : <ArrowUp size={15} />}
                  </button>
                </div>
              </div>
            ) : (
              <div className="composer-foot-unified">
                <div className="composer-group composer-models">
                  <input
                    ref={fileRef}
                    type="file"
                    multiple
                    className="sr-only"
                    aria-hidden
                    tabIndex={-1}
                    onChange={(e) => {
                      if (e.target.files?.length) void composer.current?.addFiles(e.target.files);
                      e.target.value = "";
                    }}
                  />
                  <ModePicker value={runMode} onChange={setRunMode} />
                  <span className="composer-pill-sep" aria-hidden />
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
                    className="send-btn"
                    aria-label="Create the project"
                    disabled={action.busy !== null}
                    onClick={() => submit()}
                  >
                    {action.busy ? <span className="spin" aria-hidden /> : <ArrowUp size={15} />}
                  </button>
                </div>
              </div>
            )
          }
        />
        {mode === "new" && (
          <div className="home-meta">
            <label className="home-meta-left home-inline-folder">
              <span className="mono muted" title={workspace ?? undefined} data-testid="new-project-folder">
                {workspace ? `${workspace}/` : "folder/"}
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
            <span className="home-meta-access">
              <Shield size={11} aria-hidden />
              {access}
            </span>
          </div>
        )}
        <Problem error={action.error} />
        {mode === "new" && !firstRun && !rolesOpen && (missing.length > 0 || pages == null) && (
          <p className="home-choose">
            <button type="button" className="link" onClick={() => setRolesOpen(true)}>
              {missing.length ? "Choose providers" : "Choose pages at once"}
            </button>
            {missing.length > 0 && pages == null ? " and how many pages to run at once." : missing.length > 0 ? " for each role, then you only do this once." : "."}
          </p>
        )}
      </div>
      <div className="home-below">
        {firstRun && <ProviderSetup providers={providerList} checking={providers.isFetching} />}
        <div className={`options-slide ${rolesOpen ? "open" : ""}`} aria-hidden={!rolesOpen}>
          <div className="options-slide-inner">
            {rolesOpen && (
              <div className="home-roles">
                <div className="row between">
                  <strong className="small">All roles and pages</strong>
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
              </div>
            )}
          </div>
        </div>
      {(needsRuns.length > 0 || studio.waitingComputer?.handoff) && (
        <section className="home-needs-rail" aria-label="Needs you" data-testid="home-needs-rail">
          <div className="home-needs-head">
            <h2>
              <CircleAlert size={15} aria-hidden />
              Needs you
            </h2>
            <span className="needs-pill">
              {needsRuns.length + (studio.waitingComputer?.handoff ? 1 : 0)}
            </span>
          </div>
          <div className="home-needs-strip">
            {studio.waitingComputer?.handoff && (
              <article className="card gallery-card needs-you home-needs-bot-card">
                <Link
                  to={`/computer?bot=${encodeURIComponent(studio.waitingComputer.bot_id || "taskmaster-pa")}&session=${encodeURIComponent(studio.waitingComputer.id)}`}
                  className="frame-link"
                >
                  {studio.waitingComputer.latest_screen ? (
                    <img
                      className="frame shot"
                      src={`data:${studio.waitingComputer.latest_screen.mime};base64,${studio.waitingComputer.latest_screen.data}`}
                      alt={`${studio.waitingComputer.bot_name} screen`}
                    />
                  ) : (
                    <div className="frame typed">
                      <div className="typed-line">{studio.waitingComputer.bot_name}</div>
                      <div className="typed-sub clip">{studio.waitingComputer.handoff.reason}</div>
                      <div className="typed-phase">Needs you</div>
                    </div>
                  )}
                </Link>
                <div className="card-foot">
                  <div className="grow">
                    <Link
                      to={`/computer?bot=${encodeURIComponent(studio.waitingComputer.bot_id || "taskmaster-pa")}&session=${encodeURIComponent(studio.waitingComputer.id)}`}
                      className="card-title clip"
                    >
                      {studio.waitingComputer.bot_name}
                      <span className="needs-pill" style={{ marginLeft: 6 }}>
                        Needs you
                      </span>
                    </Link>
                    <div className="card-meta clip">{studio.waitingComputer.handoff.reason}</div>
                  </div>
                </div>
              </article>
            )}
            {needsRuns.map(({ run, group }, i) => (
              <RunCard key={`need:${run.id}`} run={run} group={group} index={i} folder={name} />
            ))}
          </div>
        </section>
      )}
      {!settings.data && runs.length === 0 && <Loading rows={2} tall label="Loading the gallery" />}
      {settings.data && list.length === 0 && (
        <section className="home-empty" aria-label="No runs yet">
          <p>{name ? <>No runs in {name} yet. <Link to="/runs/new">Start one inside it</Link>, or describe a new project above.</> : "No projects yet. Describe one above and Taskmaster builds it."}</p>
        </section>
      )}
      {list.length > 0 && (
        <section className="home-recent" aria-label="Recent runs">
          <div className="home-recent-head">
            <h2>Recent runs{name ? <> in <span className="mono">{name}</span></> : null}</h2>
            <div className="home-recent-actions">
              <button type="button" className="icon" aria-label="Previous runs" onClick={() => scrollStrip(strip.current, -1)}>
                <ArrowLeft size={16} />
              </button>
              <button type="button" className="icon" aria-label="Next runs" onClick={() => scrollStrip(strip.current, 1)}>
                <ArrowRight size={16} />
              </button>
              <button ref={showAllBtn} type="button" className="ghost small" data-testid="show-all" onClick={() => setAllOpen(true)}>
                Show all
                <ChevronRight size={14} aria-hidden />
              </button>
            </div>
          </div>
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
