//! Studio endpoints: Living Codebase Atlas, Preflight Doctor, Policy-as-Code,
//! Interactive Plan editing, Checkpoint Time-Travel, Run Forking, and
//! secret-redacted `.tmrun.json` Flight Recorder bundles.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Command;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_core::{Event, Plan, RunPhase, totals, valid_key};

use super::{App, Decision, Reply, accepted, fail, ok};
use crate::policy::{Policy, redact_json, render_policy_toml};
use crate::secret::random_hex;
use crate::time::rfc3339_now;

/// `GET /api/atlas?refresh=1` — build or return cached Living Codebase Atlas.
pub(super) async fn atlas(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
) -> Reply {
    let refresh = query
        .get("refresh")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let project = app.project();
    let result = tokio::task::spawn_blocking(move || crate::atlas::build_or_load(&project, refresh))
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("atlas task failed: {err}")))?;
    ok(json!({ "atlas": result }))
}

/// `GET /api/doctor` — sub-second Preflight readiness check for the open project.
pub(super) async fn doctor(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let report = tokio::task::spawn_blocking(move || crate::doctor::run(&project))
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("doctor task failed: {err}")))?;
    ok(json!({ "doctor": report }))
}

/// `GET /api/policy` — active Policy-as-Code rules, source path, and rendered TOML.
pub(super) async fn get_policy(State(app): State<Arc<App>>) -> Reply {
    let project = app.project();
    let policy = Policy::load(&project);
    let source = Policy::source(&project);
    let toml = render_policy_toml(&policy);
    ok(json!({
        "policy": policy,
        "source": source,
        "toml": toml,
    }))
}

#[derive(Deserialize)]
pub(super) struct SavePolicyBody {
    policy: Policy,
    #[serde(default)]
    repo_file: bool,
}

/// `POST /api/policy` — validate and save Policy-as-Code rules.
pub(super) async fn save_policy(
    State(app): State<Arc<App>>,
    Json(body): Json<SavePolicyBody>,
) -> Reply {
    if let Some(cap) = body.policy.max_run_cost_usd
        && (!cap.is_finite() || cap <= 0.0)
    {
        return Err(fail(StatusCode::BAD_REQUEST, "max_run_cost_usd must be a positive number"));
    }
    if let Some(cap) = body.policy.daily_budget_usd
        && (!cap.is_finite() || cap <= 0.0)
    {
        return Err(fail(StatusCode::BAD_REQUEST, "daily_budget_usd must be a positive number"));
    }
    let project = app.project();
    let source = body
        .policy
        .save(&project, body.repo_file)
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    let toml = render_policy_toml(&body.policy);
    ok(json!({
        "ok": true,
        "policy": body.policy,
        "source": source,
        "toml": toml,
    }))
}

#[derive(Deserialize)]
pub(super) struct UpdatePlanBody {
    plan: Plan,
}

/// Validate a human-edited plan before saving it during `awaiting_approval`.
fn validate_edited_plan(plan: &Plan) -> Result<(), String> {
    if plan.pages.is_empty() {
        return Err("plan must contain at least one unit".into());
    }
    let mut ids = HashSet::new();
    for page in &plan.pages {
        if !valid_key(&page.id) {
            return Err(format!("invalid unit id `{}`", page.id));
        }
        if !ids.insert(page.id.as_str()) {
            return Err(format!("duplicate unit id `{}`", page.id));
        }
        if page.brief.trim().is_empty() {
            return Err(format!("unit `{}` has an empty brief", page.id));
        }
        let glob = page.owned_glob.trim();
        if glob.is_empty() || glob.starts_with('/') || glob.contains("..") {
            return Err(format!("unit `{}` has an invalid owned_glob `{}`", page.id, page.owned_glob));
        }
    }
    // Verify dependency references and acyclicity.
    let deps_map: HashMap<&str, &[String]> =
        plan.pages.iter().map(|p| (p.id.as_str(), p.depends_on.as_slice())).collect();
    for page in &plan.pages {
        for dep in &page.depends_on {
            if dep == &page.id {
                return Err(format!("unit `{}` cannot depend on itself", page.id));
            }
            if !ids.contains(dep.as_str()) {
                return Err(format!("unit `{}` depends on unknown unit `{dep}`", page.id));
            }
        }
    }
    fn has_cycle<'a>(
        node: &'a str,
        deps: &HashMap<&'a str, &'a [String]>,
        state: &mut HashMap<&'a str, u8>,
    ) -> bool {
        match state.get(node).copied().unwrap_or(0) {
            1 => return true,
            2 => return false,
            _ => {}
        }
        state.insert(node, 1);
        if let Some(list) = deps.get(node) {
            for dep in *list {
                if has_cycle(dep.as_str(), deps, state) {
                    return true;
                }
            }
        }
        state.insert(node, 2);
        false
    }
    let mut state = HashMap::new();
    for page in &plan.pages {
        if has_cycle(page.id.as_str(), &deps_map, &mut state) {
            return Err(format!("dependency cycle involving unit `{}`", page.id));
        }
    }
    let mut contract_paths = HashSet::new();
    for contract in &plan.contracts {
        let p = contract.path.trim();
        if p.is_empty() || p.starts_with('/') || p.contains("..") {
            return Err(format!("invalid contract path `{}`", contract.path));
        }
        if !contract_paths.insert(p) {
            return Err(format!("duplicate contract path `{}`", contract.path));
        }
    }
    Ok(())
}

