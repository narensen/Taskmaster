//! Provider-agnostic Native Rust Agent (`tm-agent`), `models.dev` catalog, and Local LLM registry.
//!
//! Runs directly against native HTTP streaming APIs without any external coding CLI:
//! - **OpenAI-compatible** (`OpenAI`, `OpenRouter`, `Ollama`, `vLLM`, `LM Studio`, `Azure OpenAI`,
//!   `DeepSeek`, `Groq`, `xAI`, `Bedrock`/`Vertex` OpenAI gateways, and custom endpoints)
//! - **Anthropic Messages API** (`POST /v1/messages` SSE)
//! - **Google Gemini API** (`POST /v1beta/models/{model}:streamGenerateContent?alt=sse`)
//!
//! Features:
//! - Resumable JSONL session transcripts (`SessionStarted`, `Session::session_id`, `Harness::resume_kept`)
//! - Built-in worktree tools (`read_file`, `list_files`, `grep_files`, `write_file`, `edit_file`, `run_shell`)
//! - Full MCP tool bridge (`task.dictionary`)
//! - Strict [`PermissionGate`] enforcement on **every** built-in and MCP tool call
//! - Cached `models.dev` model capability & pricing catalog with offline fallback

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use tokio::sync::mpsc;

use crate::acp_registry::intern_static;
use crate::providers::ModelChoice;
use crate::{
    Decision, DictionaryAccess, Freed, Harness, HarnessEvent, PermissionGate, PermissionRequest,
    RunSummary, Session, ToolKind, Usage, WorkerTask, clip_result,
};

const MAX_ROUNDS: usize = 48;
const MAX_READ_BYTES: usize = 256 * 1024;
const MAX_SHELL_CAPTURE_BYTES: usize = 128 * 1024;
const DEFAULT_MAX_TOKENS: u64 = 16384;
const MODELS_DEV_URL: &str = "https://models.dev/api.json";
const MODELS_DEV_TTL_SECS: u64 = 24 * 60 * 60;

/// Wire protocol spoken by a native LLM provider endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeProviderKind {
    OpenAiCompat,
    Anthropic,
    Gemini,
}

/// Configuration profile for one direct-HTTP LLM provider (cloud or local).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NativeProviderProfile {
    pub id: String,
    pub name: String,
    pub kind: NativeProviderKind,
    pub base_url: String,
    pub api_key_env: String,
    pub default_model: String,
    pub models: Vec<String>,
    pub local: bool,
    pub enabled: bool,
    pub extra_headers: Vec<(String, String)>,
}

impl Default for NativeProviderProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: String::new(),
            api_key_env: String::new(),
            default_model: String::new(),
            models: Vec::new(),
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        }
    }
}

impl NativeProviderProfile {
    pub fn validate(&self) -> Result<()> {
        let id = self.id.trim();
        if id.is_empty()
            || id.len() > 32
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
            || !id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        {
            bail!("provider `id` must be 1..=32 lowercase chars (a-z, 0-9, -, _) starting with a letter");
        }
        if crate::HARNESSES.contains(&id) {
            bail!("`{id}` is a built-in harness; choose a distinct native provider id");
        }
        let url = self.base_url.trim();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            bail!("provider `{id}` requires an http:// or https:// `base_url`");
        }
        Ok(())
    }

    pub fn sanitized(mut self) -> Result<Self> {
        self.id = self.id.trim().to_ascii_lowercase();
        self.base_url = self.base_url.trim().trim_end_matches('/').to_string();
        self.api_key_env = self.api_key_env.trim().to_string();
        self.default_model = self.default_model.trim().to_string();
        if self.name.trim().is_empty() {
            self.name = self.id.clone();
        } else {
            self.name = self.name.trim().to_string();
        }
        self.validate()?;
        Ok(self)
    }
}

/// Curated presets for direct cloud & local LLM providers.
pub fn preset_profiles() -> Vec<NativeProviderProfile> {
    vec![
        NativeProviderProfile {
            id: "anthropic".into(),
            name: "Anthropic (Direct)".into(),
            kind: NativeProviderKind::Anthropic,
            base_url: "https://api.anthropic.com/v1".into(),
            api_key_env: "ANTHROPIC_API_KEY".into(),
            default_model: "claude-sonnet-4-5".into(),
            models: vec!["claude-opus-4-5".into(), "claude-sonnet-4-5".into(), "claude-haiku-4-5".into()],
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "openai".into(),
            name: "OpenAI (Direct)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://api.openai.com/v1".into(),
            api_key_env: "OPENAI_API_KEY".into(),
            default_model: "gpt-5".into(),
            models: vec!["gpt-5".into(), "gpt-5-mini".into(), "o3".into(), "gpt-4.1".into()],
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "gemini-api".into(),
            name: "Google Gemini (Direct)".into(),
            kind: NativeProviderKind::Gemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key_env: "GEMINI_API_KEY".into(),
            default_model: "gemini-2.5-pro".into(),
            models: vec!["gemini-2.5-pro".into(), "gemini-2.5-flash".into()],
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "ollama".into(),
            name: "Ollama (Local)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "http://127.0.0.1:11434/v1".into(),
            api_key_env: String::new(),
            default_model: "qwen2.5-coder:32b".into(),
            models: Vec::new(),
            local: true,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "lmstudio".into(),
            name: "LM Studio (Local)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key_env: String::new(),
            default_model: "local-model".into(),
            models: Vec::new(),
            local: true,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "vllm".into(),
            name: "vLLM (Local)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "http://127.0.0.1:8000/v1".into(),
            api_key_env: "VLLM_API_KEY".into(),
            default_model: "default".into(),
            models: Vec::new(),
            local: true,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "deepseek".into(),
            name: "DeepSeek (Direct)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://api.deepseek.com/v1".into(),
            api_key_env: "DEEPSEEK_API_KEY".into(),
            default_model: "deepseek-reasoner".into(),
            models: vec!["deepseek-reasoner".into(), "deepseek-chat".into()],
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "groq".into(),
            name: "Groq (Direct)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://api.groq.com/openai/v1".into(),
            api_key_env: "GROQ_API_KEY".into(),
            default_model: "llama-3.3-70b-versatile".into(),
            models: vec!["llama-3.3-70b-versatile".into()],
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "xai".into(),
            name: "xAI (Direct)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://api.x.ai/v1".into(),
            api_key_env: "XAI_API_KEY".into(),
            default_model: "grok-4".into(),
            models: vec!["grok-4".into()],
            local: false,
            enabled: true,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "azure-openai".into(),
            name: "Azure OpenAI".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://replace-me.openai.azure.com/openai/v1".into(),
            api_key_env: "AZURE_OPENAI_API_KEY".into(),
            default_model: "gpt-4.1".into(),
            models: Vec::new(),
            local: false,
            enabled: false,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "bedrock".into(),
            name: "AWS Bedrock (OpenAI Gateway)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1".into(),
            api_key_env: "AWS_BEARER_TOKEN_BEDROCK".into(),
            default_model: "anthropic.claude-sonnet-4-5-20250929-v1:0".into(),
            models: Vec::new(),
            local: false,
            enabled: false,
            extra_headers: Vec::new(),
        },
        NativeProviderProfile {
            id: "vertex".into(),
            name: "Google Vertex AI (OpenAI Gateway)".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "https://us-central1-aiplatform.googleapis.com/v1beta1/projects/replace-me/locations/us-central1/endpoints/openapi".into(),
            api_key_env: "VERTEX_ACCESS_TOKEN".into(),
            default_model: "google/gemini-2.5-pro".into(),
            models: Vec::new(),
            local: false,
            enabled: false,
            extra_headers: Vec::new(),
        },
    ]
}

fn config_root() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("taskmaster"));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(".taskmaster"))
}

pub fn profiles_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(".taskmaster").join("native-providers.json"))
}

pub fn provider_key_path(id: &str) -> Option<PathBuf> {
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if safe.is_empty() {
        return None;
    }
    Some(config_root()?.join("keys").join(format!("{safe}.key")))
}

pub fn save_provider_key(id: &str, key: &str) -> Result<PathBuf> {
    let path = provider_key_path(id).context("cannot locate config directory for provider key")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let trimmed = key.trim();
    if trimmed.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(path);
    }
    std::fs::write(&path, format!("{trimmed}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

pub fn load_provider_key(profile: &NativeProviderProfile) -> Option<String> {
    if !profile.api_key_env.is_empty()
        && let Ok(val) = std::env::var(&profile.api_key_env)
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(path) = provider_key_path(&profile.id)
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub fn load_profiles_at(path: &Path) -> Vec<NativeProviderProfile> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<NativeProviderProfile>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.sanitized().ok())
        .collect()
}

pub fn save_profiles_at(path: &Path, profiles: &[NativeProviderProfile]) -> Result<()> {
    let mut clean = Vec::with_capacity(profiles.len());
    for p in profiles {
        clean.push(p.clone().sanitized()?);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&clean)?)?;
    Ok(())
}

pub fn upsert_profile_at(path: &Path, profile: NativeProviderProfile) -> Result<Vec<NativeProviderProfile>> {
    let clean = profile.sanitized()?;
    let mut list = load_profiles_at(path);
    if let Some(existing) = list.iter_mut().find(|p| p.id == clean.id) {
        *existing = clean;
    } else {
        list.push(clean);
    }
    save_profiles_at(path, &list)?;
    Ok(list)
}

pub fn delete_profile_at(path: &Path, id: &str) -> Result<Vec<NativeProviderProfile>> {
    let target = id.trim().to_ascii_lowercase();
    let mut list = load_profiles_at(path);
    list.retain(|p| p.id != target);
    save_profiles_at(path, &list)?;
    Ok(list)
}

pub fn load_profiles() -> Vec<NativeProviderProfile> {
    profiles_path().map(|p| load_profiles_at(&p)).unwrap_or_default()
}

pub fn upsert_profile(profile: NativeProviderProfile) -> Result<Vec<NativeProviderProfile>> {
    let path = profiles_path().context("HOME is not set")?;
    upsert_profile_at(&path, profile)
}

pub fn delete_profile(id: &str) -> Result<Vec<NativeProviderProfile>> {
    let path = profiles_path().context("HOME is not set")?;
    delete_profile_at(&path, id)
}

/// Merged list of saved native profiles plus built-in presets.
pub fn all_profiles() -> Vec<NativeProviderProfile> {
    let mut out = load_profiles();
    for preset in preset_profiles() {
        if !out.iter().any(|p| p.id == preset.id) {
            out.push(preset);
        }
    }
    out
}

fn local_probe_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(700))
            .timeout(Duration::from_millis(1500))
            .build()
    })
}

fn ollama_stream_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(300))
            .timeout_write(Duration::from_secs(60))
            .build()
    })
}

fn native_stream_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(600))
            .build()
    })
}

/// Probe a local LLM server (Ollama `/api/tags` or OpenAI-compatible `/models`) with a fast timeout.
pub fn probe_local_models(profile: &NativeProviderProfile) -> Vec<ModelChoice> {
    let agent = local_probe_agent();
    let models_url = format!("{}/models", profile.base_url.trim_end_matches('/'));
    if let Ok(resp) = agent.get(&models_url).call()
        && let Ok(val) = resp.into_json::<Value>()
        && let Some(arr) = val["data"].as_array()
    {
        let mut out: Vec<ModelChoice> = arr
            .iter()
            .filter_map(|item| {
                let id = item["id"].as_str()?.trim();
                if id.is_empty() {
                    return None;
                }
                Some(ModelChoice {
                    id: id.to_string(),
                    name: item["name"].as_str().unwrap_or(id).to_string(),
                    default: id == profile.default_model,
                    capabilities: None,
                    context_length: None,
                })
            })
            .collect();
        if !out.is_empty() {
            if !out.iter().any(|m| m.default) {
                out[0].default = true;
            }
            return out;
        }
    }
    // Fallback for Ollama native `/api/tags` endpoint.
    if let Some(root) = profile.base_url.strip_suffix("/v1") {
        let tags_url = format!("{root}/api/tags");
        if let Ok(resp) = agent.get(&tags_url).call()
            && let Ok(val) = resp.into_json::<Value>()
            && let Some(arr) = val["models"].as_array()
        {
            let mut out: Vec<ModelChoice> = arr
                .iter()
                .filter_map(|item| {
                    let id = item["name"].as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    Some(ModelChoice {
                        id: id.to_string(),
                        name: id.to_string(),
                        default: id == profile.default_model,
                        capabilities: None,
                        context_length: None,
                    })
                })
                .collect();
            if !out.is_empty() {
                if !out.iter().any(|m| m.default) {
                    out[0].default = true;
                }
                return out;
            }
        }
    }
    Vec::new()
}

/// Resolve an enabled native LLM profile into a runnable [`NativeAgent`] harness.
pub fn resolve_harness(id: &str) -> Option<NativeAgent> {
    let target = id.trim().to_ascii_lowercase();
    let profile = all_profiles().into_iter().find(|p| p.id == target && p.enabled)?;
    // Require either a local endpoint or a configured key (or explicitly saved custom profile).
    let is_saved = load_profiles().iter().any(|p| p.id == target);
    if !is_saved && !profile.local && load_provider_key(&profile).is_none() {
        return None;
    }
    Some(NativeAgent::new(profile))
}

