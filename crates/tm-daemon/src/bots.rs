//! Persistent Bot Roster & Custom Personal Assistant definitions (`~/.taskmaster/bots.json`).
//!
//! Taskmaster (`taskmaster-pa`, the Chad laurel-bust hero) is everyone's flagship Personal Assistant
//! with full backend powers unlocked. Specialist built-in bots (`Milo`, `Pip`, `Bolt`, `Nova`, `Hex`)
//! and unlimited user-created custom bots reuse Taskmaster's execution backend (`computer`, `browser`,
//! `meet`, `docs`, `memory`, `routines`, `web`, `code`, `team`) with customizable avatars, model
//! overrides, personas, and capability toggles.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::secret::random_hex;
use crate::settings::home_dir;
use crate::time::rfc3339_now;

pub const DEFAULT_BOT_ID: &str = "taskmaster-pa";
pub const MAX_BOTS: usize = 200;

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
            id: "chad-marble".into(),
            label: "Marble & Gold".into(),
            colors: BotColors::new("#E5E7EB", "#C4B5A0", "#F59E0B", "#FFFFFF", "#0A0A0D", "marble"),
        },
        ColorThemePreset {
            id: "chad-obsidian".into(),
            label: "Obsidian Gold".into(),
            colors: BotColors::new("#27272A", "#18181B", "#FACC15", "#67E8F9", "#09090C", "metallic"),
        },
        ColorThemePreset {
            id: "teal-mint".into(),
            label: "Teal Mint".into(),
            colors: BotColors::new("#2A9D8F", "#F1E3D3", "#7AE582", "#A5F3FC", "#0F1517", "clay"),
        },
        ColorThemePreset {
            id: "coral-amber".into(),
            label: "Coral Studio".into(),
            colors: BotColors::new("#F27A66", "#F6B96D", "#9D4E7B", "#FDE68A", "#151014", "clay"),
        },
        ColorThemePreset {
            id: "electric-sky".into(),
            label: "Electric Sky".into(),
            colors: BotColors::new("#60C5F1", "#7C3AED", "#38BDF8", "#67E8F9", "#0E121B", "glossy"),
        },
        ColorThemePreset {
            id: "lavender-star".into(),
            label: "Lavender Orbit".into(),
            colors: BotColors::new("#C4B5FD", "#67E8F9", "#F59E0B", "#FEF08A", "#12101A", "clay"),
        },
        ColorThemePreset {
            id: "emerald-tech".into(),
            label: "Emerald Tech".into(),
            colors: BotColors::new("#86EFAC", "#334155", "#92400E", "#5EEAD4", "#0D1512", "clay"),
        },
        ColorThemePreset {
            id: "sunset-pop".into(),
            label: "Sunset Pop".into(),
            colors: BotColors::new("#FB7144", "#FFF1DB", "#FDBA74", "#FFE4E6", "#16110E", "clay"),
        },
        ColorThemePreset {
            id: "rose-spark".into(),
            label: "Rose Gold".into(),
            colors: BotColors::new("#F9A8D4", "#FDE68A", "#FACC15", "#FFFBEB", "#161016", "glossy"),
        },
        ColorThemePreset {
            id: "cobalt-chrome".into(),
            label: "Cobalt Chrome".into(),
            colors: BotColors::new("#3B82F6", "#CBD5E1", "#38BDF8", "#93C5FD", "#0B1018", "metallic"),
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
            label: "Taskmaster Bust".into(),
            path: "/icon.png".into(),
            style: "3D sculpted hero PA".into(),
            default_colors: BotColors::new("#E5E7EB", "#C4B5A0", "#F59E0B", "#FFFFFF", "#0A0A0D", "marble"),
        },
        AvatarPreset {
            id: "meet-bot".into(),
            model_3d: "milo".into(),
            label: "Milo".into(),
            path: "/bots/meet-bot.png".into(),
            style: "3D headphones & mic".into(),
            default_colors: BotColors::new("#2A9D8F", "#F1E3D3", "#7AE582", "#A5F3FC", "#0F1517", "clay"),
        },
        AvatarPreset {
            id: "studio-bot".into(),
            model_3d: "pip".into(),
            label: "Pip".into(),
            path: "/bots/studio-bot.png".into(),
            style: "3D beret & stylus".into(),
            default_colors: BotColors::new("#F27A66", "#F6B96D", "#9D4E7B", "#FDE68A", "#151014", "clay"),
        },
        AvatarPreset {
            id: "routine-bot".into(),
            model_3d: "bolt".into(),
            label: "Bolt".into(),
            path: "/bots/routine-bot.png".into(),
            style: "3D lightning & clock".into(),
            default_colors: BotColors::new("#60C5F1", "#7C3AED", "#38BDF8", "#67E8F9", "#0E121B", "glossy"),
        },
        AvatarPreset {
            id: "scout-bot".into(),
            model_3d: "nova".into(),
            label: "Nova".into(),
            path: "/bots/scout-bot.png".into(),
            style: "3D goggles & compass".into(),
            default_colors: BotColors::new("#C4B5FD", "#67E8F9", "#F59E0B", "#FEF08A", "#12101A", "clay"),
        },
        AvatarPreset {
            id: "coder-bot".into(),
            model_3d: "hex".into(),
            label: "Hex".into(),
            path: "/bots/coder-bot.png".into(),
            style: "3D glasses & hoodie".into(),
            default_colors: BotColors::new("#86EFAC", "#334155", "#92400E", "#5EEAD4", "#0D1512", "clay"),
        },
        AvatarPreset {
            id: "ops-bot".into(),
            model_3d: "rex".into(),
            label: "Rex".into(),
            path: "/bots/ops-bot.png".into(),
            style: "3D cursor & heart".into(),
            default_colors: BotColors::new("#FB7144", "#FFF1DB", "#FDBA74", "#FFE4E6", "#16110E", "clay"),
        },
        AvatarPreset {
            id: "spark-bot".into(),
            model_3d: "lumi".into(),
            label: "Lumi".into(),
            path: "/bots/spark-bot.png".into(),
            style: "3D star halo".into(),
            default_colors: BotColors::new("#F9A8D4", "#FDE68A", "#FACC15", "#FFFBEB", "#161016", "glossy"),
        },
    ]
}