/// `POST /api/runs/{id}/plan` — edit the plan interactively while awaiting approval.
pub(super) async fn update_plan(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<UpdatePlanBody>,
) -> Reply {
    let run = app.known(&id)?;
    if app.is_active(&id) {
        return Err(fail(StatusCode::CONFLICT, "cannot edit a plan while the run is active"));
    }
    if run.phase != RunPhase::AwaitingApproval {
        return Err(fail(
            StatusCode::CONFLICT,
            "plan can only be edited while the run is awaiting approval",
        ));
    }
    validate_edited_plan(&body.plan).map_err(|msg| fail(StatusCode::BAD_REQUEST, msg))?;

    let records = app.records();
    records.save_plan(&id, &body.plan)?;
    let mut events = records.events(&id)?;
    events.push(Event::PlanReady(body.plan.clone()));
    records.save_events(&id, &events)?;
    app.live().notify_events(&id);
    if let Some(mut req) = records.request(&id)?
        && req.plan.is_some()
    {
        req.plan = Some(body.plan.clone());
        records.save_request(&id, &req)?;
    }
    app.summary_cache.lock().unwrap().remove(&(app.project(), id.clone()));

    let updated = app.known(&id)?;
    let mut view = app.view(&id, &updated)?;
    let request = app.request_for(&id)?;
    view["plan"] = json!(updated.plan);
    view["prompt"] = json!(request.prompt);
    view["roles"] = json!(request.roles);
    view["models"] = json!(request.models);
    ok(view)
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct Checkpoint {
    pub sha: String,
    pub short_sha: String,
    pub kind: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

fn collect_checkpoints(app: &App, id: &str) -> Vec<Checkpoint> {
    let project = app.project();
    let records = app.records();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Checkpoint> = Vec::new();

    // 1. Committed changes recorded in changes.jsonl (richest metadata: page + model).
    if let Ok(changes) = records.changes(id) {
        for entry in changes {
            let Some(commit) = entry.commit.filter(|c| !c.is_empty()) else {
                continue;
            };
            if !seen.insert(commit.clone()) {
                continue;
            }
            let short_sha = commit.chars().take(8).collect();
            let label = if entry.summary.trim().is_empty() {
                match &entry.page {
                    Some(page) => format!("Unit `{page}` committed"),
                    None => "Change committed".into(),
                }
            } else {
                entry.summary.clone()
            };
            out.push(Checkpoint {
                sha: commit,
                short_sha,
                kind: "unit".into(),
                label,
                ref_name: None,
                page: entry.page,
                model: entry.model,
                at: if entry.at.is_empty() { None } else { Some(entry.at) },
            });
        }
    }

    // 2. Git checkpoint refs under `refs/taskmaster/{id}/*`.
    let prefix = format!("refs/taskmaster/{id}/");
    if let Ok(output) = Command::new("git")
        .args([
            "for-each-ref",
            "--format=%(objectname)\t%(refname)\t%(creatordate:iso-strict)\t%(subject)",
            &prefix,
        ])
        .current_dir(&project)
        .output()
        && output.status.success()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let parts: Vec<&str> = line.splitn(4, '\t').collect();
            if parts.len() < 2 {
                continue;
            }
            let sha = parts[0].trim().to_string();
            let ref_name = parts[1].trim().to_string();
            let at = parts.get(2).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let subject = parts.get(3).map(|s| s.trim()).unwrap_or("");
            if sha.is_empty() {
                continue;
            }
            let tail = ref_name.strip_prefix(&prefix).unwrap_or(&ref_name);
            let short_sha: String = sha.chars().take(8).collect();
            if seen.insert(sha.clone()) {
                out.push(Checkpoint {
                    sha,
                    short_sha,
                    kind: "checkpoint".into(),
                    label: if subject.is_empty() { tail.to_string() } else { subject.to_string() },
                    ref_name: Some(ref_name),
                    page: None,
                    model: None,
                    at,
                });
            }
        }
    }

    // 3. Branch commits between base and branch (if available in meta/status).
    let meta = records.meta(id).ok().flatten();
    let status = records.status(id).ok().flatten();
    let base = meta
        .as_ref()
        .and_then(|m| m.base.clone())
        .or_else(|| status.as_ref().and_then(|s| s.get("base")?.as_str().map(String::from)));
    let branch = meta
        .as_ref()
        .and_then(|m| m.branch.clone())
        .or_else(|| status.as_ref().and_then(|s| s.get("branch")?.as_str().map(String::from)));

    if let (Some(base_sha), Some(branch_name)) = (base, branch) {
        let range = format!("{base_sha}..{branch_name}");
        if let Ok(output) = Command::new("git")
            .args(["log", "--reverse", "--format=%H\t%cI\t%s", &range])
            .current_dir(&project)
            .output()
            && output.status.success()
        {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let parts: Vec<&str> = line.splitn(3, '\t').collect();
                if parts.is_empty() {
                    continue;
                }
                let sha = parts[0].trim().to_string();
                if sha.is_empty() || !seen.insert(sha.clone()) {
                    continue;
                }
                let at = parts.get(1).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                let subject = parts.get(2).map(|s| s.trim()).unwrap_or("Commit");
                let short_sha = sha.chars().take(8).collect();
                out.push(Checkpoint {
                    sha,
                    short_sha,
                    kind: "commit".into(),
                    label: subject.to_string(),
                    ref_name: Some(branch_name.clone()),
                    page: None,
                    model: None,
                    at,
                });
            }
        }
    }

    out
}