// ---------------------------------------------------------------------------
// `models.dev` Capability & Pricing Catalog (24h local cache + offline fallback)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub context_limit: Option<u64>,
    pub output_limit: Option<u64>,
    pub input_cost_per_m: Option<f64>,
    pub output_cost_per_m: Option<f64>,
    pub cache_read_per_m: Option<f64>,
    pub cache_write_per_m: Option<f64>,
    pub reasoning: bool,
    pub tool_call: bool,
}

/// Parse the `models.dev/api.json` payload into normalized [`ModelCatalogEntry`] rows.
pub fn parse_models_dev_json(raw: &str) -> Result<Vec<ModelCatalogEntry>> {
    let val: Value = serde_json::from_str(raw).context("invalid models.dev JSON")?;
    let Some(providers) = val.as_object() else {
        bail!("models.dev root must be an object");
    };
    let mut out = Vec::new();
    for (prov_id, prov_val) in providers {
        let Some(models) = prov_val.get("models").and_then(Value::as_object) else {
            continue;
        };
        for (model_id, m) in models {
            let cost = m.get("cost");
            let limit = m.get("limit");
            out.push(ModelCatalogEntry {
                provider: prov_id.clone(),
                id: model_id.clone(),
                name: m.get("name").and_then(Value::as_str).unwrap_or(model_id).to_string(),
                context_limit: limit.and_then(|l| l.get("context")).and_then(Value::as_u64),
                output_limit: limit.and_then(|l| l.get("output")).and_then(Value::as_u64),
                input_cost_per_m: cost.and_then(|c| c.get("input")).and_then(Value::as_f64),
                output_cost_per_m: cost.and_then(|c| c.get("output")).and_then(Value::as_f64),
                cache_read_per_m: cost.and_then(|c| c.get("cache_read")).and_then(Value::as_f64),
                cache_write_per_m: cost.and_then(|c| c.get("cache_write")).and_then(Value::as_f64),
                reasoning: m.get("reasoning").and_then(Value::as_bool).unwrap_or(false),
                tool_call: m.get("tool_call").and_then(Value::as_bool).unwrap_or(true),
            });
        }
    }
    out.sort_by(|a, b| a.provider.cmp(&b.provider).then(a.id.cmp(&b.id)));
    Ok(out)
}

pub fn builtin_catalog_fallback() -> Vec<ModelCatalogEntry> {
    vec![
        ModelCatalogEntry {
            provider: "anthropic".into(),
            id: "claude-opus-4-5".into(),
            name: "Claude Opus 4.5".into(),
            context_limit: Some(200_000),
            output_limit: Some(32_000),
            input_cost_per_m: Some(15.0),
            output_cost_per_m: Some(75.0),
            cache_read_per_m: Some(1.5),
            cache_write_per_m: Some(18.75),
            reasoning: true,
            tool_call: true,
        },
        ModelCatalogEntry {
            provider: "anthropic".into(),
            id: "claude-sonnet-4-5".into(),
            name: "Claude Sonnet 4.5".into(),
            context_limit: Some(200_000),
            output_limit: Some(64_000),
            input_cost_per_m: Some(3.0),
            output_cost_per_m: Some(15.0),
            cache_read_per_m: Some(0.3),
            cache_write_per_m: Some(3.75),
            reasoning: true,
            tool_call: true,
        },
        ModelCatalogEntry {
            provider: "openai".into(),
            id: "gpt-5".into(),
            name: "GPT-5".into(),
            context_limit: Some(400_000),
            output_limit: Some(128_000),
            input_cost_per_m: Some(1.25),
            output_cost_per_m: Some(10.0),
            cache_read_per_m: Some(0.125),
            cache_write_per_m: None,
            reasoning: true,
            tool_call: true,
        },
        ModelCatalogEntry {
            provider: "google".into(),
            id: "gemini-2.5-pro".into(),
            name: "Gemini 2.5 Pro".into(),
            context_limit: Some(1_048_576),
            output_limit: Some(65_536),
            input_cost_per_m: Some(1.25),
            output_cost_per_m: Some(10.0),
            cache_read_per_m: Some(0.31),
            cache_write_per_m: None,
            reasoning: true,
            tool_call: true,
        },
        ModelCatalogEntry {
            provider: "xai".into(),
            id: "grok-4".into(),
            name: "Grok 4".into(),
            context_limit: Some(256_000),
            output_limit: Some(32_000),
            input_cost_per_m: Some(3.0),
            output_cost_per_m: Some(15.0),
            cache_read_per_m: Some(0.75),
            cache_write_per_m: None,
            reasoning: true,
            tool_call: true,
        },
        ModelCatalogEntry {
            provider: "deepseek".into(),
            id: "deepseek-reasoner".into(),
            name: "DeepSeek Reasoner".into(),
            context_limit: Some(128_000),
            output_limit: Some(32_000),
            input_cost_per_m: Some(0.55),
            output_cost_per_m: Some(2.19),
            cache_read_per_m: Some(0.14),
            cache_write_per_m: None,
            reasoning: true,
            tool_call: true,
        },
    ]
}

fn catalog_cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("taskmaster").join("models-dev.json"))
}

struct CachedModelsDevCatalog {
    path: PathBuf,
    len: u64,
    mtime: SystemTime,
    entries: Vec<ModelCatalogEntry>,
}

static MODELS_DEV_CATALOG_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<CachedModelsDevCatalog>>> =
    std::sync::OnceLock::new();

fn cached_catalog_for(path: &Path, len: u64, mtime: SystemTime) -> Option<Vec<ModelCatalogEntry>> {
    let cache = MODELS_DEV_CATALOG_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let guard = cache.lock().unwrap();
    let entry = guard.as_ref()?;
    (entry.path == path && entry.len == len && entry.mtime == mtime)
        .then(|| entry.entries.clone())
}

fn store_cached_catalog(path: &Path, entries: &[ModelCatalogEntry]) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    let Ok(mtime) = meta.modified() else { return };
    let cache = MODELS_DEV_CATALOG_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    *cache.lock().unwrap() = Some(CachedModelsDevCatalog {
        path: path.to_path_buf(),
        len: meta.len(),
        mtime,
        entries: entries.to_vec(),
    });
}

/// Load `models.dev` catalog from 24h local cache, optionally refreshing online when `allow_network` is true.
pub fn load_models_dev_catalog(allow_network: bool) -> (Vec<ModelCatalogEntry>, &'static str) {
    if let Some(cache) = catalog_cache_path() {
        let meta_info = std::fs::metadata(&cache)
            .ok()
            .and_then(|m| Some((m.len(), m.modified().ok()?)));
        let fresh = meta_info
            .and_then(|(_, t)| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age.as_secs() < MODELS_DEV_TTL_SECS);
        if fresh {
            if let Some((len, mtime)) = meta_info
                && let Some(cached) = cached_catalog_for(&cache, len, mtime)
            {
                return (cached, "cache");
            }
            if let Ok(raw) = std::fs::read_to_string(&cache)
                && let Ok(parsed) = parse_models_dev_json(&raw)
                && !parsed.is_empty()
            {
                store_cached_catalog(&cache, &parsed);
                return (parsed, "cache");
            }
        }
        if allow_network {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(3))
                .timeout(Duration::from_secs(8))
                .build();
            if let Ok(resp) = agent.get(MODELS_DEV_URL).call()
                && let Ok(raw) = resp.into_string()
                && let Ok(parsed) = parse_models_dev_json(&raw)
                && !parsed.is_empty()
            {
                if let Some(parent) = cache.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&cache, raw);
                store_cached_catalog(&cache, &parsed);
                return (parsed, "models.dev");
            }
        }
        if let Some((len, mtime)) = meta_info
            && let Some(cached) = cached_catalog_for(&cache, len, mtime)
        {
            return (cached, "stale-cache");
        }
        if let Ok(raw) = std::fs::read_to_string(&cache)
            && let Ok(parsed) = parse_models_dev_json(&raw)
            && !parsed.is_empty()
        {
            store_cached_catalog(&cache, &parsed);
            return (parsed, "stale-cache");
        }
    }
    (builtin_catalog_fallback(), "builtin")
}

// ---------------------------------------------------------------------------
// Resumable JSONL Session Persistence
// ---------------------------------------------------------------------------

pub fn native_sessions_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir)
        .join("taskmaster")
        .join("native-sessions")
}

fn session_jsonl_path(dir: &Path, session_id: &str) -> PathBuf {
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    dir.join(format!("{}.jsonl", if safe.is_empty() { "session" } else { &safe }))
}

pub fn append_session_message(dir: &Path, session_id: &str, msg: &Value) {
    let path = session_jsonl_path(dir, session_id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(line) = serde_json::to_string(msg)
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path)
    {
        use std::io::Write as _;
        let _ = writeln!(f, "{line}");
    }
}

