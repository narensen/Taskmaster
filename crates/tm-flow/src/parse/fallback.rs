//! Multi-language heuristic AST-lite extractor for `.flow`.
//!
//! Used for languages without a compiled tree-sitter grammar (Go, Java, Kotlin, Ruby,
//! C/C++, C#, PHP, Swift, Scala, Zig, Lua, Shell, Protobuf, GraphQL, SQL, etc.) or
//! when a language's Cargo feature is disabled. Extracts symbols with multi-line block
//! spans, doc comments, imports, and lightweight call sites so polyglot repositories
//! participate in `smart_context`, `search`, `impact`, `callers`, and `taint`.

use std::path::Path;

use crate::model::{Node, NodeKind, NodeStatus, body_hash, file_node_id, sig_hash};
use crate::parse::{NameCounter, ParsedFile, RawCall, RawImport, clean_signature, make_file_node};

const CALL_KEYWORDS: &[&str] = &[
    "if", "else", "for", "while", "switch", "case", "match", "return", "sizeof", "typeof",
    "catch", "throw", "new", "delete", "fn", "func", "function", "def", "class", "struct",
    "enum", "interface", "trait", "impl", "type", "import", "from", "use", "require",
];

pub fn parse(path: &str, lang: &str, source: &str, blob: &str) -> ParsedFile {
    let file_id = file_node_id(lang, path);
    let mut nodes = vec![make_file_node(lang, path, source, None)];
    let mut imports: Vec<RawImport> = Vec::new();
    let mut calls: Vec<RawCall> = Vec::new();
    let mut counter = NameCounter::default();

    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let all_lines: Vec<&str> = source.lines().collect();

    for (idx, raw) in all_lines.iter().enumerate() {
        let line = raw.trim();
        let is_md = matches!(ext.as_str(), "md" | "mdx");
        if line.is_empty()
            || line.starts_with("//")
            || (!is_md && line.starts_with('#'))
            || line.starts_with("/*")
        {
            extract_import_line(&ext, line, &mut imports);
            continue;
        }
        extract_import_line(&ext, line, &mut imports);

        let line_no = idx as u32 + 1;
        let extracted: Option<(String, NodeKind, bool, String)> = match ext.as_str() {
            "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs" => {
                let (exported, rest) = if let Some(r) = line.strip_prefix("export default ") {
                    (true, r)
                } else if let Some(r) = line.strip_prefix("export ") {
                    (true, r)
                } else {
                    (false, line)
                };
                let rest = rest.strip_prefix("async ").unwrap_or(rest);
                match_prefixes(
                    rest,
                    &[
                        ("function ", NodeKind::Function),
                        ("interface ", NodeKind::Type),
                        ("type ", NodeKind::Type),
                        ("class ", NodeKind::Class),
                        ("enum ", NodeKind::Type),
                        ("const ", NodeKind::Const),
                    ],
                )
                .map(|(name, kind)| (name, kind, exported, clean_signature(line.trim_end_matches('{'))))
            }
            "rs" => {
                let (exported, rest) = if let Some(r) = line.strip_prefix("pub(crate) ") {
                    (true, r)
                } else if let Some(r) = line.strip_prefix("pub ") {
                    (true, r)
                } else {
                    (false, line)
                };
                let rest = rest.strip_prefix("async ").unwrap_or(rest);
                match_prefixes(
                    rest,
                    &[
                        ("fn ", NodeKind::Function),
                        ("struct ", NodeKind::Type),
                        ("enum ", NodeKind::Type),
                        ("trait ", NodeKind::Type),
                        ("type ", NodeKind::Type),
                        ("const ", NodeKind::Const),
                    ],
                )
                .map(|(name, kind)| (name, kind, exported, clean_signature(line.trim_end_matches('{'))))
            }
            "py" | "pyi" if !raw.starts_with(' ') && !raw.starts_with('\t') => {
                let rest = line.strip_prefix("async ").unwrap_or(line);
                match_prefixes(rest, &[("def ", NodeKind::Function), ("class ", NodeKind::Class)])
                    .map(|(name, kind)| {
                        let exported = !name.starts_with('_');
                        (name, kind, exported, clean_signature(line.trim_end_matches(':')))
                    })
            }
            "go" if !raw.starts_with(' ') && !raw.starts_with('\t') => {
                if let Some(after) = line.strip_prefix("func ") {
                    let after_recv = if let Some(rest) = after.strip_prefix('(') {
                        rest.split_once(')').map(|(_, r)| r.trim()).unwrap_or(after)
                    } else {
                        after
                    };
                    leading_ident(after_recv).map(|name| {
                        let exported = name.chars().next().is_some_and(char::is_uppercase);
                        (name.to_string(), NodeKind::Function, exported, clean_signature(line.trim_end_matches('{')))
                    })
                } else {
                    match_prefixes(line, &[("type ", NodeKind::Type), ("const ", NodeKind::Const)])
                        .map(|(name, kind)| {
                            let exported = name.chars().next().is_some_and(char::is_uppercase);
                            (name, kind, exported, clean_signature(line.trim_end_matches('{')))
                        })
                }
            }
            "rb" if !raw.starts_with(' ') && !raw.starts_with('\t') => {
                match_prefixes(
                    line,
                    &[("def ", NodeKind::Function), ("class ", NodeKind::Class), ("module ", NodeKind::Module)],
                )
                .map(|(name, kind)| (name, kind, true, clean_signature(line)))
            }
            "proto" => match_prefixes(
                line,
                &[
                    ("service ", NodeKind::InterfaceOrContract()),
                    ("message ", NodeKind::Type),
                    ("rpc ", NodeKind::Method),
                    ("enum ", NodeKind::Type),
                ],
            )
            .map(|(name, kind)| (name, kind, true, clean_signature(line.trim_end_matches('{')))),
            "graphql" | "gql" => match_prefixes(
                line,
                &[
                    ("type ", NodeKind::Type),
                    ("input ", NodeKind::Type),
                    ("interface ", NodeKind::Type),
                    ("enum ", NodeKind::Type),
                    ("query ", NodeKind::Function),
                    ("mutation ", NodeKind::Function),
                ],
            )
            .map(|(name, kind)| (name, kind, true, clean_signature(line.trim_end_matches('{')))),
            "md" | "mdx" if line.starts_with('#') => {
                let heading = line.trim_start_matches('#').trim();
                (!heading.is_empty()).then(|| {
                    let clean = heading
                        .chars()
                        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == ' ')
                        .collect::<String>()
                        .trim()
                        .replace(' ', "_");
                    (clean, NodeKind::Module, true, clean_signature(line))
                })
            }
            "css" | "scss" if !raw.starts_with(' ') && !raw.starts_with('\t') && line.ends_with('{') => {
                let sel = line.trim_end_matches('{').trim();
                (!sel.is_empty() && !sel.starts_with('@')).then(|| {
                    let name = sel.split([',', ':', ' ']).next().unwrap_or(sel).trim().to_string();
                    (name, NodeKind::Type, true, clean_signature(sel))
                })
            }
            "toml" if line.starts_with('[') && line.ends_with(']') => {
                let sect = line.trim_matches(['[', ']', ' ']);
                (!sect.is_empty()).then(|| (sect.to_string(), NodeKind::Module, true, clean_signature(line)))
            }
            "json" if !raw.starts_with("    ") && line.starts_with('"') && line.contains("\":") => {
                line.split_once("\":").map(|(k, _)| {
                    let name = k.trim_matches('"').to_string();
                    (name, NodeKind::Const, true, clean_signature(line))
                })
            }
            "yaml" | "yml" if !raw.starts_with(' ') && !raw.starts_with('\t') && line.ends_with(':') => {
                let key = line.trim_end_matches(':').trim();
                (!key.is_empty()).then(|| (key.to_string(), NodeKind::Module, true, clean_signature(line)))
            }
            "sql" => {
                let upper = line.to_ascii_lowercase();
                match_prefixes(
                    &upper,
                    &[
                        ("create table ", NodeKind::Type),
                        ("create or replace function ", NodeKind::Function),
                        ("create function ", NodeKind::Function),
                        ("create view ", NodeKind::Type),
                    ],
                )
                .map(|(name, kind)| (name, kind, true, clean_signature(line)))
            }
            _ => {
                let rest = line
                    .strip_prefix("export ")
                    .or_else(|| line.strip_prefix("public "))
                    .or_else(|| line.strip_prefix("protected "))
                    .or_else(|| line.strip_prefix("private "))
                    .or_else(|| line.strip_prefix("internal "))
                    .or_else(|| line.strip_prefix("pub "))
                    .unwrap_or(line);
                let rest = rest
                    .strip_prefix("static ")
                    .or_else(|| rest.strip_prefix("async "))
                    .unwrap_or(rest);
                match_prefixes(
                    rest,
                    &[
                        ("class ", NodeKind::Class),
                        ("interface ", NodeKind::Type),
                        ("struct ", NodeKind::Type),
                        ("enum ", NodeKind::Type),
                        ("trait ", NodeKind::Type),
                        ("fn ", NodeKind::Function),
                        ("fun ", NodeKind::Function),
                        ("func ", NodeKind::Function),
                        ("function ", NodeKind::Function),
                        ("def ", NodeKind::Function),
                        ("service ", NodeKind::Type),
                    ],
                )
                .map(|(name, kind)| (name, kind, !line.starts_with("private "), clean_signature(line.trim_end_matches('{'))))
            }
        };

        if let Some((name, kind, exported, sig)) = extracted {
            let end_line = estimate_block_end(&ext, &all_lines, idx);
            let span_text = all_lines[idx..end_line].join("\n");
            let doc = preceding_doc_comment(&all_lines, idx);
            let id = counter.next_id(lang, path, &name);

            if matches!(kind, NodeKind::Function | NodeKind::Method) {
                extract_call_sites(&id, &all_lines[idx..end_line], &mut calls);
            }

            nodes.push(Node {
                id,
                kind,
                name,
                path: path.to_string(),
                parent: None,
                span: [line_no, end_line as u32],
                sig_hash: sig_hash(&sig),
                body_hash: body_hash(&span_text),
                sig,
                exported,
                doc,
                owner: None,
                anchors: None,
                status: NodeStatus::Built,
            });
        }
    }

    ParsedFile {
        path: path.to_string(),
        lang: lang.to_string(),
        blob: blob.to_string(),
        file_id,
        nodes,
        imports,
        relations: Vec::new(),
        calls,
    }
}