/// `GET /api/runs/{id}/checkpoints` — list git checkpoints & committed milestones for time-travel.
pub(super) async fn checkpoints(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    app.known(&id)?;
    let ctx = app.ctx();
    let app_bg = app.clone();
    let id_bg = id.clone();
    let list = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || collect_checkpoints(&app_bg, &id_bg))
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let turns = crate::checkpoints::list_async(&app.project(), &id).await;
    ok(json!({ "checkpoints": list, "turn_checkpoints": turns }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct ForkRunBody {
    pub id: Option<String>,
    pub prompt: Option<String>,
    pub plan: Option<Plan>,
    pub yes: Option<bool>,
    pub parallel: Option<usize>,
    pub max_cost_usd: Option<f64>,
    pub note: Option<String>,
    pub checkpoint_sha: Option<String>,
    pub from_turn: Option<usize>,
    pub mode: Option<String>,
    pub workspace: Option<String>,
    pub hold: Option<bool>,
}

/// `POST /api/runs/{id}/fork` — fork a run into a fresh run id from a checkpoint SHA or turn with optional plan/prompt/budget overrides.
pub(crate) async fn fork_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ForkRunBody>,
) -> Reply {
    let source_run = app.known(&id)?;
    let mut req = app.request_for(&id)?;

    let new_id = match body.id {
        Some(custom) => custom,
        None => format!("run-{}", random_hex(4)?),
    };
    if !valid_key(&new_id) {
        return Err(fail(StatusCode::BAD_REQUEST, "a run id uses letters, digits, `_` and `-`"));
    }
    if app.replay(&new_id)?.is_some() {
        return Err(fail(StatusCode::CONFLICT, format!("run `{new_id}` already exists")));
    }

    if let Some(ref raw_mode) = body.mode {
        req.mode = super::mode_of(Some(raw_mode.as_str()))?;
    }
    if let Some(ref raw_ws) = body.workspace {
        req.workspace = super::workspace_of(Some(raw_ws.as_str()))?;
    }
    if let Some(hold) = body.hold {
        req.hold = hold;
    }

    // Resolve optional checkpoint SHA or turn checkpoint commit so the fork actually branches from it.
    let project = app.project();
    let ckpt_sha = body.checkpoint_sha.clone();
    let from_turn = body.from_turn;
    let id_for_git = id.clone();
    let base_sha: Option<String> = tokio::task::spawn_blocking(move || {
        if let Some(raw_sha) = ckpt_sha.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if raw_sha.starts_with('-')
                || crate::git::git(&project, &["rev-parse", "--verify", "--quiet", &format!("{raw_sha}^{{commit}}")]).is_err()
            {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    format!("checkpoint commit `{raw_sha}` was not found in repository"),
                ));
            }
            return Ok(Some(raw_sha.to_string()));
        }
        if let Some(turn) = from_turn.filter(|&t| t >= 1) {
            let b_ref = crate::checkpoints::branch_ref(&id_for_git, turn);
            let t_ref = crate::checkpoints::turn_ref(&id_for_git, turn);
            if let Ok(sha) = crate::git::git(&project, &["rev-parse", "--verify", "--quiet", &b_ref])
                .or_else(|_| crate::git::git(&project, &["rev-parse", "--verify", "--quiet", &t_ref]))
            {
                let trimmed = sha.trim().to_string();
                if !trimmed.is_empty() {
                    return Ok(Some(trimmed));
                }
            }
        }
        Ok(None)
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))??;
    if let Some(ref sha) = base_sha {
        req.base_ref = Some(sha.clone());
    }

    let custom_plan = body.plan.is_some();
    if let Some(plan) = body.plan {
        validate_edited_plan(&plan).map_err(|msg| fail(StatusCode::BAD_REQUEST, msg))?;
        req.plan = Some(plan);
        req.prompt = None;
    } else if let Some(prompt) = body.prompt.filter(|p| !p.trim().is_empty()) {
        req.prompt = Some(prompt);
        req.plan = None;
    } else if req.prompt.is_none() && req.plan.is_none() {
        if let Some(ref plan) = source_run.plan {
            req.plan = Some(plan.clone());
        } else {
            return Err(fail(StatusCode::BAD_REQUEST, "source run has neither a prompt nor a plan to fork"));
        }
    }

    if let Some(parallel) = body.parallel {
        req.parallel = Some(parallel.max(1));
    }
    if let Some(cap) = body.max_cost_usd {
        if !cap.is_finite() || cap <= 0.0 {
            return Err(fail(StatusCode::BAD_REQUEST, "max_cost_usd must be positive"));
        }
        req.max_cost_usd = Some(cap);
    }

    let effective_yes = body.yes.unwrap_or(req.mode == crate::RunMode::Agent && !custom_plan);
    let decision = if effective_yes { Decision::Approve } else { Decision::Continue };
    app.records().save_request(&new_id, &req)?;

    // Persist branching session tree lineage & carry a lossless handoff packet from parent -> child.
    let project = app.project();
    let parent_lineage = read_lineage(&project, &id);
    let root_id = parent_lineage
        .as_ref()
        .map(|l| l.root_run_id.clone())
        .unwrap_or_else(|| id.clone());
    let lineage = SessionLineage {
        parent_run_id: Some(id.clone()),
        root_run_id: root_id.clone(),
        fork_turn: body.from_turn,
        fork_checkpoint: base_sha.clone(),
        label: body
            .note
            .as_deref()
            .map(|n| n.lines().next().unwrap_or("").chars().take(60).collect())
            .filter(|s: &String| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Fork of {id}")),
        created_at: rfc3339_now(),
    };
    let _ = write_lineage(&project, &new_id, &lineage);

    // Build a lossless handoff packet from parent run state so the forked branch inherits full context.
    let parent_events = app.records().events(&id).unwrap_or_default();
    let parent_status = app.records().status(&id).ok().flatten().unwrap_or_default();
    let parent_meta = app.records().meta(&id).ok().flatten();
    let parent_diff_stat = crate::handoff::diff_stat(
        &project,
        &parent_status,
        parent_meta.as_ref().and_then(|m| m.base.as_deref()),
        parent_meta.as_ref().and_then(|m| m.branch.as_deref()),
    );
    let (ptotal, _) = app.live().read(&id, usize::MAX);
    let (_, ptail) = app.live().read(&id, ptotal.saturating_sub(200));
    let from_map = BTreeMap::from([("parent".to_string(), id.clone())]);
    let to_map = BTreeMap::from([("fork".to_string(), format!("{} ({})", new_id, req.roles.master))]);
    let pending_feedback: Vec<tm_core::PendingFeedback> = app
        .live()
        .notes(&id)
        .into_iter()
        .filter(|n| !n.delivered)
        .map(|n| tm_core::PendingFeedback {
            id: n.id,
            to: n.to,
            text: n.text,
            queued: n.queued,
            context: n.context,
        })
        .collect();
    let (handoff_text, packet) = crate::handoff::compile_packet(
        &crate::handoff::Facts {
            plan: req.plan.as_ref(),
            run: &source_run,
            events: &parent_events,
            diff_stat: parent_diff_stat,
            error: parent_status["error"].as_str(),
            said: crate::suggest::last_words(&ptail, 6),
            pending_feedback,
            original_prompt: req.prompt.as_deref(),
            worktree: Some(&project.display().to_string()),
            multi_repo_context: Vec::new(),
            handoff_mode: "context_handoff",
        },
        &from_map,
        &to_map,
    );
    let _ = app.records().save_handoff(
        &new_id,
        &crate::handoff::Handoff {
            id: format!("ho-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "fork".into())),
            mode: "context_handoff".into(),
            from: from_map,
            to: to_map,
            text: handoff_text,
            at: rfc3339_now(),
            used: false,
            acknowledged_at: None,
            acknowledged_by: None,
            packet: Some(packet),
        },
    );

    if let Some(note) = body.note.filter(|n| !n.trim().is_empty()) {
        let context_prefix = match (&base_sha, body.from_turn) {
            (Some(sha), Some(turn)) => format!("[Forked from run `{id}` turn {turn} at `{}`]\n\n", &sha[..sha.len().min(7)]),
            (Some(sha), None) => format!("[Forked from run `{id}` at checkpoint `{}`]\n\n", &sha[..sha.len().min(7)]),
            _ => format!("[Forked from run `{id}`]\n\n"),
        };
        let _ = app.live().add_note(&new_id, "master", &format!("{context_prefix}{note}"));
    }
    app.start(&new_id, req, decision)?;
    accepted(json!({ "id": new_id, "forked_from": id, "root_id": root_id, "base_ref": base_sha }))
}

pub(super) fn build_redacted_bundle(app: &App, id: &str) -> Result<Value, super::ApiError> {
    let run = app.known(id)?;
    let records = app.records();
    let view = app.view(id, &run)?;
    let events = records.events(id)?;
    let ledger = records.ledger(id)?;
    let changes = records.project_changes(id)?;
    let transcript = records.transcript(id)?;
    let checkpoints = collect_checkpoints(app, id);

    // Compute cache economics & per-role breakdown.
    let spent = totals(&ledger);
    let total_input = spent.input + spent.cache_read + spent.cache_write;
    let cache_hit_rate = if total_input > 0 {
        (spent.cache_read as f64) / (total_input as f64)
    } else {
        0.0
    };
    let mut by_role: BTreeMap<String, Value> = BTreeMap::new();
    for entry in &ledger {
        let slot = by_role.entry(entry.role.name().to_string()).or_insert_with(|| {
            json!({
                "calls": 0u64,
                "cost_usd": 0.0f64,
                "input": 0u64,
                "cache_read": 0u64,
                "cache_write": 0u64,
                "output": 0u64,
                "seconds": 0.0f64,
            })
        });
        if let Some(obj) = slot.as_object_mut() {
            obj["calls"] = json!(obj["calls"].as_u64().unwrap_or(0) + 1);
            obj["cost_usd"] = json!(obj["cost_usd"].as_f64().unwrap_or(0.0) + entry.cost_usd.unwrap_or(0.0));
            obj["input"] = json!(obj["input"].as_u64().unwrap_or(0) + entry.input);
            obj["cache_read"] = json!(obj["cache_read"].as_u64().unwrap_or(0) + entry.cache_read);
            obj["cache_write"] = json!(obj["cache_write"].as_u64().unwrap_or(0) + entry.cache_write);
            obj["output"] = json!(obj["output"].as_u64().unwrap_or(0) + entry.output);
            obj["seconds"] = json!(obj["seconds"].as_f64().unwrap_or(0.0) + entry.seconds);
        }
    }

    let mut raw = json!({
        "format": "tmrun/v1",
        "exported_at": rfc3339_now(),
        "run": view,
        "plan": run.plan,
        "events": events,
        "ledger": ledger,
        "changes": changes,
        "transcript": transcript,
        "checkpoints": checkpoints,
        "cache_economics": {
            "total_input_tokens": total_input,
            "fresh_input_tokens": spent.input,
            "cached_read_tokens": spent.cache_read,
            "cache_write_tokens": spent.cache_write,
            "output_tokens": spent.output,
            "cache_hit_rate": cache_hit_rate,
            "total_cost_usd": spent.cost_usd,
            "by_role": by_role,
        }
    });

    let policy = Policy::load(&app.project());
    redact_json(&mut raw, &policy.redact_patterns);
    Ok(raw)
}

/// `GET /api/runs/{id}/bundle` — secret-redacted portable `.tmrun.json` Flight Recorder bundle.
pub(super) async fn bundle(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    let ctx = app.ctx();
    let app_bg = app.clone();
    let built = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || build_redacted_bundle(&app_bg, &id))
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))??;
    ok(built)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct CreateShareBody {
    title: Option<String>,
    ttl_secs: Option<u64>,
    interactive: Option<bool>,
}