pub fn load_session_messages(dir: &Path, session_id: &str) -> Vec<Value> {
    let path = session_jsonl_path(dir, session_id);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|mut msg| {
            // Never reload legacy base64 screenshots from disk on resume.
            if is_image_user_message(&msg) {
                msg["content"] = json!("[Earlier screenshot omitted from saved transcript]");
                msg["_tm_synthetic"] = json!(true);
            }
            msg
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Symlink-Safe Worktree File & Shell Tools (100% PermissionGate Enforced)
// ---------------------------------------------------------------------------

/// Resolve `rel` safely inside `root`, rejecting `..`, absolute paths, and symlink escapes.
pub(crate) fn safe_join_canonical(root: &Path, rel: &str) -> Result<PathBuf> {
    let trimmed = rel.trim().trim_start_matches("./");
    let p = Path::new(trimmed);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        bail!("path `{rel}` must be relative to the worktree root");
    }
    let canon_root = crate::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let joined = canon_root.join(p);
    // Walk up until an existing ancestor is found, canonicalize it, and verify containment.
    let mut probe = joined.as_path();
    while !probe.exists() {
        match probe.parent() {
            Some(parent) => probe = parent,
            None => break,
        }
    }
    if probe.exists() {
        let canon_probe = crate::paths::canonicalize(probe)?;
        if !canon_probe.starts_with(&canon_root) {
            bail!("path `{rel}` escapes the worktree via symlink");
        }
    }
    Ok(joined)
}

fn native_tool_schemas(read_only: bool, code_mode: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a UTF-8 file inside the worktree.",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "list_files",
                "description": "List files inside the worktree.",
                "parameters": {
                    "type": "object",
                    "properties": { "dir": { "type": "string" } }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "grep_files",
                "description": "Search for a substring across files inside the worktree.",
                "parameters": {
                    "type": "object",
                    "properties": { "query": { "type": "string" } },
                    "required": ["query"]
                }
            }
        }),
    ];
    if !read_only && !code_mode {
        tools.extend([
            json!({
                "type": "function",
                "function": {
                    "name": "write_file",
                    "description": "Write or replace a file inside the worktree.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "content": { "type": "string" }
                        },
                        "required": ["path", "content"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "edit_file",
                    "description": "Replace one unique occurrence of `old_string` with `new_string` inside a worktree file.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "old_string": { "type": "string" },
                            "new_string": { "type": "string" }
                        },
                        "required": ["path", "old_string", "new_string"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "run_shell",
                    "description": "Execute a shell command inside the worktree (timeout default 900s; give long work hours).",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "command": { "type": "string" },
                            "timeout_secs": { "type": "integer" }
                        },
                        "required": ["command"]
                    }
                }
            }),
        ]);
    }
    tools
}

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<String>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if out.len() >= limit {
            break;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(name_str.as_ref(), ".git" | "node_modules" | "target" | ".next" | ".flow") {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_files(root, &path, out, limit);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_native_builtin_tool(
    name: &str,
    args: &Value,
    cwd: &Path,
    read_only: bool,
    code_mode: bool,
    gate: &Arc<dyn PermissionGate>,
    events: &mpsc::Sender<HarnessEvent>,
    denied: &mut u32,
) -> Option<String> {
    match name {
        "read_file" => {
            let rel = args["path"].as_str().unwrap_or("");
            let path = match safe_join_canonical(cwd, rel) {
                Ok(p) => p,
                Err(e) => return Some(format!("error: {e}")),
            };
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "read_file".into(),
                    kind: ToolKind::Read,
                    paths: vec![path.clone()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "read_file".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let slice = &bytes[..bytes.len().min(MAX_READ_BYTES)];
                    Some(String::from_utf8_lossy(slice).into_owned())
                }
                Err(e) => Some(format!("error reading `{rel}`: {e}")),
            }
        }
        "list_files" => {
            let sub = args["dir"].as_str().unwrap_or("");
            let dir = if sub.trim().is_empty() {
                cwd.to_path_buf()
            } else {
                match safe_join_canonical(cwd, sub) {
                    Ok(p) => p,
                    Err(e) => return Some(format!("error: {e}")),
                }
            };
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "list_files".into(),
                    kind: ToolKind::Read,
                    paths: vec![dir.clone()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "list_files".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let cwd_buf = cwd.to_path_buf();
            let files = tokio::task::spawn_blocking(move || {
                let canon_cwd = crate::paths::canonicalize(&cwd_buf).unwrap_or(cwd_buf);
                let mut files = Vec::new();
                walk_files(&canon_cwd, &dir, &mut files, 200);
                files.sort();
                files
            })
            .await
            .unwrap_or_default();
            Some(files.join("\n"))
        }
        "grep_files" => {
            let query = args["query"].as_str().unwrap_or("");
            if query.is_empty() {
                return Some("error: empty query".into());
            }
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "grep_files".into(),
                    kind: ToolKind::Read,
                    paths: vec![cwd.to_path_buf()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "grep_files".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let cwd_buf = cwd.to_path_buf();
            let query_owned = query.to_string();
            let hits = tokio::task::spawn_blocking(move || {
                let canon_cwd = crate::paths::canonicalize(&cwd_buf).unwrap_or(cwd_buf);
                let mut files = Vec::new();
                walk_files(&canon_cwd, &canon_cwd, &mut files, 500);
                let mut hits = Vec::new();
                for rel in files {
                    if hits.len() >= 100 {
                        break;
                    }
                    let Ok(text) = std::fs::read_to_string(canon_cwd.join(&rel)) else { continue };
                    for (i, line) in text.lines().enumerate() {
                        if line.contains(&query_owned) {
                            hits.push(format!("{rel}:{}: {line}", i + 1));
                            if hits.len() >= 100 {
                                break;
                            }
                        }
                    }
                }
                hits
            })
            .await
            .unwrap_or_default();
            Some(if hits.is_empty() { "no matches".into() } else { hits.join("\n") })
        }
        "write_file" => {
            if read_only || code_mode {
                let tool = if code_mode { "write_file (use run_code)" } else { "write_file" };
                if !code_mode {
                    *denied += 1;
                }
                let _ = events.send(HarnessEvent::PermissionDecided { tool: tool.into(), allowed: false }).await;
                return Some("error: write_file disabled in this mode".into());
            }
            let rel = args["path"].as_str().unwrap_or("");
            let content = args["content"].as_str().unwrap_or("");
            let path = match safe_join_canonical(cwd, rel) {
                Ok(p) => p,
                Err(e) => return Some(format!("error: {e}")),
            };
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "write_file".into(),
                    kind: ToolKind::Edit,
                    paths: vec![path.clone()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "write_file".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(&path, content) {
                Ok(()) => Some(format!("wrote {} bytes to {rel}", content.len())),
                Err(e) => Some(format!("error writing `{rel}`: {e}")),
            }
        }
        "edit_file" => {
            if read_only || code_mode {
                let tool = if code_mode { "edit_file (use run_code)" } else { "edit_file" };
                if !code_mode {
                    *denied += 1;
                }
                let _ = events.send(HarnessEvent::PermissionDecided { tool: tool.into(), allowed: false }).await;
                return Some("error: edit_file disabled in this mode".into());
            }
            let rel = args["path"].as_str().unwrap_or("");
            let old = args["old_string"].as_str().unwrap_or("");
            let new = args["new_string"].as_str().unwrap_or("");
            if old.is_empty() {
                return Some("error: old_string must not be empty".into());
            }
            let path = match safe_join_canonical(cwd, rel) {
                Ok(p) => p,
                Err(e) => return Some(format!("error: {e}")),
            };
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "edit_file".into(),
                    kind: ToolKind::Edit,
                    paths: vec![path.clone()],
                    command: None,
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "edit_file".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let current = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => return Some(format!("error reading `{rel}`: {e}")),
            };
            let matches = current.match_indices(old).count();
            if matches != 1 {
                return Some(format!("error: old_string matched {matches} times (must match exactly once)"));
            }
            let updated = current.replacen(old, new, 1);
            match std::fs::write(&path, updated) {
                Ok(()) => Some(format!("edited {rel}")),
                Err(e) => Some(format!("error writing `{rel}`: {e}")),
            }
        }
        "run_shell" => {
            if read_only || code_mode {
                let tool = if code_mode { "run_shell (use run_code)" } else { "run_shell" };
                if !code_mode {
                    *denied += 1;
                }
                let _ = events.send(HarnessEvent::PermissionDecided { tool: tool.into(), allowed: false }).await;
                return Some("error: run_shell disabled in this mode".into());
            }
            let command = args["command"].as_str().unwrap_or("").trim();
            if command.is_empty() {
                return Some("error: command is required".into());
            }
            let allowed = gate
                .decide_async(&PermissionRequest {
                    tool: "run_shell".into(),
                    kind: ToolKind::Execute,
                    paths: vec![cwd.to_path_buf()],
                    command: Some(command.to_string()),
                    url: None,
                })
                .await
                == Decision::Allow;
            let _ = events.send(HarnessEvent::PermissionDecided { tool: "run_shell".into(), allowed }).await;
            if !allowed {
                *denied += 1;
                return Some("permission denied".into());
            }
            let timeout_secs = args["timeout_secs"].as_u64().unwrap_or(900).clamp(1, 24 * 3600);
            #[cfg(unix)]
            let mut cmd = {
                let mut c = tokio::process::Command::new("/bin/sh");
                c.args(["-c", command]);
                c
            };
            #[cfg(windows)]
            let mut cmd = {
                let mut c = tokio::process::Command::new("cmd");
                c.args(["/C", command]);
                c
            };
            cmd.current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .env("NO_COLOR", "1");
            let (mut child, guard) = match crate::spawn_grouped(&mut cmd) {
                Ok(pair) => pair,
                Err(e) => return Some(format!("error spawning shell: {e}")),
            };
            let out_t = child.stdout.take().map(|mut s| {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    while let Ok(n) = s.read(&mut tmp).await {
                        if n == 0 { break; }
                        if buf.len() < MAX_SHELL_CAPTURE_BYTES {
                            let take = (MAX_SHELL_CAPTURE_BYTES - buf.len()).min(n);
                            buf.extend_from_slice(&tmp[..take]);
                        }
                    }
                    buf
                })
            });
            let err_t = child.stderr.take().map(|mut s| {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    while let Ok(n) = s.read(&mut tmp).await {
                        if n == 0 { break; }
                        if buf.len() < MAX_SHELL_CAPTURE_BYTES {
                            let take = (MAX_SHELL_CAPTURE_BYTES - buf.len()).min(n);
                            buf.extend_from_slice(&tmp[..take]);
                        }
                    }
                    buf
                })
            });
            let waited = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await;
            let (code, timed_out) = match waited {
                Ok(Ok(st)) => {
                    let c = st.code().unwrap_or(-1);
                    let _ = guard.release(&mut child).await;
                    (c, false)
                }
                Ok(Err(e)) => {
                    let _ = guard.release(&mut child).await;
                    return Some(format!("shell wait error: {e}"));
                }
                Err(_) => {
                    let _ = guard.release(&mut child).await;
                    (-1, true)
                }
            };
            let stdout = match out_t {
                Some(t) => String::from_utf8_lossy(&t.await.unwrap_or_default()).into_owned(),
                None => String::new(),
            };
            let stderr = match err_t {
                Some(t) => String::from_utf8_lossy(&t.await.unwrap_or_default()).into_owned(),
                None => String::new(),
            };
            Some(json!({
                "exit_code": code,
                "timed_out": timed_out,
                "stdout": stdout,
                "stderr": stderr,
            }).to_string())
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Multi-Protocol Streaming Turn Client (OpenAI-compat, Anthropic, Gemini)
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct PendingCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Debug, Default)]
struct StreamTurn {
    text: String,
    tool_calls: Vec<PendingCall>,
    usage: Usage,
    cost_usd: Option<f64>,
    model: Option<String>,
}

/// Parse one Anthropic Messages API SSE event into [`StreamTurn`] + emit events.
fn apply_anthropic_sse_event(
    event_type: &str,
    data: &Value,
    turn: &mut StreamTurn,
    pending_by_idx: &mut BTreeMap<usize, PendingCall>,
    events: &mpsc::Sender<HarnessEvent>,
) {
    match event_type {
        "message_start" => {
            if let Some(m) = data["message"]["model"].as_str() {
                turn.model = Some(m.to_string());
            }
            if let Some(u) = data["message"]["usage"].as_object() {
                turn.usage.input = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                turn.usage.cache_read = u.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0);
                turn.usage.cache_write = u.get("cache_creation_input_tokens").and_then(Value::as_u64).unwrap_or(0);
            }
        }
        "content_block_start" => {
            let idx = data["index"].as_u64().unwrap_or(0) as usize;
            let block = &data["content_block"];
            if block["type"].as_str() == Some("tool_use") {
                pending_by_idx.insert(
                    idx,
                    PendingCall {
                        id: block["id"].as_str().unwrap_or("").to_string(),
                        name: block["name"].as_str().unwrap_or("").to_string(),
                        arguments: String::new(),
                    },
                );
            }
        }
        "content_block_delta" => {
            let idx = data["index"].as_u64().unwrap_or(0) as usize;
            let delta = &data["delta"];
            match delta["type"].as_str() {
                Some("text_delta") => {
                    if let Some(t) = delta["text"].as_str()
                        && !t.is_empty()
                    {
                        turn.text.push_str(t);
                        let _ = events.blocking_send(HarnessEvent::Text { text: t.to_string() });
                    }
                }
                Some("thinking_delta") => {
                    if let Some(t) = delta["thinking"].as_str()
                        && !t.is_empty()
                    {
                        let _ = events.blocking_send(HarnessEvent::Thought { text: t.to_string() });
                    }
                }
                Some("input_json_delta") => {
                    if let Some(part) = delta["partial_json"].as_str()
                        && let Some(call) = pending_by_idx.get_mut(&idx)
                    {
                        call.arguments.push_str(part);
                    }
                }
                _ => {}
            }
        }
        "message_delta" => {
            if let Some(out) = data["usage"]["output_tokens"].as_u64() {
                turn.usage.output = out;
            }
        }
        _ => {}
    }
}

/// Parse one Google Gemini SSE `data` chunk into [`StreamTurn`] + emit events.
fn apply_gemini_sse_chunk(
    data: &Value,
    turn: &mut StreamTurn,
    call_seq: &mut usize,
    events: &mpsc::Sender<HarnessEvent>,
) {
    if let Some(u) = data["usageMetadata"].as_object() {
        let prompt = u.get("promptTokenCount").and_then(Value::as_u64).unwrap_or(0);
        let cached = u.get("cachedContentTokenCount").and_then(Value::as_u64).unwrap_or(0);
        let out = u.get("candidatesTokenCount").and_then(Value::as_u64).unwrap_or(0);
        turn.usage.input = prompt.saturating_sub(cached);
        turn.usage.cache_read = cached;
        turn.usage.output = out;
    }
    let Some(parts) = data["candidates"][0]["content"]["parts"].as_array() else {
        return;
    };
    for part in parts {
        if let Some(text) = part["text"].as_str()
            && !text.is_empty()
        {
            if part["thought"].as_bool() == Some(true) {
                let _ = events.blocking_send(HarnessEvent::Thought { text: text.to_string() });
            } else {
                turn.text.push_str(text);
                let _ = events.blocking_send(HarnessEvent::Text { text: text.to_string() });
            }
        }
        if let Some(fc) = part.get("functionCall").filter(|v| v.is_object()) {
            *call_seq += 1;
            let name = fc["name"].as_str().unwrap_or("").to_string();
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({})).to_string();
            turn.tool_calls.push(PendingCall {
                id: format!("gem_call_{}", *call_seq),
                name,
                arguments: args,
            });
        }
    }
}

fn openai_tools_to_anthropic(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|t| {
            let f = t.get("function")?;
            Some(json!({
                "name": f["name"],
                "description": f["description"].as_str().unwrap_or(""),
                "input_schema": f.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            }))
        })
        .collect()
}

fn openai_tools_to_gemini(tools: &[Value]) -> Value {
    let decls: Vec<Value> = tools
        .iter()
        .filter_map(|t| {
            let f = t.get("function")?;
            Some(json!({
                "name": f["name"],
                "description": f["description"].as_str().unwrap_or(""),
                "parameters": f.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            }))
        })
        .collect();
    json!([{ "functionDeclarations": decls }])
}

fn openai_messages_to_anthropic(messages: &[Value]) -> (String, Vec<Value>) {
    let mut system = String::new();
    let mut out: Vec<Value> = Vec::new();
    for m in messages {
        match m["role"].as_str() {
            Some("system") => {
                if let Some(s) = m["content"].as_str() {
                    if !system.is_empty() {
                        system.push('\n');
                    }
                    system.push_str(s);
                }
            }
            Some("user") => {
                out.push(json!({ "role": "user", "content": m["content"] }));
            }
            Some("assistant") => {
                let mut blocks = Vec::new();
                if let Some(text) = m["content"].as_str().filter(|s| !s.is_empty()) {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                if let Some(tcs) = m["tool_calls"].as_array() {
                    for tc in tcs {
                        let input: Value = tc["function"]["arguments"]
                            .as_str()
                            .and_then(|s| serde_json::from_str(s).ok())
                            .unwrap_or_else(|| json!({}));
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": tc["id"],
                            "name": tc["function"]["name"],
                            "input": input,
                        }));
                    }
                }
                if !blocks.is_empty() {
                    out.push(json!({ "role": "assistant", "content": blocks }));
                }
            }
            Some("tool") => {
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m["tool_call_id"],
                    "content": m["content"].as_str().unwrap_or(""),
                });
                if let Some(last) = out.last_mut()
                    && last["role"] == "user"
                    && let Some(arr) = last["content"].as_array_mut()
                    && arr.first().is_some_and(|b| b["type"] == "tool_result")
                {
                    arr.push(block);
                } else {
                    out.push(json!({ "role": "user", "content": [block] }));
                }
            }
            _ => {}
        }
    }
    (system, out)
}

