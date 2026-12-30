//! Branching session tree, lossless cross-harness handoff packets, and smart compaction types.
//!
//! Pure domain types and algorithms — zero I/O lives in `tm-core`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// One node in a branching run/session lineage tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionNode {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub root_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_turn: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_checkpoint: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub compactions: usize,
    #[serde(default)]
    pub has_handoff: bool,
}

/// Complete lineage tree rooted at `root_id` focused on `focus_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTree {
    pub root_id: String,
    pub focus_id: String,
    pub nodes: Vec<SessionNode>,
    /// Ordered path from `root_id` down to `focus_id` (inclusive).
    pub ancestors: Vec<String>,
    /// Parent run id -> ordered child run ids.
    pub children: BTreeMap<String, Vec<String>>,
}

impl SessionTree {
    /// Build a branching session tree around `focus_id` from a flat list of nodes.
    pub fn build(mut nodes: Vec<SessionNode>, focus_id: &str) -> Self {
        let by_id: HashMap<String, SessionNode> =
            nodes.iter().cloned().map(|n| (n.id.clone(), n)).collect();

        // Walk upward from focus_id to find true root (cycle-safe).
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = focus_id.to_string();
        while seen.insert(cur.clone()) {
            chain.push(cur.clone());
            match by_id.get(&cur).and_then(|n| n.parent_id.as_ref()) {
                Some(parent) if by_id.contains_key(parent) => cur = parent.clone(),
                _ => break,
            }
        }
        chain.reverse();
        let root_id = chain
            .first()
            .cloned()
            .or_else(|| by_id.get(focus_id).map(|n| n.root_id.clone()))
            .unwrap_or_else(|| focus_id.to_string());

        // Filter nodes belonging to this root family.
        nodes.retain(|n| n.id == root_id || n.root_id == root_id || chain.contains(&n.id));
        nodes.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

        let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for node in &nodes {
            if let Some(parent) = &node.parent_id {
                children.entry(parent.clone()).or_default().push(node.id.clone());
            }
        }

        Self {
            root_id,
            focus_id: focus_id.to_string(),
            nodes,
            ancestors: chain,
            children,
        }
    }
}

/// Structured actionable feedback attachment persisted alongside a note/message and
/// preserved across reloads, retries, edits, and provider handoffs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FeedbackContext {
    Diff {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
        /// `"new"` | `"old"` | `"context"`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        side: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        excerpt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
    },
    Terminal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        excerpt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default)]
        redacted: bool,
    },
    Preview {
        route: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewport: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selector: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        screenshot_data_url: Option<String>,
    },
    Subagent {
        agent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        excerpt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
}

/// Maximum size of a terminal excerpt attached to feedback (keeps prompts bounded).
pub const MAX_TERMINAL_EXCERPT_CHARS: usize = 4_000;

/// Maximum size of a diff/subagent excerpt attached to feedback.
pub const MAX_SNIPPET_EXCERPT_CHARS: usize = 2_400;

/// Redact likely secrets from terminal output and clamp to [`MAX_TERMINAL_EXCERPT_CHARS`].
/// Returns `(sanitized_text, any_secret_redacted)`.
pub fn redact_terminal_secrets(input: &str) -> (String, bool) {
    let mut redacted = false;
    let mut out = String::with_capacity(input.len());

    // First scrub multi-line PEM private key blocks.
    let mut in_pem = false;
    for line in input.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----") {
            in_pem = true;
            redacted = true;
            out.push_str("[REDACTED PRIVATE KEY]\n");
            continue;
        }
        if in_pem {
            if trimmed.starts_with("-----END ") && trimmed.contains("PRIVATE KEY-----") {
                in_pem = false;
            }
            continue;
        }
        let (clean_line, line_hit) = redact_line_secrets(line);
        if line_hit {
            redacted = true;
        }
        out.push_str(&clean_line);
    }

    // Clamp keeping the tail (errors appear at the bottom of terminal output).
    let char_count = out.chars().count();
    if char_count > MAX_TERMINAL_EXCERPT_CHARS {
        let keep = MAX_TERMINAL_EXCERPT_CHARS.saturating_sub(16);
        let tail: String = out.chars().skip(char_count - keep).collect();
        out = format!("...[truncated]\n{tail}");
    }
    (out, redacted)
}