/// `POST /api/runs/{id}/share` — create a signed, read-only, secret-redacted trajectory link (`tm share`).
pub(super) async fn create_share_link(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<CreateShareBody>>,
) -> Reply {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let ctx = app.ctx();
    let app_bg = app.clone();
    let meta = tokio::task::spawn_blocking(move || -> Result<crate::share::ShareMeta, super::ApiError> {
        super::SCOPED_PROJECT.sync_scope(ctx, || {
            let bundle = build_redacted_bundle(&app_bg, &id)?;
            let mut meta = crate::share::create_share(
                &app_bg.project(),
                &app_bg.owner_auth,
                &id,
                body.title.as_deref(),
                bundle,
                body.ttl_secs,
            )
            .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
            if let Some(inter) = body.interactive {
                let _ = crate::share::set_share_interactive(&app_bg.project(), &meta.id, inter);
                meta.interactive = inter;
            }
            Ok(meta)
        })
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))??;
    let path = format!("/share/{}?sig={}", meta.id, meta.signature);
    let base = app
        .owner_auth
        .public_url()
        .unwrap_or_else(|| format!("http://{}", app.addr));
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    ok(json!({ "share": meta, "path": path, "url": url }))
}

/// `GET /api/shares` — list active trajectory shares.
pub(super) async fn list_shares(State(app): State<Arc<App>>) -> Reply {
    ok(json!({ "shares": crate::share::list_shares(&app.project()) }))
}