fn openai_messages_to_gemini(messages: &[Value]) -> (Option<String>, Vec<Value>) {
    let mut system = None;
    let mut contents = Vec::new();
    let mut id_to_name: HashMap<String, String> = HashMap::new();
    for m in messages {
        match m["role"].as_str() {
            Some("system") => {
                if let Some(s) = m["content"].as_str() {
                    system = Some(s.to_string());
                }
            }
            Some("user") => {
                if let Some(s) = m["content"].as_str() {
                    contents.push(json!({ "role": "user", "parts": [{ "text": s }] }));
                }
            }
            Some("assistant") => {
                let mut parts = Vec::new();
                if let Some(s) = m["content"].as_str().filter(|s| !s.is_empty()) {
                    parts.push(json!({ "text": s }));
                }
                if let Some(tcs) = m["tool_calls"].as_array() {
                    for tc in tcs {
                        let id = tc["id"].as_str().unwrap_or("").to_string();
                        let name = tc["function"]["name"].as_str().unwrap_or("").to_string();
                        let args: Value = tc["function"]["arguments"]
                            .as_str()
                            .and_then(|s| serde_json::from_str(s).ok())
                            .unwrap_or_else(|| json!({}));
                        id_to_name.insert(id, name.clone());
                        parts.push(json!({ "functionCall": { "name": name, "args": args } }));
                    }
                }
                if !parts.is_empty() {
                    contents.push(json!({ "role": "model", "parts": parts }));
                }
            }
            Some("tool") => {
                let call_id = m["tool_call_id"].as_str().unwrap_or("");
                let name = id_to_name.get(call_id).cloned().unwrap_or_else(|| "tool".into());
                contents.push(json!({
                    "role": "user",
                    "parts": [{
                        "functionResponse": {
                            "name": name,
                            "response": { "output": m["content"].as_str().unwrap_or("") }
                        }
                    }]
                }));
            }
            _ => {}
        }
    }
    (system, contents)
}

const MAX_KEPT_IMAGE_MESSAGES: usize = 2;
const LOCAL_OUTPUT_RESERVE_TOKENS: u64 = 1024;
const LOCAL_MIN_PROMPT_TOKENS: u64 = 2048;

fn is_synthetic_user_message(msg: &Value) -> bool {
    msg.get("_tm_synthetic").and_then(Value::as_bool) == Some(true) || is_image_user_message(msg)
}

fn strip_internal_keys(msg: &Value) -> Value {
    let Some(map) = msg.as_object() else {
        return msg.clone();
    };
    let mut clean = serde_json::Map::with_capacity(map.len());
    for (k, v) in map {
        if !k.starts_with("_tm_") {
            clean.insert(k.clone(), v.clone());
        }
    }
    Value::Object(clean)
}

fn tool_priority(tool: &Value) -> u8 {
    let name = tool
        .pointer("/function/name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.starts_with("computer_")
        || name.starts_with("browser_")
        || matches!(name.as_str(), "search_tool" | "use_tool")
    {
        0
    } else if name.starts_with("memory_")
        || name.starts_with("web_")
        || name.starts_with("doc_")
        || matches!(
            name.as_str(),
            "read_file" | "list_files" | "grep_files" | "write_file" | "edit_file" | "run_shell" | "run_code"
        )
    {
        1
    } else if name.starts_with("routine_")
        || name.starts_with("bot_")
        || name.starts_with("card_")
        || name.starts_with("ask_")
        || name.starts_with("page_")
    {
        2
    } else {
        3
    }
}

/// Select tools that fit within `max_tool_tokens` by priority (desktop/browser -> memory/web/files ->
/// routines/bots -> other MCP tools). Returns `(kept_tools, dropped_tool_names, kept_tokens)`.
pub(crate) fn select_tools_for_context(tools: &[Value], max_tool_tokens: u64) -> (Vec<Value>, Vec<String>, u64) {
    if tools.is_empty() {
        return (Vec::new(), Vec::new(), 0);
    }
    let total: u64 = tools.iter().map(estimate_value_tokens).sum();
    if total <= max_tool_tokens {
        return (tools.to_vec(), Vec::new(), total);
    }
    let mut indexed: Vec<(usize, u8, u64)> = tools
        .iter()
        .enumerate()
        .map(|(i, t)| (i, tool_priority(t), estimate_value_tokens(t)))
        .collect();
    indexed.sort_by_key(|&(i, prio, _)| (prio, i));

    let mut kept_flags = vec![false; tools.len()];
    let mut used = 0u64;
    for (i, _, cost) in indexed {
        if used + cost <= max_tool_tokens {
            kept_flags[i] = true;
            used += cost;
        }
    }
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for (i, t) in tools.iter().enumerate() {
        if kept_flags[i] {
            kept.push(t.clone());
        } else {
            let name = t
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            dropped.push(name);
        }
    }
    (kept, dropped, used)
}

fn is_ollama_profile(profile: &NativeProviderProfile) -> bool {
    profile.id == "ollama" || profile.base_url.contains(":11434")
}

fn ollama_root_url(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    trimmed.strip_suffix("/v1").unwrap_or(trimmed).to_string()
}

#[derive(Debug, Clone, Default)]
struct OllamaModelInfo {
    context_length: Option<u64>,
    param_count: Option<u64>,
    supports_vision: Option<bool>,
    supports_tools: Option<bool>,
}

fn total_system_ram_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb.saturating_mul(1024));
        }
    }
    None
}

/// Choose an Ollama `num_ctx` that fits bot prompts (16k-32k) without exceeding the model's
/// own limit or blowing out VRAM/RAM on modest machines (e.g. 8 GB GPU / 14 GB RAM).
pub(crate) fn choose_ollama_num_ctx(
    model_limit: Option<u64>,
    param_count: Option<u64>,
    total_ram_bytes: Option<u64>,
) -> u64 {
    let ram_gb = total_ram_bytes.map(|b| b / (1024 * 1024 * 1024));
    let mut target: u64 = match param_count {
        Some(p) if p <= 5_500_000_000 => 32_768,
        Some(p) if p <= 9_000_000_000 => {
            if ram_gb.is_some_and(|gb| gb < 12) { 16_384 } else { 24_576 }
        }
        _ => 16_384,
    };
    if ram_gb.is_some_and(|gb| gb < 10) {
        target = target.min(16_384);
    }
    match model_limit.filter(|&n| n > 0) {
        Some(limit) => target.min(limit),
        None => target,
    }
}

const OLLAMA_INFO_CACHE_TTL: Duration = Duration::from_secs(300);

type OllamaInfoCache = std::sync::Mutex<HashMap<(String, String), (std::time::Instant, OllamaModelInfo)>>;

fn ollama_model_info_cache() -> &'static OllamaInfoCache {
    static CACHE: std::sync::OnceLock<OllamaInfoCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn query_ollama_model_info(base_url: &str, model: &str) -> OllamaModelInfo {
    let root = ollama_root_url(base_url);
    let key = (root.clone(), model.to_string());
    if let Some((at, info)) = ollama_model_info_cache().lock().unwrap().get(&key)
        && at.elapsed() < OLLAMA_INFO_CACHE_TTL
    {
        return info.clone();
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(500))
        .timeout(Duration::from_secs(2))
        .build();
    let Ok(resp) = agent
        .post(&format!("{root}/api/show"))
        .set("Content-Type", "application/json")
        .send_json(json!({ "model": model }))
    else {
        return OllamaModelInfo::default();
    };
    let Ok(val) = resp.into_json::<Value>() else {
        return OllamaModelInfo::default();
    };
    let mut info = OllamaModelInfo::default();
    if let Some(caps) = val.get("capabilities").and_then(Value::as_array) {
        let cap_strs: Vec<&str> = caps.iter().filter_map(Value::as_str).collect();
        if !cap_strs.is_empty() {
            info.supports_vision = Some(cap_strs.iter().any(|c| c.eq_ignore_ascii_case("vision")));
            info.supports_tools = Some(cap_strs.iter().any(|c| c.eq_ignore_ascii_case("tools")));
        }
    }
    if let Some(mi) = val.get("model_info").and_then(Value::as_object) {
        info.context_length = mi
            .iter()
            .find(|(k, _)| k.ends_with(".context_length"))
            .and_then(|(_, v)| v.as_u64())
            .filter(|&n| n > 0);
        info.param_count = mi
            .get("general.parameter_count")
            .and_then(Value::as_u64)
            .filter(|&n| n > 0);
    }
    if info.context_length.is_some() || info.supports_tools.is_some() || info.supports_vision.is_some() {
        ollama_model_info_cache()
            .lock()
            .unwrap()
            .insert(key, (std::time::Instant::now(), info.clone()));
    }
    info
}

fn is_image_user_message(msg: &Value) -> bool {
    msg.get("role").and_then(Value::as_str) == Some("user")
        && msg
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(|p| p.get("type").and_then(Value::as_str) == Some("image_url")))
}

/// Attach screenshots returned by MCP tools to `messages`, keeping at most [`MAX_KEPT_IMAGE_MESSAGES`]
/// image messages for vision models and sending a short text note for non-vision models.
/// Returns `(in_memory_msg, disk_text_note)` — the disk note NEVER contains base64 image data.
pub(crate) fn attach_round_images(
    messages: &mut Vec<Value>,
    round_images: Vec<(String, String)>,
    supports_vision: bool,
) -> Option<(Value, Value)> {
    if round_images.is_empty() {
        return None;
    }
    if !supports_vision {
        let note = json!({
            "role": "user",
            "content": "[Screenshot captured, but this local model does not support vision. Rely on the text output from tools.]",
            "_tm_synthetic": true
        });
        messages.push(note.clone());
        return Some((note.clone(), note));
    }
    // Keep only the newest couple of image messages in the conversation.
    let existing_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, m)| is_image_user_message(m).then_some(i))
        .collect();
    let keep_existing = MAX_KEPT_IMAGE_MESSAGES.saturating_sub(1);
    if existing_indices.len() > keep_existing {
        let drop_count = existing_indices.len() - keep_existing;
        for idx in existing_indices.into_iter().take(drop_count) {
            messages[idx]["content"] = json!("[Earlier screenshot omitted to keep context fast]");
            messages[idx]["_tm_synthetic"] = json!(true);
        }
    }
    let mut parts = vec![json!({
        "type": "text",
        "text": "Captured desktop screenshot from the tool call above:"
    })];
    let kept: Vec<(String, String)> = if round_images.len() > MAX_KEPT_IMAGE_MESSAGES {
        round_images[round_images.len() - MAX_KEPT_IMAGE_MESSAGES..].to_vec()
    } else {
        round_images
    };
    let count = kept.len();
    for (mime, data) in kept {
        parts.push(json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{mime};base64,{data}") }
        }));
    }
    let msg = json!({
        "role": "user",
        "content": parts,
        "_tm_synthetic": true,
    });
    let disk_note = json!({
        "role": "user",
        "content": format!("[{count} desktop screenshot(s) captured in earlier turn; image omitted from saved transcript]"),
        "_tm_synthetic": true,
    });
    messages.push(msg.clone());
    Some((msg, disk_note))
}

fn estimate_value_tokens(val: &Value) -> u64 {
    match val {
        Value::String(s) => (s.len() as u64).div_ceil(3),
        Value::Array(arr) => arr
            .iter()
            .map(|item| {
                if item.get("type").and_then(Value::as_str) == Some("image_url") {
                    768
                } else {
                    estimate_value_tokens(item)
                }
            })
            .sum(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| {
                if k == "images" {
                    v.as_array().map(|a| a.len() as u64 * 768).unwrap_or(0)
                } else {
                    (k.len() as u64).div_ceil(3) + estimate_value_tokens(v)
                }
            })
            .sum(),
        _ => 2,
    }
}

fn estimate_message_tokens(msg: &Value) -> u64 {
    8 + estimate_value_tokens(msg)
}

fn estimate_messages_tokens(messages: &[Value]) -> u64 {
    messages.iter().map(estimate_message_tokens).sum()
}