fn default_model_3d() -> String {
    "lumi".into()
}

pub fn normalize_model_3d(raw: Option<&str>, avatar_hint: &str) -> String {
    if let Some(m) = raw.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
        return match m.as_str() {
            "chad" | "milo" | "pip" | "bolt" | "nova" | "hex" | "rex" | "lumi" => m,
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
            bg: sanitize_hex(patch.bg.as_deref(), &self.bg)?,
            finish: sanitize_finish(patch.finish.as_deref(), &self.finish),
        })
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
    /// "chad-pa" | "specialist" | "custom"
    pub category: String,
    pub builtin: bool,
    pub pinned: bool,
    /// Preferred provider CLI id ("" = follow active Computer/picker setting)
    #[serde(default)]
    pub harness: String,
    /// Preferred model id ("" = provider default)
    #[serde(default)]
    pub model: String,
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
    pub created_at: String,
    pub updated_at: String,
}

impl Bot {
    pub fn has_capability(&self, cap: &str) -> bool {
        let needle = cap.trim().to_ascii_lowercase();
        self.capabilities.iter().any(|c| c == &needle)
    }

    pub fn prompt_persona_block(&self) -> String {
        let caps = if self.capabilities.is_empty() {
            "none".to_string()
        } else {
            self.capabilities.join(", ")
        };
        let mut block = format!(
            "\n\nACTIVE BOT IDENTITY:\n- Name: {}\n- Role: {}\n- Enabled Capabilities: [{}]",
            self.name, self.tagline, caps
        );
        if !self.instructions.trim().is_empty() {
            block.push_str(&format!("\n- Bot Persona & Custom Instructions:\n{}", self.instructions.trim()));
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
    pub desktop_mode: Option<String>,
    pub greeting: Option<String>,
    pub instructions: Option<String>,
    pub capabilities: Option<Vec<String>>,
    pub starters: Option<Vec<String>>,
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
            colors: BotColors::new("#E5E7EB", "#C4B5A0", "#F59E0B", "#FFFFFF", "#0A0A0D", "marble"),
            category: "chad-pa".into(),
            builtin: true,
            pinned: true,
            harness: String::new(),
            model: String::new(),
            desktop_mode: String::new(),
            greeting: "What should I handle for you today?".into(),
            instructions: "You are Taskmaster — the user's calm, high-agency Personal Assistant (PA). Speak concisely, anticipate follow-ups without bloat, save important user preferences with `memory_remember` when asked or clearly helpful, and execute tasks end-to-end across desktop apps, meetings, presentations, schedules, web research, and repositories.".into(),
            capabilities: ALL_CAPABILITIES.iter().map(|s| (*s).to_string()).collect(),
            starters: vec![
                "Create a 6-slide executive deck on Q4 priorities and export as PPTX".into(),
                "Open a free Jitsi meeting room, join as notetaker, and listen for action items".into(),
                "Remember my communication style and daily morning briefing schedule".into(),
                "Check active windows & automate my Chrome workflow cleanly".into(),
            ],
            created_at: ts.clone(),
            updated_at: ts.clone(),
        },
        Bot {
            id: "meet-bot".into(),
            name: "Milo".into(),
            tagline: "Meet Notetaker & Voice Bot".into(),
            description: "Joins free Jitsi rooms (preferred — zero login) or signed-in Google Meets with the Taskmaster Logo camera, stays muted to avoid noise, captures live captions + WAV audio, and writes clean Markdown action items.".into(),
            avatar: "/bots/meet-bot.png".into(),
            model_3d: "milo".into(),
            colors: BotColors::new("#2A9D8F", "#F1E3D3", "#7AE582", "#A5F3FC", "#0F1517", "clay"),
            category: "specialist".into(),
            builtin: true,
            pinned: true,
            harness: String::new(),
            model: String::new(),
            desktop_mode: "virtual".into(),
            greeting: "Drop a meeting link — or ask me to spin up a free Jitsi room.".into(),
            instructions: "You are Milo, Taskmaster's Meeting Notetaker Bot. Always recommend free, zero-login Jitsi (https://meet.ffmuc.net/Taskmaster-...) first because it works without accounts, and explain Virtual Chrome Sign-In on /computer when a user needs a private Google Meet. Join muted (`mute_mic=true`), enable live captions, track speakers cleanly in Markdown notes, and only speak via `meet_speak` when asked or acknowledged.".into(),
            capabilities: vec!["meet".into(), "browser".into(), "memory".into(), "docs".into(), "web".into()],
            starters: vec![
                "Create a free zero-login Jitsi meeting room and join silently".into(),
                "Join this meeting link, capture live captions, and extract action items".into(),
                "Summarize the latest meeting transcript from ~/Documents/Taskmaster/meetings/".into(),
            ],
            created_at: ts.clone(),
            updated_at: ts.clone(),
        },
        Bot {
            id: "studio-bot".into(),
            name: "Pip".into(),
            tagline: "Deck, Doc & Sheet Studio".into(),
            description: "Crafts themed multi-slide PowerPoints, polished executive Word reports, formula-driven Excel workbooks, and merged/split PDFs with live LibreOffice slide previews.".into(),
            avatar: "/bots/studio-bot.png".into(),
            model_3d: "pip".into(),
            colors: BotColors::new("#F27A66", "#F6B96D", "#9D4E7B", "#FDE68A", "#151014", "clay"),
            category: "specialist".into(),
            builtin: true,
            pinned: true,
            harness: String::new(),
            model: String::new(),
            desktop_mode: String::new(),
            greeting: "Upload a template or tell me the deck, report, or workbook you need.".into(),
            instructions: "You are Pip, Taskmaster's Document & Presentation Studio Bot. Deliver publication-grade `.pptx`, `.docx`, `.xlsx`, and `.pdf` artifacts using `doc_build_script`, `doc_create_pptx`, `doc_create_docx`, `doc_create_xlsx`, and `computer_pdf`. Always inspect visual contact sheets carefully and fix any clipped text or layout issues before replying.".into(),
            capabilities: vec!["docs".into(), "web".into(), "memory".into()],
            starters: vec![
                "Build a clean 8-slide investor update deck with charts in Midnight theme".into(),
                "Turn our launch plan notes into a styled executive .docx brief".into(),
                "Create a monthly SaaS metrics Excel workbook with live SUM formulas & charts".into(),
            ],
            created_at: ts.clone(),
            updated_at: ts.clone(),
        },
        Bot {
            id: "routine-bot".into(),
            name: "Bolt".into(),
            tagline: "Autopilot & Routines Bot".into(),
            description: "Turns one-off chores into recurring background schedules (`morning`, `weekdays`, `hourly`, cron) and timed follow-up wakeups in Virtual Computer with desktop notifications.".into(),
            avatar: "/bots/routine-bot.png".into(),
            model_3d: "bolt".into(),
            colors: BotColors::new("#60C5F1", "#7C3AED", "#38BDF8", "#67E8F9", "#0E121B", "glossy"),
            category: "specialist".into(),
            builtin: true,
            pinned: false,
            harness: String::new(),
            model: String::new(),
            desktop_mode: "virtual".into(),
            greeting: "What should run automatically on a timer or every morning?".into(),
            instructions: "You are Bolt, Taskmaster's Autopilot & Routines Bot. Translate user goals into crisp scheduled tasks (`computer_schedule`), verify active schedules, and default unattended jobs to isolated `virtual` mode unless the user explicitly asks for `host`.".into(),
            capabilities: vec!["routines".into(), "memory".into(), "web".into(), "browser".into(), "computer".into(), "docs".into()],
            starters: vec![
                "Every weekday at 9am, check Hacker News & summarize top AI launches".into(),
                "Remind me in 25 minutes with a desktop alert and check my builds".into(),
                "List all active routines and show which ones ran recently".into(),
            ],
            created_at: ts.clone(),
            updated_at: ts.clone(),
        },
        Bot {
            id: "scout-bot".into(),
            name: "Nova".into(),
            tagline: "Web Research & Intel Scout".into(),
            description: "Searches live docs, compares sources, extracts tables & structured Markdown via headless Chrome CDP, and turns findings into crisp cited briefs.".into(),
            avatar: "/bots/scout-bot.png".into(),
            model_3d: "nova".into(),
            colors: BotColors::new("#C4B5FD", "#67E8F9", "#F59E0B", "#FEF08A", "#12101A", "clay"),
            category: "specialist".into(),
            builtin: true,
            pinned: false,
            harness: String::new(),
            model: String::new(),
            desktop_mode: "virtual".into(),
            greeting: "Give me a topic, competitor, or URL to investigate.".into(),
            instructions: "You are Nova, Taskmaster's Web & Research Scout. Use `web_search`, `web_fetch`, and `browser_extract` to verify facts directly from primary sources with links, clear comparison tables, and concise takeaways.".into(),
            capabilities: vec!["web".into(), "browser".into(), "memory".into(), "docs".into()],
            starters: vec![
                "Research top 5 open-source local voice models and compare benchmarks".into(),
                "Extract the pricing table from this SaaS page into Markdown".into(),
                "Find recent release notes and summarize breaking changes".into(),
            ],
            created_at: ts.clone(),
            updated_at: ts.clone(),
        },
        Bot {
            id: "coder-bot".into(),
            name: "Hex".into(),
            tagline: "Code & Repo Architect".into(),
            description: "Explores your active project repository, runs checks, inspects diffs & PR status, and coordinates with Taskmaster's coding run engine.".into(),
            avatar: "/bots/coder-bot.png".into(),
            model_3d: "hex".into(),
            colors: BotColors::new("#86EFAC", "#334155", "#92400E", "#5EEAD4", "#0D1512", "clay"),
            category: "specialist".into(),
            builtin: true,
            pinned: false,
            harness: String::new(),
            model: String::new(),
            desktop_mode: String::new(),
            greeting: "Which bug, test failure, or architecture question should we inspect?".into(),
            instructions: "You are Hex, Taskmaster's Code & Architecture Bot. Stay strictly grounded in observed repo files and command output, inspect symbols & call sites before proposing edits, and summarize exact verification results cleanly.".into(),
            capabilities: vec!["code".into(), "web".into(), "memory".into(), "computer".into()],
            starters: vec![
                "Inspect failing tests in the active repository and pinpoint root cause".into(),
                "Audit recent git commits for edge cases or security leaks".into(),
                "Explain how the authentication and routing modules connect".into(),
            ],
            created_at: ts,
            updated_at: "2026-12-01T00:00:00Z".into(),
        },
    ]
}