fn line_may_have_secret(bytes: &[u8]) -> bool {
    let len = bytes.len();
    if len < 6 {
        return false;
    }
    let mut has_sep = false;
    let mut has_key_hint = false;
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        match b {
            b'=' => has_sep = true,
            b':' => {
                has_sep = true;
                if i + 3 < len
                    && bytes[i + 1] == b'/'
                    && bytes[i + 2] == b'/'
                    && bytes[i + 3..].contains(&b'@')
                {
                    return true;
                }
            }
            b'B' | b'b' => {
                if (i + 7 <= len
                    && matches!(&bytes[i..i + 7], b"Bearer " | b"bearer " | b"BEARER "))
                    || (i + 6 <= len
                        && matches!(&bytes[i..i + 6], b"Basic " | b"basic " | b"BASIC "))
                {
                    return true;
                }
            }
            b's' => {
                if i + 3 <= len && matches!(&bytes[i + 1..i + 3], b"k-" | b"k_") {
                    return true;
                }
                if !has_key_hint && i + 4 <= len && bytes[i..i + 4].eq_ignore_ascii_case(b"SECR") {
                    has_key_hint = true;
                }
            }
            b'S' => {
                if !has_key_hint && i + 4 <= len && bytes[i..i + 4].eq_ignore_ascii_case(b"SECR") {
                    has_key_hint = true;
                }
            }
            b'g' => {
                if (i + 4 <= len
                    && matches!(&bytes[i + 1..i + 4], b"hp_" | b"ho_" | b"hu_" | b"hs_"))
                    || (i + 11 <= len && &bytes[i + 1..i + 11] == b"ithub_pat_")
                {
                    return true;
                }
            }
            b'x' => {
                if i + 5 <= len && matches!(&bytes[i + 1..i + 5], b"oxb-" | b"oxp-" | b"oxa-") {
                    return true;
                }
            }
            b'A' => {
                if i + 4 <= len && matches!(&bytes[i + 1..i + 4], b"Iza" | b"KIA" | b"SIA") {
                    return true;
                }
                if !has_key_hint
                    && i + 4 <= len
                    && (bytes[i..i + 4].eq_ignore_ascii_case(b"API_")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"APIK")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"ACCE")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"AUTH"))
                {
                    has_key_hint = true;
                }
            }
            b'a' => {
                if !has_key_hint
                    && i + 4 <= len
                    && (bytes[i..i + 4].eq_ignore_ascii_case(b"API_")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"APIK")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"ACCE")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"AUTH"))
                {
                    has_key_hint = true;
                }
            }
            b't' => {
                if i + 7 <= len && &bytes[i + 1..i + 7] == b"m-tok-" {
                    return true;
                }
                if !has_key_hint && i + 4 <= len && bytes[i..i + 4].eq_ignore_ascii_case(b"TOKE") {
                    has_key_hint = true;
                }
            }
            b'T' => {
                if !has_key_hint && i + 4 <= len && bytes[i..i + 4].eq_ignore_ascii_case(b"TOKE") {
                    has_key_hint = true;
                }
            }
            b'P' | b'p' => {
                if !has_key_hint
                    && i + 4 <= len
                    && (bytes[i..i + 4].eq_ignore_ascii_case(b"PASS")
                        || bytes[i..i + 4].eq_ignore_ascii_case(b"PRIV"))
                {
                    has_key_hint = true;
                }
            }
            _ => {}
        }
        if has_sep && has_key_hint {
            return true;
        }
        i += 1;
    }
    false
}