/// Fit `messages` into `max_ctx_tokens` (minus `reserve_tokens` for tools + generation).
/// Trims old tool results first, then drops old turns, then shortens very long current-round tool
/// results if needed. NEVER drops the system/opening brief, the latest real user request (ignoring
/// synthetic screenshot/no-vision notes), or the current active tool-calling round.
/// Returns a plain error if the brief + latest request + current round still cannot fit.
///
/// Multiplicative path: runs every tool round x messages. Tracks token sum incrementally so
/// trimming and dropping are O(N) instead of O(N^2).
pub(crate) fn fit_messages_to_context(
    messages: &[Value],
    max_ctx_tokens: u64,
    reserve_tokens: u64,
    model_name: &str,
) -> Result<Vec<Value>> {
    let budget = max_ctx_tokens.saturating_sub(reserve_tokens);
    let mut out = messages.to_vec();
    let mut total_tokens = estimate_messages_tokens(&out);
    if total_tokens <= budget {
        return Ok(out);
    }

    let find_latest_real_user = |msgs: &[Value]| -> Option<usize> {
        msgs.iter()
            .rposition(|m| m.get("role").and_then(Value::as_str) == Some("user") && !is_synthetic_user_message(m))
            .or_else(|| msgs.iter().rposition(|m| m.get("role").and_then(Value::as_str) == Some("user")))
    };
    let find_current_round_start = |msgs: &[Value], latest_user: Option<usize>| -> usize {
        let after = latest_user.unwrap_or(0);
        msgs.iter()
            .enumerate()
            .rev()
            .find(|&(i, m)| {
                i > after
                    && m.get("role").and_then(Value::as_str) == Some("assistant")
                    && m.get("tool_calls").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
            })
            .map(|(i, _)| i)
            .unwrap_or(msgs.len())
    };

    // Pass 1: trim ONLY older tool results (before the current round).
    let latest_user = find_latest_real_user(&out);
    let current_round_start = find_current_round_start(&out, latest_user);
    for msg in out.iter_mut().take(current_round_start) {
        if total_tokens <= budget {
            return Ok(out);
        }
        if msg.get("role").and_then(Value::as_str) == Some("tool") {
            let current_len = msg["content"].as_str().map(str::len).unwrap_or(0);
            if current_len > 80 {
                let before = estimate_message_tokens(msg);
                msg["content"] = json!("[Earlier tool result trimmed to fit local context]");
                let after = estimate_message_tokens(msg);
                total_tokens = total_tokens.saturating_sub(before).saturating_add(after);
            }
        }
    }
    if total_tokens <= budget {
        return Ok(out);
    }

    // Pass 2: drop oldest unprotected turns BEFORE the current round (keeping opening brief,
    // system messages, latest real user request, and the entire current round).
    let mut cur_latest_user = find_latest_real_user(&out);
    let mut cur_round_start = find_current_round_start(&out, cur_latest_user);
    let mut i = 0;
    while i < cur_round_start && total_tokens > budget {
        let protected = i == 0
            || out[i].get("role").and_then(Value::as_str) == Some("system")
            || cur_latest_user == Some(i);
        if protected {
            i += 1;
            continue;
        }
        let role = out[i].get("role").and_then(Value::as_str).unwrap_or("");
        let removed_count = if role == "assistant" {
            let mut end = i + 1;
            while end < cur_round_start && out[end].get("role").and_then(Value::as_str) == Some("tool") {
                end += 1;
            }
            for m in &out[i..end] {
                total_tokens = total_tokens.saturating_sub(estimate_message_tokens(m));
            }
            out.drain(i..end);
            end - i
        } else {
            total_tokens = total_tokens.saturating_sub(estimate_message_tokens(&out[i]));
            out.remove(i);
            1
        };
        cur_round_start = cur_round_start.saturating_sub(removed_count);
        if let Some(lu) = cur_latest_user
            && lu > i
        {
            cur_latest_user = Some(lu.saturating_sub(removed_count));
        }
    }
    if total_tokens <= budget {
        return Ok(out);
    }

    // Pass 3: if still over budget, shorten (never blank or drop) very long tool results
    // in the current round so the model still sees what just happened.
    for msg in out.iter_mut().skip(cur_round_start) {
        if total_tokens <= budget {
            return Ok(out);
        }
        if msg.get("role").and_then(Value::as_str) == Some("tool")
            && let Some(text) = msg["content"].as_str()
            && text.len() > 600
        {
            let before = estimate_message_tokens(msg);
            let head: String = text.chars().take(500).collect();
            msg["content"] = json!(format!("{head}\n...[tool output shortened to fit local context]"));
            let after = estimate_message_tokens(msg);
            total_tokens = total_tokens.saturating_sub(before).saturating_add(after);
        }
    }

    if total_tokens > budget {
        bail!(
            "This prompt is too large for `{model_name}`'s local context (~{total_tokens} tokens + {reserve_tokens} reserved, limit {max_ctx_tokens}). Start a shorter conversation or switch to a larger model."
        );
    }
    Ok(out)
}

/// Convert internal OpenAI-format messages into Ollama's native `/api/chat` message list.
pub(crate) fn openai_messages_to_ollama(messages: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        let role = m["role"].as_str().unwrap_or("user");
        match role {
            "system" => {
                if let Some(s) = m["content"].as_str() {
                    out.push(json!({ "role": "system", "content": s }));
                }
            }
            "user" => {
                if let Some(s) = m["content"].as_str() {
                    out.push(json!({ "role": "user", "content": s }));
                } else if let Some(arr) = m["content"].as_array() {
                    let mut texts = Vec::new();
                    let mut images = Vec::new();
                    for part in arr {
                        match part["type"].as_str() {
                            Some("text") => {
                                if let Some(t) = part["text"].as_str() {
                                    texts.push(t.to_string());
                                }
                            }
                            Some("image_url") => {
                                if let Some(url) = part.pointer("/image_url/url").and_then(Value::as_str) {
                                    let b64 = url
                                        .split_once("base64,")
                                        .map(|(_, data)| data)
                                        .unwrap_or(url);
                                    if !b64.is_empty() {
                                        images.push(Value::String(b64.to_string()));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    let mut obj = json!({ "role": "user", "content": texts.join("\n") });
                    if !images.is_empty() {
                        obj["images"] = Value::Array(images);
                    }
                    out.push(obj);
                }
            }
            "assistant" => {
                let mut obj = json!({
                    "role": "assistant",
                    "content": m["content"].as_str().unwrap_or(""),
                });
                if let Some(tcs) = m["tool_calls"].as_array()
                    && !tcs.is_empty()
                {
                    let ollama_calls: Vec<Value> = tcs
                        .iter()
                        .map(|tc| {
                            let name = tc["function"]["name"].as_str().unwrap_or("");
                            let args_val: Value = match &tc["function"]["arguments"] {
                                Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                                other if other.is_object() => other.clone(),
                                _ => json!({}),
                            };
                            json!({
                                "function": {
                                    "name": name,
                                    "arguments": args_val,
                                }
                            })
                        })
                        .collect();
                    obj["tool_calls"] = Value::Array(ollama_calls);
                }
                out.push(obj);
            }
            "tool" => {
                out.push(json!({
                    "role": "tool",
                    "content": m["content"].as_str().unwrap_or(""),
                }));
            }
            _ => {}
        }
    }
    out
}

/// Apply one NDJSON chunk from Ollama's `/api/chat` stream into [`StreamTurn`].
fn apply_ollama_chat_chunk(
    chunk: &Value,
    turn: &mut StreamTurn,
    call_seq: &mut usize,
    events: &mpsc::Sender<HarnessEvent>,
) -> Result<bool> {
    if let Some(err) = chunk.get("error").and_then(Value::as_str)
        && !err.trim().is_empty()
    {
        bail!("Ollama error: {err}");
    }
    if turn.model.is_none()
        && let Some(m) = chunk.get("model").and_then(Value::as_str)
        && !m.trim().is_empty()
    {
        turn.model = Some(m.to_string());
    }
    if let Some(msg) = chunk.get("message") {
        if let Some(thinking) = msg.get("thinking").and_then(Value::as_str)
            && !thinking.is_empty()
        {
            let _ = events.blocking_send(HarnessEvent::Thought { text: thinking.to_string() });
        }
        if let Some(content) = msg.get("content").and_then(Value::as_str)
            && !content.is_empty()
        {
            turn.text.push_str(content);
            let _ = events.blocking_send(HarnessEvent::Text { text: content.to_string() });
        }
        if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                *call_seq += 1;
                let name = tc.pointer("/function/name").and_then(Value::as_str).unwrap_or("").to_string();
                if name.is_empty() {
                    continue;
                }
                let args = match tc.pointer("/function/arguments") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => "{}".to_string(),
                };
                let id = tc
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("ollama_call_{}", *call_seq));
                turn.tool_calls.push(PendingCall { id, name, arguments: args });
            }
        }
    }
    if chunk.get("done").and_then(Value::as_bool) == Some(true) {
        if let Some(p) = chunk.get("prompt_eval_count").and_then(Value::as_u64) {
            turn.usage.input = p;
        }
        if let Some(c) = chunk.get("prompt_eval_cached_count").and_then(Value::as_u64) {
            turn.usage.cache_read = c;
        }
        if let Some(e) = chunk.get("eval_count").and_then(Value::as_u64) {
            turn.usage.output = e;
        }
        return Ok(true);
    }
    Ok(false)
}

fn format_ureq_error(provider: &str, err: ureq::Error) -> anyhow::Error {
    match err {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            let brief: String = body.trim().chars().take(400).collect();
            if brief.is_empty() {
                anyhow::anyhow!("{provider} HTTP {code}")
            } else {
                anyhow::anyhow!("{provider} HTTP {code}: {brief}")
            }
        }
        other => anyhow::anyhow!("{provider} HTTP error: {other}"),
    }
}

