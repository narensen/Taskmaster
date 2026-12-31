//! Pull the JSON an agent was told to reply with out of its prose.

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tm_core::{ContractFile, DraftEntry, EntryKind, Estimate, Finding, PagePlan, PhaseSketch, Plan, ProjectKind, ResearchNote};

#[derive(Deserialize)]
struct RawPlan {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default, alias = "overview")]
    summary: String,
    #[serde(default)]
    contracts: Vec<ContractFile>,
    /// Planners write `units` or `workers`; `pages` is still read.
    #[serde(default, alias = "units", alias = "workers")]
    pages: Vec<PagePlan>,
    #[serde(default)]
    estimate: Option<Estimate>,
    #[serde(default)]
    dictionary: Vec<RawEntry>,
    #[serde(default)]
    design: Value,
    #[serde(default)]
    phases: Vec<Value>,
    #[serde(default)]
    research: Vec<Value>,
}

/// A phase of the sketch as a planner wrote it: lists or text are both read, and a phase
/// with no goal is dropped rather than failing the plan.
fn phase_of(value: &Value, index: usize) -> Option<PhaseSketch> {
    let text = |key: &str| match &value[key] {
        Value::String(s) => s.trim().to_string(),
        Value::Array(items) => items.iter().filter_map(|i| i.as_str().map(str::trim).map(str::to_string)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    let goal = [text("goal"), text("summary"), text("title")].into_iter().find(|t| !t.is_empty())?;
    let id = [text("id"), text("name")].into_iter().find(|t| !t.is_empty()).unwrap_or_else(|| format!("phase-{}", index + 1));
    let delivers = match &value["delivers"] {
        Value::Array(items) => items.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        Value::String(s) => s.split([',', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
        _ => Vec::new(),
    };
    Some(PhaseSketch { id, goal, delivers, interfaces: text("interfaces"), test: text("test"), needs: text("needs") })
}

/// A dictionary item as a planner wrote it. An unknown `kind` is read as a hint rather than
/// throwing the whole plan away.
#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    key: String,
    #[serde(default)]
    kind: Value,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    stack: String,
}

impl RawEntry {
    fn entry(self) -> DraftEntry {
        let kind = serde_json::from_value::<EntryKind>(self.kind).unwrap_or(EntryKind::Hint);
        DraftEntry { key: self.key, kind, summary: self.summary, content: self.content, stack: self.stack }
    }
}

/// The kind a plan names, or, when it names none, the one its units imply: routes, a design
/// or web files mean web; anything else is a library.
fn plan_kind(named: Option<&str>, pages: &[PagePlan], contracts: &[ContractFile], design: &str) -> ProjectKind {
    if let Some(kind) = named.and_then(ProjectKind::parse) {
        return kind;
    }
    const WEB: [&str; 7] = [".html", ".css", ".tsx", ".jsx", ".vue", ".svelte", "app/"];
    let routed = pages.iter().any(|p| p.route.trim().starts_with('/'));
    let web_files = contracts.iter().map(|c| c.path.as_str()).chain(pages.iter().map(|p| p.owned_glob.as_str())).any(|t| WEB.iter().any(|w| t.contains(w)));
    if routed || !design.trim().is_empty() || web_files { ProjectKind::Web } else { ProjectKind::Library }
}

/// The planner's design spec as text. Models write it as a string or as an object of
/// sections (`{"palette": "...", "a11y": ["...", "..."]}`); both become `section: text` lines.
fn design_text(value: &Value) -> String {
    fn flat(value: &Value) -> String {
        match value {
            Value::String(s) => s.trim().to_string(),
            Value::Array(items) => items.iter().map(flat).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("; "),
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| format!("{k} {}", flat(v)))
                .collect::<Vec<_>>()
                .join("; "),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| (k, flat(v)))
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("- {k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n"),
        other => flat(other),
    }
}

/// The last complete JSON value in `text` that opens with `open` and ends at the last `close`.
/// Agents wrap answers in fences and sentences; the braces in the prose come first and fail
/// to parse, so the first opening bracket that *does* parse through the end is the value.
fn last_json(text: &str, open: char, close: char) -> Option<Value> {
    let end = text.rfind(close)?;
    let slice = &text[..=end];
    slice.char_indices().filter(|(_, c)| *c == open).find_map(|(start, _)| serde_json::from_str(&slice[start..]).ok())
}

/// Extract markdown fenced code block bodies (outermost to innermost, returned last-to-first).
fn extract_fenced_blocks(text: &str) -> Vec<(bool, String)> {
    let mut blocks: Vec<(bool, String)> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_ascii_lowercase();
            let is_json_fence = lang.is_empty() || lang == "json" || lang == "json5" || lang == "jsonc";
            let start = i + 1;
            let mut end = lines.len();
            let mut j = start;
            while j < lines.len() {
                if lines[j].trim_start().starts_with("```") {
                    end = j;
                    break;
                }
                j += 1;
            }
            if end > start {
                blocks.push((is_json_fence, lines[start..end].join("\n")));
            }
            i = if end < lines.len() { end + 1 } else { lines.len() };
        } else {
            i += 1;
        }
    }
    blocks.reverse();
    blocks
}

/// Skip ASCII whitespace and JSON5/JS comments (`// ...` and `/* ... */`).
fn skip_ws_and_comments(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_start();
        if let Some(rest) = trimmed.strip_prefix("//") {
            match rest.find('\n') {
                Some(nl) => s = &rest[nl + 1..],
                None => return "",
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("/*") {
            match rest.find("*/") {
                Some(end) => s = &rest[end + 2..],
                None => return "",
            }
            continue;
        }
        return trimmed;
    }
}

/// True when `slice` begins with `{` followed by plausible JSON/JSON5 object syntax (not prose like `{this}`).
fn looks_like_json_object_start(slice: &str) -> bool {
    let Some(rest) = slice.strip_prefix('{') else {
        return false;
    };
    let rest = skip_ws_and_comments(rest);
    if rest.is_empty() {
        return false;
    }
    let first = rest.chars().next().unwrap();
    if matches!(first, '}' | '"' | '\'' | '\u{201C}' | '\u{201D}') {
        return true;
    }
    if first.is_ascii_alphabetic() || first == '_' || first == '$' {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '-'))
            .unwrap_or(rest.len());
        let after = skip_ws_and_comments(&rest[end..]);
        if after.starts_with(':') {
            return true;
        }
    }
    false
}

/// Find the outermost balanced `{ ... }` span starting at byte 0 (tracking double-quoted strings loosely).
fn balanced_object_end(slice: &str) -> Option<usize> {
    if !slice.starts_with('{') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (idx, ch) in slice.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx + ch.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

/// Extract candidate JSON object substrings from a model reply, ordered most-likely first.
fn json_object_candidates(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |s: &str| {
        let trimmed = s.trim();
        if !trimmed.is_empty() && !out.iter().any(|have| have == trimmed) {
            out.push(trimmed.to_string());
        }
    };

    // 1. Markdown fenced blocks (last to first).
    for (is_json_fence, body) in extract_fenced_blocks(text) {
        if let Some(start) = body.find('{') {
            let tail = &body[start..];
            let slice = match tail.rfind('}') {
                Some(end) => &tail[..=end],
                None => tail,
            };
            if is_json_fence || looks_like_json_object_start(slice) {
                push_unique(slice);
            }
        }
    }

    // 2. Unwrapped text: strip an outer fence if the entire reply is wrapped in one.
    let trimmed = text.trim();
    let unwrapped = if let Some(after_open) = trimmed.strip_prefix("```") {
        let body = after_open.split_once('\n').map_or(after_open, |(_, rest)| rest);
        body.trim_end().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };

    if let Some(first_brace) = unwrapped.find('{') {
        let from_first = &unwrapped[first_brace..];
        if let Some(last_close) = from_first.rfind('}') {
            let outer = &from_first[..=last_close];
            if looks_like_json_object_start(outer) || outer.contains("\":") {
                push_unique(outer);
                if let Some(bal_end) = balanced_object_end(outer)
                    && bal_end < outer.len()
                {
                    push_unique(&outer[..bal_end]);
                }
            }
            // If prose before the JSON contained a brace like `{foo}`, locate the first `{`
            // that actually starts a JSON object.
            if !looks_like_json_object_start(outer) {
                for (offset, ch) in outer.char_indices() {
                    if ch == '{' && offset > 0 && looks_like_json_object_start(&outer[offset..]) {
                        let sub = &outer[offset..];
                        push_unique(sub);
                        if let Some(bal_end) = balanced_object_end(sub)
                            && bal_end < sub.len()
                        {
                            push_unique(&sub[..bal_end]);
                        }
                        break;
                    }
                }
            }
        } else if looks_like_json_object_start(from_first) {
            // Truncated JSON object with no closing `}` yet.
            push_unique(from_first);
        }
    }

    out
}

/// Extract the best raw JSON object candidate from a reply (for `ask_repair` when local repair fails).
pub fn extract_json_object_candidate(text: &str) -> Option<String> {
    json_object_candidates(text).into_iter().next()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Object,
    Array,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseState {
    Value,
    KeyOrEnd,
    Colon,
    CommaOrEnd,
}

/// Check if `rest` (already trimmed of leading whitespace/comments) begins a plausible JSON object key followed by `:`.
fn looks_like_object_key(rest: &str, allow_json5: bool) -> bool {
    let Some(first) = rest.chars().next() else {
        return false;
    };
    if matches!(first, '"' | '\u{201C}' | '\u{201D}') {
        let mut i = first.len_utf8();
        let bytes = rest.as_bytes();
        let mut escaped = false;
        let mut chars_seen = 0usize;
        while i < bytes.len() && chars_seen < 160 {
            let ch = rest[i..].chars().next().unwrap();
            i += ch.len_utf8();
            chars_seen += 1;
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '\n' || ch == '\r' {
                return false;
            }
            if ch == '"' || (first != '"' && ch == '\u{201D}') {
                let after = skip_ws_and_comments(&rest[i..]);
                return after.starts_with(':');
            }
        }
        return false;
    }
    if allow_json5 && matches!(first, '\'' | '\u{2018}' | '\u{2019}') {
        let mut i = first.len_utf8();
        let mut escaped = false;
        let mut chars_seen = 0usize;
        while i < rest.len() && chars_seen < 160 {
            let ch = rest[i..].chars().next().unwrap();
            i += ch.len_utf8();
            chars_seen += 1;
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '\n' || ch == '\r' {
                return false;
            }
            if ch == '\'' || (first != '\'' && ch == '\u{2019}') {
                let after = skip_ws_and_comments(&rest[i..]);
                return after.starts_with(':');
            }
        }
        return false;
    }
    if allow_json5 && (first.is_ascii_alphabetic() || first == '_' || first == '$') {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '-'))
            .unwrap_or(rest.len());
        let after = skip_ws_and_comments(&rest[end..]);
        return after.starts_with(':');
    }
    false
}