trait ProtoKindExt {
    #[allow(non_snake_case)]
    fn InterfaceOrContract() -> Self;
}

impl ProtoKindExt for NodeKind {
    fn InterfaceOrContract() -> Self {
        NodeKind::Type
    }
}

fn estimate_block_end(ext: &str, lines: &[&str], start_idx: usize) -> usize {
    if matches!(ext, "py" | "pyi" | "rb") {
        let base_indent = lines[start_idx].len() - lines[start_idx].trim_start().len();
        let mut end = start_idx + 1;
        while end < lines.len() {
            let l = lines[end];
            if l.trim().is_empty() {
                end += 1;
                continue;
            }
            let indent = l.len() - l.trim_start().len();
            if ext == "rb" && l.trim() == "end" && indent <= base_indent {
                end += 1;
                break;
            }
            if indent <= base_indent {
                break;
            }
            end += 1;
        }
        return end.min(start_idx + 220);
    }

    let mut depth: i32 = 0;
    let mut seen_open = false;
    let limit = (start_idx + 250).min(lines.len());
    for (offset, l) in lines[start_idx..limit].iter().enumerate() {
        for ch in l.chars() {
            if ch == '{' {
                depth += 1;
                seen_open = true;
            } else if ch == '}' {
                depth -= 1;
            }
        }
        if seen_open && depth <= 0 {
            return start_idx + offset + 1;
        }
        if !seen_open && offset > 2 {
            break;
        }
    }
    start_idx + 1
}