/// Read an Ollama `/api/chat` NDJSON stream to completion. Fails on read error or if the
/// stream terminates without a `done: true` chunk (so partial/timed-out streams never succeed).
fn read_ollama_ndjson_stream<R: BufRead>(
    reader: R,
    provider_name: &str,
    events: &mpsc::Sender<HarnessEvent>,
    timing: Option<&crate::TurnTiming>,
) -> Result<StreamTurn> {
    let mut turn = StreamTurn::default();
    let mut call_seq = 0usize;
    let mut saw_done = false;
    for line_res in reader.lines() {
        let line = line_res.with_context(|| format!("{provider_name} stream read interrupted"))?;
        if let Some(t) = timing {
            t.note_first_byte();
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(chunk) = serde_json::from_str::<Value>(trimmed) else { continue };
        if apply_ollama_chat_chunk(&chunk, &mut turn, &mut call_seq, events)? {
            saw_done = true;
            break;
        }
    }
    if !saw_done {
        bail!("{provider_name} stream ended before finishing (missing done chunk)");
    }
    Ok(turn)
}

#[allow(clippy::too_many_arguments)]
fn stream_one_round_blocking(
    profile: &NativeProviderProfile,
    api_key: Option<&str>,
    model: &str,
    messages: &[Value],
    tools: &[Value],
    num_ctx: Option<u64>,
    events: &mpsc::Sender<HarnessEvent>,
    timing: Option<&crate::TurnTiming>,
) -> Result<StreamTurn> {
    if let Some(t) = timing {
        t.note_spawned();
    }
    if profile.kind == NativeProviderKind::OpenAiCompat && is_ollama_profile(profile) {
        // Use an idle read timeout (not a hard total-turn timeout) so a 32k prompt on a laptop GPU
        // can finish prefill + streaming without cutting off mid-answer.
        let ollama_agent = ollama_stream_agent();
        let root = ollama_root_url(&profile.base_url);
        let url = format!("{root}/api/chat");
        let ollama_msgs = openai_messages_to_ollama(messages);
        let mut body = json!({
            "model": model,
            "messages": ollama_msgs,
            "stream": true,
        });
        if let Some(ctx) = num_ctx {
            body["options"] = json!({ "num_ctx": ctx });
        }
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools.to_vec());
        }
        let mut req = ollama_agent.post(&url).set("Content-Type", "application/json");
        if let Some(key) = api_key {
            req = req.set("Authorization", &format!("Bearer {key}"));
        }
        for (k, v) in &profile.extra_headers {
            req = req.set(k, v);
        }
        let resp = req.send_json(&body).map_err(|e| format_ureq_error(&profile.name, e))?;
        return read_ollama_ndjson_stream(BufReader::new(resp.into_reader()), &profile.name, events, timing);
    }

    let agent = native_stream_agent();
    let clean_messages: Vec<Value> = messages.iter().map(strip_internal_keys).collect();

    match profile.kind {
        NativeProviderKind::OpenAiCompat => {
            let url = format!("{}/chat/completions", profile.base_url.trim_end_matches('/'));
            let mut body = json!({
                "model": model,
                "messages": clean_messages,
                "stream": true,
                "stream_options": { "include_usage": true },
                "max_tokens": DEFAULT_MAX_TOKENS,
            });
            if !tools.is_empty() {
                body["tools"] = Value::Array(tools.to_vec());
                body["tool_choice"] = json!("auto");
            }
            let mut req = agent.post(&url).set("Content-Type", "application/json");
            if let Some(key) = api_key {
                req = req.set("Authorization", &format!("Bearer {key}"));
            }
            for (k, v) in &profile.extra_headers {
                req = req.set(k, v);
            }
            let resp = req.send_json(&body).map_err(|e| format_ureq_error(&profile.name, e))?;
            let mut turn = StreamTurn::default();
            let mut pending: BTreeMap<usize, PendingCall> = BTreeMap::new();
            let reader = BufReader::new(resp.into_reader());
            for line in reader.lines().map_while(Result::ok) {
                if let Some(t) = timing {
                    t.note_first_byte();
                }
                let trimmed = line.trim();
                let Some(payload) = trimmed.strip_prefix("data:").map(str::trim) else {
                    continue;
                };
                if payload == "[DONE]" {
                    break;
                }
                let Ok(chunk) = serde_json::from_str::<Value>(payload) else { continue };
                if let Some(m) = chunk["model"].as_str() {
                    turn.model = Some(m.to_string());
                }
                if let Some(u) = chunk["usage"].as_object() {
                    let prompt = u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let cached = u
                        .get("prompt_tokens_details")
                        .and_then(|d| d.get("cached_tokens"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    turn.usage.input = prompt.saturating_sub(cached);
                    turn.usage.cache_read = cached;
                    turn.usage.output = u.get("completion_tokens").and_then(Value::as_u64).unwrap_or(0);
                    if let Some(c) = u.get("cost").and_then(Value::as_f64) {
                        turn.cost_usd = Some(c);
                    }
                }
                let delta = &chunk["choices"][0]["delta"];
                if let Some(r) = delta["reasoning"].as_str().or_else(|| delta["reasoning_content"].as_str())
                    && !r.is_empty()
                {
                    let _ = events.blocking_send(HarnessEvent::Thought { text: r.to_string() });
                }
                if let Some(c) = delta["content"].as_str()
                    && !c.is_empty()
                {
                    turn.text.push_str(c);
                    let _ = events.blocking_send(HarnessEvent::Text { text: c.to_string() });
                }
                if let Some(arr) = delta["tool_calls"].as_array() {
                    for tc in arr {
                        let idx = tc["index"].as_u64().unwrap_or(0) as usize;
                        let entry = pending.entry(idx).or_default();
                        if let Some(id) = tc["id"].as_str().filter(|s| !s.is_empty()) {
                            entry.id = id.to_string();
                        }
                        if let Some(name) = tc["function"]["name"].as_str().filter(|s| !s.is_empty()) {
                            entry.name.push_str(name);
                        }
                        if let Some(args) = tc["function"]["arguments"].as_str() {
                            entry.arguments.push_str(args);
                        }
                    }
                }
            }
            turn.tool_calls = pending.into_values().collect();
            Ok(turn)
        }
        NativeProviderKind::Anthropic => {
            let url = format!("{}/messages", profile.base_url.trim_end_matches('/'));
            let (system, msgs) = openai_messages_to_anthropic(messages);
            let mut body = json!({
                "model": model,
                "max_tokens": DEFAULT_MAX_TOKENS.min(8192),
                "messages": msgs,
                "stream": true,
            });
            if !system.is_empty() {
                body["system"] = json!(system);
            }
            if !tools.is_empty() {
                body["tools"] = Value::Array(openai_tools_to_anthropic(tools));
            }
            let mut req = agent
                .post(&url)
                .set("Content-Type", "application/json")
                .set("anthropic-version", "2023-06-01");
            if let Some(key) = api_key {
                req = req.set("x-api-key", key);
            }
            for (k, v) in &profile.extra_headers {
                req = req.set(k, v);
            }
            let resp = req.send_json(&body).map_err(|e| anyhow::anyhow!("Anthropic HTTP error: {e}"))?;
            let mut turn = StreamTurn::default();
            let mut pending: BTreeMap<usize, PendingCall> = BTreeMap::new();
            let mut current_event = String::new();
            let reader = BufReader::new(resp.into_reader());
            for line in reader.lines().map_while(Result::ok) {
                if let Some(t) = timing {
                    t.note_first_byte();
                }
                let trimmed = line.trim();
                if let Some(ev) = trimmed.strip_prefix("event:") {
                    current_event = ev.trim().to_string();
                } else if let Some(payload) = trimmed.strip_prefix("data:").map(str::trim)
                    && let Ok(val) = serde_json::from_str::<Value>(payload)
                {
                    apply_anthropic_sse_event(&current_event, &val, &mut turn, &mut pending, events);
                }
            }
            turn.tool_calls = pending.into_values().collect();
            Ok(turn)
        }
        NativeProviderKind::Gemini => {
            let url = format!(
                "{}/models/{}:streamGenerateContent?alt=sse",
                profile.base_url.trim_end_matches('/'),
                model
            );
            let (system, contents) = openai_messages_to_gemini(messages);
            let mut body = json!({ "contents": contents });
            if let Some(sys) = system {
                body["systemInstruction"] = json!({ "parts": [{ "text": sys }] });
            }
            if !tools.is_empty() {
                body["tools"] = openai_tools_to_gemini(tools);
            }
            let mut req = agent.post(&url).set("Content-Type", "application/json");
            if let Some(key) = api_key {
                req = req.set("x-goog-api-key", key);
            }
            for (k, v) in &profile.extra_headers {
                req = req.set(k, v);
            }
            let resp = req.send_json(&body).map_err(|e| anyhow::anyhow!("Gemini HTTP error: {e}"))?;
            let mut turn = StreamTurn::default();
            let mut call_seq = 0usize;
            let reader = BufReader::new(resp.into_reader());
            for line in reader.lines().map_while(Result::ok) {
                if let Some(t) = timing {
                    t.note_first_byte();
                }
                let trimmed = line.trim();
                let Some(payload) = trimmed.strip_prefix("data:").map(str::trim) else {
                    continue;
                };
                if let Ok(val) = serde_json::from_str::<Value>(payload) {
                    apply_gemini_sse_chunk(&val, &mut turn, &mut call_seq, events);
                }
            }
            Ok(turn)
        }
    }
}

/// Provider-agnostic native Rust agent harness (`tm-agent`).
#[derive(Debug, Clone)]
pub struct NativeAgent {
    pub id: &'static str,
    pub profile: NativeProviderProfile,
    pub api_key: Option<String>,
    pub sessions_dir: PathBuf,
}

impl NativeAgent {
    pub fn new(profile: NativeProviderProfile) -> Self {
        let id = intern_static(&profile.id);
        Self {
            id,
            profile,
            api_key: None,
            sessions_dir: native_sessions_dir(),
        }
    }

    pub fn with_api_key(mut self, key: Option<String>) -> Self {
        self.api_key = key;
        self
    }

    pub fn with_sessions_dir(mut self, dir: PathBuf) -> Self {
        self.sessions_dir = dir;
        self
    }

    fn resolve_key(&self) -> Result<Option<String>> {
        if let Some(k) = self.api_key.as_deref().filter(|s| !s.trim().is_empty()) {
            return Ok(Some(k.trim().to_string()));
        }
        if let Some(k) = load_provider_key(&self.profile) {
            return Ok(Some(k));
        }
        if self.profile.local {
            return Ok(None);
        }
        bail!(
            "{} needs an API key (set {} or save it in Settings -> Providers)",
            self.profile.name,
            if self.profile.api_key_env.is_empty() {
                "your provider key"
            } else {
                &self.profile.api_key_env
            }
        )
    }
}

pub struct NativeSession {
    session_id: String,
    sessions_dir: PathBuf,
    profile: NativeProviderProfile,
    api_key: Option<String>,
    model: String,
    cwd: PathBuf,
    read_only: bool,
    code_mode: bool,
    dictionary: Option<DictionaryAccess>,
    mcp_tool_names: Vec<String>,
    tools: Vec<Value>,
    gate: Arc<dyn PermissionGate>,
    messages: Vec<Value>,
    num_ctx: Option<u64>,
    supports_vision: Option<bool>,
    supports_tools: Option<bool>,
}

impl NativeSession {
    fn push_and_persist(&mut self, msg: Value) {
        append_session_message(&self.sessions_dir, &self.session_id, &msg);
        self.messages.push(msg);
    }

    async fn run_turn(
        &mut self,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> Result<RunSummary> {
        let fut = async {
            let mut total_usage = Usage::default();
            let mut total_cost: Option<f64> = None;
            let mut denied: u32 = 0;
            let mut requests: u32 = 0;

            let raw_tools = if self.supports_tools == Some(false) {
                Vec::new()
            } else {
                self.tools.clone()
            };
            let (active_tools, tools_tokens) = if let Some(ctx) = self.num_ctx {
                // Leave room for the prompt + output; drop lower-priority tools if schemas exceed budget.
                let min_msg_room = LOCAL_MIN_PROMPT_TOKENS.min(ctx / 2);
                let max_tool_budget = ctx.saturating_sub(LOCAL_OUTPUT_RESERVE_TOKENS + min_msg_room);
                let (kept, dropped, used) = select_tools_for_context(&raw_tools, max_tool_budget);
                if !dropped.is_empty() {
                    let _ = events
                        .send(HarnessEvent::Thought {
                            text: format!(
                                "Omitted {} lower-priority tool(s) ({}) to fit `{}`'s {ctx}-token local context.",
                                dropped.len(),
                                dropped.join(", "),
                                self.model
                            ),
                        })
                        .await;
                }
                (Arc::new(kept), used)
            } else {
                let used = estimate_value_tokens(&Value::Array(raw_tools.clone()));
                (Arc::new(raw_tools), used)
            };

            for _round in 0..MAX_ROUNDS {
                requests += 1;
                let profile = self.profile.clone();
                let key = self.api_key.clone();
                let model = self.model.clone();
                let num_ctx = self.num_ctx;
                let msgs = if let Some(ctx) = num_ctx {
                    // Reserve the true tool schema size + output reserve (never capped to hide overflow).
                    let reserve = tools_tokens.saturating_add(LOCAL_OUTPUT_RESERVE_TOKENS);
                    fit_messages_to_context(&self.messages, ctx, reserve, &model)?
                } else {
                    self.messages.clone()
                };
                // Multiplicative path: tool rounds x 48 JSON schemas. Share via Arc instead of deep-cloning every round.
                let tools = Arc::clone(&active_tools);
                let ev_tx = events.clone();
                let turn_timing = crate::current_turn_timing();

                let turn = tokio::task::spawn_blocking(move || {
                    stream_one_round_blocking(&profile, key.as_deref(), &model, &msgs, &tools, num_ctx, &ev_tx, turn_timing.as_deref())
                })
                .await
                .context("native agent HTTP thread panicked")??;

                total_usage.input += turn.usage.input;
                total_usage.output += turn.usage.output;
                total_usage.cache_read += turn.usage.cache_read;
                total_usage.cache_write += turn.usage.cache_write;
                if let Some(c) = turn.cost_usd {
                    total_cost = Some(total_cost.unwrap_or(0.0) + c);
                }

                if turn.tool_calls.is_empty() {
                    if !turn.text.is_empty() {
                        self.push_and_persist(json!({ "role": "assistant", "content": turn.text }));
                    }
                    return Ok(RunSummary {
                        ok: true,
                        usage: total_usage,
                        cost_usd: total_cost,
                        denied,
                        freed: Some(Freed::default()),
                        requests: Some(requests),
                    });
                }

                let assistant_calls: Vec<Value> = turn
                    .tool_calls
                    .iter()
                    .enumerate()
                    .map(|(i, tc)| {
                        let id = if tc.id.is_empty() { format!("call_{requests}_{i}") } else { tc.id.clone() };
                        json!({
                            "id": id,
                            "type": "function",
                            "function": { "name": tc.name, "arguments": tc.arguments }
                        })
                    })
                    .collect();
                self.push_and_persist(json!({
                    "role": "assistant",
                    "content": if turn.text.is_empty() { Value::Null } else { Value::String(turn.text) },
                    "tool_calls": assistant_calls,
                }));

                let mut round_images: Vec<(String, String)> = Vec::new();
                for (i, tc) in turn.tool_calls.into_iter().enumerate() {
                    let call_id = if tc.id.is_empty() { format!("call_{requests}_{i}") } else { tc.id };
                    let parsed_args: Value = serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                    let _ = events
                        .send(HarnessEvent::ToolCall {
                            id: call_id.clone(),
                            name: tc.name.clone(),
                            input: parsed_args.clone(),
                        })
                        .await;

                    let output = if self.mcp_tool_names.iter().any(|n| n == &tc.name) {
                        // Enforce PermissionGate on EVERY MCP tool call!
                        let kind = if crate::acp::is_browser_tool(&tc.name) {
                            ToolKind::Browser
                        } else {
                            ToolKind::Dictionary
                        };
                        let allowed = self
                            .gate
                            .decide_async(&PermissionRequest {
                                tool: tc.name.clone(),
                                kind,
                                paths: Vec::new(),
                                command: None,
                                url: parsed_args["url"].as_str().map(str::to_string),
                            })
                            .await
                            == Decision::Allow;
                        let _ = events
                            .send(HarnessEvent::PermissionDecided { tool: tc.name.clone(), allowed })
                            .await;
                        if !allowed {
                            denied += 1;
                            "permission denied".to_string()
                        } else if let Some(dict) = &self.dictionary {
                            match crate::openrouter::call_mcp_tool_reply_pub(dict, &tc.name, parsed_args).await {
                                Ok(reply) => {
                                    round_images.extend(reply.images);
                                    reply.text
                                }
                                Err(err) => format!("error: {err:#}"),
                            }
                        } else {
                            "error: MCP server not attached".to_string()
                        }
                    } else if let Some(out) = run_native_builtin_tool(
                        &tc.name,
                        &parsed_args,
                        &self.cwd,
                        self.read_only,
                        self.code_mode,
                        &self.gate,
                        &events,
                        &mut denied,
                    )
                    .await
                    {
                        out
                    } else {
                        format!("error: unknown tool `{}`", tc.name)
                    };

                    let clipped = clip_result(&output);
                    let _ = events
                        .send(HarnessEvent::ToolResult {
                            id: call_id.clone(),
                            text: clipped.clone(),
                            diff: None,
                        })
                        .await;
                    self.push_and_persist(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": clipped,
                    }));
                }
                if !round_images.is_empty() {
                    let can_see = self.supports_vision != Some(false);
                    if let Some((_img_msg, disk_note)) = attach_round_images(&mut self.messages, round_images, can_see) {
                        // Persist only the text note to disk, never base64 screenshots.
                        append_session_message(&self.sessions_dir, &self.session_id, &disk_note);
                    }
                }
            }
            bail!("{} exceeded {MAX_ROUNDS} tool-calling rounds", self.profile.name);
        };
        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| anyhow::anyhow!("{} timed out after {}s", self.profile.name, timeout.as_secs()))?
    }
}

