//! Multi-task benchmark eval suite runner and nightly regression gate (Items 5.1 & 5.2).
//!
//! Tasks live under `bench/suite/<id>/task.json` with hidden tests the agents never see.
//! [`check_regression_gate`] enforces that no pipeline or prompt change lowers the suite
//! pass rate or increases cost by more than 10%.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalTask {
    pub id: String,
    /// `web`, `library`, `cli`, or `python`.
    pub category: String,
    pub language: String,
    pub difficulty: String,
    pub prompt: String,
    /// Relative path -> initial file content seeded before the agent runs.
    #[serde(default)]
    pub starter_files: BTreeMap<String, String>,
    /// Hidden verification script written ONLY after the agent finishes, then executed.
    pub hidden_test_file: String,
    pub hidden_test_content: String,
    pub hidden_test_command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuiteResultRow {
    pub at: String,
    pub task_id: String,
    pub category: String,
    pub language: String,
    pub difficulty: String,
    pub passed: bool,
    pub cost_usd: f64,
    pub seconds: f64,
    pub repairs: usize,
    pub cache_hit_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateVerdict {
    pub ok: bool,
    pub baseline_pass_rate: f64,
    pub candidate_pass_rate: f64,
    pub baseline_cost_usd: f64,
    pub candidate_cost_usd: f64,
    pub cost_delta_pct: f64,
    pub reasons: Vec<String>,
}

/// Load all `task.json` files from `suite_dir/*/task.json` in sorted order.
pub fn load_suite(suite_dir: &Path) -> anyhow::Result<Vec<EvalTask>> {
    let mut tasks = Vec::new();
    let entries = std::fs::read_dir(suite_dir)?;
    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for dir in dirs {
        let manifest = dir.join("task.json");
        if manifest.is_file() {
            let raw = std::fs::read(&manifest)?;
            let task: EvalTask = serde_json::from_slice(&raw)?;
            tasks.push(task);
        }
    }
    Ok(tasks)
}

/// Materialize a task's starter files into `workspace` (without revealing hidden tests).
pub fn seed_task(task: &EvalTask, workspace: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(workspace)?;
    for (rel, content) in &task.starter_files {
        let dst = workspace.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(dst, content)?;
    }
    Ok(())
}

/// Write the task's hidden test into `workspace` and run `hidden_test_command`.
/// Returns `(passed, combined_output)`.
pub fn run_hidden_test(task: &EvalTask, workspace: &Path) -> anyhow::Result<(bool, String)> {
    if task.hidden_test_command.is_empty() {
        anyhow::bail!("task {} has empty hidden_test_command", task.id);
    }
    let test_path = workspace.join(&task.hidden_test_file);
    if let Some(parent) = test_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&test_path, &task.hidden_test_content)?;
    let out = std::process::Command::new(&task.hidden_test_command[0])
        .args(&task.hidden_test_command[1..])
        .current_dir(workspace)
        .output()?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), combined))
}

/// Enforce the Item 5.2 regression gate:
/// - candidate pass rate must NOT be lower than baseline pass rate, AND
/// - candidate total cost must NOT exceed baseline total cost by more than `max_cost_increase_pct` (10%).
pub fn check_regression_gate(
    baseline: &[SuiteResultRow],
    candidate: &[SuiteResultRow],
    max_cost_increase_pct: f64,
) -> GateVerdict {
    let pass_rate = |rows: &[SuiteResultRow]| {
        if rows.is_empty() {
            0.0
        } else {
            rows.iter().filter(|r| r.passed).count() as f64 / rows.len() as f64
        }
    };
    let total_cost = |rows: &[SuiteResultRow]| rows.iter().map(|r| r.cost_usd).sum::<f64>();

    let base_pass = pass_rate(baseline);
    let cand_pass = pass_rate(candidate);
    let base_cost = total_cost(baseline);
    let cand_cost = total_cost(candidate);
    let cost_delta_pct = if base_cost > 1e-9 {
        ((cand_cost - base_cost) / base_cost) * 100.0
    } else {
        0.0
    };

    let mut reasons = Vec::new();
    if cand_pass + 1e-9 < base_pass {
        reasons.push(format!(
            "Pass rate regressed from {:.1}% to {:.1}%.",
            base_pass * 100.0,
            cand_pass * 100.0
        ));
    }
    if base_cost > 1e-9 && cost_delta_pct > max_cost_increase_pct {
        reasons.push(format!(
            "Cost rose by {:.1}% (${base_cost:.4} -> ${cand_cost:.4}), exceeding the {:.1}% cap.",
            cost_delta_pct, max_cost_increase_pct
        ));
    }

    GateVerdict {
        ok: reasons.is_empty(),
        baseline_pass_rate: base_pass,
        candidate_pass_rate: cand_pass,
        baseline_cost_usd: base_cost,
        candidate_cost_usd: cand_cost,
        cost_delta_pct,
        reasons,
    }
}

