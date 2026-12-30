//! Persistent Bot Roster & Custom Personal Assistant definitions (`~/.taskmaster/bots.json`).
//!
//! Taskmaster (`taskmaster-pa`) is the built-in assistant. Chats and routines refer
//! to bots by stable ID. Display names can change independently of those links.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::secret::random_hex;
use crate::settings::home_dir;
use crate::time::rfc3339_now;

pub const DEFAULT_BOT_ID: &str = "taskmaster-pa";
pub const MAX_BOTS: usize = 200;
const MAX_NAME_LEN: usize = 60;

pub const ALL_CAPABILITIES: &[&str] = &[
    "computer",
    "browser",
    "meet",
    "docs",
    "memory",
    "routines",
    "web",
    "code",
    "team",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BotColors {
    pub primary: String,
    pub secondary: String,
    pub accent: String,
    pub eyes: String,
    pub bg: String,
    pub finish: String,
}

impl Default for BotColors {
    fn default() -> Self {
        Self::new("#F48FB1", "#FCE4EC", "#FDE047", "#FFF59D", "#121118", "clay")
    }
}

impl BotColors {
    pub fn new(
        primary: &str,
        secondary: &str,
        accent: &str,
        eyes: &str,
        bg: &str,
        finish: &str,
    ) -> Self {
        Self {
            primary: primary.into(),
            secondary: secondary.into(),
            accent: accent.into(),
            eyes: eyes.into(),
            bg: bg.into(),
            finish: finish.into(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.primary.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ColorThemePreset {
    pub id: String,
    pub label: String,
    pub colors: BotColors,
}

pub fn color_presets() -> Vec<ColorThemePreset> {
    vec![
        ColorThemePreset {
            id: "white".into(),
            label: "Pure White".into(),
            colors: BotColors::new("#F4F4F6", "#18181E", "#FFFFFF", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "bronze".into(),
            label: "Warm Bronze".into(),
            colors: BotColors::new("#9A6338", "#2B1A0D", "#C48A5A", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "crimson".into(),
            label: "Crimson".into(),
            colors: BotColors::new("#EF2E48", "#3B0E16", "#FDA4AF", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "tangerine".into(),
            label: "Tangerine".into(),
            colors: BotColors::new("#F25C19", "#3B1808", "#FB923C", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "amber".into(),
            label: "Amber".into(),
            colors: BotColors::new("#F59B0B", "#3A2404", "#FCD34D", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "gold".into(),
            label: "Sun Gold".into(),
            colors: BotColors::new("#F7CE00", "#3D3204", "#FEF08A", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "emerald".into(),
            label: "Emerald".into(),
            colors: BotColors::new("#1CC86E", "#0D3520", "#6EE7B7", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "teal".into(),
            label: "Lagoon Teal".into(),
            colors: BotColors::new("#12B59A", "#0B332C", "#5EEAD4", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "blue".into(),
            label: "Electric Blue".into(),
            colors: BotColors::new("#1A84FF", "#0F2744", "#60A5FA", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "violet".into(),
            label: "Vivid Violet".into(),
            colors: BotColors::new("#9364FF", "#241744", "#C4B5FD", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "pink".into(),
            label: "Neon Pink".into(),
            colors: BotColors::new("#FF2E88", "#3D0C24", "#F9A8D4", "#111116", "transparent", "glossy"),
        },
        ColorThemePreset {
            id: "slate".into(),
            label: "Titanium".into(),
            colors: BotColors::new("#7E808A", "#1E1E24", "#CBD5E1", "#111116", "transparent", "metallic"),
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AvatarPreset {
    pub id: String,
    pub model_3d: String,
    pub label: String,
    pub path: String,
    pub style: String,
    pub default_colors: BotColors,
}

pub fn avatar_presets() -> Vec<AvatarPreset> {
    vec![
        AvatarPreset {
            id: "chad-pa".into(),
            model_3d: "chad".into(),
            label: "Taskmaster".into(),
            path: "/icon.png".into(),
            style: "3D sculpted relief".into(),
            default_colors: BotColors::new("#F2F2F6", "#18181E", "#FFFFFF", "#FFFFFF", "transparent", "marble"),
        },
        AvatarPreset {
            id: "meet-bot".into(),
            model_3d: "milo".into(),
            label: "Hexagon".into(),
            path: "/bots/meet-bot.png".into(),
            style: "Rounded hexagon".into(),
            default_colors: BotColors::new("#F4F4F6", "#18181E", "#FFFFFF", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "spark-bot".into(),
            model_3d: "lumi".into(),
            label: "Pebble".into(),
            path: "/bots/spark-bot.png".into(),
            style: "Smooth sphere".into(),
            default_colors: BotColors::new("#1A84FF", "#0F2744", "#60A5FA", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "studio-bot".into(),
            model_3d: "pip".into(),
            label: "Cushion".into(),
            path: "/bots/studio-bot.png".into(),
            style: "Tilted squircle".into(),
            default_colors: BotColors::new("#F25C19", "#3B1808", "#FB923C", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "scout-bot".into(),
            model_3d: "nova".into(),
            label: "Star".into(),
            path: "/bots/scout-bot.png".into(),
            style: "4-point star".into(),
            default_colors: BotColors::new("#9364FF", "#241744", "#C4B5FD", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "routine-bot".into(),
            model_3d: "bolt".into(),
            label: "Drop".into(),
            path: "/bots/routine-bot.png".into(),
            style: "Sculpted droplet".into(),
            default_colors: BotColors::new("#F7CE00", "#3D3204", "#FEF08A", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "coder-bot".into(),
            model_3d: "hex".into(),
            label: "Clover".into(),
            path: "/bots/coder-bot.png".into(),
            style: "4-lobe clover".into(),
            default_colors: BotColors::new("#1CC86E", "#0D3520", "#6EE7B7", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "ops-bot".into(),
            model_3d: "rex".into(),
            label: "Delta".into(),
            path: "/bots/ops-bot.png".into(),
            style: "Rounded triangle".into(),
            default_colors: BotColors::new("#EF2E48", "#3B0E16", "#FDA4AF", "#111116", "transparent", "glossy"),
        },
        AvatarPreset {
            id: "dots-orb".into(),
            model_3d: "orb".into(),
            label: "Cloud".into(),
            path: "/bots/spark-bot.png".into(),
            style: "Soft cloud".into(),
            default_colors: BotColors::new("#12B59A", "#0B332C", "#5EEAD4", "#111116", "transparent", "glossy"),
        },
    ]
}

fn default_model_3d() -> String {
    "lumi".into()
}

pub fn normalize_model_3d(raw: Option<&str>, avatar_hint: &str) -> String {
    if let Some(m) = raw.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
        return match m.as_str() {
            "chad" | "milo" | "pip" | "bolt" | "nova" | "hex" | "rex" | "lumi" | "orb" | "ink" | "cap" | "fin" | "dune" => m,
            "dots" | "voice" => "orb".into(),
            _ => "lumi".into(),
        };
    }
    let low = avatar_hint.to_ascii_lowercase();
    if low.contains("icon.png") || low.contains("chad") {
        "chad".into()
    } else if low.contains("meet") {
        "milo".into()
    } else if low.contains("studio") {
        "pip".into()
    } else if low.contains("routine") {
        "bolt".into()
    } else if low.contains("scout") {
        "nova".into()
    } else if low.contains("coder") {
        "hex".into()
    } else if low.contains("ops") {
        "rex".into()
    } else if low.contains("orb") || low.contains("dots") {
        "orb".into()
    } else {
        "lumi".into()
    }
}

fn sanitize_hex(raw: Option<&str>, fallback: &str) -> anyhow::Result<String> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(fallback.to_string());
    };
    let clean = s.strip_prefix('#').unwrap_or(s);
    if clean.len() == 6 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(format!("#{}", clean.to_ascii_uppercase()));
    }
    if clean.len() == 3 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
        let expanded: String = clean.chars().flat_map(|c| [c, c]).collect();
        return Ok(format!("#{}", expanded.to_ascii_uppercase()));
    }
    anyhow::bail!("invalid hex color `{s}` (expected #RRGGBB)")
}

fn sanitize_bg(raw: Option<&str>, fallback: &str) -> anyhow::Result<String> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(fallback.to_string());
    };
    if s.eq_ignore_ascii_case("transparent") {
        return Ok("transparent".into());
    }
    sanitize_hex(Some(s), fallback)
}

fn sanitize_finish(raw: Option<&str>, fallback: &str) -> String {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("clay") => "clay".into(),
        Some("glossy") => "glossy".into(),
        Some("metallic") => "metallic".into(),
        Some("marble") => "marble".into(),
        _ => fallback.to_string(),
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct BotColorsPatch {
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub accent: Option<String>,
    pub eyes: Option<String>,
    pub bg: Option<String>,
    pub finish: Option<String>,
}

impl BotColors {
    pub fn apply_patch(&self, patch: &BotColorsPatch) -> anyhow::Result<Self> {
        Ok(Self {
            primary: sanitize_hex(patch.primary.as_deref(), &self.primary)?,
            secondary: sanitize_hex(patch.secondary.as_deref(), &self.secondary)?,
            accent: sanitize_hex(patch.accent.as_deref(), &self.accent)?,
            eyes: sanitize_hex(patch.eyes.as_deref(), &self.eyes)?,
            bg: sanitize_bg(patch.bg.as_deref(), &self.bg)?,
            finish: sanitize_finish(patch.finish.as_deref(), &self.finish),
        })
    }
}

fn default_onboarding_state() -> String {
    "done".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotOnboarding {
    /// `"pending" | "active" | "done" | "skipped"`
    #[serde(default = "default_onboarding_state")]
    pub state: String,
    #[serde(default)]
    pub step: u32,
    #[serde(default)]
    pub answers: Vec<String>,
    #[serde(default)]
    pub asked_at: u64,
}

impl Default for BotOnboarding {
    fn default() -> Self {
        Self {
            state: "done".into(),
            step: 0,
            answers: Vec::new(),
            asked_at: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub description: String,
    pub avatar: String,
    #[serde(default = "default_model_3d")]
    pub model_3d: String,
    #[serde(default)]
    pub colors: BotColors,
    /// "chad-pa" | "custom"
    pub category: String,
    pub builtin: bool,
    pub pinned: bool,
    /// Preferred provider CLI id ("" = follow active Computer/picker setting)
    #[serde(default)]
    pub harness: String,
    /// Preferred model id ("" = provider default)
    #[serde(default)]
    pub model: String,
    /// Optional backup engine id to try if the primary engine fails ("" = default failover policy)
    #[serde(default)]
    pub backup_harness: String,
    /// Preferred desktop execution mode: "" (inherit) | "virtual" | "host"
    #[serde(default)]
    pub desktop_mode: String,
    #[serde(default)]
    pub greeting: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub starters: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub custom_mcps: Vec<String>,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub auto_speak: bool,
    /// AFK Mode: finish without asking, except for money and secrets.
    #[serde(default)]
    pub afk: bool,
    #[serde(default)]
    pub onboarding: BotOnboarding,
    pub created_at: String,
    pub updated_at: String,
}

impl Bot {
    pub fn has_capability(&self, cap: &str) -> bool {
        let needle = cap.trim().to_ascii_lowercase();
        self.capabilities.iter().any(|c| c == &needle)
    }

    pub fn is_t3_assistant(&self) -> bool {
        self.has_capability("code") && [&self.name, &self.description, &self.tagline].iter().any(|text| {
            text.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word.eq_ignore_ascii_case("t3") || word.eq_ignore_ascii_case("t3code"))
        })
    }

    pub fn prompt_persona_block(&self) -> String {
        let caps = if self.capabilities.is_empty() {
            "none".to_string()
        } else {
            self.capabilities.join(", ")
        };
        let mut block = format!(
            "\n\nBOT IDENTITY: {} — {} | Capabilities: [{}]",
            self.name, self.tagline, caps
        );
        if !self.instructions.trim().is_empty() {
            block.push_str(&format!("\nInstructions:\n{}", self.instructions.trim()));
        }
        block
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct BotUpsert {
    pub id: Option<String>,
    pub name: Option<String>,
    pub tagline: Option<String>,
    pub description: Option<String>,
    pub avatar: Option<String>,
    pub model_3d: Option<String>,
    pub colors: Option<BotColorsPatch>,
    pub category: Option<String>,
    pub pinned: Option<bool>,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub backup_harness: Option<String>,
    pub desktop_mode: Option<String>,
    pub greeting: Option<String>,
    pub instructions: Option<String>,
    pub capabilities: Option<Vec<String>>,
    pub starters: Option<Vec<String>>,
    pub skills: Option<Vec<String>>,
    pub custom_mcps: Option<Vec<String>>,
    pub expected_custom_mcps: Option<Vec<String>>,
    pub voice: Option<String>,
    pub auto_speak: Option<bool>,
    pub onboarding: Option<BotOnboarding>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct BotsDiskFile {
    #[serde(default)]
    bots: Vec<Bot>,
}

fn sanitize_avatar(raw: Option<&str>, fallback: &str) -> anyhow::Result<String> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Ok(fallback.to_string());
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        return Ok(trimmed.chars().take(240).collect());
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Ok(trimmed.chars().take(500).collect());
    }
    if trimmed.starts_with("data:image/") && trimmed.len() <= 256 * 1024 {
        return Ok(trimmed.to_string());
    }
    anyhow::bail!("avatar must be a local preset path (/bots/... or /icon.png), http(s) URL, or small image data URI")
}

fn normalize_desktop_mode(raw: Option<&str>, fallback: &str) -> String {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("virtual") => "virtual".into(),
        Some("host") => "host".into(),
        Some("inherit") | Some("") => String::new(),
        Some(_) => fallback.to_string(),
        None => fallback.to_string(),
    }
}

pub fn normalize_capabilities(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let low = item.trim().to_ascii_lowercase();
        let canonical = match low.as_str() {
            "computer" | "desktop" | "os" => Some("computer"),
            "browser" | "cdp" | "chrome" => Some("browser"),
            "meet" | "meetings" | "voice" => Some("meet"),
            "docs" | "studio" | "pptx" | "slides" => Some("docs"),
            "memory" | "mem" => Some("memory"),
            "routines" | "schedule" | "scheduler" | "cron" => Some("routines"),
            "web" | "search" | "research" => Some("web"),
            "code" | "repo" | "git" => Some("code"),
            "team" | "agents" | "subagents" => Some("team"),
            _ => None,
        };
        if let Some(c) = canonical
            && !out.iter().any(|existing| existing == c)
        {
            out.push(c.to_string());
        }
    }
    out
}

fn clean_starters(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(6)
        .map(|s| s.chars().take(240).collect())
        .collect()
}

fn clean_tag_list(items: &[String], max_items: usize) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: String = trimmed.chars().take(64).collect();
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&val)) {
            out.push(val);
        }
        if out.len() >= max_items {
            break;
        }
    }
    out
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 28 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

fn name_key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn checked_name(bots: &[Bot], name: &str, editing: Option<usize>) -> anyhow::Result<String> {
    let name: String = name.trim().chars().take(MAX_NAME_LEN).collect();
    let name = name.trim_end();
    anyhow::ensure!(!name.is_empty(), "Enter a bot name.");
    let key = name_key(name);
    if bots.iter().enumerate().any(|(i, b)| Some(i) != editing && name_key(&b.name) == key) {
        anyhow::bail!("A bot named “{name}” already exists. Choose a different name.");
    }
    Ok(name.to_string())
}

// Reserve existing names before assigning suffixes so a duplicate cannot take
// another bot's explicit name. Each base remembers its next suffix during import.
fn reserve_name(names: &mut HashMap<String, usize>, base: &str) -> String {
    let key = name_key(base);
    loop {
        let n = names.entry(key.clone()).or_default();
        *n += 1;
        if *n == 1 {
            return base.to_owned();
        }
        let suffix = format!(" ({n})");
        let stem: String = base.chars().take(MAX_NAME_LEN - suffix.len()).collect();
        let candidate = format!("{}{suffix}", stem.trim_end());
        if let std::collections::hash_map::Entry::Vacant(slot) = names.entry(name_key(&candidate)) {
            slot.insert(1);
            return candidate;
        }
    }
}

fn taken_names(bots: &[Bot]) -> HashMap<String, usize> {
    bots.iter().map(|b| (name_key(&b.name), 1)).collect()
}

/// Deduplication window for identical conversational bot requests (10 minutes).
const CONVERSE_DEDUP_WINDOW_SECS: u64 = 10 * 60;

fn normalize_request_key(text: &str) -> String {
    text.to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_job_key(text: &str) -> String {
    const FILLER: &[&str] = &[
        "please", "can", "you", "make", "create", "build", "set", "up", "me", "a", "an", "new",
        "bot", "assistant", "agent", "that", "which", "who", "to", "for", "my", "the",
    ];
    let normalized = normalize_request_key(text);
    let mut words: Vec<&str> = normalized.split_whitespace().collect();
    // Strip leading conversational request scaffolding ("make me a bot to ...").
    let first_job = words
        .iter()
        .position(|w| !FILLER.contains(w))
        .unwrap_or(words.len());
    words.drain(..first_job);
    // Drop trailing "bot"/"assistant" suffix ("create a research analyst bot").
    while words.last().is_some_and(|w| matches!(*w, "bot" | "assistant" | "agent")) {
        words.pop();
    }
    words.join(" ")
}

fn strip_numeric_suffix(name: &str) -> &str {
    let trimmed = name.trim();
    if let Some(open) = trimmed.rfind(" (")
        && let Some(inner) = trimmed[open + 2..].strip_suffix(')')
        && !inner.is_empty()
        && inner.bytes().all(|b| b.is_ascii_digit())
    {
        return trimmed[..open].trim_end();
    }
    trimmed
}

/// The role a person already named, such as "Essay editor" in "Essay editor for my book".
fn stated_role(prompt: &str) -> Option<String> {
    const LEAD: &[&str] = &["create", "make", "build", "add", "i", "want", "need", "me", "us", "a", "an", "my", "new", "please", "be"];
    const STOP: &[&str] = &["for", "to", "who", "that", "which", "of", "with", "in", "on", "and", "from"];
    const NOT_ROLES: &[&str] = &[
        "remember", "monitor", "answer", "deliver", "discover", "order", "gather", "consider", "newsletter", "letter", "paper", "number",
        "weather", "twitter", "browser", "computer", "folder", "offer", "customer", "whether", "or", "error", "other", "after", "over",
        "important", "restaurant", "list", "exist", "plant", "want",
    ];
    let first = prompt.trim().split(['.', ',', ';', ':', '!', '?', '\n']).next()?;
    let words: Vec<&str> = first
        .split_whitespace()
        .skip_while(|w| LEAD.contains(&w.to_ascii_lowercase().as_str()))
        .take_while(|w| !STOP.contains(&w.to_ascii_lowercase().as_str()))
        .collect();
    let last = words.last()?.to_ascii_lowercase();
    let is_role = ["er", "or", "ist", "yst", "ant"].iter().any(|end| last.ends_with(end)) && !NOT_ROLES.contains(&last.as_str());
    // A sentence such as "Tell me the weather tomorrow for" is not a name.
    let plain = words.iter().all(|w| w.chars().all(|c| c.is_alphabetic() || c == '-'));
    if !(2..=3).contains(&words.len()) || !is_role || !plain {
        return None;
    }
    let name = words.join(" ");
    let mut chars = name.chars();
    Some(chars.next()?.to_uppercase().chain(chars).take(32).collect())
}

/// Derive a short, sensible role noun for a bot created from a sentence (never a verb or fragment).
pub fn derive_conversation_role_name(prompt: &str) -> &'static str {
    let low = prompt.trim().to_ascii_lowercase();
    let cleaned: String = low
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let has_word = |targets: &[&str]| words.iter().any(|w| targets.contains(w));

    if has_word(&["twitter", "tweet", "tweets"])
        || low.contains("x account")
        || low.contains("x feed")
        || low.contains(" x ")
        || low.ends_with(" x")
    {
        return "Scout";
    }
    if has_word(&["mail", "gmail", "email", "emails", "inbox", "outlook", "newsletter", "newsletters"]) {
        return "Mail";
    }
    if has_word(&["meeting", "meetings", "calendar", "standup", "jitsi", "zoom", "appointment", "appointments"])
        || low.contains("call notes")
    {
        return "Meetings";
    }
    if has_word(&["research", "analyst", "news", "monitor", "watch", "trends", "competitor", "competitors", "market"]) {
        return "Researcher";
    }
    if has_word(&["t3", "t3code", "code", "coding", "repo", "repos", "github", "git", "pr", "prs", "bug", "bugs", "deploy", "devops", "ci"])
        || low.contains("pull request")
    {
        return "Coder";
    }
    if has_word(&["finance", "budget", "expense", "expenses", "spending", "invoice", "invoices", "billing", "stock", "stocks", "crypto", "portfolio", "tax", "taxes", "accounting"]) {
        return "Finance";
    }
    if has_word(&["linkedin", "instagram", "tiktok", "youtube", "reddit", "followers"])
        || low.contains("social media")
    {
        return "Social";
    }
    if has_word(&["travel", "flight", "flights", "hotel", "hotels", "trip", "itinerary"]) {
        return "Travel";
    }
    if has_word(&["notes", "note", "notion", "obsidian", "memo", "memos"]) {
        return "Notes";
    }
    if has_word(&["slides", "deck", "pptx", "presentation", "spreadsheet", "xlsx", "docx", "document", "documents", "report", "reports"]) {
        return "Docs";
    }
    if has_word(&["write", "writing", "blog", "copy", "editor", "proofread", "article", "articles"]) {
        return "Writer";
    }
    if has_word(&["support", "ticket", "tickets", "customer", "customers", "helpdesk"]) {
        return "Support";
    }
    if has_word(&["sales", "lead", "leads", "crm", "outreach", "prospect", "prospects"]) {
        return "Sales";
    }
    if has_word(&["whatsapp", "slack", "discord", "telegram", "dm", "dms", "message", "messages", "chat", "reply", "replies"]) {
        return "Messenger";
    }
    if has_word(&["fitness", "workout", "gym", "health", "sleep", "habit", "habits", "coach"]) {
        return "Coach";
    }
    if has_word(&["shop", "shopping", "deal", "deals", "price", "prices", "order", "orders", "amazon"]) {
        return "Shopper";
    }
    if has_word(&["browser", "scrape", "automate", "workflow", "workflows"])
        || low.contains("web operator")
    {
        return "Operator";
    }
    if has_word(&["study", "learn", "tutor", "exam", "flashcard", "flashcards", "language"]) {
        return "Tutor";
    }
    if has_word(&["plan", "meals", "meal", "recipe", "recipes", "grocery", "groceries", "todo", "tasks", "reminder", "reminders", "briefing", "schedule", "daily"]) {
        return "Planner";
    }
    "Companion"
}

/// Counts of resources cleaned up when a custom bot is deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletedBotCleanup {
    pub cards_closed: usize,
    pub tasks_closed: usize,
    pub routines_removed: usize,
    pub notifications_removed: usize,
}

/// Close open cards, tasks, routines, and notifications belonging to a deleted bot.
pub fn cleanup_deleted_bot_resources(
    bot_id: &str,
    cards: &crate::bot_cards::BotCardsStore,
    tasks: &crate::bot_cards::BotTasksStore,
    routines_path: Option<&Path>,
) -> DeletedBotCleanup {
    let cards_closed = cards.close_for_bot(bot_id);
    let tasks_closed = tasks.close_for_bot(bot_id);
    let routines_removed = match routines_path {
        Some(path) => crate::scheduler::close_routines_for_bot_at(path, bot_id).unwrap_or(0),
        None => 0,
    };
    crate::recipes::Book::global().forget_bot(bot_id);
    let notifications_removed = crate::notify::remove_for_bot(bot_id);
    let _ = crate::checkins::CheckinStore::global().remove_held_for_bot(bot_id);
    DeletedBotCleanup {
        cards_closed,
        tasks_closed,
        routines_removed,
        notifications_removed,
    }
}

pub fn builtin_bots() -> Vec<Bot> {
    let ts = "2026-12-01T00:00:00Z".to_string();
    vec![
        Bot {
            id: DEFAULT_BOT_ID.into(),
            name: "Taskmaster".into(),
            tagline: "Everyone's Personal Assistant".into(),
            description: "Your flagship Chad Personal Assistant. Runs your computer, joins meetings with a notetaker camera, builds presentations & spreadsheets, schedules recurring routines, remembers your context, and ships code.".into(),
            avatar: "/icon.png".into(),
            model_3d: "chad".into(),
            colors: BotColors::new("#F2F2F6", "#18181E", "#FFFFFF", "#FFFFFF", "transparent", "marble"),
            category: "chad-pa".into(),
            builtin: true,
            pinned: true,
            harness: String::new(),
            model: String::new(),
            backup_harness: String::new(),
            desktop_mode: String::new(),
            greeting: "What should I handle for you today?".into(),
            instructions: "You are Taskmaster — the user's calm, high-agency Personal Assistant (PA). Speak concisely, anticipate follow-ups without bloat, save important user preferences with `user_memory_save` when asked or clearly helpful, and execute tasks end-to-end across desktop apps, meetings, presentations, interactive Muse canvases, schedules, web research, and repositories.".into(),
            capabilities: ALL_CAPABILITIES.iter().map(|s| (*s).to_string()).collect(),
            starters: vec![
                "Create a 6-slide executive deck on Q4 priorities and export as PPTX".into(),
                "Open a free Jitsi meeting room, join as notetaker, and listen for action items".into(),
                "Remember my communication style and daily morning briefing schedule".into(),
                "Check active windows & automate my Chrome workflow cleanly".into(),
            ],
            skills: Vec::new(),
            custom_mcps: vec!["*".into()],
            voice: "alloy".into(),
            auto_speak: false,
            afk: false,
            onboarding: BotOnboarding::default(),
            created_at: ts.clone(),
            updated_at: ts,
        },
    ]
}

/// Thread-safe store managing Taskmaster Chad PA & user-created custom Bots in `~/.taskmaster/bots.json`.
pub struct BotStore {
    path: Option<PathBuf>,
    bots: Mutex<Vec<Bot>>,
    persist_lock: Mutex<()>,
}

static GLOBAL_BOT_STORE: OnceLock<Arc<BotStore>> = OnceLock::new();

impl BotStore {
    pub fn default_path() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        Some(home_dir()?.join(".taskmaster").join("bots.json"))
    }

    pub fn global() -> &'static Arc<Self> {
        GLOBAL_BOT_STORE.get_or_init(|| Arc::new(Self::open(Self::default_path())))
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let mut loaded = path
            .as_ref()
            .and_then(|p| crate::log::read_private(p).ok())
            .and_then(|b| serde_json::from_slice::<BotsDiskFile>(&b).ok())
            .map(|f| f.bots)
            .unwrap_or_default();

        // Prune any retired built-in specialist entries (only Taskmaster Chad PA is built-in; every other bot is custom)
        // and backfill 3D/color fields on existing saved entries cleanly.
        let mut changed = false;
        let before_len = loaded.len();
        loaded.retain(|b| !(b.builtin && b.id != DEFAULT_BOT_ID));
        if loaded.len() != before_len {
            changed = true;
        }
        let seeds = builtin_bots();
        for existing in &mut loaded {
            if let Some(seed) = seeds.iter().find(|s| s.id == existing.id) {
                if existing.model_3d.trim().is_empty() {
                    existing.model_3d = seed.model_3d.clone();
                    changed = true;
                }
                if existing.colors.is_empty() {
                    existing.colors = seed.colors.clone();
                    changed = true;
                }
            } else {
                if existing.model_3d.trim().is_empty() {
                    existing.model_3d = normalize_model_3d(None, &existing.avatar);
                    changed = true;
                }
                if existing.colors.is_empty() {
                    existing.colors = BotColors::default();
                    changed = true;
                }
            }
        }
        for seed in seeds {
            if !loaded.iter().any(|b| b.id == seed.id) {
                loaded.push(seed);
                changed = true;
            }
        }
        // Older versions allowed duplicates. Keep the built-in's name, then the
        // first spelling in file order. Never merge bots or regenerate their IDs.
        let mut names = taken_names(&loaded);
        let mut seen: HashSet<_> = loaded.iter().filter(|b| b.builtin).map(|b| name_key(&b.name)).collect();
        for bot in loaded.iter_mut().filter(|b| !b.builtin) {
            if !seen.insert(name_key(&bot.name)) {
                bot.name = reserve_name(&mut names, bot.name.trim());
                changed = true;
            }
        }
        let store = Self {
            path,
            bots: Mutex::new(loaded),
            persist_lock: Mutex::new(()),
        };
        if changed {
            let snapshot = store.bots.lock().unwrap().clone();
            store.persist_snapshot(snapshot);
        }
        store
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn persist_snapshot(&self, items: Vec<Bot>) {
        let Some(ref path) = self.path else {
            return;
        };
        let _io = self.persist_lock.lock().unwrap();
        let _ = crate::log::write_private_json(path, &BotsDiskFile { bots: items });
    }

    pub fn list(&self) -> Vec<Bot> {
        let mut out = self.bots.lock().unwrap().clone();
        out.sort_by(|a, b| {
            let a_main = a.id == DEFAULT_BOT_ID;
            let b_main = b.id == DEFAULT_BOT_ID;
            b_main
                .cmp(&a_main)
                .then_with(|| b.pinned.cmp(&a.pinned))
                .then_with(|| b.builtin.cmp(&a.builtin))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    pub fn get(&self, id: &str) -> Option<Bot> {
        let target = id.trim();
        self.bots.lock().unwrap().iter().find(|b| b.id == target).cloned()
    }

    /// Clear a saved model the provider no longer lists. Other bot fields stay as they are.
    pub fn clear_model(&self, harness: &str, model: &str) {
        let model = model.trim();
        if model.is_empty() {
            return;
        }
        let want = crate::provider_cache::provider_id_for(harness);
        let snapshot = {
            let mut guard = self.bots.lock().unwrap();
            let mut changed = false;
            for bot in guard.iter_mut() {
                let saved = crate::provider_cache::provider_id_for(&bot.harness);
                let harness_ok = bot.harness.is_empty() || saved == want;
                if harness_ok && bot.model == model {
                    bot.model.clear();
                    bot.updated_at = rfc3339_now();
                    changed = true;
                }
            }
            changed.then(|| guard.clone())
        };
        if let Some(snapshot) = snapshot {
            self.persist_snapshot(snapshot);
        }
    }

    pub fn resolve_or_default(&self, id: Option<&str>) -> Bot {
        if let Some(req) = id.map(str::trim).filter(|s| !s.is_empty())
            && let Some(hit) = self.get(req)
        {
            return hit;
        }
        self.get(DEFAULT_BOT_ID)
            .unwrap_or_else(|| builtin_bots().into_iter().next().unwrap())
    }

    pub fn upsert(&self, patch: BotUpsert) -> anyhow::Result<Bot> {
        let (saved, snapshot) = {
            let mut guard = self.bots.lock().unwrap();
            let saved = self.upsert_locked(&mut guard, patch)?;
            (saved, guard.clone())
        };
        self.persist_snapshot(snapshot);
        Ok(saved)
    }

    fn upsert_locked(&self, guard: &mut Vec<Bot>, patch: BotUpsert) -> anyhow::Result<Bot> {
        let now = rfc3339_now();
        let existing_idx = patch
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|eid| guard.iter().position(|b| b.id == eid));

        if let Some(expected) = &patch.expected_custom_mcps {
            anyhow::ensure!(existing_idx.is_some_and(|idx| &guard[idx].custom_mcps == expected),
                "Connector access changed. Reload before editing permissions.");
        }
        let saved = if let Some(idx) = existing_idx {
            let mut b = guard[idx].clone();
            if let Some(ref name) = patch.name {
                b.name = checked_name(guard, name, Some(idx))?;
            }
            if let Some(ref tagline) = patch.tagline {
                b.tagline = tagline.trim().chars().take(120).collect();
            }
            if let Some(ref desc) = patch.description {
                b.description = desc.trim().chars().take(500).collect();
            }
            if let Some(ref av) = patch.avatar {
                b.avatar = sanitize_avatar(Some(av), &b.avatar)?;
            }
            if let Some(ref m3d) = patch.model_3d {
                b.model_3d = normalize_model_3d(Some(m3d), &b.avatar);
            }
            if let Some(ref cpatch) = patch.colors {
                b.colors = b.colors.apply_patch(cpatch)?;
            }
            if !b.builtin
                && let Some(ref cat) = patch.category
            {
                let c = cat.trim().to_ascii_lowercase();
                if c == "custom" {
                    b.category = c;
                }
            }
            if let Some(p) = patch.pinned {
                b.pinned = p;
            }
            if let Some(ref h) = patch.harness {
                b.harness = h.trim().chars().take(40).collect();
            }
            if let Some(ref m) = patch.model {
                b.model = m.trim().chars().take(120).collect();
            }
            if let Some(ref bh) = patch.backup_harness {
                b.backup_harness = bh.trim().chars().take(40).collect();
            }
            if let Some(ref dm) = patch.desktop_mode {
                b.desktop_mode = normalize_desktop_mode(Some(dm), &b.desktop_mode);
            }
            if let Some(ref g) = patch.greeting {
                b.greeting = g.trim().chars().take(240).collect();
            }
            if let Some(ref instr) = patch.instructions {
                b.instructions = instr.trim().chars().take(4000).collect();
            }
            if let Some(ref caps) = patch.capabilities {
                b.capabilities = normalize_capabilities(caps);
            }
            if let Some(ref starters) = patch.starters {
                b.starters = clean_starters(starters);
            }
            if let Some(ref skills) = patch.skills {
                b.skills = clean_tag_list(skills, 24);
            }
            if let Some(ref mcps) = patch.custom_mcps {
                b.custom_mcps = clean_tag_list(mcps, 24);
            }
            if let Some(ref voice) = patch.voice {
                b.voice = voice.trim().chars().take(48).collect();
            }
            if let Some(auto_speak) = patch.auto_speak {
                b.auto_speak = auto_speak;
            }
            if let Some(ref onb) = patch.onboarding {
                b.onboarding = onb.clone();
            }
            if b.id == DEFAULT_BOT_ID {
                b.pinned = true;
            }
            b.updated_at = now;
            guard[idx] = b.clone();
            b
        } else {
            if guard.len() >= MAX_BOTS {
                anyhow::bail!("maximum number of bots ({MAX_BOTS}) reached");
            }
            let clean_name = checked_name(guard, patch.name.as_deref().unwrap_or_default(), None)?;
            let base_slug = slugify(&clean_name);
            let new_id = loop {
                let suf = random_hex(3).unwrap_or_else(|_| "1".into());
                let candidate = if base_slug.is_empty() {
                    format!("bot-{suf}")
                } else {
                    format!("{base_slug}-{suf}")
                };
                if !guard.iter().any(|b| b.id == candidate) {
                    break candidate;
                }
            };
            let avatar = sanitize_avatar(patch.avatar.as_deref(), "/bots/spark-bot.png")?;
            let model_3d = normalize_model_3d(patch.model_3d.as_deref(), &avatar);
            let default_palette = avatar_presets()
                .into_iter()
                .find(|p| p.model_3d == model_3d)
                .map(|p| p.default_colors)
                .unwrap_or_default();
            let colors = match patch.colors {
                Some(ref cp) => default_palette.apply_patch(cp)?,
                None => default_palette,
            };
            let caps = match patch.capabilities {
                Some(ref raw) => normalize_capabilities(raw),
                None => ALL_CAPABILITIES.iter().map(|s| (*s).to_string()).collect(),
            };
            let bot = Bot {
                id: new_id,
                name: clean_name,
                tagline: patch
                    .tagline
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .chars()
                    .take(120)
                    .collect(),
                description: patch
                    .description
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .chars()
                    .take(500)
                    .collect(),
                avatar,
                model_3d,
                colors,
                category: "custom".into(),
                builtin: false,
                pinned: patch.pinned.unwrap_or(true),
                harness: patch.harness.as_deref().map(str::trim).unwrap_or("").chars().take(40).collect(),
                model: patch.model.as_deref().map(str::trim).unwrap_or("").chars().take(120).collect(),
                backup_harness: patch.backup_harness.as_deref().map(str::trim).unwrap_or("").chars().take(40).collect(),
                desktop_mode: normalize_desktop_mode(patch.desktop_mode.as_deref(), ""),
                greeting: patch
                    .greeting
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("How can I help?")
                    .chars()
                    .take(240)
                    .collect(),
                instructions: patch
                    .instructions
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .chars()
                    .take(4000)
                    .collect(),
                capabilities: caps,
                starters: patch
                    .starters
                    .as_deref()
                    .map(clean_starters)
                    .unwrap_or_default(),
                skills: patch
                    .skills
                    .as_deref()
                    .map(|s| clean_tag_list(s, 24))
                    .unwrap_or_default(),
                custom_mcps: patch
                    .custom_mcps
                    .as_deref()
                    .map(|s| clean_tag_list(s, 24))
                    .unwrap_or_default(),
                voice: patch
                    .voice
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .chars()
                    .take(48)
                    .collect(),
                auto_speak: patch.auto_speak.unwrap_or(false),
                afk: false,
                onboarding: patch.onboarding.unwrap_or_default(),
                created_at: now.clone(),
                updated_at: now,
            };
            guard.push(bot.clone());
            bot
        };
        Ok(saved)
    }

    pub fn clone_bot(&self, source_id: &str, new_name: Option<&str>) -> anyhow::Result<Bot> {
        let src = self
            .get(source_id)
            .with_context(|| format!("unknown bot `{source_id}`"))?;
        let (saved, snapshot) = {
            let mut guard = self.bots.lock().unwrap();
            let name = new_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let base: String = src.name.chars().take(MAX_NAME_LEN - " Copy".len()).collect();
                    reserve_name(&mut taken_names(&guard), &format!("{} Copy", base.trim_end()))
                });
            let saved = self.upsert_locked(&mut guard, BotUpsert {
                name: Some(name),
                tagline: Some(src.tagline),
                description: Some(src.description),
                avatar: Some(src.avatar),
                model_3d: Some(src.model_3d),
                colors: Some(BotColorsPatch {
                    primary: Some(src.colors.primary),
                    secondary: Some(src.colors.secondary),
                    accent: Some(src.colors.accent),
                    eyes: Some(src.colors.eyes),
                    bg: Some(src.colors.bg),
                    finish: Some(src.colors.finish),
                }),
                pinned: Some(true),
                harness: Some(src.harness),
                model: Some(src.model),
                backup_harness: Some(src.backup_harness),
                desktop_mode: Some(src.desktop_mode),
                greeting: Some(src.greeting),
                instructions: Some(src.instructions),
                capabilities: Some(src.capabilities),
                starters: Some(src.starters),
                skills: Some(src.skills),
                custom_mcps: Some(src.custom_mcps),
                voice: Some(src.voice),
                auto_speak: Some(src.auto_speak),
                ..Default::default()
            })?;
            (saved, guard.clone())
        };
        self.persist_snapshot(snapshot);
        Ok(saved)
    }

    pub fn toggle_pin(&self, id: &str, pinned: Option<bool>) -> anyhow::Result<Bot> {
        let (out, snapshot) = {
            let mut guard = self.bots.lock().unwrap();
            let b = guard
                .iter_mut()
                .find(|x| x.id == id.trim())
                .with_context(|| format!("unknown bot `{id}`"))?;
            if b.id == DEFAULT_BOT_ID {
                b.pinned = true;
            } else {
                b.pinned = pinned.unwrap_or(!b.pinned);
            }
            b.updated_at = rfc3339_now();
            (b.clone(), guard.clone())
        };
        self.persist_snapshot(snapshot);
        Ok(out)
    }

    pub fn set_afk(&self, id: &str, on: bool) -> anyhow::Result<Bot> {
        let (out, snapshot) = {
            let mut guard = self.bots.lock().unwrap();
            let b = guard
                .iter_mut()
                .find(|x| x.id == id.trim())
                .with_context(|| format!("unknown bot `{id}`"))?;
            b.afk = on;
            b.updated_at = rfc3339_now();
            (b.clone(), guard.clone())
        };
        self.persist_snapshot(snapshot);
        Ok(out)
    }

    pub fn update_onboarding(&self, id: &str, state: &str, step: u32, answer: Option<&str>) -> Option<Bot> {
        let (out, snapshot) = {
            let mut guard = self.bots.lock().unwrap();
            let b = guard.iter_mut().find(|x| x.id == id)?;
            b.onboarding.state = state.to_string();
            b.onboarding.step = step;
            if let Some(a) = answer.map(str::trim).filter(|s| !s.is_empty()) {
                b.onboarding.answers.push(a.chars().take(240).collect());
            }
            if state == "active" && b.onboarding.asked_at == 0 {
                b.onboarding.asked_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
            }
            (b.clone(), guard.clone())
        };
        self.persist_snapshot(snapshot);
        Some(out)
    }

    /// Create a bot conversationally (`"make me a bot that handles my X account"`).
    /// Returns `(bot, assignment_to_start_immediately)`.
    /// Names are sensible short role nouns (never verbs or sentence fragments);
    /// repeating the same request within 10 minutes or matching an existing bot's
    /// name and job returns the existing bot instead of creating duplicates.
    pub fn create_from_conversation(&self, prompt: &str) -> anyhow::Result<(Bot, Option<String>)> {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.create_from_conversation_at(prompt, now_unix)
    }

    pub fn create_from_conversation_at(
        &self,
        prompt: &str,
        now_unix: u64,
    ) -> anyhow::Result<(Bot, Option<String>)> {
        let clean = prompt.trim();
        let low = clean.to_ascii_lowercase();
        let stated = stated_role(clean);
        let base_role = stated.as_deref().unwrap_or_else(|| derive_conversation_role_name(clean));
        let is_x = base_role == "Scout";
        let direct_task = extract_direct_assignment(clean);
        let req_key = normalize_request_key(clean);
        let job_key = normalize_job_key(clean);
        let role_key = name_key(base_role);

        let mut guard = self.bots.lock().unwrap();
        // 1. Return existing custom bot if the same request arrived within 10 minutes,
        //    or if an existing custom bot already has the same role name and job.
        for existing in guard.iter().filter(|b| !b.builtin) {
            let ex_req = normalize_request_key(&existing.description);
            let ex_job = normalize_job_key(&existing.description);
            let within_window = crate::time::parse_rfc3339(&existing.created_at)
                .is_some_and(|created_ts| now_unix.saturating_sub(created_ts) <= CONVERSE_DEDUP_WINDOW_SECS);
            let same_request = (!req_key.is_empty() && ex_req == req_key)
                || (!job_key.is_empty() && ex_job == job_key);
            if within_window && same_request {
                return Ok((existing.clone(), direct_task));
            }
            let same_name = name_key(strip_numeric_suffix(&existing.name)) == role_key;
            if same_name && !job_key.is_empty() && ex_job == job_key {
                return Ok((existing.clone(), direct_task));
            }
        }

        let onboarding = if direct_task.is_some() {
            BotOnboarding {
                state: "skipped".into(),
                step: 0,
                answers: Vec::new(),
                asked_at: 0,
            }
        } else {
            BotOnboarding {
                state: "pending".into(),
                step: 0,
                answers: Vec::new(),
                asked_at: 0,
            }
        };
        let starters = if is_x {
            vec![
                "Grow followers".into(),
                "Research accounts".into(),
                "Draft posts".into(),
                "Something else".into(),
            ]
        } else {
            vec![
                "Research & monitor".into(),
                "Draft replies".into(),
                "Daily briefing".into(),
                "Something else".into(),
            ]
        };
        let bot_name = reserve_name(&mut taken_names(&guard), base_role);
        // Match the directory's starter portraits. Other prompts rotate through
        // the colorful presets without modifying any existing bot's appearance.
        let model = if low.contains("research analyst") {
            "nova"
        } else if low.contains("inbox triager") {
            "pip"
        } else if low.contains("meeting brief") {
            "hex"
        } else if low.contains("web operator") {
            "lumi"
        } else {
            const MODELS: [&str; 7] = ["lumi", "nova", "pip", "hex", "bolt", "rex", "orb"];
            MODELS[guard.len() % MODELS.len()]
        };
        let preset = avatar_presets().into_iter().find(|preset| preset.model_3d == model);
        let mut bot = self.upsert_locked(&mut guard, BotUpsert {
            avatar: preset.map(|preset| preset.path),
            model_3d: Some(model.into()),
            name: Some(bot_name.clone()),
            tagline: Some(format!("Dedicated assistant · {}", clean.chars().take(60).collect::<String>())),
            description: Some(clean.chars().take(500).collect()),
            greeting: Some(format!("Hi, I'm {bot_name}. What should I help with first?")),
            instructions: Some(format!(
                "You are {bot_name}. Purpose requested by user: {clean}. Follow the user's preferences and ask concisely only when needed."
            )),
            starters: Some(starters),
            custom_mcps: Some(Vec::new()),
            onboarding: Some(onboarding),
            ..Default::default()
        })?;
        // Stamp deterministic timestamp for window deduplication.
        let ts = crate::time::rfc3339(now_unix);
        if let Some(slot) = guard.iter_mut().find(|b| b.id == bot.id) {
            slot.created_at = ts.clone();
            slot.updated_at = ts.clone();
            bot.created_at = ts.clone();
            bot.updated_at = ts;
        }
        let snapshot = guard.clone();
        drop(guard);
        self.persist_snapshot(snapshot);
        Ok((bot, direct_task))
    }

    pub fn reset_builtin(&self, id: &str) -> anyhow::Result<Bot> {
        let seed = builtin_bots()
            .into_iter()
            .find(|b| b.id == id.trim())
            .with_context(|| format!("`{id}` is not a built-in bot"))?;
        let snapshot = {
            let mut guard = self.bots.lock().unwrap();
            let existing = guard.iter().position(|b| b.id == seed.id);
            if checked_name(&guard, &seed.name, existing).is_err() {
                anyhow::bail!("Rename the other bot named “{}” before restoring defaults.", seed.name);
            }
            if let Some(idx) = existing {
                guard[idx] = seed.clone();
            } else {
                guard.push(seed.clone());
            }
            guard.clone()
        };
        self.persist_snapshot(snapshot);
        Ok(seed)
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<()> {
        let (deleted_id, snapshot) = {
            let mut guard = self.bots.lock().unwrap();
            let idx = guard
                .iter()
                .position(|b| b.id == id.trim())
                .with_context(|| format!("unknown bot `{id}`"))?;
            if guard[idx].builtin {
                anyhow::bail!("Built-in bots cannot be deleted; edit, unpin, or clone instead");
            }
            let removed = guard.remove(idx);
            (removed.id, guard.clone())
        };
        self.persist_snapshot(snapshot);
        let rpath = crate::scheduler::routines_path().ok();
        let _ = cleanup_deleted_bot_resources(
            &deleted_id,
            crate::bot_cards::BotCardsStore::global(),
            crate::bot_cards::BotTasksStore::global(),
            rpath.as_deref(),
        );
        Ok(())
    }
}

/// Detect when a conversational bot prompt already includes a concrete assignment
/// (e.g. `"make me a bot to research 30 AI accounts to follow"`), skipping onboarding questions.
pub fn extract_direct_assignment(prompt: &str) -> Option<String> {
    let clean = prompt.trim();
    let low = clean.to_ascii_lowercase();
    let action_cues = [
        "research ", "find ", "list ", "summarize ", "watch ", "monitor ", "draft ",
        "check ", "search ", "track ", "build ", "audit ", "analyze ", "collect ",
    ];
    let has_number = clean.chars().any(|c| c.is_ascii_digit());
    let has_action = action_cues.iter().any(|c| low.contains(c));
    if has_action || (has_number && clean.split_whitespace().count() >= 6) {
        Some(clean.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn named(name: &str) -> BotUpsert {
        BotUpsert { name: Some(name.into()), ..Default::default() }
    }

    #[test]
    fn a_role_the_person_named_is_kept() {
        assert_eq!(stated_role("Essay editor for my book").as_deref(), Some("Essay editor"));
        assert_eq!(stated_role("Create a travel planner that finds flights").as_deref(), Some("Travel planner"));
        for other in ["Remember to order", "watch the news for me", "check my newsletter", "help me with my mail", "Tell me the weather"] {
            assert_eq!(stated_role(other), None, "{other}");
        }
    }

    #[test]
    fn stale_connector_access_cannot_restore_a_revoked_grant() {
        let store = BotStore::open(None);
        let bot = store.upsert(BotUpsert { custom_mcps: Some(vec!["notes".into()]), ..named("Helper") }).unwrap();
        let mut edit = BotUpsert {
            id: Some(bot.id.clone()),
            expected_custom_mcps: Some(bot.custom_mcps),
            custom_mcps: Some(vec![]),
            ..Default::default()
        };
        store.upsert(edit.clone()).unwrap();
        edit.custom_mcps = Some(vec!["notes".into(), "calendar".into()]);
        assert!(store.upsert(edit).unwrap_err().to_string().contains("Connector access changed"));
        assert!(store.get(&bot.id).unwrap().custom_mcps.is_empty());
    }

    #[test]
    fn checks_stored_names_on_create_rename_clone_and_reset() {
        let store = BotStore::open(None);
        let original = store.upsert(named("Café Brief")).unwrap();
        let err = store.upsert(named("  CAFÉ   brief ")).unwrap_err();
        assert!(err.to_string().contains("Choose a different name"));
        assert!(store.clone_bot(&original.id, Some("TASKMASTER")).is_err());

        let mut edit = named("taskmaster");
        edit.id = Some(original.id.clone());
        assert!(store.upsert(edit.clone()).is_err());
        assert_eq!(store.get(&original.id).unwrap(), original);
        edit.name = Some("CAFÉ BRIEF".into());
        assert_eq!(store.upsert(edit).unwrap().id, original.id);

        let long = "名".repeat(MAX_NAME_LEN);
        store.upsert(named(&long)).unwrap();
        assert!(store.upsert(named(&format!("{long}!"))).is_err());

        store.upsert(BotUpsert { id: Some(DEFAULT_BOT_ID.into()), ..named("Atlas") }).unwrap();
        let other = store.upsert(named("Taskmaster")).unwrap();
        let error = store.reset_builtin(DEFAULT_BOT_ID).unwrap_err();
        assert!(error.to_string().contains("Rename the other bot"));
        assert_eq!(store.get(DEFAULT_BOT_ID).unwrap().name, "Atlas");
        store.delete(&other.id).unwrap();
        assert_eq!(store.reset_builtin(DEFAULT_BOT_ID).unwrap().name, "Taskmaster");
    }

    #[test]
    fn conversation_portraits_follow_the_starter_or_rotate() {
        let store = BotStore::open(None);
        let (first, _) = store.create_from_conversation("Plan meals").unwrap();
        let (second, _) = store.create_from_conversation("Write notes").unwrap();
        assert_ne!(first.colors.primary, second.colors.primary);
        let (analyst, _) = store.create_from_conversation("Create a Research Analyst bot").unwrap();
        assert_eq!(analyst.model_3d, "nova");
        assert_eq!(analyst.colors.primary, "#9364FF");
    }

    #[test]
    fn generated_names_are_unique_and_match_the_conversation() {
        let store = BotStore::open(None);
        store.upsert(named("Scout")).unwrap();
        let (bot, _) = store.create_from_conversation("Help with my Twitter feed").unwrap();
        assert_eq!(bot.name, "Scout (2)");
        assert!(bot.greeting.contains(&bot.name));
        assert!(bot.instructions.contains(&bot.name));
        assert!(bot.custom_mcps.is_empty());
        let long = store.upsert(named(&"a".repeat(MAX_NAME_LEN))).unwrap();
        let first = store.clone_bot(&long.id, None).unwrap();
        let second = store.clone_bot(&long.id, None).unwrap();
        assert!(first.name.ends_with(" Copy"));
        assert!(second.name.ends_with(" (2)"));
        assert!(second.name.chars().count() <= MAX_NAME_LEN);
    }

    #[test]
    fn legacy_duplicates_keep_ids_and_settings_across_reopens() {
        let path = std::env::temp_dir().join(format!("tm-bots-names-{}.json", std::process::id()));
        let mut bots = Vec::new();
        for (i, name) in ["Scout", "scout", "Scout (2)", "Taskmaster"].iter().enumerate() {
            let mut bot = builtin_bots().remove(0);
            bot.id = format!("custom-{i}");
            bot.name = name.to_string();
            bot.builtin = false;
            bot.custom_mcps = vec!["calendar".into()];
            bots.push(bot);
        }
        std::fs::write(&path, json!({ "bots": bots }).to_string()).unwrap();
        let store = BotStore::for_test(path.clone());
        assert_eq!(store.list().len(), 5);
        assert_eq!(store.get(DEFAULT_BOT_ID).unwrap().name, "Taskmaster");
        bots[1].name = "scout (3)".into();
        bots[3].name = "Taskmaster (2)".into();
        for bot in bots {
            assert_eq!(store.get(&bot.id).unwrap(), bot);
        }
        assert_eq!(BotStore::for_test(path.clone()).list(), store.list());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn seeds_only_chad_taskmaster_pa_and_prunes_legacy_specialists() {
        let tmp = std::env::temp_dir().join(format!("tm-bots-seed-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        // Write a legacy specialist entry to confirm BotStore prunes built-in specialists cleanly.
        let legacy = json!({
            "bots": [{
                "id": "meet-bot",
                "name": "Milo",
                "tagline": "Old specialist",
                "description": "",
                "avatar": "/bots/meet-bot.png",
                "category": "specialist",
                "builtin": true,
                "pinned": true,
                "created_at": "2026-12-01T00:00:00Z",
                "updated_at": "2026-12-01T00:00:00Z"
            }]
        });
        std::fs::write(&tmp, legacy.to_string()).unwrap();

        let store = BotStore::for_test(tmp.clone());
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, DEFAULT_BOT_ID);
        assert_eq!(list[0].model_3d, "chad");
        assert!(list[0].has_capability("meet"));
        assert!(list[0].has_capability("computer"));
        assert!(list[0].has_capability("docs"));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn clear_model_drops_only_the_matching_saved_id() {
        let tmp = std::env::temp_dir().join(format!("tm-bots-model-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let raw = json!({
            "bots": [{
                "id": "custom-1",
                "name": "Custom",
                "tagline": "",
                "description": "",
                "avatar": "/icon.png",
                "category": "custom",
                "builtin": false,
                "pinned": false,
                "harness": "grok",
                "model": "grok-old",
                "created_at": "2026-12-01T00:00:00Z",
                "updated_at": "2026-12-01T00:00:00Z"
            }]
        });
        std::fs::write(&tmp, raw.to_string()).unwrap();
        let store = BotStore::for_test(tmp.clone());
        store.clear_model("grok-build", "grok-4.7");
        assert_eq!(store.get("custom-1").unwrap().model, "grok-old");
        store.clear_model("grok-build", "grok-old");
        assert!(store.get("custom-1").unwrap().model.is_empty());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn create_clone_pin_and_delete_custom_bot_persists_cleanly() {
        let tmp = std::env::temp_dir().join(format!("tm-bots-crud-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let store = BotStore::for_test(tmp.clone());

        let created = store
            .upsert(BotUpsert {
                name: Some("Founder Coach".into()),
                tagline: Some("Weekly ops & pitch critic".into()),
                avatar: Some("/bots/spark-bot.png".into()),
                capabilities: Some(vec!["docs".into(), "memory".into(), "web".into()]),
                instructions: Some("Be blunt, metric-focused, and concise.".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(!created.builtin);
        assert_eq!(created.capabilities, vec!["docs", "memory", "web"]);

        // Cannot delete built-in Chad PA.
        assert!(store.delete(DEFAULT_BOT_ID).is_err());

        // Clone Taskmaster PA into a customizable PA variant.
        let cloned = store.clone_bot(DEFAULT_BOT_ID, Some("Work PA")).unwrap();
        assert!(!cloned.builtin);
        assert_eq!(cloned.name, "Work PA");
        assert!(cloned.has_capability("routines"));

        // Re-open from disk and check persistence + custom delete.
        let reopened = BotStore::for_test(tmp.clone());
        assert!(reopened.get(&created.id).is_some());
        reopened.delete(&created.id).unwrap();
        assert!(reopened.get(&created.id).is_none());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn custom_bot_colors_and_3d_models_sanitize_and_persist() {
        let tmp = std::env::temp_dir().join(format!("tm-bots-colors-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let store = BotStore::for_test(tmp.clone());

        let created = store
            .upsert(BotUpsert {
                name: Some("Neon Chad".into()),
                model_3d: Some("chad".into()),
                colors: Some(BotColorsPatch {
                    primary: Some("#abc".into()),
                    secondary: Some("#112233".into()),
                    accent: Some("#ff00aa".into()),
                    eyes: Some("#00ffff".into()),
                    bg: Some("#050508".into()),
                    finish: Some("metallic".into()),
                }),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(created.model_3d, "chad");
        assert_eq!(created.colors.primary, "#AABBCC");
        assert_eq!(created.colors.finish, "metallic");

        assert!(
            store
                .upsert(BotUpsert {
                    name: Some("Bad Color".into()),
                    colors: Some(BotColorsPatch {
                        primary: Some("not-a-color".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .is_err()
        );

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn conversation_bot_uses_short_role_names_and_deduplicates_requests() {
        let store = BotStore::open(None);
        let t0 = 1_760_000_000u64;

        // Sentence fragments / verbs must become sensible short role names.
        let (mail_bot, _) = store
            .create_from_conversation_at("Reply with a short summary to every client email", t0)
            .unwrap();
        assert_eq!(mail_bot.name, "Mail");

        let (meet_bot, _) = store
            .create_from_conversation_at("Create Meeting notes after every Friday standup", t0)
            .unwrap();
        assert_eq!(meet_bot.name, "Meetings");

        let (res_bot, _) = store
            .create_from_conversation_at("Make me a bot to research AI startups", t0)
            .unwrap();
        assert_eq!(res_bot.name, "Researcher");

        let (msg_bot, _) = store
            .create_from_conversation_at("Reply with thanks when someone messages me", t0)
            .unwrap();
        assert_eq!(msg_bot.name, "Messenger");

        // Same request repeated within 10 minutes returns the existing bot (no duplicates).
        let (res_dup_fast, _) = store
            .create_from_conversation_at("Make me a bot to research AI startups", t0 + 120)
            .unwrap();
        assert_eq!(res_dup_fast.id, res_bot.id);

        // Same name and job even after 10 minutes returns the existing bot.
        let (res_dup_later, _) = store
            .create_from_conversation_at("Create a bot to research AI startups", t0 + 3600)
            .unwrap();
        assert_eq!(res_dup_later.id, res_bot.id);

        // A genuinely different research job creates a distinct bot.
        let (other_res, _) = store
            .create_from_conversation_at("Research biotech funding rounds", t0 + 120)
            .unwrap();
        assert_ne!(other_res.id, res_bot.id);
        assert_eq!(other_res.name, "Researcher (2)");
    }

    #[test]
    fn deleting_a_bot_closes_its_open_cards_tasks_routines_and_notifications() {
        let dir = std::env::temp_dir().join(format!("tm-bot-del-cascade-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bots_path = dir.join("bots.json");
        let cards_path = dir.join("cards.json");
        let tasks_path = dir.join("tasks.json");
        let routines_path = dir.join("routines.json");
        let inbox_path = dir.join("inbox.json");

        let store = BotStore::for_test(bots_path);
        let cards = crate::bot_cards::BotCardsStore::for_test(cards_path);
        let tasks = crate::bot_cards::BotTasksStore::for_test(tasks_path);

        let bot = store.upsert(named("Temporary Mail")).unwrap();
        let keeper = store.upsert(named("Keeper")).unwrap();

        cards.create(crate::bot_cards::Card {
            id: "c-gone".into(),
            bot_id: bot.id.clone(),
            session_id: None,
            kind: "question".into(),
            created_at: 100,
            status: "open".into(),
            prompt: "Confirm?".into(),
            options: vec!["Yes".into()],
            multi: false,
            allow_custom: false,
            allow_skip: true,
            payload: json!({}),
            answer: None,
            answered_by: None,
            answered_at: None,
            audit_log: Vec::new(),
        });
        cards.create(crate::bot_cards::Card {
            id: "c-keep".into(),
            bot_id: keeper.id.clone(),
            session_id: None,
            kind: "question".into(),
            created_at: 101,
            status: "open".into(),
            prompt: "Keep me?".into(),
            options: vec!["Yes".into()],
            multi: false,
            allow_custom: false,
            allow_skip: true,
            payload: json!({}),
            answer: None,
            answered_by: None,
            answered_at: None,
            audit_log: Vec::new(),
        });
        tasks.create_for_session(&bot.id, "s-gone", "Check inbox", "body");
        tasks.create_for_session(&keeper.id, "s-keep", "Stay working", "body");

        let now = crate::scheduler::WallClock::from_unix_offset(1_760_000_000, 0, "UTC");
        crate::scheduler::upsert_routine_at(
            &routines_path,
            crate::scheduler::ComputerRoutine {
                name: "Gone routine".into(),
                kind: "cron".into(),
                schedule: "0 9 * * *".into(),
                prompt: "Check".into(),
                bot_id: Some(bot.id.clone()),
                ..Default::default()
            },
            &now,
        )
        .unwrap();
        crate::scheduler::upsert_routine_at(
            &routines_path,
            crate::scheduler::ComputerRoutine {
                name: "Keeper routine".into(),
                kind: "cron".into(),
                schedule: "0 9 * * *".into(),
                prompt: "Check".into(),
                bot_id: Some(keeper.id.clone()),
                ..Default::default()
            },
            &now,
        )
        .unwrap();

        crate::notify::with_test_inbox_path(Some(inbox_path), || {
            crate::notify::push_inbox("bot_done", "Gone notice", "Done", Some(&format!("/?bot={}", bot.id)));
            crate::notify::push_inbox("bot_done", "Keep notice", "Done", Some(&format!("/?bot={}", keeper.id)));

            let cleanup = cleanup_deleted_bot_resources(&bot.id, &cards, &tasks, Some(&routines_path));
            assert_eq!(cleanup.cards_closed, 1);
            assert_eq!(cleanup.tasks_closed, 1);
            assert_eq!(cleanup.routines_removed, 1);
            assert_eq!(cleanup.notifications_removed, 1);

            assert_eq!(cards.get("c-gone").unwrap().status, "cancelled");
            assert_eq!(cards.get("c-keep").unwrap().status, "open");
            assert_eq!(tasks.get_for_session("s-gone").unwrap().status, "stopped");
            assert_eq!(tasks.get_for_session("s-keep").unwrap().status, "working");

            let rem_routines = crate::scheduler::list_routines_at(&routines_path, &now);
            assert_eq!(rem_routines.len(), 1);
            assert_eq!(rem_routines[0].bot_id.as_deref(), Some(keeper.id.as_str()));

            let rem_notifs = crate::notify::list_inbox();
            assert_eq!(rem_notifs.len(), 1);
            assert_eq!(rem_notifs[0].title, "Keep notice");
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_bots_json_loads_without_backup_harness_and_persists_backup() {
        let dir = std::env::temp_dir().join(format!("tm-bots-legacy-{}", random_hex(4).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bots.json");
        let legacy = r#"{
            "bots": [
                {
                    "id": "legacy-bot",
                    "name": "Legacy",
                    "tagline": "Old file",
                    "description": "",
                    "avatar": "/bots/spark-bot.png",
                    "category": "custom",
                    "builtin": false,
                    "pinned": true,
                    "harness": "ollama",
                    "model": "qwen3.5:4b",
                    "created_at": "2025-01-01T00:00:00Z",
                    "updated_at": "2025-01-01T00:00:00Z"
                }
            ]
        }"#;
        std::fs::write(&path, legacy).unwrap();
        let store = BotStore::open(Some(path.clone()));
        let bot = store.get("legacy-bot").expect("legacy bot must load");
        assert_eq!(bot.harness, "ollama");
        assert_eq!(bot.model, "qwen3.5:4b");
        assert_eq!(bot.backup_harness, "");

        let updated = store
            .upsert(BotUpsert {
                id: Some("legacy-bot".into()),
                backup_harness: Some("claude".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated.backup_harness, "claude");

        let reloaded = BotStore::open(Some(path));
        assert_eq!(reloaded.get("legacy-bot").unwrap().backup_harness, "claude");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