/// Check if what follows a closing `}` or `]` is plausible given the parent container on `stack`.
fn valid_after_container_close(after: &str, stack: &[Container], allow_json5: bool) -> bool {
    if stack.len() <= 1 {
        return after.is_empty();
    }
    let parent = stack[stack.len() - 2];
    match parent {
        Container::Object => {
            if after.starts_with('}') {
                return true;
            }
            if let Some(after_comma) = after.strip_prefix(',') {
                let next = skip_ws_and_comments(after_comma);
                return next.starts_with('}') || looks_like_object_key(next, allow_json5);
            }
            false
        }
        Container::Array => {
            if after.starts_with(']') {
                return true;
            }
            if let Some(after_comma) = after.strip_prefix(',') {
                let next = skip_ws_and_comments(after_comma);
                return next.starts_with(']') || looks_like_array_value_start(next, allow_json5);
            }
            false
        }
    }
}

/// Check if `rest` (trimmed of ws/comments) begins a plausible JSON array element value.
fn looks_like_array_value_start(rest: &str, allow_json5: bool) -> bool {
    let Some(first) = rest.chars().next() else {
        return false;
    };
    if matches!(first, '{' | '[' | '-' | '0'..='9') {
        return true;
    }
    for kw in ["true", "false", "null"] {
        if let Some(tail) = rest.strip_prefix(kw) {
            let next_ok = tail
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || matches!(c, ',' | ']' | '}' | '/'));
            if next_ok {
                return true;
            }
        }
    }
    if matches!(first, '"' | '\u{201C}' | '\u{201D}')
        || (allow_json5 && matches!(first, '\'' | '\u{2018}' | '\u{2019}'))
    {
        // Confirm the next quoted token is actually a JSON element (followed by `,` or `]`),
        // not a pair of unescaped quotes embedded inside a single string like `"say "hi", "bye" now"`.
        let mut i = first.len_utf8();
        let mut escaped = false;
        while i < rest.len() {
            let ch = rest[i..].chars().next().unwrap();
            i += ch.len_utf8();
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '\n' || ch == '\r' {
                return false;
            }
            let closes = match first {
                '"' => ch == '"',
                '\u{201C}' | '\u{201D}' => ch == '"' || ch == '\u{201D}',
                '\'' => ch == '\'',
                '\u{2018}' | '\u{2019}' => ch == '\'' || ch == '\u{2019}',
                _ => false,
            };
            if closes {
                let after = skip_ws_and_comments(&rest[i..]);
                return after.starts_with(',') || after.starts_with(']');
            }
        }
        return false;
    }
    false
}

/// Decide whether an unescaped quote at `pos_after_quote` validly terminates the current JSON string,
/// or is an unescaped interior quote that must be escaped as `\"`.
fn is_valid_string_close(
    input: &str,
    pos_after_quote: usize,
    expecting_key: bool,
    stack: &[Container],
    allow_json5: bool,
) -> bool {
    let rest = skip_ws_and_comments(&input[pos_after_quote..]);
    if expecting_key {
        return rest.starts_with(':');
    }
    match stack.last() {
        Some(Container::Object) => {
            if let Some(after_brace) = rest.strip_prefix('}') {
                return valid_after_container_close(skip_ws_and_comments(after_brace), stack, allow_json5);
            }
            if let Some(after_comma) = rest.strip_prefix(',') {
                let next = skip_ws_and_comments(after_comma);
                if let Some(after_brace) = next.strip_prefix('}') {
                    return valid_after_container_close(skip_ws_and_comments(after_brace), stack, allow_json5);
                }
                return looks_like_object_key(next, allow_json5);
            }
            false
        }
        Some(Container::Array) => {
            if let Some(after_bracket) = rest.strip_prefix(']') {
                return valid_after_container_close(skip_ws_and_comments(after_bracket), stack, allow_json5);
            }
            if let Some(after_comma) = rest.strip_prefix(',') {
                let next = skip_ws_and_comments(after_comma);
                if let Some(after_bracket) = next.strip_prefix(']') {
                    return valid_after_container_close(skip_ws_and_comments(after_bracket), stack, allow_json5);
                }
                return looks_like_array_value_start(next, allow_json5);
            }
            false
        }
        None => rest.is_empty(),
    }
}

fn push_escaped_control(out: &mut String, ch: char) {
    match ch {
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        '\u{0008}' => out.push_str("\\b"),
        '\u{000C}' => out.push_str("\\f"),
        c => {
            use std::fmt::Write as _;
            let _ = write!(out, "\\u{:04x}", c as u32);
        }
    }
}

/// Deterministic, single-pass local JSON repair:
/// - strips `//` and `/* ... */` comments outside strings
/// - converts smart/curly quotes used as JSON delimiters
/// - removes trailing commas before `}` and `]`
/// - escapes raw newlines/tabs/control chars inside strings
/// - escapes invalid backslash escapes inside strings (e.g. `\d`, `\'`)
/// - escapes unescaped interior double quotes inside string values using structural lookahead
/// - when `allow_json5` is true, also converts single-quoted strings and unquoted object keys.
fn repair_json(input: &str, allow_json5: bool) -> String {
    let mut out = String::with_capacity(input.len() + 64);
    let mut stack: Vec<Container> = Vec::new();
    let mut state = ParseState::Value;
    let mut i = 0usize;

    while i < input.len() {
        let ch = input[i..].chars().next().unwrap();

        if ch.is_whitespace() {
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        // Line comment outside string.
        if input[i..].starts_with("//") {
            match input[i + 2..].find('\n') {
                Some(nl) => {
                    out.push('\n');
                    i += 2 + nl + 1;
                }
                None => break,
            }
            continue;
        }
        // Block comment outside string.
        if input[i..].starts_with("/*") {
            match input[i + 2..].find("*/") {
                Some(end) => i += 2 + end + 2,
                None => break,
            }
            continue;
        }

        match ch {
            '{' => {
                out.push('{');
                stack.push(Container::Object);
                state = ParseState::KeyOrEnd;
                i += 1;
            }
            '}' => {
                out.push('}');
                if matches!(stack.last(), Some(Container::Object)) {
                    stack.pop();
                }
                state = ParseState::CommaOrEnd;
                i += 1;
            }
            '[' => {
                out.push('[');
                stack.push(Container::Array);
                state = ParseState::Value;
                i += 1;
            }
            ']' => {
                out.push(']');
                if matches!(stack.last(), Some(Container::Array)) {
                    stack.pop();
                }
                state = ParseState::CommaOrEnd;
                i += 1;
            }
            ':' => {
                out.push(':');
                state = ParseState::Value;
                i += 1;
            }
            ',' => {
                let next = skip_ws_and_comments(&input[i + 1..]);
                if next.starts_with('}') || next.starts_with(']') {
                    // Drop trailing comma.
                    i += 1;
                } else {
                    out.push(',');
                    state = match stack.last() {
                        Some(Container::Object) => ParseState::KeyOrEnd,
                        _ => ParseState::Value,
                    };
                    i += 1;
                }
            }
            '"' | '\u{201C}' | '\u{201D}' => {
                let opened_smart = ch != '"';
                let expecting_key = state == ParseState::KeyOrEnd;
                out.push('"');
                i += ch.len_utf8();
                while i < input.len() {
                    let sc = input[i..].chars().next().unwrap();
                    if sc == '\\' {
                        let next_pos = i + 1;
                        if next_pos >= input.len() {
                            out.push_str("\\\\");
                            i = next_pos;
                            break;
                        }
                        let esc = input[next_pos..].chars().next().unwrap();
                        if matches!(esc, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') {
                            out.push('\\');
                            out.push(esc);
                            i = next_pos + esc.len_utf8();
                        } else if esc == 'u' {
                            let hex_start = next_pos + 1;
                            let hex_ok = input.len() >= hex_start + 4
                                && input[hex_start..hex_start + 4].bytes().all(|b| b.is_ascii_hexdigit());
                            if hex_ok {
                                out.push_str(&input[i..hex_start + 4]);
                                i = hex_start + 4;
                            } else {
                                out.push_str("\\\\u");
                                i = hex_start;
                            }
                        } else {
                            // Invalid JSON escape like `\d`, `\s`, `\'`: escape the backslash so the next loop iteration handles `esc`.
                            out.push_str("\\\\");
                            i = next_pos;
                        }
                        continue;
                    }
                    if (sc as u32) < 0x20 {
                        push_escaped_control(&mut out, sc);
                        i += sc.len_utf8();
                        continue;
                    }
                    let is_quote_candidate = sc == '"' || (opened_smart && sc == '\u{201D}');
                    if is_quote_candidate {
                        let after = i + sc.len_utf8();
                        if is_valid_string_close(input, after, expecting_key, &stack, allow_json5) {
                            out.push('"');
                            i = after;
                            break;
                        } else {
                            out.push_str("\\\"");
                            i = after;
                            continue;
                        }
                    }
                    out.push(sc);
                    i += sc.len_utf8();
                }
                state = if expecting_key { ParseState::Colon } else { ParseState::CommaOrEnd };
            }
            '\'' | '\u{2018}' | '\u{2019}' if allow_json5 => {
                let opened_smart = ch != '\'';
                let expecting_key = state == ParseState::KeyOrEnd;
                out.push('"');
                i += ch.len_utf8();
                while i < input.len() {
                    let sc = input[i..].chars().next().unwrap();
                    if sc == '\\' {
                        let next_pos = i + 1;
                        if next_pos >= input.len() {
                            out.push_str("\\\\");
                            i = next_pos;
                            break;
                        }
                        let esc = input[next_pos..].chars().next().unwrap();
                        if esc == '\'' {
                            out.push('\'');
                            i = next_pos + 1;
                        } else if matches!(esc, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') {
                            out.push('\\');
                            out.push(esc);
                            i = next_pos + esc.len_utf8();
                        } else if esc == 'u' {
                            let hex_start = next_pos + 1;
                            let hex_ok = input.len() >= hex_start + 4
                                && input[hex_start..hex_start + 4].bytes().all(|b| b.is_ascii_hexdigit());
                            if hex_ok {
                                out.push_str(&input[i..hex_start + 4]);
                                i = hex_start + 4;
                            } else {
                                out.push_str("\\\\u");
                                i = hex_start;
                            }
                        } else {
                            out.push_str("\\\\");
                            i = next_pos;
                        }
                        continue;
                    }
                    if (sc as u32) < 0x20 {
                        push_escaped_control(&mut out, sc);
                        i += sc.len_utf8();
                        continue;
                    }
                    if sc == '"' {
                        out.push_str("\\\"");
                        i += 1;
                        continue;
                    }
                    if sc == '\'' || (opened_smart && sc == '\u{2019}') {
                        let after = i + sc.len_utf8();
                        if is_valid_string_close(input, after, expecting_key, &stack, allow_json5) {
                            out.push('"');
                            i = after;
                            break;
                        } else {
                            out.push('\'');
                            i = after;
                            continue;
                        }
                    }
                    out.push(sc);
                    i += sc.len_utf8();
                }
                state = if expecting_key { ParseState::Colon } else { ParseState::CommaOrEnd };
            }
            _ if allow_json5 && state == ParseState::KeyOrEnd && (ch.is_ascii_alphabetic() || ch == '_' || ch == '$') => {
                let end = i
                    + input[i..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '-'))
                        .unwrap_or(input.len() - i);
                let ident = &input[i..end];
                let after = skip_ws_and_comments(&input[end..]);
                if after.starts_with(':') {
                    out.push('"');
                    out.push_str(ident);
                    out.push('"');
                    i = end;
                    state = ParseState::Colon;
                } else {
                    out.push_str(ident);
                    i = end;
                }
            }
            _ => {
                out.push(ch);
                i += ch.len_utf8();
                if matches!(state, ParseState::Value) && !ch.is_whitespace() {
                    // Consume the rest of a bare primitive token (number/bool/null).
                    while i < input.len() {
                        let nc = input[i..].chars().next().unwrap();
                        if nc.is_whitespace() || matches!(nc, ',' | '}' | ']' | ':') {
                            break;
                        }
                        out.push(nc);
                        i += nc.len_utf8();
                    }
                    state = ParseState::CommaOrEnd;
                }
            }
        }
    }

    out
}