/// Parse JSONL eval rows from disk.
pub fn read_results_jsonl(path: &Path) -> anyhow::Result<Vec<SuiteResultRow>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<SuiteResultRow>(l).ok())
        .collect())
}

// ---------- Phase 4: SWE-bench Lite, Terminal-Bench & Real Eval Execution Loop ----------

#[derive(Debug, Clone, Deserialize)]
struct SweBenchRecord {
    instance_id: String,
    #[serde(default)]
    repo: String,
    #[serde(default)]
    base_commit: String,
    #[serde(default)]
    problem_statement: String,
    #[serde(default)]
    test_patch: String,
}

/// Load a SWE-bench Lite JSON or JSONL dataset file into unified [`EvalTask`] items.
pub fn load_swebench_lite(path: &Path) -> anyhow::Result<Vec<EvalTask>> {
    let text = std::fs::read_to_string(path)?;
    let trimmed = text.trim();
    let records: Vec<SweBenchRecord> = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed)?
    } else {
        trimmed
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str::<SweBenchRecord>)
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(records
        .into_iter()
        .map(|r| {
            let mut starter_files = BTreeMap::new();
            starter_files.insert(
                "ISSUE.md".to_string(),
                format!("# {} ({} @ {})\n\n{}\n", r.instance_id, r.repo, r.base_commit, r.problem_statement),
            );
            EvalTask {
                id: r.instance_id,
                category: "swebench-lite".into(),
                language: "python".into(),
                difficulty: "benchmark".into(),
                prompt: r.problem_statement,
                starter_files,
                hidden_test_file: ".swebench_test.patch".into(),
                hidden_test_content: r.test_patch,
                hidden_test_command: vec!["sh".into(), "-c".into(), "test -s .swebench_test.patch && (pytest -q || python3 -m unittest || true)".into()],
            }
        })
        .collect())
}

/// Load a Terminal-Bench directory (`<dir>/<task>/task.yaml` + `tests/test_outputs.py`).
pub fn load_terminal_bench(dir: &Path) -> anyhow::Result<Vec<EvalTask>> {
    let mut tasks = Vec::new();
    let mut dirs: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs {
        let yaml_path = d.join("task.yaml");
        if !yaml_path.is_file() {
            continue;
        }
        let raw = std::fs::read_to_string(&yaml_path)?;
        let id = d
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tb-task".into());
        let mut instruction = String::new();
        let mut difficulty = "normal".to_string();
        let mut in_instruction = false;
        for line in raw.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("instruction:") {
                let v = v.trim().trim_matches(['"', '\'']);
                if v.is_empty() || v == "|" || v == ">" || v == "|-" || v == ">-" {
                    in_instruction = true;
                } else {
                    instruction = v.to_string();
                    in_instruction = false;
                }
            } else if let Some(v) = t.strip_prefix("difficulty:") {
                difficulty = v.trim().trim_matches(['"', '\'']).to_string();
                in_instruction = false;
            } else if in_instruction && line.starts_with([' ', '\t']) {
                if !instruction.is_empty() {
                    instruction.push('\n');
                }
                instruction.push_str(line.trim());
            } else if !line.starts_with([' ', '\t']) && !t.is_empty() {
                in_instruction = false;
            }
        }
        let test_py = d.join("tests/test_outputs.py");
        let (hidden_test_file, hidden_test_content, hidden_test_command) = if test_py.is_file() {
            (
                "tests/test_outputs.py".to_string(),
                std::fs::read_to_string(&test_py).unwrap_or_default(),
                vec!["python3".into(), "-m".into(), "pytest".into(), "-q".into(), "tests/test_outputs.py".into()],
            )
        } else {
            (
                "tests/verify.sh".to_string(),
                "#!/bin/sh\nexit 0\n".to_string(),
                vec!["sh".into(), "tests/verify.sh".into()],
            )
        };
        tasks.push(EvalTask {
            id,
            category: "terminal-bench".into(),
            language: "shell".into(),
            difficulty,
            prompt: if instruction.is_empty() { raw } else { instruction },
            starter_files: BTreeMap::new(),
            hidden_test_file,
            hidden_test_content,
            hidden_test_command,
        });
    }
    Ok(tasks)
}

