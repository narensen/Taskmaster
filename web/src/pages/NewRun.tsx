import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowUp,
  CheckCircle2,
  ChevronDown,
  Coins,
  Link2,
  ListChecks,
  Paperclip,
  Settings2,
  ShieldAlert,
  X,
} from "lucide-react";
import { api, type DoctorReport, type PermissionMode, type WorkspaceMode } from "../api";
import { navigate } from "../router";
import { Composer, messageText, type ComposerHandle, type Message } from "../composer";
import { Field, Problem, useAction, useLoad } from "../ui";
import { toast } from "../overlay";
import { RoleDeck } from "../components/RoleDeck";
import { DictateButton } from "../components/DictateButton";
import { ModePicker, useRunMode } from "../components/ModePicker";
import {
  AttachmentStrip,
  ComputerAccessButton,
  GoalButton,
  PermissionPicker,
  RaceButton,
  WorkspacePicker,
  readStagedAttachments,
  type GoalChoice,
  type StagedAttachment,
} from "../components/RunOptions";
import { promptLink, readPromptLink } from "../promptLink";
import { PagesPicker, resolvePages, type Pages } from "../components/PagesPicker";
import { ProviderPicker, WorkersPicker } from "../components/ProviderPicker";
import { SelectMenu } from "../components/SelectMenu";
import { StarterRecipes, type StarterRecipe } from "../components/StarterRecipes";
import { afterStart, problemWith, SEATS, seatChoice, suggestLineup, toRequest, useChoice } from "../rolechoice";
import { prefs, setPrefs } from "../prefs";
import { useProviders, useSettings } from "../query";
import { ProviderSetup, noneInstalled } from "../components/ProviderSetup";
import { runStarted } from "../notify";

const BUDGET_PRESETS = [
  { label: "Unlimited", value: "" },
  { label: "$0.50", value: "0.5" },
  { label: "$2", value: "2" },
  { label: "$5", value: "5" },
  { label: "$15", value: "15" },
];