/// Format an accurate JSON syntax error with line, column, serde message, and short context snippet.
fn format_json_error(candidate: &str, err: &serde_json::Error) -> String {
    let line = err.line();
    let col = err.column();
    let raw_msg = err.to_string();
    let suffix = format!(" at line {line} column {col}");
    let msg = raw_msg.strip_suffix(&suffix).unwrap_or(&raw_msg);

    let snippet = candidate
        .lines()
        .nth(line.saturating_sub(1))
        .map(|line_text| {
            let chars: Vec<char> = line_text.chars().collect();
            let idx = col.saturating_sub(1).min(chars.len());
            let start = idx.saturating_sub(35);
            let end = (idx + 35).min(chars.len());
            let mut s = String::new();
            if start > 0 {
                s.push('…');
            }
            for &c in &chars[start..end] {
                if c == '\t' {
                    s.push(' ');
                } else {
                    s.push(c);
                }
            }
            if end < chars.len() {
                s.push('…');
            }
            s
        })
        .unwrap_or_default();

    if snippet.is_empty() {
        format!("invalid JSON at line {line} column {col}: {msg}")
    } else {
        format!("invalid JSON at line {line} column {col}: {msg} (near `{snippet}`)")
    }
}

/// Parse a JSON object from `text`, trying strict JSON first and then deterministic local repair.
/// Returns `missing_msg` only when no JSON object exists; otherwise reports exact line/column + snippet.
pub(crate) fn parse_json_object_lenient(text: &str, missing_msg: &str) -> anyhow::Result<Value> {
    if let Some(val @ Value::Object(_)) = last_json(text, '{', '}') {
        return Ok(val);
    }
    for (_, body) in extract_fenced_blocks(text) {
        if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(body.trim()) {
            return Ok(val);
        }
    }
    let candidates = json_object_candidates(text);
    if candidates.is_empty() {
        bail!("{missing_msg}");
    }
    for cand in &candidates {
        if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(cand) {
            return Ok(val);
        }
        let repaired = repair_json(cand, false);
        if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(&repaired) {
            return Ok(val);
        }
        let repaired_json5 = repair_json(cand, true);
        if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(&repaired_json5) {
            return Ok(val);
        }
    }
    let best = &candidates[0];
    match serde_json::from_str::<Value>(best) {
        Ok(_) => bail!("{missing_msg}"),
        Err(err) => bail!("{}", format_json_error(best, &err)),
    }
}

/// A worker objecting to a Dictionary entry. `None` when the reply is ordinary work.
pub fn parse_flag(text: &str) -> Option<(String, String)> {
    let value = last_json(text, '{', '}')?;
    let flag = value.get("flag")?;
    let key = flag["key"].as_str()?.trim().to_string();
    let issue = flag["issue"].as_str()?.trim().to_string();
    if key.is_empty() || issue.is_empty() { None } else { Some((key, issue)) }
}

