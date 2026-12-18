// Settings sections for Phase 3-5 daemon operations: notifications & webhooks,
// scheduled runs, remote runners & environments, monthly spend,
// retention GC, egress audit log, stratified scorecard, and eval suite overview.

import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  api,
  type EnrolledRunnerView,
  type EvalRunSummary,
  type GcReport,
  type NodeHealth,
  type NotificationConfig,
  type RemoteRunnerJob,
} from "../api";
import { Problem, Switch } from "../ui";
import { keys, useCachedLoad } from "../query";
import { toast } from "../overlay";
import { SelectMenu } from "../components/SelectMenu";
import { Link } from "../router";

function OpsSection({ id, title, note, children }: { id: string; title: string; note?: string; children: ReactNode }) {
  return (
    <section id={id} className="settings-section" aria-labelledby={`h-${id}`}>
      <div className="settings-head">
        <h2 className="section-title" id={`h-${id}`}>
          {title}
        </h2>
        {note && <p className="muted small">{note}</p>}
      </div>
      <div className="settings-body">{children}</div>
    </section>
  );
}

export function WebhookNotificationsSection() {
  const loaded = useCachedLoad(keys.notifications, api.notifications, 30_000);
  const [draft, setDraft] = useState<NotificationConfig | null>(null);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const data = loaded.data;
  const cfg: NotificationConfig = draft ?? data ?? {
    desktop: true,
    webhook_url: "",
    on_approval: true,
    on_limit: true,
    on_finish: true,
  };

  const save = async () => {
    setSaving(true);
    setActionError(null);
    try {
      const next = await api.updateNotifications({
        ...cfg,
        webhook_url: cfg.webhook_url?.trim() || null,
      });
      loaded.setData(next);
      setDraft(null);
      toast("Daemon alerts saved");
    } catch (err) {
      setActionError("Could not save daemon alerts. Your changes are still here.");
      toast("Could not save alerts", err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const sendTest = async () => {
    setTesting(true);
    setActionError(null);
    try {
      const res = await api.testNotification();
      toast(res.sent ? "Test alert dispatched" : "Alerts are disabled");
    } catch (err) {
      setActionError("Could not send a test alert. Try again.");
      toast("Test alert failed", err instanceof Error ? err.message : String(err));
    } finally {
      setTesting(false);
    }
  };

  return (
    <OpsSection
      id="daemon-alerts"
      title="Daemon alerts & webhooks"
      note="Daemon-side desktop notifications and HTTPS webhooks (Slack, Discord, or custom). Payloads are scrubbed for secrets before sending."
    >
      <div className="ops-stack" data-testid="ops-notifications">
        {loaded.error && (
          <Problem error="Couldn’t load daemon alert settings." onRetry={() => void loaded.reload()} />
        )}
        {actionError && <Problem error={actionError} />}
        {!data ? (
          loaded.error ? null : <p className="muted small" role="status">Loading alert settings…</p>
        ) : (
          <>
            <label className="row between gap">
              <span>Daemon desktop notifications</span>
              <Switch on={cfg.desktop} label="Daemon desktop notifications" onChange={(desktop) => setDraft({ ...cfg, desktop })} />
            </label>
            <div className="row gap wrap">
              <label className="check small">
                <input type="checkbox" checked={cfg.on_approval} onChange={(e) => setDraft({ ...cfg, on_approval: e.target.checked })} />
                Approval waiting
              </label>
              <label className="check small">
                <input type="checkbox" checked={cfg.on_limit} onChange={(e) => setDraft({ ...cfg, on_limit: e.target.checked })} />
                Provider limit hit
              </label>
              <label className="check small">
                <input type="checkbox" checked={cfg.on_finish} onChange={(e) => setDraft({ ...cfg, on_finish: e.target.checked })} />
                Run finished
              </label>
            </div>
            <div className="row gap wrap">
              <input
                className="grow mono"
                aria-label="Webhook URL"
                placeholder="https://hooks.example.com/taskmaster"
                value={cfg.webhook_url ?? ""}
                onChange={(e) => setDraft({ ...cfg, webhook_url: e.target.value })}
              />
              <button type="button" className="small" disabled={saving || !draft} onClick={() => void save()}>
                {saving ? <><span className="spin" aria-hidden /> Saving…</> : "Save"}
              </button>
              <button type="button" className="ghost small" disabled={testing} onClick={() => void sendTest()}>
                {testing ? <><span className="spin" aria-hidden /> Sending…</> : "Send test"}
              </button>
            </div>
          </>
        )}
      </div>
    </OpsSection>
  );
}

export function SchedulesSection() {
  const loaded = useCachedLoad(keys.schedules, api.schedules, 30_000);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<"cron" | "once">("cron");
  const [schedule, setSchedule] = useState("nightly");
  const [prompt, setPrompt] = useState("");
  const [cap, setCap] = useState("");
  const [busy, setBusy] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !prompt.trim()) return;
    setBusy(true);
    setActionError(null);
    try {
      const parsedCap = cap.trim() ? Number(cap.trim()) : undefined;
      await api.upsertSchedule({
        name: name.trim(),
        kind,
        schedule: kind === "cron" ? schedule.trim() || "nightly" : undefined,
        when: kind === "once" ? schedule.trim() || "20m" : undefined,
        prompt: prompt.trim(),
        max_cost_usd: parsedCap && Number.isFinite(parsedCap) ? parsedCap : undefined,
      });
      setName("");
      setPrompt("");
      setCap("");
      await loaded.reload();
      toast(kind === "once" ? "Future run scheduled" : "Schedule saved");
    } catch (err) {
      toast("Invalid schedule", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const toggle = async (id: string, label: string, enabled: boolean) => {
    setBusyId(id);
    setActionError(null);
    try {
      await api.toggleSchedule(id, enabled);
      await loaded.reload();
    } catch {
      setActionError(`Couldn’t update ${label}. Try again.`);
    } finally {
      setBusyId(null);
    }
  };

  const run = async (id: string, label: string) => {
    setBusyId(id);
    setActionError(null);
    try {
      const res = await api.runSchedule(id);
      toast("Schedule started", res.run_id);
      await loaded.reload();
    } catch (err) {
      setActionError(`Couldn’t start ${label}.`);
      toast("Could not run schedule", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const remove = async (id: string, label: string) => {
    setBusyId(id);
    setActionError(null);
    try {
      await api.removeSchedule(id);
      await loaded.reload();
    } catch {
      setActionError(`Couldn’t remove ${label}. Try again.`);
    } finally {
      setBusyId(null);
    }
  };

  const data = loaded.data;

  return (
    <OpsSection
      id="schedules"
      title="Scheduled runs"
      note="Recurring runs on a preset (hourly, morning, weekdays, nightly, weekly, cron) or one-shot future tasks (20m, tomorrow 09:00), executed automatically by the daemon."
    >
      <div className="ops-stack" data-testid="ops-schedules">
        <div className="row between gap wrap">
          <span className="muted small">Routines is the main home for tasks, feed watches, workflows, and project schedules.</span>
          <Link to="/routines?tab=schedules" className="small">
            Open Routines →
          </Link>
        </div>
        {loaded.error && <Problem error="Couldn’t load scheduled runs." onRetry={() => void loaded.reload()} />}
        {actionError && <Problem error={actionError} />}
        {loaded.loading && !data ? (
          <div className="muted small" role="status">Loading scheduled runs…</div>
        ) : data && data.length === 0 ? (
          <div className="muted small">No scheduled runs configured.</div>
        ) : data ? (
          <ul className="plain-list">
            {data.map((s) => (
              <li key={s.id} className="ops-row">
                <div className="grow">
                  <div className="row gap wrap">
                    <strong>{s.name}</strong>
                    <span className="mono small muted">{s.kind === "once" ? `once (${s.schedule})` : s.schedule}</span>
                    {s.max_cost_usd != null && <span className="mono small muted">cap ${s.max_cost_usd}</span>}
                    {s.next_run_at && s.enabled && (
                      <span className="mono small muted">next {new Date(s.next_run_at).toLocaleString()}</span>
                    )}
                    {s.last_run_id && (
                      <span className="mono small muted">last {s.last_run_id}</span>
                    )}
                  </div>
                  <div className="muted small clip">{s.prompt}</div>
                </div>
                <Switch
                  on={s.enabled}
                  disabled={busyId === s.id}
                  label={`Enable ${s.name}`}
                  onChange={(enabled) => void toggle(s.id, s.name, enabled)}
                />
                <button
                  type="button"
                  className="icon"
                  disabled={busyId === s.id}
                  aria-label={`Run ${s.name} now`}
                  onClick={() => void run(s.id, s.name)}
                >
                  run
                </button>
                <button
                  type="button"
                  className="icon"
                  disabled={busyId === s.id}
                  aria-label={`Remove ${s.name}`}
                  onClick={() => void remove(s.id, s.name)}
                >
                  remove
                </button>
              </li>
            ))}
          </ul>
        ) : null}
        <form className="ops-form-grid" onSubmit={(e) => void add(e)}>
          <input aria-label="Schedule name" placeholder="Name (e.g. Nightly audit)" value={name} onChange={(e) => setName(e.target.value)} />
          <div className="row gap">
            <select
              className="mono small"
              value={kind}
              onChange={(e) => {
                const next = e.target.value as "cron" | "once";
                setKind(next);
                setSchedule(next === "once" ? "20m" : "nightly");
              }}
              aria-label="Schedule kind"
            >
              <option value="cron">recurring</option>
              <option value="once">once</option>
            </select>
            <input
              className="mono grow"
              aria-label="Schedule time or preset"
              placeholder={kind === "once" ? "20m | 18:30 | tomorrow 09:00" : "nightly | weekdays | 0 3 * * *"}
              value={schedule}
              onChange={(e) => setSchedule(e.target.value)}
            />
          </div>
          <input className="mono" aria-label="Cost cap in USD" type="number" step="0.5" min="0.1" placeholder="Cap USD" value={cap} onChange={(e) => setCap(e.target.value)} />
          <input className="ops-span-full" aria-label="Prompt for the scheduled run" placeholder="Prompt for the scheduled run" value={prompt} onChange={(e) => setPrompt(e.target.value)} />
          <div>
            <button type="submit" className="small" disabled={busy || !name.trim() || !prompt.trim()}>
              {busy ? <><span className="spin" aria-hidden /> Adding…</> : kind === "once" ? "Schedule future run" : "Add schedule"}
            </button>
          </div>
        </form>
      </div>
    </OpsSection>
  );
}

export function RemoteMeshSection() {
  const runners = useCachedLoad(keys.runners, api.runners, 30_000);
  const envs = useCachedLoad(keys.environments, api.environments, 30_000);
  const [kind, setKind] = useState<"runner" | "environment">("runner");
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [probes, setProbes] = useState<Record<string, NodeHealth>>({});
  const [enrolled, setEnrolled] = useState<EnrolledRunnerView[]>([]);
  const [enrolledState, setEnrolledState] = useState<"loading" | "ready" | "error">("loading");
  const [jobs, setJobs] = useState<RemoteRunnerJob[]>([]);
  const [enrollLabel, setEnrollLabel] = useState("");
  const [joinCmd, setJoinCmd] = useState<string | null>(null);
  const [enrolling, setEnrolling] = useState(false);
  const [adding, setAdding] = useState(false);
  const [finding, setFinding] = useState(false);
  const [discoveryError, setDiscoveryError] = useState<string | null>(null);
  const [nodeError, setNodeError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [found, setFound] = useState<import("../api").DiscoveredHost[] | null>(null);
  const formRef = useRef<HTMLFormElement>(null);

  const loadEnrolled = async () => {
    setEnrolledState("loading");
    try {
      const res = await api.enrolledRunners();
      setEnrolled(res.runners);
      setJobs(res.jobs);
      setEnrolledState("ready");
    } catch {
      setEnrolledState("error");
    }
  };

  useEffect(() => {
    void loadEnrolled();
  }, []);

  const enroll = async () => {
    setEnrolling(true);
    setNodeError(null);
    try {
      const res = await api.enrollRunner({ label: enrollLabel.trim() || "Remote Orb" });
      setJoinCmd(res.join_command);
      setEnrollLabel("");
      await navigator.clipboard?.writeText(res.join_command).catch(() => {});
      toast("Runner enrollment token created", "Run the join command on your remote machine.");
      void loadEnrolled();
    } catch (err) {
      setNodeError("Couldn’t create the runner enrollment token. Try again.");
      toast("Enrollment failed", err instanceof Error ? err.message : String(err));
    } finally {
      setEnrolling(false);
    }
  };

  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !url.trim() || adding) return;
    setAdding(true);
    setNodeError(null);
    try {
      const body = { name: name.trim(), url: url.trim(), token: token.trim() || undefined };
      if (kind === "runner") {
        await api.upsertRunner(body);
        await runners.reload();
      } else {
        await api.upsertEnvironment(body);
        await envs.reload();
      }
      setName("");
      setUrl("");
      setToken("");
      toast(`${kind === "runner" ? "Runner" : "Environment"} saved`);
    } catch (err) {
      setNodeError(`Couldn’t save this ${kind}. Check the address and try again.`);
      toast("Could not save node", err instanceof Error ? err.message : String(err));
    } finally {
      setAdding(false);
    }
  };

  const probe = async (id: string, label: string) => {
    setNodeError(null);
    try {
      const h = await api.probeRunner(id);
      setProbes((prev) => ({ ...prev, [id]: h }));
    } catch (err) {
      setNodeError(`Couldn’t probe ${label}. Try again.`);
      toast("Probe failed", err instanceof Error ? err.message : String(err));
    }
  };

  const discover = async () => {
    setFinding(true);
    setDiscoveryError(null);
    try {
      setFound(await api.discoverHosts());
    } catch {
      setFound(null);
      setDiscoveryError("Couldn’t search ~/.ssh/config or WSL. Try again.");
    } finally {
      setFinding(false);
    }
  };

  return (
    <OpsSection
      id="remote-mesh"
      title="Remote runners & environments"
      note="Connect remote tm-daemon hosts over Tailscale or LAN. Bearer tokens are vaulted in the OS keychain and never exported."
    >
      <div className="ops-stack" data-testid="ops-mesh">
        <div className="ops-subblock" data-testid="self-hosted-orbs">
          <div className="row between wrap gap">
            <div className="muted small strong">
              Self-Hosted Orbs ({enrolledState === "loading" ? "…" : enrolled.length} enrolled · NAT-safe outbound polling)
            </div>
            <div className="row gap wrap">
              <input
                className="mono"
                aria-label="New runner name"
                placeholder="Runner name (e.g. linux-gpu)"
                value={enrollLabel}
                onChange={(e) => setEnrollLabel(e.target.value)}
              />
              <button
                type="button"
                className="primary small"
                disabled={enrolling}
                onClick={() => void enroll()}
                data-testid="enroll-runner-btn"
              >
                {enrolling ? <><span className="spin" aria-hidden /> Generating…</> : "Enroll Runner"}
              </button>
            </div>
          </div>
          {enrolledState === "error" && (
            <Problem error="Couldn’t load enrolled runners." onRetry={() => void loadEnrolled()} />
          )}
          <div className="row gap wrap" data-testid="host-discovery">
            <button
              type="button"
              className="ghost small"
              disabled={finding}
              onClick={() => void discover()}
            >
              {finding ? <><span className="spin" aria-hidden /> Searching…</> : "Find SSH and WSL hosts"}
            </button>
            {discoveryError && <Problem error={discoveryError} onRetry={() => void discover()} />}
            {found?.length === 0 && <span className="muted small">None found in ~/.ssh/config or WSL.</span>}
            {found?.map((h) => (
              <button
                key={`${h.source}:${h.name}`}
                type="button"
                className="chip small"
                title={`${h.user ? `${h.user}@` : ""}${h.address}${h.port ? `:${h.port}` : ""}`}
                onClick={() => {
                  setKind("runner");
                  setName(h.name);
                  setUrl(`http://${h.address}:47737`);
                  setNotice(`Filled ${h.name} into the form below.`);
                  requestAnimationFrame(() => {
                    formRef.current?.scrollIntoView({ block: "center" });
                    formRef.current?.querySelector<HTMLInputElement>('input[aria-label="Node name"]')?.focus();
                  });
                }}
              >
                {h.source} · {h.name}
              </button>
            ))}
          </div>
          {notice && <span className="muted small" role="status">{notice}</span>}
          {joinCmd && (
            <pre className="phase4-join-cmd mono small" data-testid="runner-join-command">
              {joinCmd}
            </pre>
          )}
          {enrolledState === "loading" && enrolled.length === 0 && (
            <div className="muted small" role="status">Loading enrolled runners…</div>
          )}
          {enrolled.length > 0 && (
            <ul className="plain-list">
              {enrolled.map((r) => (
                <li key={r.id} className="ops-row">
                  <div className="grow">
                    <div className="row gap wrap">
                      <strong>{r.name}</strong>
                      <span className="small muted">{r.online ? "online" : "offline"}</span>
                      <span className="mono small muted">{r.os}/{r.arch} · {r.cpus} CPUs</span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="icon"
                    aria-label={`Revoke ${r.name}`}
                    onClick={() => {
                      setNodeError(null);
                      void api.revokeEnrolledRunner(r.id).then(
                        () => loadEnrolled(),
                        () => setNodeError(`Couldn’t revoke ${r.name}. Try again.`),
                      );
                    }}
                  >
                    revoke
                  </button>
                </li>
              ))}
            </ul>
          )}
          {jobs.length > 0 && (
            <div className="muted small mono">Recent remote jobs: {jobs.length}</div>
          )}
        </div>
        <div className="muted small strong">Runners ({runners.data?.length ?? (runners.loading ? "…" : 0)})</div>
        {runners.error && <Problem error="Couldn’t load remote runners." onRetry={() => void runners.reload()} />}
        {runners.loading && !runners.data ? (
          <div className="muted small" role="status">Loading remote runners…</div>
        ) : runners.data && runners.data.length === 0 ? (
          <div className="muted small">No remote runners linked.</div>
        ) : runners.data ? (
          <ul className="plain-list">
            {runners.data.map((n) => {
              const p = probes[n.id];
              return (
                <li key={n.id} className="ops-row">
                  <div className="grow">
                    <div className="row gap wrap">
                      <strong>{n.name}</strong>
                      <span className="mono small muted">{n.url}</span>
                      {n.has_token && <span className="mono small muted">· vaulted token</span>}
                    </div>
                    {p && (
                      <div className="muted small mono">
                        {p.reachable ? `reachable · ${p.latency_ms}ms${p.version ? ` · v${p.version}` : ""}` : `unreachable · ${p.error ?? "error"}`}
                      </div>
                    )}
                  </div>
                  <button type="button" className="ghost small" onClick={() => void probe(n.id, n.name)}>Probe</button>
                  <button
                    type="button"
                    className="icon"
                    aria-label={`Remove runner ${n.name}`}
                    onClick={() => {
                      setNodeError(null);
                      void api.removeRunner(n.id).then(
                        () => runners.reload(),
                        () => setNodeError(`Couldn’t remove ${n.name}. Try again.`),
                      );
                    }}
                  >
                    remove
                  </button>
                </li>
              );
            })}
          </ul>
        ) : null}
        <div className="muted small strong">Environments ({envs.data?.length ?? (envs.loading ? "…" : 0)})</div>
        {envs.error && <Problem error="Couldn’t load remote environments." onRetry={() => void envs.reload()} />}
        {envs.loading && !envs.data ? (
          <div className="muted small" role="status">Loading remote environments…</div>
        ) : envs.data && envs.data.length === 0 ? (
          <div className="muted small">No remote environments linked.</div>
        ) : envs.data ? (
          <ul className="plain-list">
            {envs.data.map((n) => (
              <li key={n.id} className="ops-row">
                <div className="grow">
                  <div className="row gap wrap">
                    <strong>{n.name}</strong>
                    <span className="mono small muted">{n.url}</span>
                    {n.has_token && <span className="mono small muted">· vaulted token</span>}
                  </div>
                </div>
                <button
                  type="button"
                  className="icon"
                  aria-label={`Remove environment ${n.name}`}
                  onClick={() => {
                    setNodeError(null);
                    void api.removeEnvironment(n.id).then(
                      () => envs.reload(),
                      () => setNodeError(`Couldn’t remove ${n.name}. Try again.`),
                    );
                  }}
                >
                  remove
                </button>
              </li>
            ))}
          </ul>
        ) : null}
        <form ref={formRef} className="ops-form-grid" onSubmit={(e) => void add(e)}>
          <SelectMenu
            ariaLabel="Node kind"
            value={kind}
            options={[
              { value: "runner", label: "Remote runner" },
              { value: "environment", label: "Remote environment" },
            ]}
            onChange={(v) => setKind(v as "runner" | "environment")}
          />
          <input aria-label="Node name" placeholder="Name (e.g. build-box)" value={name} onChange={(e) => setName(e.target.value)} />
          <input aria-label="Node URL" className="mono" placeholder="http://100.x.y.z:8737" value={url} onChange={(e) => setUrl(e.target.value)} />
          <input aria-label="Bearer token" type="password" placeholder="Bearer token (optional)" value={token} onChange={(e) => setToken(e.target.value)} />
          <div className="ops-span-full">
            <button type="submit" className="small" disabled={adding || !name.trim() || !url.trim()}>
              {adding ? <><span className="spin" aria-hidden /> Adding…</> : `Add ${kind}`}
            </button>
          </div>
        </form>
        {nodeError && <Problem error={nodeError} />}
      </div>
    </OpsSection>
  );
}

export function OperationsSection() {
  const spend = useCachedLoad(keys.monthlySpend, () => api.monthlySpend(), 30_000);
  const egress = useCachedLoad(keys.egressLog, () => api.egressLog(30), 30_000);
  const stratified = useCachedLoad(keys.stratifiedScorecard, () => api.stratifiedScorecard(), 30_000);
  const evalSuite = useCachedLoad(keys.evalSuite, api.evalSuite, 60_000);
  const [gcResult, setGcResult] = useState<GcReport | null>(null);
  const [runningGc, setRunningGc] = useState(false);
  const [evalRuns, setEvalRuns] = useState<EvalRunSummary[]>([]);
  const [evalRunsError, setEvalRunsError] = useState(false);
  const [runningEval, setRunningEval] = useState(false);
  const [syncingErr, setSyncingErr] = useState(false);
  const [errSyncMsg, setErrSyncMsg] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const loadEvalRuns = async () => {
    setEvalRunsError(false);
    try {
      setEvalRuns(await api.evalRuns());
    } catch {
      setEvalRunsError(true);
    }
  };

  useEffect(() => {
    void loadEvalRuns();
  }, []);

  const reloadAll = () => {
    void spend.reload();
    void egress.reload();
    void stratified.reload();
    void evalSuite.reload();
    void loadEvalRuns();
  };

  const triggerEval = async () => {
    setRunningEval(true);
    setActionError(null);
    try {
      const summary = await api.runEvalSuite({ limit: 3 });
      setEvalRuns((prev) => [summary, ...prev]);
      toast("Eval run finished", `${summary.passed}/${summary.total} passed (${Math.round(summary.pass_rate * 100)}%)`);
    } catch (err) {
      setActionError("The eval run failed. Try again.");
      toast("Eval run failed", err instanceof Error ? err.message : String(err));
    } finally {
      setRunningEval(false);
    }
  };

  const triggerErrorographySync = async () => {
    setSyncingErr(true);
    setActionError(null);
    try {
      const res = await api.syncErrorography();
      const msg = `Pulled ${res.sync.pulled}, pushed ${res.sync.pushed} (${res.sync.remote ?? "no Commons remote configured"})`;
      setErrSyncMsg(msg);
      toast("Open Errorography synced", msg);
    } catch (err) {
      setActionError("Open Errorography sync failed. Try again.");
      toast("Errorography sync failed", err instanceof Error ? err.message : String(err));
    } finally {
      setSyncingErr(false);
    }
  };

  const triggerGc = async () => {
    setRunningGc(true);
    setActionError(null);
    try {
      const report = await api.runGc({ max_runs: 50, max_age_days: 30, prune_worktrees: true });
      setGcResult(report);
      toast("Retention GC complete", `Removed ${report.removed_runs.length} runs, freed ${Math.round(report.bytes_freed / 1024)} KB`);
    } catch (err) {
      setActionError("Retention GC failed. Try again.");
      toast("GC failed", err instanceof Error ? err.message : String(err));
    } finally {
      setRunningGc(false);
    }
  };

  const statsError = Boolean(spend.error || egress.error || stratified.error || evalSuite.error || evalRunsError);

  return (
    <OpsSection
      id="operations"
      title="Operations, egress & auto-routing"
      note="Monthly spend alert status, retention garbage collection, daemon egress audit log, stratified auto-routing, and the benchmark eval suite. Prometheus metrics are exposed at /metrics."
    >
      <div className="ops-stack" data-testid="ops-overview">
        {statsError && <Problem error="Some operations stats couldn’t load." onRetry={reloadAll} />}
        {actionError && <Problem error={actionError} />}
        <div className="ops-cards">
          <div className="ops-card">
            <div className="muted small">Monthly spend ({spend.data?.current_month ?? "—"})</div>
            <div className="mono strong ops-metric">
              {spend.loading && !spend.data ? "…" : spend.error && !spend.data ? "—" : `$${(spend.data?.current_month_usd ?? 0).toFixed(2)}`}
              {spend.data?.alert_triggered && <span className="ops-alert-tag">alert</span>}
            </div>
            <div className="muted small">
              {spend.loading && !spend.data
                ? "Loading spend…"
                : spend.error && !spend.data
                  ? "Spend unavailable"
                  : `${spend.data?.total_runs ?? 0} runs${spend.data?.alert_threshold_usd != null ? ` · cap $${spend.data.alert_threshold_usd.toFixed(2)}` : ""}`}
            </div>
          </div>

          <div className="ops-card">
            <div className="muted small">Auto-route pick</div>
            <div className="mono strong ops-metric">
              {stratified.loading && !stratified.data ? "…" : stratified.error && !stratified.data ? "—" : stratified.data?.auto_route?.key ?? "need history"}
            </div>
            <div className="muted small">
              {stratified.loading && !stratified.data
                ? "Loading history…"
                : stratified.error && !stratified.data
                  ? "History unavailable"
                  : `${stratified.data?.slices.length ?? 0} stratified slices`}
            </div>
          </div>

          <div className="ops-card">
            <div className="muted small">Eval suite</div>
            <div className="mono strong ops-metric">
              {evalSuite.loading && !evalSuite.data ? "…" : evalSuite.error && !evalSuite.data ? "—" : `${evalSuite.data?.length ?? 0} tasks`}
            </div>
            <div className="muted small">
              {evalSuite.loading && !evalSuite.data
                ? "Loading eval suite…"
                : evalSuite.error && !evalSuite.data
                  ? "Eval suite unavailable"
                  : "Run via `tm-daemon eval --suite bench/suite`"}
            </div>
          </div>
        </div>

        <div className="row gap wrap">
          <button type="button" className="small" disabled={runningGc} onClick={() => void triggerGc()}>
            {runningGc ? "Running GC…" : "Run retention GC"}
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={runningEval}
            onClick={() => void triggerEval()}
            data-testid="run-eval-btn"
          >
            {runningEval ? "Running eval…" : "Run Eval Suite"}
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={syncingErr}
            onClick={() => void triggerErrorographySync()}
            data-testid="sync-errorography-btn"
          >
            {syncingErr ? "Syncing…" : "Sync Open Errorography"}
          </button>
          <button type="button" className="ghost small" onClick={reloadAll}>
            Reload stats
          </button>
          {errSyncMsg && <span className="muted small mono" data-testid="errorography-sync-msg">{errSyncMsg}</span>}
          {evalRunsError && !evalRuns.length ? (
            <span className="muted small">Last eval unavailable.</span>
          ) : evalRuns[0] && (
            <span className="muted small mono" data-testid="eval-last-result">
              Last eval: {evalRuns[0]?.passed}/{evalRuns[0]?.total} ({evalRuns[0]?.format})
            </span>
          )}
          {gcResult && (
            <span className="muted small mono">
              GC: removed {gcResult.removed_runs.length} runs, kept {gcResult.kept_runs}
              {gcResult.worktrees_pruned ? ", worktrees pruned" : ""}
            </span>
          )}
        </div>

        <div className="ops-subblock">
          <div className="muted small strong">Recent egress audit ({egress.data?.length ?? (egress.loading ? "…" : 0)})</div>
          {egress.error && <Problem error="Couldn’t load the egress audit log." onRetry={() => void egress.reload()} />}
          {egress.loading && !egress.data ? (
            <div className="muted small" role="status">Loading egress audit…</div>
          ) : egress.data && egress.data.length === 0 ? (
            <div className="muted small">No outbound network requests logged yet.</div>
          ) : egress.data ? (
            <div className="settings-table-scroll" role="region" aria-label="Recent egress audit table" tabIndex={0}>
              <table className="table small">
                <thead>
                  <tr>
                    <th>Host</th>
                    <th>Status</th>
                    <th>Reason</th>
                  </tr>
                </thead>
                <tbody>
                  {egress.data.slice(0, 10).map((e, i) => (
                    <tr key={`${e.at}-${i}`}>
                      <td className="mono">{e.host}</td>
                      <td className="mono">{e.allowed ? "allowed" : "blocked"}</td>
                      <td className="muted">{e.reason ?? "—"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null}
        </div>
      </div>
    </OpsSection>
  );
}