#[async_trait]
impl Session for NativeSession {
    fn session_id(&self) -> Option<&str> {
        Some(&self.session_id)
    }

    async fn follow_up(
        &mut self,
        text: String,
        events: mpsc::Sender<HarnessEvent>,
        timeout: Duration,
    ) -> Result<RunSummary> {
        self.push_and_persist(json!({ "role": "user", "content": text }));
        self.run_turn(events, timeout).await
    }

    async fn close(self: Box<Self>) -> Freed {
        Freed::default()
    }
}

#[async_trait]
impl Harness for NativeAgent {
    fn id(&self) -> &'static str {
        self.id
    }

    async fn run(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> Result<RunSummary> {
        let (res, sess) = self.run_kept(task, gate, events).await;
        if let Some(s) = sess {
            let _ = s.close().await;
        }
        res
    }

    async fn run_kept(
        &self,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (Result<RunSummary>, Option<Box<dyn Session>>) {
        let api_key = match self.resolve_key() {
            Ok(k) => k,
            Err(e) => return (Err(e), None),
        };
        let model = task
            .model
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| self.profile.default_model.clone());
        let code_mode = task.code_mode && !task.read_only && task.dictionary.is_some();

        let mcp_fut = async {
            match &task.dictionary {
                Some(dict) => crate::openrouter::discover_mcp_tools_pub(dict).await,
                None => (Vec::new(), Vec::new()),
            }
        };
        let ollama_info_fut = async {
            if is_ollama_profile(&self.profile) {
                let base = self.profile.base_url.clone();
                let m = model.clone();
                let info = tokio::task::spawn_blocking(move || query_ollama_model_info(&base, &m))
                    .await
                    .unwrap_or_default();
                let ctx = choose_ollama_num_ctx(info.context_length, info.param_count, total_system_ram_bytes());
                (Some(ctx), info.supports_vision, info.supports_tools)
            } else {
                (None, None, None)
            }
        };
        let ((mcp_schemas, mcp_names), (num_ctx, supports_vision, supports_tools)) =
            tokio::join!(mcp_fut, ollama_info_fut);
        let mut tools = native_tool_schemas(task.read_only, code_mode);
        let mut seen_tools: std::collections::HashSet<String> = tools
            .iter()
            .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str).map(str::to_string))
            .collect();
        for schema in mcp_schemas {
            if let Some(name) = schema.pointer("/function/name").and_then(Value::as_str)
                && seen_tools.insert(name.to_string())
            {
                tools.push(schema);
            }
        }

        let now_nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let session_id = format!("nat-{}-{:x}", self.id, now_nanos & 0xffff_ffff_ffff);
        let _ = events
            .send(HarnessEvent::SessionStarted { session_id: session_id.clone() })
            .await;
        let _ = events
            .send(HarnessEvent::ModelSelected { requested: task.model.clone(), used: model.clone() })
            .await;

        let mut session = NativeSession {
            session_id,
            sessions_dir: self.sessions_dir.clone(),
            profile: self.profile.clone(),
            api_key,
            model,
            cwd: task.cwd.clone(),
            read_only: task.read_only,
            code_mode,
            dictionary: task.dictionary.clone(),
            mcp_tool_names: mcp_names,
            tools,
            gate,
            messages: Vec::new(),
            num_ctx,
            supports_vision,
            supports_tools,
        };
        let brief = task.framed_brief_for("run_code");
        session.push_and_persist(json!({ "role": "user", "content": brief }));
        let res = session.run_turn(events, task.timeout).await;
        match res {
            Ok(summary) if summary.ok => (Ok(summary), Some(Box::new(session))),
            other => (other, None),
        }
    }

    async fn resume_kept(
        &self,
        session_id: &str,
        prompt: String,
        task: WorkerTask,
        gate: Arc<dyn PermissionGate>,
        events: mpsc::Sender<HarnessEvent>,
    ) -> (Result<RunSummary>, Option<Box<dyn Session>>) {
        let api_key = match self.resolve_key() {
            Ok(k) => k,
            Err(e) => return (Err(e), None),
        };
        let prior = load_session_messages(&self.sessions_dir, session_id);
        let model = task
            .model
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| self.profile.default_model.clone());
        let code_mode = task.code_mode && !task.read_only && task.dictionary.is_some();
        let (mcp_schemas, mcp_names) = match &task.dictionary {
            Some(dict) => crate::openrouter::discover_mcp_tools_pub(dict).await,
            None => (Vec::new(), Vec::new()),
        };
        let mut tools = native_tool_schemas(task.read_only, code_mode);
        let mut seen_tools: std::collections::HashSet<String> = tools
            .iter()
            .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str).map(str::to_string))
            .collect();
        for schema in mcp_schemas {
            if let Some(name) = schema.pointer("/function/name").and_then(Value::as_str)
                && seen_tools.insert(name.to_string())
            {
                tools.push(schema);
            }
        }

        let _ = events
            .send(HarnessEvent::SessionStarted { session_id: session_id.to_string() })
            .await;

        let (num_ctx, supports_vision, supports_tools) = if is_ollama_profile(&self.profile) {
            let base = self.profile.base_url.clone();
            let m = model.clone();
            let info = tokio::task::spawn_blocking(move || query_ollama_model_info(&base, &m))
                .await
                .unwrap_or_default();
            let ctx = choose_ollama_num_ctx(info.context_length, info.param_count, total_system_ram_bytes());
            (Some(ctx), info.supports_vision, info.supports_tools)
        } else {
            (None, None, None)
        };

        let mut session = NativeSession {
            session_id: session_id.to_string(),
            sessions_dir: self.sessions_dir.clone(),
            profile: self.profile.clone(),
            api_key,
            model,
            cwd: task.cwd.clone(),
            read_only: task.read_only,
            code_mode,
            dictionary: task.dictionary.clone(),
            mcp_tool_names: mcp_names,
            tools,
            gate,
            messages: prior,
            num_ctx,
            supports_vision,
            supports_tools,
        };
        session.push_and_persist(json!({ "role": "user", "content": prompt }));
        let res = session.run_turn(events, task.timeout).await;
        match res {
            Ok(summary) if summary.ok => (Ok(summary), Some(Box::new(session))),
            other => (other, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_dev_catalog_parses_providers_costs_and_limits() {
        let sample = r#"{
            "anthropic": {
                "models": {
                    "claude-sonnet-4-5": {
                        "name": "Claude Sonnet 4.5",
                        "reasoning": true,
                        "tool_call": true,
                        "limit": { "context": 200000, "output": 64000 },
                        "cost": { "input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write": 3.75 }
                    }
                }
            },
            "ollama": {
                "models": {
                    "qwen2.5-coder": { "name": "Qwen 2.5 Coder", "limit": { "context": 32768 } }
                }
            }
        }"#;
        let entries = parse_models_dev_json(sample).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].provider, "anthropic");
        assert_eq!(entries[0].context_limit, Some(200_000));
        assert_eq!(entries[0].input_cost_per_m, Some(3.0));
        assert!(entries[0].reasoning);
    }

    #[test]
    fn anthropic_and_gemini_sse_parsers_extract_thoughts_text_tools_and_usage() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut turn = StreamTurn::default();
        let mut pending = BTreeMap::new();
        apply_anthropic_sse_event(
            "message_start",
            &json!({ "message": { "model": "claude-sonnet-4-5", "usage": { "input_tokens": 50, "cache_read_input_tokens": 10 } } }),
            &mut turn,
            &mut pending,
            &tx,
        );
        apply_anthropic_sse_event(
            "content_block_start",
            &json!({ "index": 0, "content_block": { "type": "tool_use", "id": "tu_1", "name": "read_file" } }),
            &mut turn,
            &mut pending,
            &tx,
        );
        apply_anthropic_sse_event(
            "content_block_delta",
            &json!({ "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"path\":\"a.rs\"}" } }),
            &mut turn,
            &mut pending,
            &tx,
        );
        apply_anthropic_sse_event(
            "content_block_delta",
            &json!({ "index": 1, "delta": { "type": "thinking_delta", "thinking": "checking" } }),
            &mut turn,
            &mut pending,
            &tx,
        );
        apply_anthropic_sse_event(
            "content_block_delta",
            &json!({ "index": 2, "delta": { "type": "text_delta", "text": "done" } }),
            &mut turn,
            &mut pending,
            &tx,
        );
        apply_anthropic_sse_event(
            "message_delta",
            &json!({ "usage": { "output_tokens": 20 } }),
            &mut turn,
            &mut pending,
            &tx,
        );
        assert_eq!(turn.usage.input, 50);
        assert_eq!(turn.usage.cache_read, 10);
        assert_eq!(turn.usage.output, 20);
        assert_eq!(turn.text, "done");
        assert_eq!(pending[&0].name, "read_file");
        assert_eq!(pending[&0].arguments, "{\"path\":\"a.rs\"}");

        let mut gturn = StreamTurn::default();
        let mut seq = 0;
        apply_gemini_sse_chunk(
            &json!({
                "candidates": [{ "content": { "parts": [
                    { "text": "thinking", "thought": true },
                    { "functionCall": { "name": "list_files", "args": {} } },
                    { "text": "answer" }
                ] } }],
                "usageMetadata": { "promptTokenCount": 100, "cachedContentTokenCount": 25, "candidatesTokenCount": 12 }
            }),
            &mut gturn,
            &mut seq,
            &tx,
        );
        assert_eq!(gturn.usage.input, 75);
        assert_eq!(gturn.usage.cache_read, 25);
        assert_eq!(gturn.usage.output, 12);
        assert_eq!(gturn.tool_calls.len(), 1);
        assert_eq!(gturn.tool_calls[0].name, "list_files");
        assert_eq!(gturn.text, "answer");
        drop(tx);
        let mut evs = Vec::new();
        while let Ok(e) = rx.try_recv() {
            evs.push(e);
        }
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Thought { text } if text == "checking")));
        assert!(evs.iter().any(|e| matches!(e, HarnessEvent::Text { text } if text == "answer")));
    }

    #[test]
    fn native_profiles_persist_and_reject_builtin_collisions() {
        let dir = std::env::temp_dir().join(format!("tm-nat-prof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("native-providers.json");

        assert!(upsert_profile_at(&path, NativeProviderProfile {
            id: "openrouter".into(),
            base_url: "https://example.com".into(),
            ..Default::default()
        }).is_err());

        let saved = upsert_profile_at(&path, NativeProviderProfile {
            id: "my-ollama".into(),
            name: "Local Ollama".into(),
            kind: NativeProviderKind::OpenAiCompat,
            base_url: "http://127.0.0.1:11434/v1/".into(),
            default_model: "qwen2.5-coder:32b".into(),
            local: true,
            ..Default::default()
        }).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(load_profiles_at(&path), saved);

        // Resumable JSONL session roundtrip.
        append_session_message(&dir, "nat-test-1", &json!({ "role": "user", "content": "hi" }));
        append_session_message(&dir, "nat-test-1", &json!({ "role": "assistant", "content": "hello" }));
        let msgs = load_session_messages(&dir, "nat-test-1");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1]["content"], "hello");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn native_builtin_tools_enforce_gate_and_run_shell() {
        let dir = std::env::temp_dir().join(format!("tm-nat-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = mpsc::channel(16);
        let mut denied = 0;

        // Read-only gate refuses run_shell and write_file.
        let ro_gate: Arc<dyn PermissionGate> = Arc::new(crate::WorktreeGate::new(&dir, vec![]).read_only());
        let w = run_native_builtin_tool(
            "write_file",
            &json!({ "path": "a.txt", "content": "x" }),
            &dir,
            false,
            false,
            &ro_gate,
            &tx,
            &mut denied,
        )
        .await
        .unwrap();
        assert_eq!(w, "permission denied");
        assert_eq!(denied, 1);

        // Shell-enabled gate allows write_file, edit_file, and run_shell.
        let rw_gate: Arc<dyn PermissionGate> = Arc::new(crate::WorktreeGate::new(&dir, vec![]).with_shell());
        let ok_w = run_native_builtin_tool(
            "write_file",
            &json!({ "path": "a.txt", "content": "hello world" }),
            &dir,
            false,
            false,
            &rw_gate,
            &tx,
            &mut denied,
        )
        .await
        .unwrap();
        assert!(ok_w.contains("wrote"));
        let ok_sh = run_native_builtin_tool(
            "run_shell",
            &json!({ "command": "cat a.txt" }),
            &dir,
            false,
            false,
            &rw_gate,
            &tx,
            &mut denied,
        )
        .await
        .unwrap();
        let parsed: Value = serde_json::from_str(&ok_sh).unwrap();
        assert_eq!(parsed["exit_code"], 0);
        assert_eq!(parsed["stdout"], "hello world");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ollama_num_ctx_respects_model_limit_and_memory() {
        let ram_14gb = Some(14 * 1024 * 1024 * 1024);
        assert_eq!(choose_ollama_num_ctx(Some(262_144), Some(4_200_000_000), ram_14gb), 32_768);
        assert_eq!(choose_ollama_num_ctx(Some(16_384), Some(4_200_000_000), ram_14gb), 16_384);
        assert_eq!(choose_ollama_num_ctx(Some(32_768), Some(7_600_000_000), ram_14gb), 24_576);
        assert_eq!(choose_ollama_num_ctx(Some(32_768), Some(7_600_000_000), Some(8 * 1024 * 1024 * 1024)), 16_384);
    }

    #[test]
    fn vision_images_pass_through_capped_and_non_vision_gets_text_note() {
        let mut msgs = vec![json!({ "role": "user", "content": "brief" })];
        attach_round_images(&mut msgs, vec![("image/jpeg".into(), "IMG1".into())], true);
        attach_round_images(&mut msgs, vec![("image/jpeg".into(), "IMG2".into())], true);
        attach_round_images(&mut msgs, vec![("image/jpeg".into(), "IMG3".into())], true);

        let image_msgs: Vec<&Value> = msgs.iter().filter(|m| is_image_user_message(m)).collect();
        assert_eq!(image_msgs.len(), 2, "must keep at most the newest 2 screenshot messages");
        assert_eq!(msgs[1]["content"], "[Earlier screenshot omitted to keep context fast]");

        // Ollama conversion turns data URI into raw base64 `images` array.
        let ollama = openai_messages_to_ollama(&msgs);
        let last = ollama.last().unwrap();
        assert_eq!(last["images"], json!(["IMG3"]));

        // Non-vision model receives a short text note instead of base64 image data.
        let mut no_vis = vec![json!({ "role": "user", "content": "brief" })];
        attach_round_images(&mut no_vis, vec![("image/png".into(), "SECRET_B64".into())], false);
        assert!(!is_image_user_message(no_vis.last().unwrap()));
        let text = no_vis.last().unwrap()["content"].as_str().unwrap();
        assert!(text.contains("does not support vision"));
        assert!(!text.contains("SECRET_B64"));
    }

    #[test]
    fn ollama_chat_chunk_parses_thinking_text_tool_calls_and_usage() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut turn = StreamTurn::default();
        let mut seq = 0;
        let done1 = apply_ollama_chat_chunk(
            &json!({
                "model": "qwen3.5:4b",
                "message": {
                    "role": "assistant",
                    "thinking": "checking files",
                    "content": "Let me look.",
                    "tool_calls": [{ "function": { "name": "read_file", "arguments": { "path": "README.md" } } }]
                },
                "done": false
            }),
            &mut turn,
            &mut seq,
            &tx,
        )
        .unwrap();
        assert!(!done1);
        let done2 = apply_ollama_chat_chunk(
            &json!({ "done": true, "prompt_eval_count": 5120, "eval_count": 42 }),
            &mut turn,
            &mut seq,
            &tx,
        )
        .unwrap();
        assert!(done2);
        assert_eq!(turn.text, "Let me look.");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "read_file");
        assert!(turn.tool_calls[0].arguments.contains("README.md"));
        assert_eq!(turn.usage.input, 5120);
        assert_eq!(turn.usage.output, 42);
        drop(tx);
        let mut saw_thought = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, HarnessEvent::Thought { text } if text == "checking files") {
                saw_thought = true;
            }
        }
        assert!(saw_thought);
    }

    #[test]
    fn context_trimming_trims_old_tool_results_then_turns_and_keeps_brief_and_latest() {
        let big_tool = "x".repeat(3000);
        let old_turn = "y".repeat(1200);
        let msgs = vec![
            json!({ "role": "user", "content": "SYSTEM BRIEF MUST STAY" }),
            json!({ "role": "user", "content": old_turn }),
            json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "t", "arguments": "{}" } }] }),
            json!({ "role": "tool", "tool_call_id": "c1", "content": big_tool }),
            json!({ "role": "user", "content": "LATEST QUESTION MUST STAY" }),
        ];

        // Budget tight enough to require trimming tool result, then dropping old turn, while keeping brief + latest.
        let fitted = fit_messages_to_context(&msgs, 300, 50, "qwen3.5:4b").unwrap();
        assert_eq!(fitted.first().unwrap()["content"], "SYSTEM BRIEF MUST STAY");
        assert_eq!(fitted.last().unwrap()["content"], "LATEST QUESTION MUST STAY");
        assert!(fitted.len() < msgs.len());

        // When only tool results need trimming, turns stay intact and tool content is replaced.
        let fitted_tools_only = fit_messages_to_context(&msgs, 700, 50, "qwen3.5:4b").unwrap();
        assert_eq!(fitted_tools_only.len(), msgs.len());
        assert_eq!(fitted_tools_only[3]["content"], "[Earlier tool result trimmed to fit local context]");

        // When even brief + latest cannot fit, return a plain error.
        let huge = vec![json!({ "role": "user", "content": "z".repeat(10_000) })];
        let err = fit_messages_to_context(&huge, 500, 100, "qwen3.5:4b").unwrap_err().to_string();
        assert!(err.contains("too large") && err.contains("qwen3.5:4b"));
    }

    #[test]
    fn tool_selection_drops_low_priority_tools_first_and_reports_true_size() {
        let big_desc = "d".repeat(600);
        let tools = vec![
            json!({ "type": "function", "function": { "name": "extra_mcp_tool", "description": big_desc, "parameters": {} } }),
            json!({ "type": "function", "function": { "name": "computer_screen", "description": big_desc, "parameters": {} } }),
            json!({ "type": "function", "function": { "name": "read_file", "description": big_desc, "parameters": {} } }),
        ];
        // Budget enough for ~2 tools (~220 tokens each), not all 3.
        let (kept, dropped, used) = select_tools_for_context(&tools, 500);
        let kept_names: Vec<&str> = kept
            .iter()
            .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str))
            .collect();
        assert!(kept_names.contains(&"computer_screen"));
        assert!(kept_names.contains(&"read_file"));
        assert_eq!(dropped, vec!["extra_mcp_tool".to_string()]);
        assert!(used > 0 && used <= 500);
    }

    #[test]
    fn synthetic_user_notes_never_steal_protection_from_real_request_or_drop_current_round() {
        let old_turn = "o".repeat(1200);
        let old_tool = "t".repeat(1800);
        let current_tool_head = "IMPORTANT_CURRENT_RESULT_HEAD_12345";
        let current_tool = format!("{current_tool_head}{}", "r".repeat(2400));
        let mut msgs = vec![
            json!({ "role": "user", "content": "SYSTEM BRIEF" }),
            json!({ "role": "user", "content": old_turn }),
            json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "old1", "type": "function", "function": { "name": "old_tool", "arguments": "{}" } }] }),
            json!({ "role": "tool", "tool_call_id": "old1", "content": old_tool }),
            json!({ "role": "user", "content": "REAL PERSON REQUEST MUST STAY" }),
            json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "cur1", "type": "function", "function": { "name": "computer_screen", "arguments": "{}" } }] }),
            json!({ "role": "tool", "tool_call_id": "cur1", "content": current_tool }),
        ];
        // Append synthetic no-vision note (role=user, _tm_synthetic=true).
        let (_in_mem, disk_note) =
            attach_round_images(&mut msgs, vec![("image/jpeg".into(), "BASE64DATA".into())], false).unwrap();
        assert!(!disk_note.to_string().contains("BASE64DATA"));

        let fitted = fit_messages_to_context(&msgs, 650, 50, "qwen3.5:4b").unwrap();
        // Real person request must still be present!
        assert!(
            fitted.iter().any(|m| m["content"] == "REAL PERSON REQUEST MUST STAY"),
            "real user request must never be dropped in favour of synthetic note"
        );
        // Current round assistant tool_call and its tool result must be preserved (shortened, not blanked or dropped)!
        assert!(
            fitted.iter().any(|m| m["role"] == "assistant" && m["tool_calls"][0]["id"] == "cur1"),
            "current round assistant call must stay"
        );
        let cur_tool_msg = fitted
            .iter()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == "cur1")
            .expect("current round tool result must stay");
        let cur_text = cur_tool_msg["content"].as_str().unwrap();
        assert!(cur_text.starts_with(current_tool_head), "current tool result must keep its head: {cur_text}");
    }

    #[test]
    fn disk_persistence_never_writes_base64_and_resume_strips_legacy_images() {
        let mut msgs = vec![json!({ "role": "user", "content": "brief" })];
        let (_in_mem, disk_note) =
            attach_round_images(&mut msgs, vec![("image/jpeg".into(), "HUGE_BASE64_PAYLOAD".into())], true).unwrap();
        assert!(!disk_note.to_string().contains("HUGE_BASE64_PAYLOAD"));

        let dir = std::env::temp_dir().join(format!("tm-nat-img-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "legacy-img-sess";
        append_session_message(
            &dir,
            sid,
            &json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "screenshot" },
                    { "type": "image_url", "image_url": { "url": "data:image/jpeg;base64,OLD_B64" } }
                ]
            }),
        );
        let loaded = load_session_messages(&dir, sid);
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].to_string().contains("OLD_B64"));
        assert!(is_synthetic_user_message(&loaded[0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ollama_stream_requires_done_chunk_and_fails_on_read_error() {
        let (tx, _rx) = mpsc::channel(16);
        // Truncated stream (partial text, no done:true) must fail.
        let truncated = "{\"model\":\"qwen3.5:4b\",\"message\":{\"role\":\"assistant\",\"content\":\"partial\"},\"done\":false}\n";
        let err = read_ollama_ndjson_stream(std::io::Cursor::new(truncated), "Ollama", &tx, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("done"), "missing done chunk must error: {err}");

        // Mid-stream read error must fail, never return partial text as Ok.
        struct FailAfterFirst {
            sent: bool,
        }
        impl std::io::Read for FailAfterFirst {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if !self.sent {
                    self.sent = true;
                    let line = b"{\"message\":{\"content\":\"hi\"},\"done\":false}\n";
                    buf[..line.len()].copy_from_slice(line);
                    return Ok(line.len());
                }
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "idle read timeout"))
            }
        }
        let err2 = read_ollama_ndjson_stream(BufReader::new(FailAfterFirst { sent: false }), "Ollama", &tx, None)
            .unwrap_err()
            .to_string();
        assert!(err2.contains("interrupted"), "read error must propagate: {err2}");

        // Complete stream with done:true succeeds.
        let ok_stream = "{\"message\":{\"content\":\"hello\"},\"done\":false}\n{\"done\":true,\"prompt_eval_count\":10,\"eval_count\":2}\n";
        let turn = read_ollama_ndjson_stream(std::io::Cursor::new(ok_stream), "Ollama", &tx, None).unwrap();
        assert_eq!(turn.text, "hello");
        assert_eq!(turn.usage.input, 10);
        assert_eq!(turn.usage.output, 2);
    }

    #[test]
    fn ollama_model_info_cache_avoids_repeat_probes() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let mut s = stream;
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = r#"{"capabilities":["completion","tools"],"model_info":{"qwen.context_length":32768}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let base = format!("http://{addr}/v1");
        let first = query_ollama_model_info(&base, "cache-test-model");
        let second = query_ollama_model_info(&base, "cache-test-model");
        assert_eq!(first.context_length, Some(32768));
        assert_eq!(second.context_length, Some(32768));
        assert_eq!(first.supports_tools, Some(true));
        assert_eq!(hits.load(Ordering::SeqCst), 1, "second probe should hit cache");
    }

    #[test]
    fn fit_messages_to_context_trims_incrementally_in_linear_time() {
        let mut msgs = vec![json!({ "role": "system", "content": "opening brief" })];
        for i in 0..120 {
            msgs.push(json!({
                "role": "assistant",
                "content": Value::Null,
                "tool_calls": [{ "id": format!("c{i}"), "type": "function", "function": { "name": "t", "arguments": "{}" } }]
            }));
            msgs.push(json!({
                "role": "tool",
                "tool_call_id": format!("c{i}"),
                "content": "x".repeat(600)
            }));
        }
        msgs.push(json!({ "role": "user", "content": "latest user request" }));
        let fitted = fit_messages_to_context(&msgs, 2000, 500, "test-model").unwrap();
        assert!(estimate_messages_tokens(&fitted) <= 1500);
        assert_eq!(fitted.first().unwrap()["content"], "opening brief");
        assert_eq!(fitted.last().unwrap()["content"], "latest user request");
    }
}