/// One reviewer's findings. `key` is the connection that reviewer was given, used when an
/// item does not name one. No JSON array is a failed review, not a clean one.
pub fn parse_review(text: &str, key: Option<String>) -> anyhow::Result<Vec<Finding>> {
    let array = last_json(text, '[', ']').context("the reply had no JSON array")?;
    let items = array.as_array().context("the reply's JSON was not an array")?;
    let mut out = Vec::new();
    for item in items {
        let Some(page) = item["page"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let Some(file) = item["file"].as_str() else { continue };
        let line = item["line"].as_u64().or_else(|| item["line"].as_str().and_then(|s| s.trim().parse().ok()));
        let Some(line) = line else { continue };
        let Ok(line) = u32::try_from(line) else { continue };
        let Some(failure) = item["failure"].as_str().map(str::trim) else { continue };
        let item_key = item["key"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or_else(|| key.clone());
        out.push(Finding {
            page: page.to_string(),
            key: item_key,
            file: file.trim().trim_start_matches("./").to_string(),
            line,
            failure: failure.to_string(),
        });
    }
    Ok(out)
}

/// A verifier's `real` field. Silence and unreadable replies count as not confirmed.
pub fn parse_verdict(text: &str) -> bool {
    last_json(text, '{', '}').and_then(|v| v["real"].as_bool()).unwrap_or(false)
}

/// Parse a batched verifier JSON array `[{"index": 0, "real": true}, ...]`.
/// Missing or malformed entries default to `false` (unconfirmed).
pub fn parse_verdicts_batch(text: &str, count: usize) -> Vec<bool> {
    let mut confirmed = vec![false; count];
    let Some(array) = last_json(text, '[', ']') else { return confirmed };
    let Some(items) = array.as_array() else { return confirmed };
    for (pos, item) in items.iter().enumerate() {
        let idx = item["index"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(pos);
        if idx < count {
            confirmed[idx] = item["real"].as_bool().unwrap_or(false);
        }
    }
    confirmed
}

/// What the Taskmaster decided about a worker's objection.
pub enum Resolution {
    Conform,
    Amend(Amendment),
}

pub struct Amendment {
    pub summary: String,
    pub content: String,
    pub kind: EntryKind,
    pub stack: String,
}

/// The planner's contracts, pages, estimate, and new Dictionary entries.
fn research_of(value: &Value) -> Option<ResearchNote> {
    if let Some(text) = value.as_str() {
        let decision = text.trim().to_string();
        return (!decision.is_empty()).then_some(ResearchNote { decision, source: String::new(), version: String::new() });
    }
    let decision = ["decision", "summary", "note", "finding"]
        .iter()
        .find_map(|k| value.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();
    if decision.is_empty() {
        return None;
    }
    let source = ["source", "url", "link"]
        .iter()
        .find_map(|k| value.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();
    let version = ["version", "applies_to", "package"]
        .iter()
        .find_map(|k| value.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();
    Some(ResearchNote { decision, source, version })
}

/// Extract the inner body of the last `<tag>...</tag>` block in `text` (case-insensitive tag name).
fn last_tag_block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    let close = format!("</{tag}>");
    let end = lower.rfind(&close)?;
    let open = format!("<{tag}");
    let start_open = lower[..end].rfind(&open)?;
    let after_open = &text[start_open + open.len()..end];
    let gt = after_open.find('>')?;
    Some(&after_open[gt + 1..])
}

/// Extract the first `<tag>...</tag>` text inside `body`.
fn single_tag_text(body: &str, tag: &str) -> String {
    let lower = body.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let Some(start) = lower.find(&open) else { return String::new() };
    let after = &body[start + open.len()..];
    let Some(gt) = after.find('>') else { return String::new() };
    let inner = &after[gt + 1..];
    let inner_lower = inner.to_ascii_lowercase();
    let Some(end) = inner_lower.find(&close) else { return String::new() };
    inner[..end].trim().to_string()
}

/// Extract all `(attrs_str, inner_body)` occurrences of `<tag ...>...</tag>` inside `body`.
fn all_tag_elements<'a>(body: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut offset = 0usize;
    while offset < body.len() {
        let slice = &body[offset..];
        let lower = slice.to_ascii_lowercase();
        let Some(rel_start) = lower.find(&open) else { break };
        let after_name = &slice[rel_start + open.len()..];
        // Ensure `<unit` does not match `<units`.
        if after_name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            offset += rel_start + open.len();
            continue;
        }
        let Some(gt) = after_name.find('>') else { break };
        let attrs = after_name[..gt].trim();
        let rest = &after_name[gt + 1..];
        let rest_lower = rest.to_ascii_lowercase();
        let Some(end) = rest_lower.find(&close) else { break };
        let inner = &rest[..end];
        out.push((attrs, inner));
        offset += rel_start + open.len() + gt + 1 + end + close.len();
    }
    out
}

/// Parse an attribute value from a tag header (`key="value"` or `key='value'`).
fn tag_attr(attrs: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{key}={quote}");
        if let Some(pos) = attrs.find(&pat) {
            let tail = &attrs[pos + pat.len()..];
            if let Some(end) = tail.find(quote) {
                return Some(tail[..end].trim().to_string());
            }
        }
    }
    None
}

/// Parse a `<tm_plan>...</tm_plan>` (or `<plan>...</plan>`) block containing human-readable
/// XML-like tags (`<kind>`, `<summary>`, `<design>`, `<contract>`, `<unit>`, `<dictionary>`).
fn parse_tagged_plan(body: &str) -> anyhow::Result<(Plan, Vec<DraftEntry>)> {
    let kind_str = single_tag_text(body, "kind");
    let summary = single_tag_text(body, "summary");
    let design = single_tag_text(body, "design");

    let mut contracts = Vec::new();
    for (attrs, inner) in all_tag_elements(body, "contract") {
        let path = tag_attr(attrs, "path").unwrap_or_default();
        let phase = tag_attr(attrs, "phase").and_then(|p| p.parse::<usize>().ok()).unwrap_or(0);
        let content = inner.trim_matches('\n').to_string();
        if !path.is_empty() || !content.is_empty() {
            contracts.push(ContractFile { path, content, phase });
        }
    }

    let mut pages = Vec::new();
    for tag in ["unit", "page"] {
        for (attrs, inner) in all_tag_elements(body, tag) {
            let id = tag_attr(attrs, "id").unwrap_or_default();
            let route = tag_attr(attrs, "route").unwrap_or_default();
            let owned_glob = tag_attr(attrs, "owned_glob")
                .or_else(|| tag_attr(attrs, "glob"))
                .unwrap_or_default();
            let ui = tag_attr(attrs, "ui").and_then(|v| match v.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Some(true),
                "false" | "0" | "no" => Some(false),
                _ => None,
            });
            let cites: Vec<String> = tag_attr(attrs, "cites")
                .map(|c| {
                    c.split([',', ' '])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let brief = inner.trim().to_string();
            pages.push(PagePlan {
                id,
                route,
                ui,
                owned_glob,
                cites,
                brief,
                ..Default::default()
            });
        }
    }

    let mut dictionary = Vec::new();
    for (attrs, inner) in all_tag_elements(body, "dictionary") {
        let key = tag_attr(attrs, "key").unwrap_or_default();
        let kind_raw = tag_attr(attrs, "kind").unwrap_or_else(|| "hint".into());
        let kind = serde_json::from_value::<EntryKind>(Value::String(kind_raw)).unwrap_or(EntryKind::Hint);
        let entry_summary = tag_attr(attrs, "summary").unwrap_or_else(|| key.clone());
        let stack = tag_attr(attrs, "stack").unwrap_or_default();
        let content = inner.trim().to_string();
        dictionary.push(DraftEntry { key, kind, summary: entry_summary, content, stack });
    }

    if pages.is_empty() && contracts.is_empty() && summary.is_empty() {
        bail!("the <tm_plan> block had no units");
    }

    let kind = plan_kind((!kind_str.is_empty()).then_some(kind_str.as_str()), &pages, &contracts, &design);
    Ok((
        Plan {
            kind,
            summary,
            contracts,
            pages,
            estimate: Estimate { tokens: 0, usd: 0.0, ..Default::default() },
            design,
            phases: Vec::new(),
            research: Vec::new(),
        },
        dictionary,
    ))
}

/// Missing `dictionary` and `estimate` mean none and zero.
/// Accepts natural prose containing `<tm_plan>...</tm_plan>` (tagged XML or JSON) as well
/// as a plain JSON plan object.
pub fn parse_plan(text: &str) -> anyhow::Result<(Plan, Vec<DraftEntry>)> {
    if let Some(hit) = limit_of(text) {
        return Err(hit.into());
    }
    if let Some(block) = last_tag_block(text, "tm_plan").or_else(|| last_tag_block(text, "plan")) {
        let trimmed = block.trim();
        let has_nested_tags = trimmed.contains("<unit") || trimmed.contains("<page") || trimmed.contains("<summary>");
        if has_nested_tags {
            return parse_tagged_plan(trimmed);
        }
        if let Ok(parsed) = parse_plan_json(trimmed) {
            return Ok(parsed);
        }
        return parse_tagged_plan(trimmed);
    }
    parse_plan_json(text)
}

fn parse_plan_json(text: &str) -> anyhow::Result<(Plan, Vec<DraftEntry>)> {
    let value = parse_json_object_lenient(text, "the plan reply had no JSON object")?;
    let raw: RawPlan = serde_json::from_value(value).context("the plan reply was not a plan")?;
    let estimate = raw.estimate.unwrap_or(Estimate { tokens: 0, usd: 0.0, ..Default::default() });
    let design = design_text(&raw.design);
    let kind = plan_kind(raw.kind.as_deref(), &raw.pages, &raw.contracts, &design);
    let dictionary = raw.dictionary.into_iter().map(RawEntry::entry).collect();
    let phases: Vec<PhaseSketch> = raw.phases.iter().enumerate().filter_map(|(i, v)| phase_of(v, i)).collect();
    // One phase is not a sketch: the plan is the whole job.
    let phases = if phases.len() >= 2 { phases } else { Vec::new() };
    let research: Vec<ResearchNote> = raw.research.iter().filter_map(research_of).collect();
    Ok((
        Plan {
            kind,
            summary: raw.summary.trim().to_string(),
            contracts: raw.contracts,
            pages: raw.pages,
            estimate,
            design,
            phases,
            research,
        },
        dictionary,
    ))
}

pub fn parse_resolution(text: &str) -> anyhow::Result<Resolution> {
    if let Some(hit) = limit_of(text) {
        return Err(hit.into());
    }
    let value = parse_json_object_lenient(text, "the arbitration reply had no JSON object")?;
    match value["resolution"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
        "conform" => Ok(Resolution::Conform),
        "amended" | "amend" => {
            let content = value["content"].as_str().context("an amendment needs content")?.to_string();
            if content.trim().is_empty() {
                bail!("an amendment's content is empty");
            }
            let summary = value["summary"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("amended entry")
                .to_string();
            let kind = match value["kind"].as_str() {
                Some(kind) => serde_json::from_value(Value::String(kind.into()))
                    .with_context(|| format!("unknown entry kind `{kind}`"))?,
                None => EntryKind::Hint,
            };
            let stack = value["stack"].as_str().unwrap_or("").to_string();
            Ok(Resolution::Amend(Amendment { summary, content, kind, stack }))
        }
        other => bail!("unknown resolution `{other}`"),
    }
}

/// Why a provider stopped the turn. The raw reply stays on the value and out of the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    Quota,
    RateLimit,
    Auth,
    /// The account has no paid balance left (HTTP 402, "usage balance exhausted").
    Balance,
}

/// Exit code returned by `tm-daemon` when a provider hits a temporary quota or HTTP 429 rate
/// limit (`EX_TEMPFAIL` = 75), so outer automation scripts stop immediately instead of firing
/// doomed runs until the reset window passes.
pub const QUOTA_LIMIT_EXIT: u8 = 75;

/// Exit code returned by `tm-daemon` when a provider requires authentication or credit balance
/// before continuing.
pub const AUTH_LIMIT_EXIT: u8 = 3;

impl LimitKind {
    /// Distinct CLI exit code for this provider limit kind.
    pub fn exit_code(self) -> u8 {
        match self {
            LimitKind::Quota | LimitKind::RateLimit => QUOTA_LIMIT_EXIT,
            LimitKind::Auth | LimitKind::Balance => AUTH_LIMIT_EXIT,
        }
    }
}

/// A provider limit found in a reply, before any role or provider name is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderLimit {
    pub kind: LimitKind,
    pub reset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    pub raw: String,
}

/// Classification determining whether a provider limit can auto-retry with backoff or requires auth/billing action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitDisposition {
    Retryable {
        after_secs: u64,
        retry_at_unix: u64,
        retry_at_label: String,
        kind: LimitKind,
    },
    FatalAuth {
        kind: LimitKind,
    },
}

impl ProviderLimit {
    /// Classify `Quota` / `RateLimit` as `Retryable` using `Retry-After` when present or bounded
    /// exponential backoff + jitter (`15s * 2^attempt` capped at `max_backoff_secs`), and
    /// `Auth` / `Balance` as `FatalAuth`.
    pub fn disposition(&self, attempt: u32, max_backoff_secs: u64) -> LimitDisposition {
        match self.kind {
            LimitKind::Auth | LimitKind::Balance => LimitDisposition::FatalAuth { kind: self.kind },
            LimitKind::RateLimit | LimitKind::Quota => {
                let cap = max_backoff_secs.max(1);
                let after_secs = if let Some(explicit) = self.retry_after_secs {
                    // Preserve explicit provider Retry-After (> max_backoff_secs signals pause-to-checkpoint instead of tight sleep).
                    explicit.clamp(1, 86_400)
                } else if self.kind == LimitKind::Quota && self.reset.is_some() {
                    // Wall-clock quota reset (e.g. "6:30 PM", "Apr 15") without a short duration will not
                    // clear during a short backoff loop; pause immediately so Switch / Retry appear without blocking.
                    cap.saturating_add(1)
                } else {
                    let base = 15u64
                        .saturating_mul(2u64.saturating_pow(attempt.min(6)))
                        .clamp(1, cap);
                    let jitter_span = (base / 5).max(1);
                    let nanos = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as u64)
                        .unwrap_or(0);
                    let jitter = nanos % (jitter_span + 1);
                    base.saturating_add(jitter).clamp(1, cap)
                };
                let now_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let retry_at_unix = now_unix.saturating_add(after_secs);
                let retry_at_label = self
                    .reset
                    .clone()
                    .unwrap_or_else(|| crate::time::rfc3339(retry_at_unix));
                LimitDisposition::Retryable {
                    after_secs,
                    retry_at_unix,
                    retry_at_label,
                    kind: self.kind,
                }
            }
        }
    }
}