fn preceding_doc_comment(lines: &[&str], idx: usize) -> Option<String> {
    if idx == 0 {
        return None;
    }
    let prev = lines[idx - 1].trim();
    for prefix in ["///", "//!", "##", "# "] {
        if let Some(rest) = prev.strip_prefix(prefix) {
            let clean = rest.trim();
            if !clean.is_empty() {
                return Some(clean.chars().take(160).collect());
            }
        }
    }
    None
}

fn extract_import_line(ext: &str, line: &str, imports: &mut Vec<RawImport>) {
    if let Some(after) = line.strip_prefix("#include ") {
        let module = after.trim().trim_matches(|c| c == '"' || c == '<' || c == '>');
        if !module.is_empty() {
            imports.push(RawImport {
                module: module.to_string(),
                relative_dots: 0,
                names: Vec::new(),
                module_alias: None,
                wildcard: false,
            });
        }
    } else if matches!(ext, "go" | "java" | "kt" | "kts" | "swift" | "scala" | "dart")
        && let Some(after) = line.strip_prefix("import ")
    {
        let module = after
            .trim()
            .trim_end_matches(';')
            .trim_matches('"')
            .trim();
        if !module.is_empty() && !module.starts_with('(') {
            imports.push(RawImport {
                module: module.to_string(),
                relative_dots: 0,
                names: Vec::new(),
                module_alias: None,
                wildcard: false,
            });
        }
    } else if let Some(after) = line.strip_prefix("use ")
        && let Some((mod_part, _)) = after.trim_end_matches(';').split_once("::")
    {
        imports.push(RawImport {
            module: mod_part.trim().to_string(),
            relative_dots: 0,
            names: Vec::new(),
            module_alias: None,
            wildcard: after.contains('*'),
        });
    }
}