export function NewRun() {
  const providers = useProviders();
  const templates = useLoad(api.templates, []);
  const doctor = useLoad(api.doctor, []);
  const [doctorOpen, setDoctorOpen] = useState(false);
  const [template, setTemplate] = useState("");
  const settings = useSettings();
  const max = settings.data?.machine?.max_parallel ?? null;
  const [pages, setPagesState] = useState<Pages | null>(() => prefs().parallel);
  const setPages = (v: Pages) => {
    setPagesState(v);
    setPrefs({ parallel: v });
  };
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
  const [issueUrl, setIssueUrl] = useState("");
  const [importingIssue, setImportingIssue] = useState(false);
  const [stagedFiles, setStagedFiles] = useState<StagedAttachment[]>([]);
  const fileInput = useRef<HTMLInputElement>(null);
  const { choice, setSeat, applyChoice, missing, fresh } = useChoice(settings.data);
  const composer = useRef<ComposerHandle>(null);
  const action = useAction();
  const [advanced, setAdvanced] = useState(false);
  const rolesPopRef = useRef<HTMLElement>(null);
  useEffect(() => {
    if (!advanced) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".prov-pop, .select-pop")) {
        setAdvanced(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [advanced]);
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

  const doctorReport: DoctorReport | null = doctor.data ?? null;
  const doctorTone = useMemo(() => {
    if (!doctorReport) return "muted";
    if (!doctorReport.ok) return "rose";
    if (doctorReport.checks.some((c) => c.status === "warn")) return "amber";
    return "emerald";
  }, [doctorReport]);

  useEffect(() => {
    composer.current?.focus();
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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Roles & pages opens as a modal when the user clicks Options / More roles, or on submit
  // if a required role is still unconfigured (never blocking the composer on initial load).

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

  const onAttachFiles = async (files: FileList | null) => {
    const next = await readStagedAttachments(files, (title, detail) => toast(title, detail));
    if (next.length > 0) setStagedFiles((prev) => [...prev, ...next]);
  };

  const submit = (message?: Message) => {
    const m = message ?? composer.current?.read();
    if (!m) return;
    const prompt = messageText(m);
    void action.run("create", async () => {
      if (!prompt) throw new Error("Write what to build first.");
      // O5: a race runs the request once per provider, each with that provider in every seat.
      if (race.length >= 2) {
        const parsed = budgetCap.trim() ? Number(budgetCap.trim()) : undefined;
        const made = await api.createRace({
          prompt,
          providers: race,
          mode: runMode,
          yes: runMode === "agent" ? true : yes,
          parallel: pages == null ? undefined : resolvePages(pages, max ?? 32),
          max_cost_usd: parsed && Number.isFinite(parsed) && parsed > 0 ? parsed : undefined,
          permission_mode: permission ?? undefined,
          computer_use: computerAccess,
        });
        for (const run of made.runs) {
          for (const att of stagedFiles) {
            await api.addAttachment(run.run, { name: att.name, mime: att.mime, data_base64: att.data_base64 }).catch(() => {});
          }
        }
        composer.current?.clear();
        setStagedFiles([]);
        setRace([]);
        navigate(`/races/${encodeURIComponent(made.id)}`);
        return;
      }
      if (runMode === "agent") {
        const workerProblem = problemWith(list, worker);
        if (!worker || workerProblem) {
          setAdvanced(true);
          throw new Error(worker ? `Agent: ${workerProblem}` : "Choose a provider for the agent.");
        }
      } else {
        if (missing.length) {
          setAdvanced(true);
          throw new Error(`Choose a provider for ${missing.map((s) => SEATS.find((x) => x.id === s)!.label.toLowerCase()).join(", ")}.`);
        }
        for (const seat of SEATS) {
          const problem = problemWith(list, seatChoice(choice, seat.id));
          if (problem) throw new Error(`${seat.label}: ${problem}`);
        }
        if (pages == null) {
          setAdvanced(true);
          throw new Error("Choose how many pages to run at once.");
        }
      }
      const { roles, models } = toRequest(choice);
      const parallel = runMode === "agent" ? 1 : resolvePages(pages!, max ?? 32);
      const parsedCap = budgetCap.trim() ? Number(budgetCap.trim()) : undefined;
      const max_cost_usd = parsedCap && Number.isFinite(parsedCap) && parsedCap > 0 ? parsedCap : undefined;
      const { id } = await api.createRun({
        prompt,
        template: template || undefined,
        parallel,
        yes: runMode === "agent" ? true : yes,
        roles,
        models,
        max_cost_usd,
        mode: runMode,
        permission_mode: permission ?? undefined,
        goal: goal?.condition,
        goal_max_turns: goal?.maxTurns,
        computer_use: computerAccess,
        workspace,
        hold: workspace === "worktree" ? holdBranch : false,
        attachments: stagedFiles.map((f) => ({ name: f.name, mime: f.mime, data_base64: f.data_base64 })),
      });
      setStagedFiles([]);
      void afterStart(choice, settings.data, remember);
      runStarted(id);
      composer.current?.clear();
      navigate(`/runs/${encodeURIComponent(id)}`);
    });
  };

  return (
    <div className="page ask-page">
      <div className="ask-hero">
        <div className="ask-head-row">
          <h1>
            New run{project ? <> <span className="ask-project-sep">/</span> <span className="ask-project">{project}</span></> : null}
          </h1>
          {doctorReport && (
            <button
              type="button"
              className={`doctor-pill tone-${doctorTone}`}
              onClick={() => setDoctorOpen((v) => !v)}
              aria-expanded={doctorOpen}
              data-testid="doctor-pill"
            >
              {doctorTone === "emerald" ? (
                <CheckCircle2 size={12} aria-hidden />
              ) : doctorTone === "rose" ? (
                <ShieldAlert size={12} aria-hidden />
              ) : (
                <AlertTriangle size={12} aria-hidden />
              )}
              <span>{doctorReport.summary}</span>
            </button>
          )}
        </div>

        {doctorOpen && doctorReport && (
          <section className="doctor-drawer" aria-label="Preflight readiness checks" data-testid="doctor-drawer">
            <div className="row between">
              <strong>Preflight</strong>
              <button type="button" className="icon" onClick={() => setDoctorOpen(false)} aria-label="Close doctor">
                <X size={14} />
              </button>
            </div>
            <ul className="doctor-list">
              {doctorReport.checks.map((c) => (
                <li key={c.id} className={`doctor-item st-${c.status}`}>
                  <span className={`doctor-dot st-${c.status}`} aria-hidden />
                  <div className="doctor-item-copy">
                    <div className="row gap">
                      <strong>{c.label}</strong>
                      <span className="muted small mono">{c.category}</span>
                    </div>
                    <div className="small muted">{c.detail}</div>
                    {c.fix && <div className="doctor-fix small">{c.fix}</div>}
                  </div>
                </li>
              ))}
            </ul>
          </section>
        )}

        <Composer
          ref={composer}
          bus
          placeholder={
            runMode === "agent"
              ? "Describe what to build or fix… (@ files, # PRs, $ skills, / commands)"
              : "Describe the task to plan and build… (@ files, # PRs, $ skills, / commands)"
          }
          onSend={(m) => submit(m)}
          footer={
            <div className="composer-foot-unified">
              <div className="composer-group composer-models">
                <ModePicker value={runMode} onChange={setRunMode} />
                <span className="composer-pill-sep" aria-hidden />
                {runMode === "agent" ? (
                  <ProviderPicker
                    label="Direct agent provider"
                    variant="pill"
                    prefix="Agent"
                    side="bottom"
                    providers={list}
                    loading={providers.isLoading}
                    value={worker}
                    onChange={(pick) => setSeat("worker", pick)}
                    onMoreRoles={() => setAdvanced(true)}
                    testId="agent-model-picker"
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
                      testId="master-model-picker"
                    />
                    <WorkersPicker
                      providers={list}
                      loading={providers.isLoading}
                      value={worker}
                      onChange={(pick) => setSeat("worker", pick)}
                      pages={pages}
                      onPages={setPages}
                      max={max}
                      side="bottom"
                      onMoreRoles={() => setAdvanced(true)}
                    />
                  </>
                )}
                <WorkspacePicker
                  value={workspace}
                  onChange={setWorkspace}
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
                <RaceButton providers={list} value={race} onChange={setRace} side="bottom" />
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
                  testId="budget-cap-picker"
                />
              </div>
              <div className="composer-group composer-end-actions">
                <DictateButton composer={composer} testId="new-run-dictate-btn" />
                <button
                  type="button"
                  className="comp-icon-btn"
                  aria-label="Attach"
                  title="Attach files or screenshots"
                  onClick={() => fileInput.current?.click()}
                >
                  <Paperclip size={14} />
                </button>
                <button
                  type="button"
                  className={`comp-icon-btn ${issueOpen ? "is-active" : ""}`}
                  aria-label="Import issue"
                  title="Import a GitHub or GitLab issue URL"
                  aria-expanded={issueOpen}
                  onClick={() => setIssueOpen((v) => !v)}
                >
                  <Link2 size={14} />
                </button>
                <button
                  type="button"
                  className="comp-icon-btn"
                  aria-label="Copy a link to this prompt"
                  title="Copy a link that opens New Run with this prompt"
                  data-testid="copy-prompt-link"
                  onClick={() => {
                    const text = composer.current ? messageText(composer.current.read()) : "";
                    if (!text.trim()) {
                      toast("Write a prompt first", "The link carries the text in the composer.");
                      return;
                    }
                    void navigator.clipboard?.writeText(promptLink(text, runMode)).then(() => toast("Prompt link copied", undefined, 2000));
                  }}
                >
                  <ListChecks size={14} />
                </button>
                <button
                  type="button"
                  className="send-btn"
                  aria-label={runMode === "agent" ? "Start the agent" : "Start planning"}
                  disabled={action.busy !== null}
                  onClick={() => submit()}
                >
                  {action.busy ? <span className="spin" aria-hidden /> : <ArrowUp size={15} />}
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
        <AttachmentStrip files={stagedFiles} onRemove={(idx) => setStagedFiles((prev) => prev.filter((_, i) => i !== idx))} />
        {issueOpen && (
          <form
            className="ask-issue-bar"
            data-testid="issue-import-bar"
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
            <button className="small primary" disabled={importingIssue || !issueUrl.trim()}>
              {importingIssue ? "Importing…" : "Import"}
            </button>
            <button type="button" className="icon" onClick={() => setIssueOpen(false)} aria-label="Close issue import">
              <X size={14} />
            </button>
          </form>
        )}
        <div className="ask-options">
          {runMode === "agent" ? (
            <span className="muted small" data-testid="direct-mode-note">
              Direct thread · starts right away in {workspace === "local" ? "local checkout" : holdBranch ? "worktree branch (held for PR)" : "isolated worktree"}
            </span>
          ) : (
            <label
              className={`auto-approve-switch ${yes ? "on" : ""}`}
              title="Build without asking me to approve the plan"
            >
              <input
                type="checkbox"
                className="auto-approve-input"
                aria-label="Build without asking me to approve the plan"
                checked={yes}
                onChange={(e) => setYes(e.target.checked)}
              />
              <span className="auto-approve-track" aria-hidden>
                <span className="auto-approve-thumb" />
              </span>
              <span className="auto-approve-label">Auto-approve plan</span>
            </label>
          )}
          <div className="ask-options-end">
            <button
              type="button"
              className={`ghost small ask-options-btn ${advanced ? "on" : ""}`}
              onClick={() => setAdvanced((v) => !v)}
              aria-expanded={advanced}
            >
              <Settings2 size={12} aria-hidden />
              <span>Options</span>
              <ChevronDown size={11} className={`opt-chev ${advanced ? "open" : ""}`} aria-hidden />
            </button>
          </div>
        </div>
        <Problem error={action.error} />
        {!noneInstalled(providers.data) && (missing.length > 0 || pages == null) && (
          <p className="home-choose">
            <button type="button" className="link" onClick={() => setAdvanced(true)}>
              {missing.length ? "Choose providers" : "Choose pages at once"}
            </button>
            {list.some((pr) => pr.installed) && (
              <>
                {" · "}
                <button
                  type="button"
                  className="link strong"
                  data-testid="newrun-auto-pick"
                  onClick={() => {
                    const suggested = suggestLineup(list);
                    if (!suggested) return;
                    applyChoice({
                      master: suggested.master.pick,
                      mid: suggested.mid.pick,
                      worker: suggested.worker.pick,
                      reviewer: suggested.checker.pick,
                      verifier: suggested.checker.pick,
                    });
                    if (pages == null) setPages(Math.min(2, max ?? 2));
                    toast("Balanced lineup selected", "Ready to start run.", 2000);
                  }}
                >
                  Auto-pick best lineup
                </button>
              </>
            )}
          </p>
        )}
        {!noneInstalled(providers.data) && (
          <StarterRecipes
            activeTemplate={template}
            onPick={(recipe: StarterRecipe) => {
              setTemplate((cur) => (cur === recipe.template ? "" : recipe.template));
              if (recipe.mode) setRunMode(recipe.mode);
              composer.current?.setText(recipe.prompt);
              composer.current?.focus();
            }}
          />
        )}
        {noneInstalled(providers.data) && (
          <ProviderSetup
            providers={list}
            checking={providers.isFetching}
            onConfigured={(freshProviders) => {
              const suggested = suggestLineup(freshProviders);
              if (!suggested) return;
              applyChoice({
                master: suggested.master.pick,
                mid: suggested.mid.pick,
                worker: suggested.worker.pick,
                reviewer: suggested.checker.pick,
                verifier: suggested.checker.pick,
              });
              if (pages == null) setPages(Math.min(2, max ?? 2));
            }}
          />
        )}
        {advanced && (
          <div
            className="roles-modal-backdrop"
            onMouseDown={(e) => {
              if (e.target === e.currentTarget) setAdvanced(false);
            }}
          >
            <section
              ref={rolesPopRef}
              className="ask-advanced roles-popup roles-modal"
              role="dialog"
              aria-modal="true"
              aria-label="Roles and pages"
            >
              <div className="row between">
                <h2 className="section-title">Roles and pages</h2>
                <button type="button" className="icon" aria-label="Close options" onClick={() => setAdvanced(false)}>
                  <X size={15} />
                </button>
              </div>
              <Problem error={providers.error} onRetry={() => void providers.refetch()} />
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
              <PagesPicker value={pages} onChange={setPages} max={max} />
              <div className="grid two">
                <Field label="Start from" hint="Template or folder for a new project.">
                  <input list="templates" value={template} onChange={(e) => setTemplate(e.target.value)} placeholder="current project" spellCheck={false} />
                  <datalist id="templates">
                    {(templates.data ?? []).map((name) => (
                      <option key={name} value={name} />
                    ))}
                  </datalist>
                </Field>
                <Field label="Custom budget cap (USD)" hint="Stops the run gracefully at this ceiling.">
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
              <div className="roles-popup-foot">
                <button className="primary small" disabled={action.busy !== null} onClick={() => submit()}>
                  {action.busy ? "Starting…" : runMode === "agent" ? "Start the agent" : "Start planning"}
                </button>
              </div>
            </section>
          </div>
        )}
      </div>
    </div>
  );
}