impl std::fmt::Display for ProviderLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            LimitKind::Quota => write!(f, "the provider hit its usage limit"),
            LimitKind::RateLimit => write!(f, "the provider is rate limited"),
            LimitKind::Auth => write!(f, "the provider needs a sign-in"),
            LimitKind::Balance => write!(f, "the provider has no usage balance left"),
        }
    }
}

impl std::error::Error for ProviderLimit {}

/// The same limit, named for the role that was asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportedLimit {
    pub provider: String,
    pub role: String,
    pub kind: LimitKind,
    pub reset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    pub raw: String,
}

impl ReportedLimit {
    pub fn new(provider: &str, role: &str, hit: ProviderLimit) -> Self {
        Self {
            provider: provider.to_string(),
            role: role.to_string(),
            kind: hit.kind,
            reset: hit.reset,
            retry_after_secs: hit.retry_after_secs,
            raw: hit.raw,
        }
    }

    pub fn provider_limit(&self) -> ProviderLimit {
        ProviderLimit {
            kind: self.kind,
            reset: self.reset.clone(),
            retry_after_secs: self.retry_after_secs,
            raw: self.raw.clone(),
        }
    }

    pub fn exit_code(&self) -> u8 {
        self.kind.exit_code()
    }

    pub fn sentence(&self) -> String {
        let who = provider_label(&self.provider);
        let what = match self.kind {
            LimitKind::Quota => format!("{who} hit its usage limit ({})", self.role),
            LimitKind::RateLimit => format!("{who} is rate limited ({})", self.role),
            LimitKind::Auth => format!("{who} needs a sign-in ({})", self.role),
            LimitKind::Balance => format!("{who} has no usage balance left ({}); add credit or switch the provider, then retry", self.role),
        };
        match &self.reset {
            Some(reset) => format!("{what}. Resets {reset}."),
            None => format!("{what}."),
        }
    }
}

impl std::fmt::Display for ReportedLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.sentence())
    }
}

impl std::error::Error for ReportedLimit {}

pub fn provider_label(id: &str) -> String {
    match id {
        "claude" => "Claude".into(),
        "codex" => "Codex".into(),
        "grok" | "grok-build" => "Grok".into(),
        "cursor" => "Cursor".into(),
        "opencode" => "OpenCode".into(),
        "openrouter" => "OpenRouter".into(),
        "agy" | "antigravity" => "Antigravity".into(),
        "kiro" => "Kiro".into(),
        "" => "The provider".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => "The provider".into(),
            }
        }
    }
}

/// Extract a typed [`ProviderLimit`] from a harness error (preferring a structured
/// [`tm_harness::QuotaError`] emitted by the harness, then falling back to text matching).
pub fn limit_from_error(err: &anyhow::Error) -> Option<ProviderLimit> {
    if let Some(q) = err.downcast_ref::<tm_harness::QuotaError>() {
        return Some(ProviderLimit {
            kind: if q.is_rate_limit { LimitKind::RateLimit } else { LimitKind::Quota },
            reset: q.reset.clone(),
            retry_after_secs: q.retry_after_secs,
            raw: q.raw.clone(),
        });
    }
    let text = format!("{err:#}");
    if let Some(hit) = limit_of(&text) {
        return Some(hit);
    }
    // An error with an attached stderr tail can have a trailing help or exit line after
    // the real auth/limit line, so check each non-empty line of the error text.
    let raw = text.trim();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let lower = line.to_ascii_lowercase();
        let kind = if balance_failure(&lower) {
            Some(LimitKind::Balance)
        } else if auth_failure(&lower) {
            Some(LimitKind::Auth)
        } else {
            None
        };
        if let Some(kind) = kind {
            let mut cut = raw.chars().take(2000).collect::<String>();
            if raw.chars().count() > 2000 {
                cut.push('…');
            }
            let reset = tm_harness::extract_reset_time(line);
            let retry_after_secs = reset
                .as_deref()
                .and_then(tm_harness::parse_retry_after_secs)
                .or_else(|| tm_harness::parse_retry_after_secs(line));
            return Some(ProviderLimit { kind, reset, retry_after_secs, raw: cut });
        }
        if let Some(hit) = tm_harness::detect_quota_or_rate_limit(line) {
            return Some(ProviderLimit {
                kind: if hit.is_rate_limit { LimitKind::RateLimit } else { LimitKind::Quota },
                reset: hit.reset,
                retry_after_secs: hit.retry_after_secs,
                raw: hit.raw,
            });
        }
    }
    None
}

/// A quota, rate-limit, or auth failure in a harness reply. A plan, a review, or an
/// arbitration that parses is left alone, even if its prose mentions a limit.
pub fn limit_of(text: &str) -> Option<ProviderLimit> {
    let raw = text.trim();
    if raw.is_empty() || has_answer_json(raw) {
        return None;
    }
    let head = raw.lines().find(|line| !line.trim().is_empty()).unwrap_or(raw);
    let tail = raw.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or(raw);
    if tail.trim_start().starts_with("RELEASE ") || tail.trim_start().starts_with("BLOCKED ") {
        return None;
    }
    let non_empty_lines = raw.lines().filter(|line| !line.trim().is_empty()).count();
    let window = if non_empty_lines <= 2 && raw.chars().count() <= 1200 { raw } else { head };
    let balance_or_auth = |text: &str| {
        let lower = text.to_ascii_lowercase();
        if balance_failure(&lower) {
            Some(LimitKind::Balance)
        } else if auth_failure(&lower) {
            Some(LimitKind::Auth)
        } else {
            None
        }
    };
    if let Some((kind, match_win)) = balance_or_auth(window)
        .map(|k| (k, window))
        .or_else(|| (non_empty_lines > 2 || raw.chars().count() > 1200).then(|| balance_or_auth(tail).map(|k| (k, tail))).flatten())
    {
        let mut cut = raw.chars().take(2000).collect::<String>();
        if raw.chars().count() > 2000 {
            cut.push('…');
        }
        let reset = tm_harness::extract_reset_time(match_win);
        let retry_after_secs = reset
            .as_deref()
            .and_then(tm_harness::parse_retry_after_secs)
            .or_else(|| tm_harness::parse_retry_after_secs(match_win));
        return Some(ProviderLimit {
            kind,
            reset,
            retry_after_secs,
            raw: cut,
        });
    }
    let hit = tm_harness::detect_quota_or_rate_limit(raw)?;
    Some(ProviderLimit {
        kind: if hit.is_rate_limit { LimitKind::RateLimit } else { LimitKind::Quota },
        reset: hit.reset,
        retry_after_secs: hit.retry_after_secs,
        raw: hit.raw,
    })
}

/// The same for the reply of a turn that ended well. An ordinary coding answer that talks
/// about rate limits, quotas, or sign-in (especially after real work, with code blocks, or
/// across multiple lines) is not a provider limit.
pub fn limit_of_answer(text: &str, worked: bool) -> Option<ProviderLimit> {
    let raw = text.trim();
    let hit = limit_of(raw)?;
    let non_empty_lines = raw.lines().filter(|l| !l.trim().is_empty()).count();
    let has_code_block = raw.contains("```");
    if matches!(hit.kind, LimitKind::Auth | LimitKind::Balance) {
        let own_words = worked || non_empty_lines > 2 || has_code_block;
        return (!own_words).then_some(hit);
    }
    let tail = raw.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(raw);
    if has_code_block || non_empty_lines > 2 || raw.chars().count() > 320 {
        // Multi-line, long, or code-bearing answers only count as a limit when the provider
        // appended its own unmistakable limit banner as the final line (e.g. Antigravity's ⚠ notice).
        return (is_provider_limit_banner(tail) && tm_harness::detect_quota_or_rate_limit(tail).is_some())
            .then_some(hit);
    }
    let looks_like_provider_notice = hit.reset.is_some()
        || hit.retry_after_secs.is_some()
        || raw.lines().any(is_provider_limit_banner);
    looks_like_provider_notice.then_some(hit)
}

/// True when `line` is phrased as a provider-emitted quota/rate-limit banner rather than
/// agent prose talking about rate limits or quotas.
fn is_provider_limit_banner(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('⚠') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "agy_error:",
        "error:",
        "api error",
        "http 429",
        "status 429",
        "status: 429",
        "429 ",
        "resource_exhausted",
        "you've hit your",
        "you have hit your",
        "claude is at its usage limit",
        "individual quota reached",
        "quota reached",
        "quota exceeded",
        "quota exhausted",
        "rate limit exceeded",
        "rate limit reached",
        "too many requests",
        "credit balance is too low",
        "out of credits",
        "usage limit",
        "spend limit",
        "insufficient_quota",
        "rate_limit",
    ];
    if PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    const UNMISTAKABLE: &[&str] = &[
        "individual quota reached",
        "you've hit your usage",
        "you have hit your usage",
        "agy_error:",
        "resource_exhausted",
        "insufficient_quota",
        "rate_limit_exceeded",
        "rate_limit_error",
        "credit balance is too low",
    ];
    UNMISTAKABLE.iter().any(|p| lower.contains(p))
}