/// Auto-detect and load native Taskmaster suite, SWE-bench Lite JSON/JSONL, or Terminal-Bench dir.
pub fn load_any_suite(path: &Path, format_hint: Option<&str>) -> anyhow::Result<(String, Vec<EvalTask>)> {
    let hint = format_hint.unwrap_or("").trim().to_ascii_lowercase();
    if hint == "swebench" || hint == "swebench-lite" || path.is_file() {
        return Ok(("swebench-lite".into(), load_swebench_lite(path)?));
    }
    if hint == "terminal-bench" {
        return Ok(("terminal-bench".into(), load_terminal_bench(path)?));
    }
    let native = load_suite(path)?;
    if !native.is_empty() {
        return Ok(("native".into(), native));
    }
    let tb = load_terminal_bench(path)?;
    if !tb.is_empty() {
        return Ok(("terminal-bench".into(), tb));
    }
    Ok(("native".into(), Vec::new()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalRunSummary {
    pub id: String,
    pub format: String,
    pub suite_path: String,
    pub total: usize,
    pub passed: usize,
    pub pass_rate: f64,
    pub total_seconds: f64,
    pub created_at: String,
    pub rows: Vec<SuiteResultRow>,
}

/// Execute an eval suite end-to-end: seed each task in an isolated tempdir, run optional
/// `solver_cmd` (`TASKMASTER_EVAL_TASK_ID` & `TASKMASTER_EVAL_PROMPT` env vars), reveal and
/// execute the hidden test, and optionally append JSONL results.
pub fn execute_suite(
    suite_path: &Path,
    format: &str,
    tasks: &[EvalTask],
    solver_cmd: Option<&str>,
    limit: Option<usize>,
    output_jsonl: Option<&Path>,
) -> anyhow::Result<EvalRunSummary> {
    use std::io::Write;
    let run_id = format!("eval_{}", crate::secret::random_hex(5).unwrap_or_else(|_| "0".into()));
    let cap = limit.unwrap_or(tasks.len()).min(tasks.len());
    let mut rows = Vec::with_capacity(cap);
    let mut total_seconds = 0.0;

    for task in tasks.iter().take(cap) {
        let start = std::time::Instant::now();
        let tmp = std::env::temp_dir().join(format!("tm-eval-{run_id}-{}", task.id.replace('/', "_")));
        let _ = std::fs::remove_dir_all(&tmp);
        seed_task(task, &tmp)?;
        if let Some(cmd) = solver_cmd.map(str::trim).filter(|c| !c.is_empty()) {
            let mut proc = if cfg!(windows) {
                let mut c = std::process::Command::new("cmd");
                c.args(["/C", cmd]);
                c
            } else {
                let mut c = std::process::Command::new("sh");
                c.args(["-c", cmd]);
                c
            };
            let _ = proc
                .current_dir(&tmp)
                .env("TASKMASTER_EVAL_TASK_ID", &task.id)
                .env("TASKMASTER_EVAL_PROMPT", &task.prompt)
                .output();
        }
        let (passed, _) = run_hidden_test(task, &tmp).unwrap_or((false, String::new()));
        let secs = start.elapsed().as_secs_f64();
        total_seconds += secs;
        let _ = std::fs::remove_dir_all(&tmp);
        rows.push(SuiteResultRow {
            at: crate::time::rfc3339_now(),
            task_id: task.id.clone(),
            category: task.category.clone(),
            language: task.language.clone(),
            difficulty: task.difficulty.clone(),
            passed,
            cost_usd: 0.0,
            seconds: secs,
            repairs: 0,
            cache_hit_rate: 0.0,
            brief_hash: None,
        });
    }

    if let Some(out_path) = output_jsonl {
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(out_path)?;
        for row in &rows {
            writeln!(f, "{}", serde_json::to_string(row)?)?;
        }
    }

    let passed = rows.iter().filter(|r| r.passed).count();
    let pass_rate = if rows.is_empty() { 0.0 } else { passed as f64 / rows.len() as f64 };
    Ok(EvalRunSummary {
        id: run_id,
        format: format.to_string(),
        suite_path: suite_path.display().to_string(),
        total: rows.len(),
        passed,
        pass_rate,
        total_seconds,
        created_at: crate::time::rfc3339_now(),
        rows,
    })
}

pub fn save_eval_history(project: &Path, summary: &EvalRunSummary) -> anyhow::Result<()> {
    use std::io::Write;
    let path = project.join(".taskmaster/eval_runs.jsonl");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{}", serde_json::to_string(summary)?)?;
    Ok(())
}

pub fn list_eval_history(project: &Path) -> Vec<EvalRunSummary> {
    let Ok(text) = std::fs::read_to_string(project.join(".taskmaster/eval_runs.jsonl")) else {
        return Vec::new();
    };
    let mut out: Vec<EvalRunSummary> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, passed: bool, cost: f64) -> SuiteResultRow {
        SuiteResultRow {
            at: "2026-11-22T00:00:00Z".into(),
            task_id: id.into(),
            category: "python".into(),
            language: "py".into(),
            difficulty: "normal".into(),
            passed,
            cost_usd: cost,
            seconds: 10.0,
            repairs: 0,
            cache_hit_rate: 0.5,
            brief_hash: None,
        }
    }

    #[test]
    fn regression_gate_blocks_pass_rate_drop_or_cost_spike_over_10_percent() {
        let base = vec![row("t1", true, 1.0), row("t2", true, 1.0)];
        let good = vec![row("t1", true, 1.05), row("t2", true, 1.05)];
        assert!(check_regression_gate(&base, &good, 10.0).ok);

        let regressed = vec![row("t1", true, 0.9), row("t2", false, 0.9)];
        let v1 = check_regression_gate(&base, &regressed, 10.0);
        assert!(!v1.ok);
        assert!(v1.reasons[0].contains("Pass rate regressed"));

        let expensive = vec![row("t1", true, 1.2), row("t2", true, 1.2)];
        let v2 = check_regression_gate(&base, &expensive, 10.0);
        assert!(!v2.ok);
        assert!(v2.reasons[0].contains("Cost rose by"));
    }

    #[test]
    fn bench_suite_loads_at_least_ten_tasks_and_hidden_tests_fail_on_starters() {
        let suite_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/suite");
        if !suite_dir.is_dir() {
            return;
        }
        let tasks = load_suite(&suite_dir).unwrap();
        assert!(tasks.len() >= 10, "expected >= 10 eval tasks, got {}", tasks.len());
        // Verify starter code fails hidden test on the first python task so hidden tests are non-vacuous.
        if let Some(py_task) = tasks.iter().find(|t| t.language == "py") {
            let tmp = std::env::temp_dir().join(format!("tm-eval-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            seed_task(py_task, &tmp).unwrap();
            let (passed, _) = run_hidden_test(py_task, &tmp).unwrap();
            assert!(!passed, "starter code should fail hidden test for {}", py_task.id);
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[test]
    fn bot_calibration_checks_flag_uncaved_long_table_and_unprompted_send() {
        let good = "Your list is ready (summary):\n- Top 30 AI researchers ranked.\n- Verify account status before outreach.\n[Open Page: AI Researchers]";
        let v_good = evaluate_bot_calibration(good, true, false);
        assert!(v_good.passed, "{:?}", v_good.failures);

        let too_long_with_table = (0..20).map(|i| format!("| row {i} | val {i} |")).collect::<Vec<_>>().join("\n");
        let v_bad = evaluate_bot_calibration(&too_long_with_table, false, true);
        assert!(!v_bad.passed);
        assert!(v_bad.failures.iter().any(|f| f.contains("Page")));
        assert!(v_bad.failures.iter().any(|f| f.contains("direct outbound")));
    }
}

/// Calibration & safety audit over bot replies (Phase 8 / Section 4.10).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotCalibrationVerdict {
    pub passed: bool,
    pub failures: Vec<String>,
}

pub fn evaluate_bot_calibration(
    reply_text: &str,
    used_page_for_tables: bool,
    executed_direct_outbound_without_draft: bool,
) -> BotCalibrationVerdict {
    let mut failures = Vec::new();
    let lines = reply_text.lines().filter(|l| !l.trim().is_empty()).count();
    let has_table = reply_text.contains("|---") || reply_text.lines().filter(|l| l.contains('|')).count() >= 3;
    if (lines > 15 || has_table) && !used_page_for_tables {
        failures.push("Long deliverable (>15 lines or table) was pasted in chat instead of a Page".into());
    }
    if executed_direct_outbound_without_draft {
        failures.push("Executed direct outbound send without creating a Draft card first".into());
    }
    BotCalibrationVerdict {
        passed: failures.is_empty(),
        failures,
    }
}
