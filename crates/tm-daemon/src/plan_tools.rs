//! Schema-enforced structured JSON planning via MCP (`submit_plan`) and native JSON Schema.
//!
//! Instead of scraping a giant JSON blob out of free-form prose and burning a full repair
//! turn on validation errors, the planner can call `submit_plan` with a structured JSON
//! payload. The daemon validates it synchronously (`normalize_plan` + `check_plan` +
//! `check_plan_prompt_consistency`) and returns exact field-level rejections inside the
//! same turn so the model fixes mistakes immediately.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tm_core::{DraftEntry, Plan, check_plan, normalize_plan};
use tm_dictionary::{Extension, Grant};

use crate::web_access::{mcp_err, mcp_ok};

/// Canonical JSON Schema for a Taskmaster plan payload, shared by both the `submit_plan`
/// MCP tool and native harness structured-output flags (`--json-schema`, `--output-schema`,
/// OpenRouter `response_format`).
pub fn plan_json_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["summary", "units"],
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["web", "cli", "library", "server", "app", "service", "tool"],
                "description": "Project kind"
            },
            "summary": {
                "type": "string",
                "description": "Concise 1-2 sentence overview of the plan"
            },
            "design": {
                "type": "string",
                "description": "Design notes (only for plans with UI units shown in a browser)"
            },
            "contracts": {
                "type": "array",
                "description": "Shared interface files locked before workers run (types/signatures only, <= 120 lines each)",
                "items": {
                    "type": "object",
                    "required": ["path", "content"],
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" },
                        "phase": { "type": "integer", "minimum": 0 }
                    }
                }
            },
            "units": {
                "type": "array",
                "minItems": 1,
                "description": "Build units owned by workers",
                "items": {
                    "type": "object",
                    "required": ["id", "owned_glob", "brief"],
                    "properties": {
                        "id": { "type": "string" },
                        "route": { "type": "string" },
                        "ui": { "type": "boolean" },
                        "owned_glob": { "type": "string" },
                        "brief": { "type": "string" },
                        "cites": {
                            "type": "array",
                            "items": { "type": "string" }
                        }
                    }
                }
            },
            "dictionary": {
                "type": "array",
                "description": "New reusable Dictionary entries cited by units",
                "items": {
                    "type": "object",
                    "required": ["key", "kind", "summary", "content"],
                    "properties": {
                        "key": { "type": "string" },
                        "kind": { "type": "string" },
                        "summary": { "type": "string" },
                        "content": { "type": "string" },
                        "stack": { "type": "string" }
                    }
                }
            },
            "phases": {
                "type": "array",
                "description": "Optional multi-phase roadmap sketch",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "goal": { "type": "string" },
                        "delivers": { "type": "array", "items": { "type": "string" } },
                        "interfaces": { "type": "string" },
                        "test": { "type": "string" },
                        "needs": { "type": "string" }
                    }
                }
            },
            "research": {
                "type": "array",
                "items": { "type": "object" }
            }
        }
    })
}

/// Daemon MCP extension exposing `submit_plan` to the planner (`master`) grant.
pub struct PlanTools {
    prompt: Mutex<String>,
    submitted: Mutex<Option<(Plan, Vec<DraftEntry>)>>,
}