fn redact_line_secrets<'a>(line: &'a str) -> (Cow<'a, str>, bool) {
    if !line_may_have_secret(line.as_bytes()) {
        return (Cow::Borrowed(line), false);
    }
    let mut redacted = false;
    let mut result = line.to_string();

    // 1. Authorization schemes: Bearer <tok>, Basic <tok>
    for scheme in ["Bearer ", "bearer ", "BEARER ", "Basic ", "basic ", "BASIC "] {
        let mut search_from = 0;
        while let Some(pos) = result[search_from..].find(scheme) {
            let start = search_from + pos + scheme.len();
            let end = result[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
                .map(|i| start + i)
                .unwrap_or(result.len());
            let token = &result[start..end];
            if token.len() >= 6 && token != "[REDACTED]" {
                result.replace_range(start..end, "[REDACTED]");
                redacted = true;
                search_from = start + "[REDACTED]".len();
            } else {
                search_from = end;
            }
        }
    }

    // 2. URL embedded credentials: scheme://user:pass@host
    let mut url_from = 0;
    while let Some(pos) = result[url_from..].find("://") {
        let after = url_from + pos + 3;
        let seg_end = result[after..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ','))
            .map(|i| after + i)
            .unwrap_or(result.len());
        let segment = &result[after..seg_end];
        if let Some(at) = segment.find('@') {
            let creds = &segment[..at];
            if creds.contains(':') && creds != "[REDACTED]" {
                result.replace_range(after..after + at, "[REDACTED]");
                redacted = true;
                url_from = after + "[REDACTED]".len() + 1;
                continue;
            }
        }
        url_from = seg_end;
    }

    // 3. Well-known API key / token prefixes
    let prefixes = [
        "sk-proj-",
        "sk-ant-",
        "sk-live-",
        "sk-test-",
        "sk_live_",
        "sk_test_",
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "AIza",
        "AKIA",
        "ASIA",
        "tm-tok-",
    ];
    for prefix in prefixes {
        let mut from = 0;
        while let Some(pos) = result[from..].find(prefix) {
            let start = from + pos;
            let boundary_ok = start == 0
                || !result[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if !boundary_ok {
                from = start + prefix.len();
                continue;
            }
            let end = result[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
                .map(|i| start + i)
                .unwrap_or(result.len());
            if end - start >= prefix.len() + 8 {
                result.replace_range(start..end, "[REDACTED]");
                redacted = true;
                from = start + "[REDACTED]".len();
            } else {
                from = end;
            }
        }
    }

    // 4. KEY=VALUE / KEY: VALUE assignments for secret-looking env/header names
    let sensitive_keys = [
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "PRIVATE_KEY",
        "ACCESS_KEY",
        "CLIENT_SECRET",
        "AUTH_HEADER",
        "AUTHORIZATION",
    ];
    let upper = result.to_ascii_uppercase();
    for key in sensitive_keys {
        let mut from = 0;
        while let Some(pos) = upper[from..].find(key) {
            let key_end = from + pos + key.len();
            if key_end >= result.len() {
                break;
            }
            // Advance past remaining identifier chars (e.g., OPENAI_API_KEY)
            let rest = &result[key_end..];
            let id_extra = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .unwrap_or(rest.len());
            let sep_idx = key_end + id_extra;
            if sep_idx >= result.len() {
                break;
            }
            let sep_rest = &result[sep_idx..];
            let trimmed_ws = sep_rest.trim_start_matches([' ', '\t']);
            let ws_len = sep_rest.len() - trimmed_ws.len();
            let sep_char = trimmed_ws.chars().next();
            if !matches!(sep_char, Some('=') | Some(':')) {
                from = sep_idx + 1;
                continue;
            }
            let val_start_raw = sep_idx + ws_len + 1;
            let after_sep = &result[val_start_raw..];
            let val_ws = after_sep.len() - after_sep.trim_start_matches([' ', '\t']).len();
            let val_start = val_start_raw + val_ws;
            if val_start >= result.len() {
                break;
            }
            let quote = result[val_start..].chars().next().filter(|c| matches!(c, '"' | '\''));
            let (inner_start, val_end) = if let Some(q) = quote {
                let is = val_start + 1;
                let ie = result[is..].find(q).map(|i| is + i).unwrap_or_else(|| {
                    result[is..].find(['\r', '\n']).map(|i| is + i).unwrap_or(result.len())
                });
                (is, ie)
            } else {
                let ie = result[val_start..]
                    .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')'))
                    .map(|i| val_start + i)
                    .unwrap_or(result.len());
                (val_start, ie)
            };
            let val = result[inner_start..val_end].trim();
            if val.len() >= 4
                && val != "[REDACTED]"
                && !val.starts_with("Bearer [REDACTED]")
                && !val.starts_with('$')
            {
                result.replace_range(inner_start..val_end, "[REDACTED]");
                redacted = true;
                break; // Re-scanning upper after mutation could skew indices; line is scrubbed.
            }
            from = val_end;
        }
        if redacted {
            break;
        }
    }

    if redacted {
        (Cow::Owned(result), true)
    } else {
        (Cow::Borrowed(line), false)
    }
}