fn extract_call_sites(from_id: &str, body_lines: &[&str], calls: &mut Vec<RawCall>) {
    let mut seen: Vec<String> = Vec::new();
    for (line_idx, raw) in body_lines.iter().enumerate() {
        if line_idx == 0 {
            continue;
        }
        let bytes = raw.as_bytes();
        for (pos, &b) in bytes.iter().enumerate() {
            if b != b'(' || pos == 0 {
                continue;
            }
            let mut start = pos;
            while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
                start -= 1;
            }
            if start == pos {
                continue;
            }
            let name = &raw[start..pos];
            if name.len() < 2 || CALL_KEYWORDS.contains(&name) {
                continue;
            }
            let receiver = if start >= 2 && bytes[start - 1] == b'.' {
                let mut r_start = start - 1;
                while r_start > 0 && (bytes[r_start - 1].is_ascii_alphanumeric() || bytes[r_start - 1] == b'_') {
                    r_start -= 1;
                }
                (r_start < start - 1).then(|| raw[r_start..start - 1].to_string())
            } else {
                None
            };
            if seen.contains(&name.to_string()) {
                continue;
            }
            seen.push(name.to_string());
            calls.push(RawCall {
                from_id: from_id.to_string(),
                receiver,
                callee: name.to_string(),
                enclosing_type: None,
                receiver_type: None,
            });
        }
    }
}

fn match_prefixes(text: &str, prefixes: &[(&str, NodeKind)]) -> Option<(String, NodeKind)> {
    for &(prefix, kind) in prefixes {
        if let Some(after) = text.strip_prefix(prefix)
            && let Some(ident) = leading_ident(after)
        {
            return Some((ident.to_string(), kind));
        }
    }
    None
}

fn leading_ident(text: &str) -> Option<&str> {
    let trimmed = text.trim_start();
    let end = trimmed
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(trimmed.len());
    if end == 0 { None } else { Some(&trimmed[..end]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_tracks_multiline_spans_and_calls_for_polyglot_sources() {
        let go_src = "package main\n\nimport \"net/http\"\n\n/// Handles requests.\nfunc HandleAuth(w http.ResponseWriter) {\n    validateToken()\n}\n";
        let parsed = parse("cmd/auth.go", "go", go_src, "abc");
        let sym = parsed.nodes.iter().find(|n| n.name == "HandleAuth").unwrap();
        assert_eq!(sym.span, [6, 8]);
        assert_eq!(sym.doc.as_deref(), Some("Handles requests."));
        assert!(sym.exported);
        assert!(parsed.calls.iter().any(|c| c.callee == "validateToken"));
        assert!(parsed.imports.iter().any(|i| i.module == "net/http"));
    }
}