/// `POST /api/shares/{id}/revoke` — revoke a trajectory share link.
pub(super) async fn revoke_share(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    let revoked = crate::share::revoke_share(&app.project(), &id)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    if !revoked {
        return Err(fail(StatusCode::NOT_FOUND, format!("no active share `{id}`")));
    }
    ok(json!({ "ok": true, "id": id }))
}

/// Public `GET /api/share/{id}?sig=...` — verify HMAC signature & return read-only redacted trajectory.
pub(super) async fn read_public_share(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Reply {
    let Some(sig) = query.get("sig").map(String::as_str).filter(|s| !s.is_empty()) else {
        return Err(fail(StatusCode::UNAUTHORIZED, "share signature `sig` is required"));
    };
    let Some(snap) = crate::share::read_verified_share(&app.project(), &app.owner_auth, &id, sig) else {
        return Err(fail(StatusCode::NOT_FOUND, "share link is invalid, expired, or revoked"));
    };
    let comments = crate::share::list_share_comments(&app.project(), &id);
    ok(json!({ "meta": snap.meta, "bundle": snap.bundle, "comments": comments }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct ShareCommentBody {
    author: String,
    kind: String,
    text: String,
}

/// Public `POST /api/share/{id}/comments?sig=...` — post a guest comment or follow-up prompt on an interactive shared trajectory.
pub(super) async fn post_public_share_comment(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    Json(body): Json<ShareCommentBody>,
) -> Reply {
    let Some(sig) = query.get("sig").map(String::as_str).filter(|s| !s.is_empty()) else {
        return Err(fail(StatusCode::UNAUTHORIZED, "share signature `sig` is required"));
    };
    let added = crate::share::add_share_comment(
        &app.project(),
        &app.owner_auth,
        &id,
        sig,
        &body.author,
        &body.kind,
        &body.text,
    )
    .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    let Some((meta, comment)) = added else {
        return Err(fail(StatusCode::NOT_FOUND, "share link is invalid, expired, or revoked"));
    };
    if comment.kind == "prompt" {
        let note = format!("[Guest share · {}]: {}", comment.author, comment.text);
        let _ = app.ctx().live.add_note_full(&meta.run_id, "master", &note, None, false);
    }
    ok(json!({ "comment": comment, "comments": crate::share::list_share_comments(&app.project(), &id) }))
}

// ---------- Branching Session Tree & Smart Context Compaction ----------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SessionLineage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_run_id: Option<String>,
    root_run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fork_turn: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fork_checkpoint: Option<String>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    created_at: String,
}

fn lineage_path(project: &std::path::Path, run_id: &str) -> std::path::PathBuf {
    project.join(".taskmaster/runs").join(run_id).join("lineage.json")
}

fn read_lineage(project: &std::path::Path, run_id: &str) -> Option<SessionLineage> {
    let text = std::fs::read_to_string(lineage_path(project, run_id)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_lineage(project: &std::path::Path, run_id: &str, lineage: &SessionLineage) -> anyhow::Result<()> {
    let path = lineage_path(project, run_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(lineage)?)?;
    Ok(())
}

fn compactions_path(project: &std::path::Path, run_id: &str) -> std::path::PathBuf {
    project.join(".taskmaster/runs").join(run_id).join("compactions.jsonl")
}

pub(crate) fn read_compactions(project: &std::path::Path, run_id: &str) -> Vec<tm_core::CompactionSnapshot> {
    let Ok(text) = std::fs::read_to_string(compactions_path(project, run_id)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<tm_core::CompactionSnapshot>(line).ok())
        .collect()
}

fn append_compaction(
    project: &std::path::Path,
    run_id: &str,
    snap: &tm_core::CompactionSnapshot,
) -> anyhow::Result<()> {
    use std::io::Write;
    let path = compactions_path(project, run_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", serde_json::to_string(snap)?)?;
    Ok(())
}

/// `GET /api/runs/{id}/tree` — full branching session tree (root, ancestors, siblings, forks).
pub(super) async fn session_tree(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    app.known(&id)?;
    let ctx = app.ctx();
    let app_bg = app.clone();
    let payload = tokio::task::spawn_blocking(move || {
        super::SCOPED_PROJECT.sync_scope(ctx, || {
            let project = app_bg.project();
            let records = app_bg.records();
            let all_ids = records.run_ids().unwrap_or_else(|_| vec![id.clone()]);
            let mut nodes = Vec::new();

            for rid in all_ids {
                let lineage = read_lineage(&project, &rid);
                let req = records.request(&rid).ok().flatten();
                let status = records.status(&rid).ok().flatten().unwrap_or_default();
                let compactions = read_compactions(&project, &rid).len();
                let has_handoff = records.handoff(&rid).ok().flatten().is_some();
                let phase = status["phase"].as_str().unwrap_or("unknown").to_string();
                let created_at = lineage
                    .as_ref()
                    .map(|l| l.created_at.clone())
                    .filter(|s| !s.is_empty())
                    .or_else(|| status["updated_at"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let label = lineage
                    .as_ref()
                    .map(|l| l.label.clone())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        req.as_ref()
                            .and_then(|r| r.prompt.as_deref())
                            .map(|p| p.lines().next().unwrap_or("").chars().take(60).collect())
                    })
                    .unwrap_or_else(|| rid.clone());
                let harness = req
                    .as_ref()
                    .map(|r| r.roles.master.clone())
                    .unwrap_or_default();
                let model = req.as_ref().and_then(|r| r.models.master.clone());

                nodes.push(tm_core::SessionNode {
                    id: rid.clone(),
                    parent_id: lineage.as_ref().and_then(|l| l.parent_run_id.clone()),
                    root_id: lineage
                        .as_ref()
                        .map(|l| l.root_run_id.clone())
                        .unwrap_or(rid),
                    fork_turn: lineage.as_ref().and_then(|l| l.fork_turn),
                    fork_checkpoint: lineage.as_ref().and_then(|l| l.fork_checkpoint.clone()),
                    label,
                    harness,
                    model,
                    phase,
                    created_at,
                    compactions,
                    has_handoff,
                });
            }

            let tree = tm_core::SessionTree::build(nodes, &id);
            let pending_handoff = crate::handoff::peek(&records, &id);
            let compactions = read_compactions(&project, &id);
            json!({
                "tree": tree,
                "handoff": pending_handoff,
                "compactions": compactions,
            })
        })
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    ok(payload)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct CompactRunBody {
    keep_recent: Option<usize>,
    max_summary_chars: Option<usize>,
}

/// `POST /api/runs/{id}/compact` — smart context compaction producing a structured snapshot + brief.
pub(super) async fn compact_run(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<CompactRunBody>>,
) -> Reply {
    app.known(&id)?;
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let keep_recent = body.keep_recent.unwrap_or(6).clamp(1, 30);
    let max_chars = body.max_summary_chars.unwrap_or(4000).clamp(500, 12_000);
    let project = app.project();
    let records = app.records();
    let (_, raw_entries) = app.live().read(&id, 0);
    let lines: Vec<String> = raw_entries
        .iter()
        .filter_map(|v| {
            let text = v["text"].as_str().or_else(|| v["message"].as_str())?;
            let kind = v["kind"].as_str().unwrap_or("msg");
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(format!("[{kind}] {trimmed}"))
            }
        })
        .collect();

    let before_text = lines.join("\n");
    let tokens_before = tm_core::estimate_tokens(&before_text);
    let (summary, facts, dropped) = if lines.len() > keep_recent {
        tm_core::compact_transcript_entries(&lines, keep_recent, max_chars)
    } else {
        (
            format!("Context is already compact ({} entries, ~{} tokens).", lines.len(), tokens_before),
            lines.iter().take(4).cloned().collect(),
            0,
        )
    };
    let tail_text = lines
        .iter()
        .rev()
        .take(keep_recent)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let tokens_after = tm_core::estimate_tokens(&summary) + tm_core::estimate_tokens(&tail_text);
    let saved_tokens = tokens_before.saturating_sub(tokens_after);
    let existing = read_compactions(&project, &id);
    let snap = tm_core::CompactionSnapshot {
        id: format!("cmp_{}", crate::secret::random_hex(5).unwrap_or_else(|_| "0".into())),
        turn_index: existing.len() + 1,
        tokens_before,
        tokens_after,
        saved_tokens,
        summary: summary.clone(),
        preserved_facts: facts,
        dropped_entries: dropped,
        created_at: rfc3339_now(),
    };
    append_compaction(&project, &id, &snap)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;

    // Queue compacted brief as next-turn context handoff if none is pending.
    if records.handoff(&id).ok().flatten().is_none_or(|h| h.used) {
        let mut from = BTreeMap::new();
        let mut to = BTreeMap::new();
        from.insert("context".into(), format!("~{tokens_before} tokens"));
        to.insert("context".into(), format!("~{tokens_after} tokens"));
        let _ = records.save_handoff(
            &id,
            &crate::handoff::Handoff {
                id: format!("ho-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "cmp".into())),
                mode: "context_handoff".into(),
                from,
                to,
                text: summary,
                at: rfc3339_now(),
                used: false,
                acknowledged_at: None,
                acknowledged_by: None,
                packet: None,
            },
        );
    }

    app.live().push(
        &id,
        &json!({ "id": "runtime", "role": "runtime" }),
        "compaction",
        json!({
            "text": format!(
                "compacted {} entries (~{} → ~{} tokens, saved ~{})",
                snap.dropped_entries, snap.tokens_before, snap.tokens_after, snap.saved_tokens
            ),
            "ok": true,
            "compaction": snap,
        }),
    );
    app.live().notify_events(&id);
    ok(json!({ "compaction": snap }))
}

/// `GET /api/runs/{id}/compactions` — list recorded context compaction snapshots.
pub(super) async fn list_compactions(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    app.known(&id)?;
    ok(json!({ "compactions": read_compactions(&app.project(), &id) }))
}