impl FeedbackContext {
    /// Sanitize secret values (for terminal excerpts) and bound excerpt sizes before persisting.
    pub fn sanitize(self) -> Self {
        match self {
            FeedbackContext::Terminal {
                terminal_id,
                run_id,
                worker_id,
                repo_id,
                repo_name,
                cwd,
                excerpt,
                note,
                redacted: already,
            } => {
                let (clean, hit) = redact_terminal_secrets(&excerpt);
                let note = note.map(|n| {
                    let (cn, _) = redact_terminal_secrets(&n);
                    cn
                });
                FeedbackContext::Terminal {
                    terminal_id,
                    run_id,
                    worker_id,
                    repo_id,
                    repo_name,
                    cwd,
                    excerpt: clean,
                    note,
                    redacted: already || hit,
                }
            }
            FeedbackContext::Diff {
                path,
                repo_id,
                repo_name,
                revision,
                side,
                start_line,
                end_line,
                excerpt,
                note,
                owner,
            } => FeedbackContext::Diff {
                path,
                repo_id,
                repo_name,
                revision,
                side,
                start_line,
                end_line,
                excerpt: excerpt.map(|s| clamp_chars(&s, MAX_SNIPPET_EXCERPT_CHARS)),
                note,
                owner,
            },
            FeedbackContext::Subagent {
                agent_id,
                label,
                excerpt,
                link,
            } => FeedbackContext::Subagent {
                agent_id,
                label,
                excerpt: excerpt.map(|s| clamp_chars(&s, MAX_SNIPPET_EXCERPT_CHARS)),
                link,
            },
            other => other,
        }
    }

    /// Format this attachment into concise, structured text for an agent prompt or handoff.
    pub fn format_for_prompt(&self) -> String {
        match self {
            FeedbackContext::Diff {
                path,
                repo_id,
                repo_name,
                revision,
                side,
                start_line,
                end_line,
                excerpt,
                note,
                owner,
            } => {
                let range = match (start_line, end_line) {
                    (Some(s), Some(e)) if e > s => format!(":{s}-{e}"),
                    (Some(s), _) => format!(":{s}"),
                    _ => String::new(),
                };
                let mut meta = Vec::new();
                if let Some(rn) = repo_name.as_deref().or(repo_id.as_deref()).filter(|s| !s.is_empty()) {
                    meta.push(format!("repo={rn}"));
                }
                if let Some(side) = side.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("side={side}"));
                }
                if let Some(rev) = revision.as_deref().filter(|s| !s.is_empty()) {
                    let short: String = rev.chars().take(12).collect();
                    meta.push(format!("rev={short}"));
                }
                if let Some(owner) = owner.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("owner={owner}"));
                }
                let meta_str = if meta.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", meta.join(", "))
                };
                let mut out = format!("[Diff] {path}{range}{meta_str}");
                if let Some(note) = note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push_str(&format!("\nNote: {note}"));
                }
                if let Some(excerpt) = excerpt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push_str(&format!("\n```diff\n{excerpt}\n```"));
                }
                out
            }
            FeedbackContext::Terminal {
                terminal_id,
                run_id,
                worker_id,
                repo_id,
                repo_name,
                cwd,
                excerpt,
                note,
                redacted,
            } => {
                let mut meta = Vec::new();
                if let Some(rn) = repo_name.as_deref().or(repo_id.as_deref()).filter(|s| !s.is_empty()) {
                    meta.push(format!("repo={rn}"));
                }
                if let Some(cwd) = cwd.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("cwd={cwd}"));
                }
                if let Some(wid) = worker_id.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("worker={wid}"));
                } else if let Some(rid) = run_id.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("run={rid}"));
                }
                if let Some(tid) = terminal_id.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("term={tid}"));
                }
                if *redacted {
                    meta.push("secrets-redacted".into());
                }
                let meta_str = if meta.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", meta.join(", "))
                };
                let mut out = format!("[Terminal]{meta_str}");
                if let Some(note) = note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push_str(&format!("\nNote: {note}"));
                }
                if !excerpt.trim().is_empty() {
                    out.push_str(&format!("\n```text\n{}\n```", excerpt.trim()));
                }
                out
            }
            FeedbackContext::Preview {
                route,
                viewport,
                selector,
                note,
                owner,
                source_file,
                screenshot_data_url,
            } => {
                let mut meta = Vec::new();
                if let Some(vp) = viewport.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("viewport={vp}"));
                }
                if let Some(sel) = selector.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("selector={sel}"));
                }
                if let Some(sf) = source_file.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("file={sf}"));
                }
                if let Some(owner) = owner.as_deref().filter(|s| !s.is_empty()) {
                    meta.push(format!("owner={owner}"));
                }
                if screenshot_data_url.as_deref().is_some_and(|s| !s.is_empty()) {
                    meta.push("screenshot-attached".into());
                }
                let meta_str = if meta.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", meta.join(", "))
                };
                let mut out = format!("[Preview] {route}{meta_str}");
                if let Some(note) = note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push_str(&format!("\nNote: {note}"));
                }
                out
            }
            FeedbackContext::Subagent {
                agent_id,
                label,
                excerpt,
                link,
            } => {
                let title = label.as_deref().filter(|s| !s.is_empty()).unwrap_or(agent_id);
                let mut out = format!("[Subagent] {title} ({agent_id})");
                if let Some(link) = link.as_deref().filter(|s| !s.is_empty()) {
                    out.push_str(&format!(" link={link}"));
                }
                if let Some(excerpt) = excerpt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push_str(&format!("\nOutput:\n{excerpt}"));
                }
                out
            }
        }
    }
}