fn has_answer_json(text: &str) -> bool {
    if let Ok(value) = parse_json_object_lenient(text, "")
        && (value.get("pages").is_some()
            || value.get("units").is_some()
            || value.get("resolution").is_some()
            || value.get("contracts").is_some()
            || value.get("flag").is_some())
    {
        return true;
    }
    last_json(text, '[', ']').and_then(|value| value.as_array().cloned()).is_some_and(|items| {
        items.iter().any(|item| item.get("failure").is_some() || item.get("page").is_some())
    })
}

fn auth_failure(text: &str) -> bool {
    const PHRASES: &[&str] = &[
        "please run /login",
        "run /login",
        "please log in",
        "not logged in",
        "not signed in",
        "sign in to",
        "sign in again",
        "auth login",
        "codex login",
        "grok login",
        "failed to authenticate",
        "authentication required",
        "authentication failed",
        "authenticationerror",
        "ai.error.authentication",
        "unauthenticated",
        "login reached its time limit",
        "session expired",
        "auth expired",
        "authentication expired",
        "oauth token expired",
        "token has expired",
        "token has been expired or revoked",
        "token expired",
        "credentials expired",
        "login expired",
        "access token could not be refreshed",
        "refresh_token_reused",
        "invalid_grant",
        "invalid api key",
        "invalid_api_key",
        "api key is missing",
        "missing api key",
        "authentication_error",
        "401 unauthorized",
        "status 401",
        "status: 401",
        "http 401",
    ];
    PHRASES.iter().any(|phrase| text.contains(phrase))
}

