import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUp,
  Archive, ArchiveRestore, Ellipsis, FileDiff, Pin, PinOff,
  ChevronDown,
  Coins,
  Link2,
  Copy,
  Paperclip,
  Settings2,
  X,
} from "lucide-react";
import { api, ApiError, type RunSummary, type PermissionMode, type WorkspaceMode } from "../api";
import { Link, navigate, useSearch } from "../router";
import { Composer, messageText, type ComposerHandle, type Message } from "../composer";
import { Field, Loading, Problem, useAction } from "../ui";
import { toast } from "../overlay";
import { RoleDeck } from "../components/RoleDeck";
import { DictateButton } from "../components/DictateButton";
import { ModePicker, useRunMode } from "../components/ModePicker";
import {
  AttachmentStrip,
  ComputerAccessButton,
  GoalButton,
  PermissionPicker,
  permissionLabel,
  RaceButton,
  WorkspacePicker,
  readStagedAttachments,
  type GoalChoice,
  type StagedAttachment,
} from "../components/RunOptions";
import { promptLink, readPromptLink } from "../promptLink";
import { ProviderPicker, WorkersPicker } from "../components/ProviderPicker";
import { SelectMenu } from "../components/SelectMenu";
import { StarterRecipes, type StarterRecipe } from "../components/StarterRecipes";
import { afterStart, problemWith, SEATS, seatChoice, suggestLineup, toRequest, useChoice } from "../rolechoice";
import { prefetchRun, useProviders, useSettings } from "../query";
import { ProviderSetup, noneInstalled } from "../components/ProviderSetup";
import { runStarted } from "../notify";

import * as Popover from "@radix-ui/react-popover";
import * as Dialog from "@radix-ui/react-dialog";
import { useQuery } from "@tanstack/react-query";
import { consumeCloneRequest } from "../commands";
import { ago, isUnpriced, phaseLabel, tokens, usd } from "../format";
import { markRunSeen, usePrefs } from "../prefs";
import { flagsOf, groupOf, toggleFlag, useRuns } from "../runs";
import { dropOnRun } from "../App";
import { openProject, projectChanged } from "../openProject";
import "./Gallery.css";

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

const BUDGET_PRESETS = [
  { label: "Unlimited", value: "" },
  { label: "$0.50", value: "0.5" },
  { label: "$2", value: "2" },
  { label: "$5", value: "5" },
  { label: "$15", value: "15" },
];

function RecentRun({ run }: { run: RunSummary }) {
  const [open, setOpen] = useState(false);
  const flags = flagsOf(run);
  const route = `/runs/${encodeURIComponent(run.id)}`;
  const when = run.last_at ?? run.started_at;
  const needsYou = groupOf(run) === "Needs you";
  return (
    <li className="start-row" data-run-state={run.state}
      onMouseEnter={() => prefetchRun(run.id)}
      onFocus={() => prefetchRun(run.id)}
      onDragOver={(event) => event.dataTransfer.types.includes("Files") && event.preventDefault()}
      onDrop={(event) => {
        if (event.dataTransfer.files.length) {
          event.preventDefault();
          void dropOnRun(run.id, event.dataTransfer.files);
        }
      }}>
      <Link morph to={route} onClick={() => markRunSeen(run)} className="start-row-link"
        style={{ viewTransitionName: morphName(run.id) }}>
        <span className="start-row-copy">
          <strong className="clip">{run.prompt_head || run.id}</strong>
          <span className="clip">{[run.prompt_head && run.id, when && ago(when),
            isUnpriced(run.spent) ? `${tokens(run.spent.tokens)} tokens` : usd(run.spent.cost_usd)].filter(Boolean).join(" · ")}</span>
        </span>
        <span className="start-state" data-waiting={needsYou} title={run.state_reason}>
          {needsYou ? "Needs you" : run.merged ? "Merged" : phaseLabel(run)}
        </span>
      </Link>
      <Popover.Root open={open} onOpenChange={setOpen}>
        <Popover.Trigger asChild>
          <button type="button" className="icon start-more" aria-label={`Actions for ${run.id}`}>
            <Ellipsis size={18} />
          </button>
        </Popover.Trigger>
        <Popover.Portal container={document.querySelector(".shell")}>
          <Popover.Content className="start-actions" aria-label={`Actions for ${run.id}`} align="end" collisionPadding={12}>
            <Link to={`${route}?lens=review`} onClick={() => markRunSeen(run)}>
              <FileDiff size={16} aria-hidden /> Review changes
            </Link>
            <button onClick={() => { setOpen(false); toggleFlag(run, "pinned"); }}>
              {flags.pinned ? <><PinOff size={16} /> Unpin</> : <><Pin size={16} /> Pin</>}
            </button>
            <button onClick={() => { setOpen(false); toggleFlag(run, "archived"); }}>
              {flags.archived ? <><ArchiveRestore size={16} /> Unarchive</> : <><Archive size={16} /> Archive</>}
            </button>
          </Popover.Content>
        </Popover.Portal>
      </Popover.Root>
    </li>
  );
}