fn clamp_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(14)).collect();
        out.push_str("\n...[truncated]");
        out
    }
}

/// Pending (undelivered) user feedback preserved inside a [`HandoffPacket`] when switching providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingFeedback {
    pub id: String,
    pub to: String,
    pub text: String,
    #[serde(default)]
    pub queued: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context: Vec<FeedbackContext>,
}

/// Lossless, provider-neutral handoff packet compiled when switching harnesses or forking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPacket {
    #[serde(default = "default_packet_version")]
    pub version: u32,
    pub from: BTreeMap<String, String>,
    pub to: BTreeMap<String, String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub open_files: Vec<String>,
    #[serde(default)]
    pub diff_stat: String,
    #[serde(default)]
    pub open_failures: Vec<String>,
    #[serde(default)]
    pub recent_turns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_feedback: Vec<PendingFeedback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// Multi-repo worktree/base/branch scopes preserved across provider switches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multi_repo_context: Vec<String>,
    /// `"context_handoff"` when switching provider/harness vs `"session_resume"` when resuming the same provider.
    #[serde(default = "default_handoff_mode")]
    pub handoff_mode: String,
    #[serde(default)]
    pub token_estimate: usize,
    pub created_at: String,
}

fn default_handoff_mode() -> String {
    "context_handoff".into()
}

fn default_packet_version() -> u32 {
    1
}

/// Record of one smart context compaction pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionSnapshot {
    pub id: String,
    pub turn_index: usize,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub saved_tokens: usize,
    pub summary: String,
    #[serde(default)]
    pub preserved_facts: Vec<String>,
    pub dropped_entries: usize,
    pub created_at: String,
}

/// Compact older transcript lines while preserving concrete decisions, file paths, errors,
/// and the `keep_recent` most recent entries verbatim.
pub fn compact_transcript_entries(
    entries: &[String],
    keep_recent: usize,
    max_summary_chars: usize,
) -> (String, Vec<String>, usize) {
    if entries.len() <= keep_recent {
        return (String::new(), Vec::new(), 0);
    }
    let split = entries.len() - keep_recent;
    let older = &entries[..split];
    let mut facts = Vec::new();
    let mut seen = HashSet::new();

    for line in older {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let high_signal = lower.contains("error")
            || lower.contains("failed")
            || lower.contains("fixed")
            || lower.contains("decid")
            || lower.contains("contract")
            || lower.contains("schema")
            || lower.contains("api")
            || lower.contains("test")
            || lower.contains(".rs")
            || lower.contains(".ts")
            || lower.contains(".tsx");
        if high_signal {
            let compact: String = trimmed
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(180)
                .collect();
            if seen.insert(compact.clone()) && facts.len() < 16 {
                facts.push(compact);
            }
        }
    }

    if facts.is_empty() {
        for line in older.iter().take(6) {
            let compact: String = line
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            if !compact.is_empty() && seen.insert(compact.clone()) {
                facts.push(compact);
            }
        }
    }

    let mut summary = format!(
        "Compacted {} earlier transcript entries into {} preserved facts:\n",
        split,
        facts.len()
    );
    for fact in &facts {
        let next = format!("- {fact}\n");
        if summary.len() + next.len() > max_summary_chars {
            break;
        }
        summary.push_str(&next);
    }
    (summary, facts, split)
}