/// A provider that wants payment before it answers again: an HTTP 402, or its words for an
/// empty prepaid balance.
fn balance_failure(text: &str) -> bool {
    const PHRASES: &[&str] = &[
        "402 payment required",
        "status 402",
        "status: 402",
        "payment_required",
        "usage balance exhausted",
        "balance exhausted",
        "insufficient balance",
        "insufficient_balance",
        "no remaining balance",
    ];
    PHRASES.iter().any(|phrase| text.contains(phrase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_flag_a_finding_list_and_a_verdict_out_of_prose() {
        let flag = "I object.\n```json\n{\"flag\":{\"key\":\"auth\",\"issue\":\"missing role\"}}\n```";
        assert_eq!(parse_flag(flag), Some(("auth".into(), "missing role".into())));
        assert_eq!(parse_flag("done"), None);

        let review = "Looks wrong [here].\n[{\"page\":\"a\",\"file\":\"./app/a/page.ts\",\"line\":\"2\",\
                      \"failure\":\"empty id renders a blank header for guests\"}]";
        let found = parse_review(review, Some("auth".into())).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file, "app/a/page.ts");
        assert_eq!(found[0].key.as_deref(), Some("auth"));
        assert_eq!(found[0].line, 2);
        assert!(parse_review("[]", None).unwrap().is_empty());
        assert!(parse_review("I could not read it.", None).is_err());

        assert!(parse_verdict("Checked. {\"real\": true}"));
        assert!(!parse_verdict("```json\n{\"real\": false, \"why\": \"already handled\"}\n```"));
        assert!(!parse_verdict("no idea"));
    }

    #[test]
    fn reads_conform_and_amend() {
        assert!(matches!(parse_resolution("{\"resolution\":\"conform\"}").unwrap(), Resolution::Conform));
        let Resolution::Amend(a) = parse_resolution(
            "{\"resolution\":\"amended\",\"kind\":\"hint\",\"summary\":\"roles\",\"content\":\"export const R = 1;\",\"stack\":\"next\"}",
        )
        .unwrap() else {
            panic!("expected an amendment");
        };
        assert_eq!(a.content, "export const R = 1;");
        assert_eq!(a.kind, EntryKind::Hint);
        assert!(parse_resolution("{\"resolution\":\"amended\",\"content\":\"\"}").is_err());
    }

    #[test]
    fn reads_a_plan_out_of_prose() {
        let text = "Locked.\n{\"pages\":[{\"id\":\"a\",\"route\":\"/a\",\"owned_glob\":\"app/a/**\",\"cites\":[\"greet\"],\"brief\":\"Build a.\"}],\
                    \"dictionary\":[{\"key\":\"greet\",\"kind\":\"hint\",\"summary\":\"greeting\",\"content\":\"export const g = 1;\"}]}";
        let (plan, dictionary) = parse_plan(text).unwrap();
        assert_eq!(plan.pages[0].id, "a");
        assert_eq!(plan.estimate.tokens, 0);
        assert!(plan.contracts.is_empty());
        assert_eq!(dictionary[0].key, "greet");
        assert_eq!(dictionary[0].stack, "");
        assert!(parse_plan("no json here").is_err());
        // An unknown entry kind is read as a hint, not a reason to lose the plan.
        let (_, entries) = parse_plan("{\"dictionary\":[{\"key\":\"greet\",\"kind\":\"nope\",\"summary\":\"x\",\"content\":\"y\"}]}").unwrap();
        assert_eq!(entries[0].kind, EntryKind::Hint);
    }

    #[test]
    fn reads_a_plan_of_modules_with_no_routes() {
        let text = "{\"kind\":\"server\",\"units\":[{\"id\":\"protocol\",\"owned_glob\":\"toyredis/protocol.py\",\"brief\":\"RESP parser.\"},\
                    {\"id\":\"tests\",\"owned_glob\":\"tests/**\",\"brief\":\"Tests.\",\"parts\":[]}]}";
        let (plan, _) = parse_plan(text).unwrap();
        assert_eq!(plan.kind, ProjectKind::Server);
        assert_eq!(plan.pages.len(), 2);
        assert!(plan.pages.iter().all(|p| p.route.is_empty() && p.cites.is_empty()));
        assert!(!plan.has_ui());
        // No kind named: routes mean web, plain modules mean a library.
        assert_eq!(parse_plan("{\"pages\":[{\"id\":\"a\",\"route\":\"/a\",\"owned_glob\":\"app/a/**\",\"brief\":\"x\"}]}").unwrap().0.kind, ProjectKind::Web);
        assert_eq!(parse_plan("{\"units\":[{\"id\":\"db\",\"owned_glob\":\"tinydb/**\",\"brief\":\"x\"}]}").unwrap().0.kind, ProjectKind::Library);
        assert_eq!(parse_plan("{\"kind\":\"api\",\"units\":[]}").unwrap().0.kind, ProjectKind::Server);
    }

    #[test]
    fn reads_the_sketch_of_phases_loosely() {
        let text = r#"{"kind":"server","phases":[
            {"id":"protocol","goal":"RESP encode and decode","delivers":["toyredis/protocol.py"],"interfaces":["def encode(v) -> bytes"],"test":"python -m pytest tests/test_protocol.py"},
            {"name":"server","summary":"The TCP server","delivers":"toyredis/server.py, tests/test_server.py","needs":"results"},
            {"id":"nothing"}],
            "units":[{"id":"protocol","owned_glob":"toyredis/protocol.py","brief":"x"}]}"#;
        let (plan, _) = parse_plan(text).unwrap();
        assert_eq!(plan.phases.len(), 2, "a phase with no goal is dropped");
        assert_eq!(plan.phases[0].interfaces, "def encode(v) -> bytes");
        assert_eq!(plan.phases[1].id, "server");
        assert_eq!(plan.phases[1].delivers, vec!["toyredis/server.py", "tests/test_server.py"]);
        assert!(plan.phases[0].overlaps() && !plan.phases[1].overlaps());
        let (single, _) = parse_plan(r#"{"phases":[{"id":"all","goal":"everything"}],"units":[]}"#).unwrap();
        assert!(single.phases.is_empty(), "one phase is the whole job");
    }

    #[test]
    fn reads_a_design_spec_as_text_or_sections() {
        let (plan, _) = parse_plan("{\"pages\":[],\"design\":\"palette #111\"}").unwrap();
        assert_eq!(plan.design, "palette #111");
        let (plan, _) = parse_plan("{\"pages\":[],\"design\":{\"palette\":\"bg #0b0b0c\",\"a11y\":[\"label inputs\",\"focus-visible ring\"]}}").unwrap();
        assert_eq!(plan.design, "- a11y: label inputs; focus-visible ring\n- palette: bg #0b0b0c");
        let (plan, _) = parse_plan("{\"pages\":[]}").unwrap();
        assert!(plan.design.is_empty());
    }

    #[test]
    fn a_provider_limit_is_not_read_as_a_missing_plan() {
        // Recorded from Codex 0.169 when the account was over its usage limit.
        let err = parse_plan("You've hit your usage limit.").unwrap_err();
        let hit = err.downcast_ref::<ProviderLimit>().expect("a typed limit");
        assert_eq!(hit.kind, LimitKind::Quota);
        assert!(!err.to_string().contains("JSON"));
        assert_eq!(hit.raw, "You've hit your usage limit.");

        let hit = limit_of("Claude is at its usage limit. Resets 6:30 PM.").unwrap();
        assert_eq!((hit.kind, hit.reset.as_deref()), (LimitKind::Quota, Some("6:30 PM")));
        let named = ReportedLimit::new("claude", "Master", hit);
        assert_eq!(named.sentence(), "Claude hit its usage limit (Master). Resets 6:30 PM.");

        let hit = limit_of("Rate limit exceeded. Try again at 4:00 PM.").unwrap();
        assert_eq!((hit.kind, hit.reset.as_deref()), (LimitKind::RateLimit, Some("4:00 PM")));
        assert_eq!(ReportedLimit::new("codex", "Worker", hit).sentence(), "Codex is rate limited (Worker). Resets 4:00 PM.");

        let hit = limit_of("Please run /login. Your session expired.").unwrap();
        assert_eq!(hit.kind, LimitKind::Auth);
        assert_eq!(ReportedLimit::new("claude", "Reviewer", hit).sentence(), "Claude needs a sign-in (Reviewer).");

        let claude_oauth = "Failed to authenticate: this login reached its time limit and cannot be renewed. Run `claude auth login` to sign in again, or use `claude setup-token` and set CLAUDE_CODE_OAUTH_TOKEN for unattended jobs";
        let hit = limit_of(claude_oauth).unwrap();
        assert_eq!(hit.kind, LimitKind::Auth);

        // Recorded from Grok Build when its prepaid balance ran out, as the ACP error arrives.
        let grok = r#"`session/prompt` failed: {"code":-32603,"message":"API error (status 402 Payment Required): Grok Build usage balance exhausted","data":null}"#;
        let hit = limit_of(grok).unwrap();
        assert_eq!(hit.kind, LimitKind::Balance);
        let named = ReportedLimit::new("grok", "Worker", hit);
        assert!(named.sentence().contains("no usage balance left (Worker)"), "{}", named.sentence());
        assert_eq!(limit_of("HTTP 402 Payment Required").unwrap().kind, LimitKind::Balance);

        // Recorded from Antigravity in a Horse Tinder repair round: alone, and appended after a
        // long reply from an earlier part of the same turn.
        let agy = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 135h35m54s.";
        let hit = limit_of(agy).unwrap();
        assert_eq!((hit.kind, hit.reset.as_deref()), (LimitKind::Quota, Some("in 135h35m54s")));
        let long = format!("{}\n\nRELEASE page:horse-tinder/horse-catalog-data\n\n{agy}\n", "Restored js/horses.js and re-verified every export. ".repeat(40));
        assert_eq!(limit_of(&long).unwrap().kind, LimitKind::Quota);
        let prose = format!("Built the catalog.\n{}\nRELEASE page:a", "The quota reached in this test is a sample value. ".repeat(40));
        assert!(limit_of(&prose).is_none(), "a long reply that only mentions a quota mid-text is not a limit");
        let short_release = "I fixed the image failure in js/horses.js.\n\n- Other horses: A direct fetch hit rate limiting (HTTP 429).\n- Tests: npm run test passes.\n\nRELEASE page:horse-tinder/horse-catalog-data";
        assert!(limit_of(short_release).is_none(), "a short worker report mentioning HTTP 429 mid-text before RELEASE is not a provider limit");

        assert!(limit_of("{\"pages\":[]}").is_none());
        assert!(parse_plan("{\"pages\":[]}").is_ok());
        match parse_resolution("You've hit your usage limit.") {
            Err(err) => assert!(err.downcast_ref::<ProviderLimit>().is_some()),
            Ok(_) => panic!("a usage limit is not an arbitration"),
        }
        assert!(matches!(parse_resolution("{\"resolution\":\"conform\"}").unwrap(), Resolution::Conform));
    }

    #[test]
    fn a_bot_that_talks_about_a_sign_in_is_not_signed_out() {
        // Recorded: it had filled in the email, and the turn was marked failed.
        let said = "**You're not signed in yet: Google needs your password.** I entered the email under \"Continue with Google\", and it reached the password screen.\n\nIn **my virtual Chrome**, type the password.\n\nThen say done.";
        assert!(limit_of(said).is_some(), "the plain look can't tell");
        assert!(limit_of_answer(said, true).is_none());
        assert!(limit_of_answer(said, false).is_none());
        assert!(limit_of_answer("You're not signed in to Gmail.", true).is_none());
        assert_eq!(limit_of_answer("Not logged in. Please run /login", false).unwrap().kind, LimitKind::Auth);
        assert_eq!(limit_of_answer("You've hit your usage limit. Resets 6:30 PM.", true).unwrap().kind, LimitKind::Quota);
    }

    #[test]
    fn fix_n9_recognizes_antigravity_quota_429_reset_and_exit_code_75() {
        let agy_text = "\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h1m23s.\n";
        let hit = limit_of(agy_text).expect("Antigravity individual quota text");
        assert_eq!(hit.kind, LimitKind::Quota);
        assert_eq!(hit.reset.as_deref(), Some("in 1h1m23s"));
        let reported = ReportedLimit::new("antigravity", "Planner", hit);
        assert_eq!(reported.exit_code(), 75);
        assert_eq!(reported.sentence(), "Antigravity hit its usage limit (Planner). Resets in 1h1m23s.");

        let agy_json = r#"AGY_ERROR: {"short_error":"RESOURCE_EXHAUSTED (code 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h1m7s.","status":"RESOURCE_EXHAUSTED","error_code":429}"#;
        let hit2 = limit_of(agy_json).expect("AGY_ERROR 429 JSON");
        assert_eq!(hit2.kind, LimitKind::Quota);
        assert_eq!(hit2.reset.as_deref(), Some("in 1h1m7s"));
        assert_eq!(hit2.kind.exit_code(), 75);

        let bare_429 = limit_of("RESOURCE_EXHAUSTED (code 429). Try again in 5m.").expect("bare 429");
        assert_eq!(bare_429.kind, LimitKind::RateLimit);
        assert_eq!(bare_429.reset.as_deref(), Some("in 5m"));
        assert_eq!(bare_429.kind.exit_code(), 75);

        assert_eq!(LimitKind::Auth.exit_code(), 3);
        assert_eq!(LimitKind::Balance.exit_code(), 3);
    }

    #[test]
    fn parses_batched_verdicts_and_batched_review_keys() {
        let verdicts = parse_verdicts_batch(
            "Checked all three:\n[{\"index\":0,\"real\":true},{\"index\":1,\"real\":false,\"why\":\"handled\"},{\"index\":2,\"real\":true}]",
            3,
        );
        assert_eq!(verdicts, vec![true, false, true]);
        // Missing or unreadable reply defaults every finding to unconfirmed.
        assert_eq!(parse_verdicts_batch("not json", 2), vec![false, false]);

        let findings = parse_review(
            r#"[{"key":"auth","page":"dashboard","file":"app/dashboard/page.ts","line":12,"failure":"missing role check"},
                {"key":"nav","page":"settings","file":"app/settings/page.ts","line":4,"failure":"dead link"}]"#,
            None,
        )
        .unwrap();
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].key.as_deref(), Some("auth"));
        assert_eq!(findings[1].key.as_deref(), Some("nav"));
    }

    #[test]
    fn repairs_real_n6_rejected_plan_replies_locally() {
        let tmh = include_str!("fixtures/n6_rejected_plan_tmh.txt");
        let (plan_tmh, dict_tmh) = parse_plan(tmh).expect("n6 tmh rejected plan must repair locally");
        assert_eq!(plan_tmh.kind, ProjectKind::Cli);
        assert_eq!(plan_tmh.pages.len(), 6);
        assert!(dict_tmh.len() >= 3);
        let cli_unit = plan_tmh.pages.iter().find(|p| p.id == "cli_integration").expect("cli_integration unit");
        assert!(cli_unit.context.contains("`None` -> `\"\"`"), "unescaped empty quotes must survive repair:\n{}", cli_unit.context);
        let cli_entry = dict_tmh.iter().find(|d| d.content.contains("empty string `\"\"`"));
        assert!(cli_entry.is_some(), "second unescaped \"\" in dictionary entry must survive repair");

        let tmhcode = include_str!("fixtures/n6_rejected_plan_tmhcode.txt");
        let (plan_code, dict_code) = parse_plan(tmhcode).expect("n6 tmhcode rejected plan must repair locally");
        assert_eq!(plan_code.kind, ProjectKind::Cli);
        assert_eq!(plan_code.pages.len(), 4);
        assert!(!dict_code.is_empty());
        let cli_docs = plan_code.pages.iter().find(|p| p.id == "cli_and_docs").expect("cli_and_docs unit");
        assert!(cli_docs.context.contains("return `\"\"`"), "unescaped \"\" in tmhcode context must survive repair:\n{}", cli_docs.context);
    }

    #[test]
    fn repairs_trailing_commas_control_chars_smart_quotes_and_json5() {
        // Code fence + trailing prose with braces + trailing commas + unescaped quotes + raw newline/tab + smart quotes
        let messy = "Here is the plan:\n```json\n{\n  // header comment\n  \u{201C}kind\u{201D}: \u{201C}cli\u{201D},\n  \"summary\": \"Line 1\n\tLine 2 with \"quoted\" text and \"\" empty\",\n  \"units\": [\n    {\n      \"id\": \"core\",\n      \"owned_glob\": \"src/**\",\n      \"brief\": \"Format None as \"\", other values as str(v)\",\n    },\n  ],\n}\n```\nNote: ignore {x} in this note.\n";
        let (plan, _) = parse_plan(messy).expect("messy JSON must repair locally");
        assert_eq!(plan.kind, ProjectKind::Cli);
        assert!(plan.summary.contains("Line 1\n\tLine 2"), "raw newline/tab preserved: {:?}", plan.summary);
        assert!(plan.summary.contains("\"quoted\""), "{:?}", plan.summary);
        assert_eq!(plan.pages.len(), 1);
        assert_eq!(plan.pages[0].brief, "Format None as \"\", other values as str(v)");

        // JSON5-ish: unquoted keys, single-quoted strings, block comment, trailing comma
        let json5 = "/* plan */\n{ kind: 'library', units: [{ id: 'a', owned_glob: 'a.py', brief: 'Build \"a\"', },], }";
        let (plan5, _) = parse_plan(json5).expect("json5-ish plan must repair locally");
        assert_eq!(plan5.kind, ProjectKind::Library);
        assert_eq!(plan5.pages[0].id, "a");
        assert_eq!(plan5.pages[0].brief, "Build \"a\"");
    }

    #[test]
    fn reports_accurate_invalid_json_line_and_column_vs_no_json_object() {
        let broken = "{\n  \"kind\": \"cli\",\n  \"units\": [\n    {\"id\": \"a\", \"owned_glob\": \"a.py\", \"brief\": [}\n  ]\n}";
        let err = parse_plan(broken).unwrap_err().to_string();
        assert!(err.starts_with("invalid JSON at line "), "expected accurate line/col error, got: {err}");
        assert!(err.contains("column "), "{err}");
        assert!(err.contains("(near `"), "expected short context snippet, got: {err}");
        assert!(!err.contains("no JSON object"), "must not falsely claim no JSON object: {err}");
        assert!(extract_json_object_candidate(broken).is_some());

        // Truncated JSON with no closing brace is also invalid JSON, not "no JSON object".
        let truncated = "{\"kind\": \"cli\", \"units\": [{\"id\": \"a\"";
        let err_trunc = parse_plan(truncated).unwrap_err().to_string();
        assert!(err_trunc.starts_with("invalid JSON at line "), "got: {err_trunc}");

        // Truly no JSON object (plain prose, or prose with non-JSON braces) reports "no JSON object".
        for prose in ["no json here", "I cannot plan {this} right now."] {
            let err_none = parse_plan(prose).unwrap_err().to_string();
            assert!(err_none.contains("no JSON object"), "for {prose:?} got: {err_none}");
            assert!(extract_json_object_candidate(prose).is_none(), "prose must not yield candidate: {prose:?}");
        }
    }

    #[test]
    fn parses_natural_prose_with_tagged_tm_plan_block() {
        let reply = r#"
Here's how I'll structure the pantry tracker:

1. Shared types in `src/types.ts` so both views stay in sync.
2. One home page worker owning `src/home/**`.

<tm_plan>
<kind>web</kind>
<summary>Build a minimal pantry tracker.</summary>
<design>Monochrome dark theme with --ink, --muted, --line.</design>
<contract path="src/types.ts">
export interface Jar {
  id: string;
  label: "glass" | "tin";
}
</contract>
<unit id="home" route="/" owned_glob="src/home/**" ui="true" cites="palette">
Build the pantry list and add-jar form using `Jar` from `src/types.ts`.
</unit>
<dictionary key="palette" kind="hint" summary="Theme tokens" stack="react">
Use --ink, --muted, --line.
</dictionary>
</tm_plan>

Ready to start once you approve!
"#;
        let (plan, dict) = parse_plan(reply).expect("tagged tm_plan should parse");
        assert_eq!(plan.kind, ProjectKind::Web);
        assert_eq!(plan.summary, "Build a minimal pantry tracker.");
        assert!(plan.design.contains("--ink"));
        assert_eq!(plan.contracts.len(), 1);
        assert_eq!(plan.contracts[0].path, "src/types.ts");
        assert!(plan.contracts[0].content.contains("\"glass\" | \"tin\""));
        assert_eq!(plan.pages.len(), 1);
        assert_eq!(plan.pages[0].id, "home");
        assert_eq!(plan.pages[0].route, "/");
        assert_eq!(plan.pages[0].owned_glob, "src/home/**");
        assert_eq!(plan.pages[0].cites, vec!["palette"]);
        assert_eq!(dict.len(), 1);
        assert_eq!(dict[0].key, "palette");
    }

    #[test]
    fn limit_disposition_distinguishes_retryable_quota_from_fatal_auth() {
        let rate = limit_of("HTTP 429 Too Many Requests, try again in 30s").unwrap();
        assert_eq!(rate.kind, LimitKind::RateLimit);
        match rate.disposition(0, 120) {
            LimitDisposition::Retryable { after_secs, retry_at_unix, kind, .. } => {
                assert_eq!(kind, LimitKind::RateLimit);
                assert_eq!(after_secs, 30, "explicit Retry-After should be preserved");
                assert!(retry_at_unix > 0);
            }
            other => panic!("expected Retryable, got {other:?}"),
        }

        let long_rate = limit_of("HTTP 429 Too Many Requests, try again in 200s").unwrap();
        match long_rate.disposition(0, 30) {
            LimitDisposition::Retryable { after_secs, .. } => {
                assert_eq!(after_secs, 200, "long Retry-After must exceed max_wait_secs to pause instead of tight sleep");
            }
            other => panic!("expected Retryable, got {other:?}"),
        }

        let quota = limit_of("individual quota reached").unwrap();
        match quota.disposition(2, 300) {
            LimitDisposition::Retryable { after_secs, .. } => {
                // 15 * 2^2 = 60s + <=20% jitter -> 60..=72s
                assert!((60..=72).contains(&after_secs), "after_secs={after_secs}");
            }
            other => panic!("expected Retryable, got {other:?}"),
        }

        let wall_quota = limit_of("You've hit your usage limit. Resets 6:30 PM.").unwrap();
        match wall_quota.disposition(0, 90) {
            LimitDisposition::Retryable { after_secs, retry_at_label, .. } => {
                assert!(after_secs > 90, "wall-clock quota reset must exceed max_wait_secs to surface immediately: {after_secs}");
                assert_eq!(retry_at_label, "6:30 PM");
            }
            other => panic!("expected Retryable, got {other:?}"),
        }

        let auth = limit_of("401 unauthorized: API key missing").unwrap();
        assert_eq!(auth.disposition(0, 120), LimitDisposition::FatalAuth { kind: LimitKind::Auth });
    }

    #[test]
    fn recognizes_signed_out_and_expired_login_for_all_engines() {
        let cases = [
            // Claude (stdout result + stderr with trailing line)
            ("claude", "Not logged in · Please run /login"),
            (
                "claude",
                "claude exited without a result event\nFailed to authenticate: this login reached its time limit and cannot be renewed.\nSee `claude --help`.",
            ),
            // Codex (empty-HOME stderr + expired token)
            (
                "codex",
                "codex exited without completing its turn\nWARNING: proceeding...\nError: Not logged in. Run `codex login` or set CODEX_API_KEY.",
            ),
            (
                "codex",
                "codex: Your access token could not be refreshed. Run `codex login`.",
            ),
            // Antigravity (ACP -32000 + OAuth UNAUTHENTICATED/invalid_grant with trailing line)
            (
                "agy",
                r#"`session/new` failed: {"code":-32000,"message":"Authentication required"}"#,
            ),
            (
                "agy",
                "agent closed its output during `initialize`\nUNAUTHENTICATED: invalid_grant: Token has been expired or revoked.\nprocess exited with status 1",
            ),
            // Grok (ACP -32000 + binary auth strings)
            (
                "grok",
                r#"`session/new` failed: {"code":-32000,"message":"Authentication required","data":"no auth method id provided"}"#,
            ),
            (
                "grok",
                "agent closed its output during `session/new`\nRun `grok login` to sign in with the required team.\nFor more info see docs.",
            ),
            (
                "grok",
                "could not renew it in the background. Run /login to sign in again.",
            ),
            // OpenCode (binary auth strings + stderr with trailing line)
            (
                "opencode",
                "agent closed its output during `session/prompt`\nAuthentication failed. Check your credentials\nSee `opencode auth --help`.",
            ),
            (
                "opencode",
                "API key is missing. Pass it as the 'apiKey' parameter",
            ),
            ("opencode", "Authentication expired"),
        ];
        for (engine, text) in cases {
            let err = anyhow::anyhow!("{text}");
            let hit = limit_from_error(&err)
                .unwrap_or_else(|| panic!("expected LimitKind::Auth for {engine}: {text:?}"));
            assert_eq!(hit.kind, LimitKind::Auth, "wrong kind for {engine}: {text:?}");
        }
    }

    #[test]
    fn coding_answers_mentioning_rate_limit_or_quota_are_not_limits() {
        let not_limits = [
            // Short summary after real work
            ("I added rate limit middleware in src/http.rs.", true),
            ("Fixed the quota exceeded error handler and ran cargo test.", true),
            ("Done. The API now returns HTTP 429 when the rate limit is hit.", true),
            // Plain prose explaining a concept
            ("A rate limit caps how many requests a client can send in a window.", false),
            // Code block with limit words on first and last lines
            (
                "Here is the rate limit middleware:\n```rust\nfn check_rate_limit() -> u16 { 429 }\n```\nThe quota exceeded branch is covered by unit tests.",
                true,
            ),
            (
                "Here is the rate limit middleware:\n```rust\nfn check_rate_limit() -> u16 { 429 }\n```\nThe quota exceeded branch is covered by unit tests.",
                false,
            ),
            // Long multi-line coding answer mentioning rate limit on first line and quota on last line
            (
                "Added rate limit handling across the API client.\n\n1. Added retry backoff.\n2. Updated docs.\n\nAll tests pass, including the quota exceeded case.",
                true,
            ),
            (
                "Added rate limit handling across the API client.\n\n1. Added retry backoff.\n2. Updated docs.\n\nAll tests pass, including the quota exceeded case.",
                false,
            ),
        ];
        for (text, worked) in not_limits {
            assert!(
                limit_of_answer(text, worked).is_none(),
                "coding answer (worked={worked}) falsely flagged as limit: {text:?}"
            );
        }

        // Real provider limits still surface.
        assert_eq!(
            limit_of_answer("You've hit your usage limit. Resets 6:30 PM.", true).unwrap().kind,
            LimitKind::Quota
        );
        assert_eq!(
            limit_of_answer("Rate limit exceeded. Try again in 30s.", true).unwrap().kind,
            LimitKind::RateLimit
        );
        let agy = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 135h35m54s.";
        assert_eq!(limit_of_answer(agy, true).unwrap().kind, LimitKind::Quota);
        let appended = format!("Updated `src/api.rs` with tests.\n\n```rust\nfn f() {{}}\n```\n\n{agy}");
        assert_eq!(limit_of_answer(&appended, true).unwrap().kind, LimitKind::Quota);
        assert_eq!(
            limit_of_answer("Not logged in. Please run /login", false).unwrap().kind,
            LimitKind::Auth
        );
    }
}