function RecentRuns({ project }: { project?: string }) {
  const { runs, status, reload } = useRuns();
  const { recentRuns, showArchived } = usePrefs();
  // 6–24 polls/minute × runs. Recompute on snapshot changes only. Keep the
  // six highest-priority rows in one pass, without fetching any row details.
  const visible = useMemo(() => {
    const rows: { run: RunSummary; weight: number; time: number }[] = [];
    for (const run of runs) {
      const group = groupOf(run);
      if (group === "Snoozed" || (group === "Archived" && !showArchived)) continue;
      const weight = group === "Needs you" ? 3 : flagsOf(run).pinned ? 2 : group === "Working" ? 1 : 0;
      const time = Math.max(recentRuns?.[run.id] ?? 0, Date.parse(run.last_at || run.started_at || "") || 0);
      const i = rows.findIndex((item) => weight > item.weight || (weight === item.weight && time > item.time));
      if (i !== -1 || rows.length < 6) {
        rows.splice(i === -1 ? rows.length : i, 0, { run, weight, time });
        if (rows.length > 6) rows.pop();
      }
    }
    return rows;
  }, [runs, recentRuns, showArchived]);
  return (
    <section className="start-recent" aria-label="Recent runs">
      <h2 className="clip">Recent runs{project && <> in <span>{project}</span></>}</h2>
      {status === "pending" ? <Loading label="Loading runs" rows={2} /> :
        status === "error" ? <Problem error="Couldn’t refresh your runs." onRetry={reload} /> :
        !visible.length && <p className="muted">Your runs will appear here.</p>}
      {!!visible.length && <ul>{visible.map(({ run }) => <RecentRun key={run.id} run={run} />)}</ul>}
    </section>
  );
}