/// Rough token estimator (~4 chars per token).
pub fn estimate_tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tree_computes_root_ancestors_and_children() {
        let nodes = vec![
            SessionNode {
                id: "run-root".into(),
                parent_id: None,
                root_id: "run-root".into(),
                fork_turn: None,
                fork_checkpoint: None,
                label: "Root".into(),
                harness: "claude".into(),
                model: None,
                phase: "done".into(),
                created_at: "2026-12-07T00:00:00Z".into(),
                compactions: 1,
                has_handoff: false,
            },
            SessionNode {
                id: "run-a".into(),
                parent_id: Some("run-root".into()),
                root_id: "run-root".into(),
                fork_turn: Some(2),
                fork_checkpoint: Some("abc123".into()),
                label: "Branch A".into(),
                harness: "codex".into(),
                model: Some("gpt-5".into()),
                phase: "building".into(),
                created_at: "2026-12-07T00:05:00Z".into(),
                compactions: 0,
                has_handoff: true,
            },
            SessionNode {
                id: "run-a1".into(),
                parent_id: Some("run-a".into()),
                root_id: "run-root".into(),
                fork_turn: Some(4),
                fork_checkpoint: Some("def456".into()),
                label: "Leaf A1".into(),
                harness: "grok".into(),
                model: None,
                phase: "done".into(),
                created_at: "2026-12-07T00:10:00Z".into(),
                compactions: 0,
                has_handoff: false,
            },
        ];
        let tree = SessionTree::build(nodes, "run-a1");
        assert_eq!(tree.root_id, "run-root");
        assert_eq!(tree.ancestors, vec!["run-root", "run-a", "run-a1"]);
        assert_eq!(tree.children.get("run-root"), Some(&vec!["run-a".to_string()]));
        assert_eq!(tree.children.get("run-a"), Some(&vec!["run-a1".to_string()]));
    }

    #[test]
    fn compact_transcript_keeps_high_signal_facts() {
        let entries = vec![
            "Started exploring repository".into(),
            "Decided to lock API schema in src/api.rs".into(),
            "Test failed with error in crates/tm-core/src/run.rs".into(),
            "Fixed compilation error in run.rs".into(),
            "Final verification passed".into(),
            "Ready for review".into(),
        ];
        let (summary, facts, dropped) = compact_transcript_entries(&entries, 2, 2000);
        assert_eq!(dropped, 4);
        assert!(facts.len() >= 2);
        assert!(summary.contains("src/api.rs"));
    }

    #[test]
    fn terminal_secret_redaction_strips_tokens_urls_and_env_secrets() {
        let raw = concat!(
            "Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.secret\n",
            "OPENAI_API_KEY=sk-proj-1234567890abcdef1234567890\n",
            "DATABASE_URL=postgres://admin:superpass123@db.internal:5432/app\n",
            "GH=ghp_abcdefghijklmnopqrstuvwxyz1234567890\n",
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA12345\n-----END RSA PRIVATE KEY-----\n",
            "Error: test failed at src/app.tsx:42\n"
        );
        let (clean, redacted) = redact_terminal_secrets(raw);
        assert!(redacted);
        assert!(!clean.contains("eyJhbGci"));
        assert!(!clean.contains("sk-proj-123456"));
        assert!(!clean.contains("superpass123"));
        assert!(!clean.contains("ghp_abcdef"));
        assert!(!clean.contains("MIIEowIBAAKCAQEA"));
        assert!(clean.contains("Error: test failed at src/app.tsx:42"));
    }
}