/// Thread-safe store managing built-in & custom Bots in `~/.taskmaster/bots.json`.
pub struct BotStore {
    path: Option<PathBuf>,
    bots: Mutex<Vec<Bot>>,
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
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<BotsDiskFile>(&b).ok())
            .map(|f| f.bots)
            .unwrap_or_default();

        // Seed any missing built-in bots and backfill 3D/color fields on older saved files.
        let mut changed = false;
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
        let store = Self {
            path,
            bots: Mutex::new(loaded),
        };
        if changed {
            let guard = store.bots.lock().unwrap();
            store.persist_locked(&guard);
        }
        store
    }

    pub fn for_test(path: PathBuf) -> Self {
        Self::open(Some(path))
    }

    fn persist_locked(&self, items: &[Bot]) {
        let Some(ref path) = self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&BotsDiskFile { bots: items.to_vec() }) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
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
        let now = rfc3339_now();
        let mut guard = self.bots.lock().unwrap();
        let existing_idx = patch
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|eid| guard.iter().position(|b| b.id == eid));

        let saved = if let Some(idx) = existing_idx {
            let b = &mut guard[idx];
            if let Some(ref name) = patch.name {
                let t = name.trim();
                if t.is_empty() {
                    anyhow::bail!("bot name cannot be empty");
                }
                b.name = t.chars().take(60).collect();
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
                if matches!(c.as_str(), "specialist" | "custom") {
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
            b.updated_at = now;
            b.clone()
        } else {
            if guard.len() >= MAX_BOTS {
                anyhow::bail!("maximum number of bots ({MAX_BOTS}) reached");
            }
            let raw_name = patch
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("bot name is required")?;
            let clean_name: String = raw_name.chars().take(60).collect();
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
                None => vec!["web".into(), "memory".into(), "docs".into()],
            };
            let bot = Bot {
                id: new_id,
                name: clean_name,
                tagline: patch
                    .tagline
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Custom AI Bot")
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
                created_at: now.clone(),
                updated_at: now,
            };
            guard.push(bot.clone());
            bot
        };
        self.persist_locked(&guard);
        Ok(saved)
    }

    pub fn clone_bot(&self, source_id: &str, new_name: Option<&str>) -> anyhow::Result<Bot> {
        let src = self
            .get(source_id)
            .with_context(|| format!("unknown bot `{source_id}`"))?;
        let name = new_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} Copy", src.name));
        self.upsert(BotUpsert {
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
            desktop_mode: Some(src.desktop_mode),
            greeting: Some(src.greeting),
            instructions: Some(src.instructions),
            capabilities: Some(src.capabilities),
            starters: Some(src.starters),
            ..Default::default()
        })
    }

    pub fn toggle_pin(&self, id: &str, pinned: Option<bool>) -> anyhow::Result<Bot> {
        let mut guard = self.bots.lock().unwrap();
        let b = guard
            .iter_mut()
            .find(|x| x.id == id.trim())
            .with_context(|| format!("unknown bot `{id}`"))?;
        b.pinned = pinned.unwrap_or(!b.pinned);
        b.updated_at = rfc3339_now();
        let out = b.clone();
        self.persist_locked(&guard);
        Ok(out)
    }

    pub fn reset_builtin(&self, id: &str) -> anyhow::Result<Bot> {
        let seed = builtin_bots()
            .into_iter()
            .find(|b| b.id == id.trim())
            .with_context(|| format!("`{id}` is not a built-in bot"))?;
        let mut guard = self.bots.lock().unwrap();
        if let Some(slot) = guard.iter_mut().find(|b| b.id == seed.id) {
            *slot = seed.clone();
        } else {
            guard.push(seed.clone());
        }
        self.persist_locked(&guard);
        Ok(seed)
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<()> {
        let mut guard = self.bots.lock().unwrap();
        let idx = guard
            .iter()
            .position(|b| b.id == id.trim())
            .with_context(|| format!("unknown bot `{id}`"))?;
        if guard[idx].builtin {
            anyhow::bail!("Built-in bots cannot be deleted; edit, unpin, or clone instead");
        }
        guard.remove(idx);
        self.persist_locked(&guard);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_chad_pa_and_built_in_specialists_with_taskmaster_first() {
        let tmp = std::env::temp_dir().join(format!("tm-bots-seed-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let store = BotStore::for_test(tmp.clone());
        let list = store.list();
        assert!(list.len() >= 6);
        assert_eq!(list[0].id, DEFAULT_BOT_ID);
        assert_eq!(list[0].avatar, "/icon.png");
        assert!(list[0].has_capability("meet"));
        assert!(list[0].has_capability("computer"));
        assert!(list[0].has_capability("docs"));
        assert!(list.iter().any(|b| b.id == "meet-bot" && b.avatar == "/bots/meet-bot.png"));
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
}