export function Gallery({ currentProject = false }: { currentProject?: boolean }) {
  const [cloneOpen, setCloneOpen] = useState(false);
  const [cloneUrl, setCloneUrl] = useState("");
  const [cloneName, setCloneName] = useState("");
  const [newName, setNewName] = useState("");
  const cloneAction = useAction();
  const [templatesOpen, setTemplatesOpen] = useState(false);
  const options = useRef<HTMLButtonElement>(null);
  const optionOpener = useRef<HTMLElement | null>(null);
  const closeOptions = useRef<HTMLButtonElement>(null);
  const submitting = useRef(false);
  const search = useSearch();
  const [advanced, setAdvanced] = useState(false);
  const templates = useQuery({ queryKey: ["templates"], queryFn: api.templates, enabled: advanced });
  const doctor = useQuery({ queryKey: ["doctor"], queryFn: api.doctor, enabled: advanced });
  const providers = useProviders();
  const [template, setTemplate] = useState("");
  const settings = useSettings();
  const [yes, setYes] = useState(false);
  const [runMode, setRunMode] = useRunMode();
  const [workspace, setWorkspace] = useState<WorkspaceMode>("worktree");
  const [holdBranch, setHoldBranch] = useState(false);
  const [permission, setPermission] = useState<PermissionMode | null>(null);
  const [goal, setGoal] = useState<GoalChoice | null>(null);
  const [race, setRace] = useState<string[]>([]);
  const [computerAccess, setComputerAccess] = useState<boolean>(() => Boolean(settings.data?.computer_use));
  const computerTouched = useRef(false);
  useEffect(() => {
    if (!computerTouched.current && settings.data?.computer_use !== undefined) {
      setComputerAccess(Boolean(settings.data.computer_use));
    }
  }, [settings.data?.computer_use]);
  const [remember, setRemember] = useState(false);
  const [budgetCap, setBudgetCap] = useState<string>("");
  const [issueOpen, setIssueOpen] = useState(false);
  const issueTrigger = useRef<HTMLButtonElement>(null);
  const closeIssue = () => {
    setIssueOpen(false);
    issueTrigger.current?.focus();
  };
  const [issueUrl, setIssueUrl] = useState("");
  const [readingFiles, setReadingFiles] = useState(false);
  const [importingIssue, setImportingIssue] = useState(false);
  const [stagedFiles, setStagedFiles] = useState<StagedAttachment[]>([]);
  const fileInput = useRef<HTMLInputElement>(null);
  const { choice, setSeat, applyChoice, missing, fresh } = useChoice(settings.data);
  const composer = useRef<ComposerHandle>(null);
  const action = useAction();
  const list = providers.data ?? [];
  const master = seatChoice(choice, "master");
  const worker = seatChoice(choice, "worker");
  const project = settings.data?.project?.split(/[/\\]/).filter(Boolean).pop();

  const budgetOptions = useMemo(() => {
    const base = BUDGET_PRESETS.map((b) => ({ value: b.value, label: b.label }));
    if (budgetCap && !base.some((b) => b.value === budgetCap)) {
      base.push({ value: budgetCap, label: `$${budgetCap}` });
    }
    return base;
  }, [budgetCap]);

  const cloning = cloneOpen && !currentProject;
  const racing = currentProject && race.length > 0;
  const needsChoice = runMode === "code" ? missing.length > 0 : !worker;
  const setup = noneInstalled(providers.data);
  const doctorReport = doctor.data;
  const seedModels = (freshProviders: typeof list) => {
    const suggested = suggestLineup(freshProviders);
    if (suggested) applyChoice({
      master: suggested.master.pick, mid: suggested.mid.pick, worker: suggested.worker.pick,
      reviewer: suggested.checker.pick, verifier: suggested.checker.pick,
    });
  };

  useEffect(() => {
    const open = () => {
      consumeCloneRequest();
      setCloneOpen(true);
    };
    if (consumeCloneRequest()) setCloneOpen(true);
    else if (currentProject) setCloneOpen(false);
    window.addEventListener("taskmaster-clone", open);
    return () => window.removeEventListener("taskmaster-clone", open);
  }, [currentProject]);

  useEffect(() => {
    if (!currentProject) return;
    if (window.matchMedia("(min-width: 800px) and (pointer: fine)").matches) composer.current?.focus();
    // A prompt link fills the composer; it never sends. The query goes, so a reload does not
    // put it back over what the person typed since.
    const link = readPromptLink(window.location.search);
    if (!link) return;
    window.history.replaceState(null, "", window.location.pathname);
    composer.current?.setText(link.prompt);
    if (link.mode) setRunMode(link.mode);
    if (link.removed)
      toast(
        "Hidden characters removed",
        `The link's prompt had ${link.removed} character${link.removed === 1 ? "" : "s"} you could not see, which can hide instructions for an agent. Read it before you send.`,
        10000,
      );
    if (link.goal)
      toast(
        "Goal left out",
        `The link asked for the goal “${link.goal}”. A goal can run a command on this machine, so set it yourself with Goal if you want it.`,
        10000,
      );
  }, [currentProject, search, setRunMode]);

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
    } catch {
      toast("Couldn’t import this issue", "Check the GitHub or GitLab link and try again.");
    } finally {
      setImportingIssue(false);
    }
  };

  const onAttachFiles = async (files: FileList | null) => {
    setReadingFiles(true);
    try {
      const next = await readStagedAttachments(files, (title, detail) => toast(title, detail));
      if (next.length > 0) setStagedFiles((prev) => [...prev, ...next]);
    } catch {
      toast("Couldn’t read this file", "Try attaching it again.");
    } finally {
      setReadingFiles(false);
    }
  };

  const submit = (message?: Message) => {
    const m = message ?? composer.current?.read();
    if (!m || submitting.current || cloning || readingFiles) return;
    const prompt = messageText(m);
    submitting.current = true;
    void action.run("create", async () => {
      if (!prompt) throw new Error("Write what to build first.");
      if (!settings.data || settings.error) throw new Error("Refresh project settings before starting.");
      // A cold catalog can be waiting on an unrelated CLI. The daemon joins
      // concurrent probes for each selected provider. At most five per submit.
      const selected = racing ? race : runMode === "code"
        ? Object.values(choice).map((pick) => pick.harness)
        : worker ? [worker.harness] : [];
      const available = providers.data ?? (selected.length
        ? (await Promise.all([...new Set(selected)].map((id) => api.providers(id)))).flat()
        : (await providers.refetch({ cancelRefetch: false })).data);
      if (!available) throw new Error("Couldn’t load models. Retry the connection.");
      if (noneInstalled(available)) throw new Error("Connect a model below before starting.");
      if (racing && race.length < 2) {
        setAdvanced(true);
        throw new Error("Select at least two providers to race.");
      }
      const attachments = stagedFiles.map(({ name, mime, data_base64 }) => ({ name, mime, data_base64 }));
      for (const file of m.attachments) {
        if (file.thumb) attachments.push({
          name: file.label, mime: file.thumb.slice(5).split(";")[0] || "image/png", data_base64: file.thumb,
        });
      }
      if (stagedFiles.reduce((total, item) => total + item.bytes, 0) +
          m.attachments.reduce((total, item) => total + (item.thumb ? item.bytes ?? 0 : 0), 0) > 10 * 1024 * 1024) {
        throw new Error("Keep attachments under 10 MB in total.");
      }
      const max_cost_usd = budgetCap.trim() ? Number(budgetCap.trim()) : undefined;
      if (max_cost_usd !== undefined && (!Number.isFinite(max_cost_usd) || max_cost_usd <= 0)) {
        setAdvanced(true);
        throw new Error("Enter a positive budget or leave it blank.");
      }
      const shared = {
        prompt, attachments, max_cost_usd, mode: runMode, template: template.trim() || undefined,
        permission_mode: permission ?? undefined, computer_use: computerAccess,
        goal: goal?.condition, goal_max_turns: goal?.maxTurns, yes: runMode === "agent" || yes,
      };
      if (racing) {
        const made = await api.createRace({ ...shared, providers: race });
        navigate(`/races/${encodeURIComponent(made.id)}`);
        return;
      }
      let effectiveChoice = choice;
      if (runMode !== "code") {
        const workerProblem = problemWith(available, worker);
        if (!worker || workerProblem) {
          setAdvanced(true);
          throw new Error(worker ? `Model: ${workerProblem}` : "Choose a provider for the model.");
        }
        if (missing.length > 0) {
          effectiveChoice = {
            master: choice.master ?? worker,
            mid: choice.mid ?? worker,
            worker,
            reviewer: choice.reviewer ?? worker,
            verifier: choice.verifier ?? worker,
          };
        }
      } else {
        if (missing.length) {
          setAdvanced(true);
          throw new Error(`Choose a provider for ${missing.map((s) => SEATS.find((x) => x.id === s)!.label.toLowerCase()).join(", ")}.`);
        }
        for (const seat of SEATS) {
          const problem = problemWith(available, seatChoice(choice, seat.id));
          if (problem) { setAdvanced(true); throw new Error(`${seat.label}: ${problem}`); }
        }
      }
      const { roles, models } = toRequest(effectiveChoice);
      const parallel = runMode === "agent" ? 1 : undefined;
      const request = { ...shared, roles, models, parallel, workspace, hold: workspace === "worktree" && holdBranch };
      let id: string;
      if (currentProject) {
        ({ id } = await api.createRun(request));
        void afterStart(effectiveChoice, settings.data, remember);
      } else {
        const typed = newName.trim();
        const base = typed || folderName(prompt);
        let result;
        for (let n = 1; n <= 6 && !result; n++) {
          try {
            result = await api.createProject({ ...request, name: n === 1 ? base : `${base}-${n}` });
          } catch (err) {
            if (!(err instanceof Error && /already exists/.test(err.message))) throw err;
            if (typed) {
              setAdvanced(true);
              throw new Error("That folder is taken. Choose a different name.");
            }
          }
        }
        if (!result) throw new Error("Choose a different folder name in Options.");
        projectChanged(result.project);
        if (!result.id) throw new Error("The folder was created. Start a run in it to continue.");
        id = result.id;
        const next = await settings.refetch();
        if (next.data?.project === result.project) void afterStart(effectiveChoice, next.data, remember);
      }
      runStarted(id);
      navigate(`/runs/${encodeURIComponent(id)}`);
    }).finally(() => { submitting.current = false; });
  };

  const clone = () => {
    if (cloneAction.busy || submitting.current) return;
    void cloneAction.run("clone", async () => {
      const url = cloneUrl.trim();
      if (!url) throw new Error("Paste a git address first.");
      const made = await api.cloneRepo({ url, name: cloneName.trim() || undefined });
      setCloneOpen(false);
      setCloneUrl("");
      setCloneName("");
      openProject(made.path, made.name);
    });
  };

  const error = action.error instanceof Error && !(action.error instanceof ApiError)
    ? action.error.message : action.error ? "Couldn’t start. Check your project, model and options, then try again." : null;
  const approve = runMode !== "agent" && (
    <label className="start-check">
      <input type="checkbox" checked={yes} onChange={(e) => setYes(e.target.checked)}
        data-testid={currentProject ? undefined : "gallery-auto-approve"}
        aria-label="Build without asking me to approve the plan" />
      Auto-approve plan
    </label>
  );
  const summary = [
    computerAccess && "Computer on", !racing && workspace === "local" && "Local checkout",
    !racing && workspace === "worktree" && holdBranch && "Hold branch", permission && permissionLabel(permission),
    goal && "Goal set", budgetCap && `$${budgetCap} limit${racing ? " per run" : ""}`,
    racing && `Race · ${race.length} providers`, !currentProject && yes && runMode !== "agent" && "Auto-approve plan",
    !currentProject && newName.trim(),
  ].filter(Boolean).join(" · ");

  return (
    <div className={`start-page ${currentProject ? "in-project" : ""}`}>
      <div className="ask-hero">
        <div className="ask-head-row">
          <h1 data-testid="home-heading">{cloning ? "Clone a repository" : currentProject ? "Start a new run" : "Start a new project"}</h1>
        </div>
        <nav aria-label="Project destination" className="home-mode">
          <Link to="/runs" data-testid="project-mode-new" aria-current={!cloning && !currentProject ? "page" : undefined}
            onClick={() => setCloneOpen(false)}>New project</Link>
          <button type="button" data-testid="project-mode-clone" aria-pressed={cloning}
            onClick={() => { setCloneOpen(true); navigate("/runs"); }}>Clone repo</button>
          {project && <Link to="/runs/new" className="clip" data-testid="project-mode-this"
            aria-current={currentProject ? "page" : undefined} title={`Run in ${project}`}>In {project}</Link>}
        </nav>
        {cloning && (
          <form
            className="start-clone"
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
            <button type="submit" aria-label="Clone repository" className="small primary" disabled={cloneAction.busy !== null || !cloneUrl.trim()}>
              {cloneAction.busy ? "Cloning…" : "Clone"}
            </button>
            <Problem error={cloneAction.error && "Couldn’t clone this repository. Check the address, access and folder name."} />
          </form>
        )}
        <div className="home-composer" hidden={cloning}>
          <Composer
            ref={composer}
            bus
            disabled={action.busy !== null}
            placeholder={!currentProject ? "Describe a new project…" : runMode === "agent"
              ? "Describe what to build or fix…" : "Describe the task to plan and build…"}
            onSend={submit}
            footer={
              <div className="start-toolbar">
                <div className="start-models">
                <ModePicker value={runMode} onChange={setRunMode} />
                {runMode !== "code" ? (
                  <ProviderPicker
                    label={runMode === "agent" ? "Direct agent provider" : "Model provider"}
                    variant="pill"
                    side="bottom"
                    providers={list}
                    loading={providers.isLoading}
                    value={worker}
                    onChange={(pick) => setSeat("worker", pick)}
                    onMoreRoles={() => setAdvanced(true)}
                    testId={currentProject ? "agent-model-picker" : "gallery-agent-picker"}
                  />
                ) : (
                  <>
                    <ProviderPicker
                      label="Quick master model"
                      variant="pill"
                      prefix="Master"
                      side="bottom"
                      providers={list}
                      loading={providers.isLoading}
                      value={master}
                      onChange={(pick) => setSeat("master", pick)}
                      onMoreRoles={() => setAdvanced(true)}
                      testId={currentProject ? "master-model-picker" : "gallery-master-picker"}
                    />
                    <WorkersPicker
                      providers={list}
                      loading={providers.isLoading}
                      value={worker}
                      onChange={(pick) => setSeat("worker", pick)}
                      side="bottom"
                      onMoreRoles={() => setAdvanced(true)}
                    />
                  </>
                )}
                </div>
                <div className="start-controls">
                  <button className="icon" type="button" aria-label={currentProject ? "Attach" : "Attach files"}
                    title="Attach files" disabled={readingFiles} onClick={() => fileInput.current?.click()}><Paperclip size={17} /></button>
                  <DictateButton composer={composer} testId={currentProject ? "new-run-dictate-btn" : "gallery-dictate-btn"} />
                  <button ref={options} type="button" className="icon" title="Models & options" aria-label="Options"
                    aria-haspopup="dialog" aria-expanded={advanced} data-testid="gallery-options-btn"
                    onClick={() => setAdvanced(true)}><Settings2 size={18} /></button>
                  <button type="button" className="start-send" disabled={!!action.busy || readingFiles}
                    aria-label={!currentProject ? "Create the project" : runMode === "agent" ? "Start the agent" : "Start planning"}
                    onClick={() => submit()}>
                    {action.busy ? <span className="spin" aria-hidden /> : <ArrowUp size={19} />}
                  </button>
                </div>
              </div>
            }
          />
        <input
          ref={fileInput}
          type="file"
          multiple
          accept="image/*,.txt,.md,.json,.log,.csv"
          style={{ display: "none" }}
          onChange={(e) => {
            void onAttachFiles(e.target.files);
            e.target.value = "";
          }}
        />
        <AttachmentStrip testId={currentProject ? "staged-attachments" : "gallery-staged-attachments"} files={stagedFiles} onRemove={(idx) => setStagedFiles((prev) => prev.filter((_, i) => i !== idx))} />
          <div className="start-tools">
            <button type="button" className="start-text" aria-expanded={templatesOpen}
              onClick={() => { setIssueOpen(false); setTemplatesOpen(!templatesOpen); }}
              data-testid="templates-toggle">
              {template || "Templates"} <ChevronDown size={13} />
            </button>
            <button type="button" className="start-text" aria-label="Import issue" aria-expanded={issueOpen}
              ref={issueTrigger} data-testid="gallery-issue-btn" onClick={() => { setTemplatesOpen(false); setIssueOpen(!issueOpen); }}>
              <Link2 size={14} />Import issue
            </button>
            {currentProject && <button className="icon" type="button" title="Copy prompt link" data-testid="copy-prompt-link"
              aria-label="Copy a link to this prompt" onClick={async () => {
                const text = composer.current && messageText(composer.current.read());
                if (!text) return toast("Write a prompt first");
                try { await navigator.clipboard.writeText(promptLink(text, runMode)); toast("Prompt link copied"); }
                catch { toast("Couldn’t copy the link", "Allow clipboard access and try again."); }
              }}><Copy size={16} /></button>}
            {currentProject && approve}
            {needsChoice && !setup && !providers.error && !providers.isLoading && (
              <button type="button" className="start-text start-choose" onClick={(event) => { optionOpener.current = event.currentTarget; setAdvanced(true); }}>Choose providers</button>
            )}
          </div>
          {runMode === "agent" && <p className="start-summary" data-testid="direct-mode-note">The agent starts immediately without a plan review.</p>}
          {summary && <p className="start-summary">{summary}</p>}
          {templatesOpen &&
            <StarterRecipes activeTemplate={template} onPick={(recipe: StarterRecipe) => {
              setTemplate(recipe.template);
              if (recipe.mode) setRunMode(recipe.mode);
              composer.current?.setText(recipe.prompt);
              setTemplatesOpen(false);
              composer.current?.focus();
            }} />
          }
        {issueOpen && (
          <form
            className="ask-issue-bar"
            onKeyDown={(event) => {
              if (event.key === "Escape" && !event.nativeEvent.isComposing) {
                event.stopPropagation();
                closeIssue();
              }
            }}
            data-testid={currentProject ? "issue-import-bar" : "gallery-issue-bar"}
            onSubmit={(e) => {
              e.preventDefault();
              void importIssue();
            }}
          >
            <input
              className="grow mono"
              aria-label="Issue URL" placeholder="Paste GitHub or GitLab issue URL"
              value={issueUrl}
              onChange={(e) => setIssueUrl(e.target.value)}
              autoFocus
            />
            <button className="small primary" disabled={importingIssue || !issueUrl.trim()}>
              {importingIssue ? "Importing…" : "Import"}
            </button>
            <button type="button" className="icon" onClick={closeIssue} aria-label="Close issue import">
              <X size={14} />
            </button>
          </form>
        )}
          {settings.error && <Problem error="Couldn’t load project settings." onRetry={() => void settings.refetch()} />}
          {providers.error && <Problem error="Couldn’t load models." onRetry={() => void providers.refetch()} />}
          {!advanced && <Problem error={error} />}
          {setup && <ProviderSetup providers={list} checking={providers.isFetching} onConfigured={seedModels} />}
        </div>
      </div>
      {!currentProject && !cloning && <RecentRuns project={project} />}
      <Dialog.Root open={advanced} onOpenChange={setAdvanced}>
        <Dialog.Portal container={document.querySelector(".shell")}>
          <Dialog.Overlay className="start-shade" />
          <Dialog.Content className="start-options" aria-describedby={undefined}
            onOpenAutoFocus={(event) => { event.preventDefault(); closeOptions.current?.focus(); }}
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              const opener = optionOpener.current;
              (opener?.isConnected ? opener : options.current)?.focus();
              optionOpener.current = null;
            }}>
            <header>
              <Dialog.Title>Models &amp; options</Dialog.Title>
              <Dialog.Close ref={closeOptions} className="icon" aria-label="Close options"><X size={18} /></Dialog.Close>
            </header>
            <div className="start-options-body">
              <Problem error={error} />
              {!currentProject && <Field label="Folder name" hint={settings.data?.workspace}>
                <input value={newName} onChange={(e) => setNewName(e.target.value)} data-testid="new-project-name"
                  placeholder="Name it from my prompt" spellCheck={false} autoComplete="off" />
              </Field>}
              <div className="start-settings">
                {!racing && <WorkspacePicker
                  value={workspace}
                  onChange={setWorkspace}
                  hold={holdBranch}
                  onHold={setHoldBranch}
                  side="bottom"
                />}
                <ComputerAccessButton
                  value={computerAccess}
                  onChange={(next) => {
                    computerTouched.current = true;
                    setComputerAccess(next);
                  }}
                />
                <PermissionPicker value={permission} onChange={setPermission} side="bottom" />
                <GoalButton value={goal} onChange={setGoal} side="bottom" />
                {currentProject && <RaceButton providers={list} value={race} onChange={setRace} side="bottom" />}
                <SelectMenu
                  ariaLabel="Run budget cap"
                  title="Maximum USD spend cap for this run"
                  variant="pill"
                  side="bottom"
                  icon={<Coins size={12} />}
                  prefix="Cap: "
                  value={budgetCap}
                  options={budgetOptions}
                  onChange={setBudgetCap}
                  testId={currentProject ? "budget-cap-picker" : "gallery-budget-select"}
                />
              </div>
              {racing && <p className="muted">Each provider gets its own branch and budget. Choose the winner after reviewing the changes.</p>}
              {!currentProject && approve}
              {providers.error && <Problem error="Couldn’t load models." onRetry={() => void providers.refetch()} />}
              <RoleDeck
                choice={choice}
                providers={list}
                loading={providers.isLoading}
                onSeat={setSeat}
                remember={remember}
                onRemember={setRemember}
                fresh={fresh}
                missing={missing}
              />
              <div className="grid two">
                <Field label="Start from" hint="Choose a template or enter a folder.">
                  <input list="templates" value={template} onChange={(e) => setTemplate(e.target.value)} placeholder={currentProject ? "Current project" : "Empty project"} spellCheck={false} />
                  <datalist id="templates">
                    {(templates.data ?? []).map((name) => (
                      <option key={name} value={name} />
                    ))}
                  </datalist>
                </Field>
                <Field label="Custom budget cap (USD)" hint="Leave blank for no limit.">
                  <input
                    type="number"
                    min="0.1"
                    step="0.5"
                    className="mono"
                    value={budgetCap}
                    onChange={(e) => setBudgetCap(e.target.value)}
                    placeholder="unlimited"
                  />
                </Field>
              </div>
              {templates.error && <Problem error="Couldn’t load templates." onRetry={() => void templates.refetch()} />}
              {doctor.error && <Problem error="Couldn’t check project readiness." onRetry={() => void doctor.refetch()} />}
              {doctorReport && <details className="start-checks">
                <summary data-testid="doctor-pill">Project checks · {doctorReport.summary}</summary>
                <ul data-testid="doctor-drawer">
                  {doctorReport.checks.map((check) => <li key={check.id}>
                    <strong>{check.label} · {check.status}</strong>
                    <p>{check.detail}</p>{check.fix && <p>{check.fix}</p>}
                  </li>)}
                </ul>
              </details>}
            </div>
            <footer><Dialog.Close className="primary small">Done</Dialog.Close></footer>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </div>
  );
}