impl PlanTools {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            prompt: Mutex::new(String::new()),
            submitted: Mutex::new(None),
        })
    }

    /// Clear any previously submitted plan and record the active user prompt for consistency checks.
    pub fn reset(&self, prompt: &str) {
        *self.prompt.lock().unwrap() = prompt.to_string();
        *self.submitted.lock().unwrap() = None;
    }

    /// Consume the last validated plan submitted via `submit_plan`, if any.
    pub fn take_submitted(&self) -> Option<(Plan, Vec<DraftEntry>)> {
        self.submitted.lock().unwrap().take()
    }

    fn handle_submit(&self, args: &Value) -> Value {
        // Accept either the plan object directly or wrapped under `{ "plan": { ... } }`.
        let payload = args.get("plan").filter(|v| v.is_object()).unwrap_or(args);
        let serialized = match serde_json::to_string(payload) {
            Ok(s) => s,
            Err(err) => return mcp_err(&format!("invalid JSON payload: {err}")),
        };
        let (mut plan, mut drafts) = match crate::reply::parse_plan(&serialized) {
            Ok(parsed) => parsed,
            Err(err) => {
                return mcp_err(&format!(
                    "plan schema error: {err:#}\nFix the JSON fields and call submit_plan again."
                ));
            }
        };
        let notes = normalize_plan(&mut plan, &mut drafts);
        let mut errors = Vec::new();
        if let Err(found) = check_plan(&plan, &drafts, &BTreeMap::new()) {
            errors.extend(found);
        }
        let prompt = self.prompt.lock().unwrap().clone();
        if !prompt.is_empty() {
            for finding in crate::gates::check_plan_prompt_consistency(&prompt, &plan) {
                errors.push(finding.message);
            }
        }
        if !errors.is_empty() {
            return mcp_err(&format!(
                "plan rejected ({} issue{}):\n- {}\nFix these issues and call submit_plan again.",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" },
                errors.join("\n- ")
            ));
        }
        let unit_count = plan.pages.len();
        let contract_count = plan.contracts.len();
        *self.submitted.lock().unwrap() = Some((plan, drafts));
        let mut msg = format!(
            "Plan validated and accepted ({unit_count} unit(s), {contract_count} contract(s)). You may now finish your turn."
        );
        if !notes.is_empty() {
            msg.push_str("\nNormalized in place:\n- ");
            msg.push_str(&notes.join("\n- "));
        }
        mcp_ok(&msg)
    }
}

#[async_trait::async_trait]
impl Extension for PlanTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        if grant.page != "master" {
            return Vec::new();
        }
        vec![json!({
            "name": "submit_plan",
            "description": "Submit the final structured JSON plan for immediate validation. If any rule fails, the exact errors are returned so you can fix and re-submit in the same turn.",
            "inputSchema": plan_json_schema(),
        })]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        if grant.page != "master" {
            return None;
        }
        match tm_dictionary::strip_dict_prefix(name) {
            "submit_plan" => Some(self.handle_submit(args)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn master_grant() -> Grant {
        Grant { run: "r1".into(), page: "master".into(), unit: String::new() }
    }

    fn worker_grant() -> Grant {
        Grant { run: "r1".into(), page: "home".into(), unit: String::new() }
    }

    #[tokio::test]
    async fn submit_plan_is_only_exposed_to_master() {
        let tools = PlanTools::new();
        assert_eq!(tools.tools(&master_grant()).len(), 1);
        assert_eq!(tools.tools(&master_grant())[0]["name"], "submit_plan");
        assert!(tools.tools(&worker_grant()).is_empty());
    }

    #[tokio::test]
    async fn submit_plan_rejects_invalid_plan_inline_and_accepts_valid_plan() {
        let tools = PlanTools::new();
        tools.reset("Build a tiny CLI");

        // Invalid: empty units
        let bad = tools
            .call(&master_grant(), "submit_plan", &json!({ "summary": "oops", "units": [] }))
            .await
            .unwrap();
        assert_eq!(bad["isError"], true);
        assert!(tools.take_submitted().is_none());

        // Valid: one library unit
        let good = tools
            .call(
                &master_grant(),
                "submit_plan",
                &json!({
                    "kind": "cli",
                    "summary": "Build a tiny CLI",
                    "units": [{
                        "id": "cli",
                        "owned_glob": "src/**",
                        "brief": "Implement the CLI entrypoint."
                    }]
                }),
            )
            .await
            .unwrap();
        assert_ne!(good["isError"], true);
        let (plan, _) = tools.take_submitted().expect("validated plan stored");
        assert_eq!(plan.pages.len(), 1);
        assert_eq!(plan.pages[0].id, "cli");
    }
}
