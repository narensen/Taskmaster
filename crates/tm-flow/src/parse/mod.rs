//! Language detection and AST/fallback parsing for `.flow`.

pub mod fallback;
#[cfg(feature = "python")]
pub mod python;
#[cfg(feature = "rust")]
pub mod rust;
#[cfg(feature = "typescript")]
pub mod typescript;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::model::{
    EdgeKind, Node, NodeKind, NodeStatus, body_hash, file_node_id, git_blob_sha,
    normalize_rel_path, sig_hash, symbol_node_id,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Jsx,
    Rust,
    Fallback(&'static str),
}

impl Language {
    pub fn name(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::TypeScript => "typescript",
            Language::Tsx => "tsx",
            Language::JavaScript => "javascript",
            Language::Jsx => "jsx",
            Language::Rust => "rust",
            Language::Fallback(name) => name,
        }
    }
}

/// Detect a supported source language from a relative file path.
pub fn detect_language(rel_path: &str) -> Option<Language> {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "py" | "pyi" => Some(Language::Python),
        "ts" | "mts" | "cts" => Some(Language::TypeScript),
        "tsx" => Some(Language::Tsx),
        "js" | "mjs" | "cjs" => Some(Language::JavaScript),
        "jsx" => Some(Language::Jsx),
        "rs" => Some(Language::Rust),
        "go" => Some(Language::Fallback("go")),
        "java" => Some(Language::Fallback("java")),
        "kt" | "kts" => Some(Language::Fallback("kotlin")),
        "rb" => Some(Language::Fallback("ruby")),
        "c" | "h" => Some(Language::Fallback("c")),
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "hh" => Some(Language::Fallback("cpp")),
        "php" => Some(Language::Fallback("php")),
        "cs" => Some(Language::Fallback("csharp")),
        "swift" => Some(Language::Fallback("swift")),
        "scala" | "sc" => Some(Language::Fallback("scala")),
        "zig" => Some(Language::Fallback("zig")),
        "lua" => Some(Language::Fallback("lua")),
        "sh" | "bash" | "zsh" => Some(Language::Fallback("shell")),
        "dart" => Some(Language::Fallback("dart")),
        "ex" | "exs" => Some(Language::Fallback("elixir")),
        "hs" => Some(Language::Fallback("haskell")),
        "ml" | "mli" => Some(Language::Fallback("ocaml")),
        "r" => Some(Language::Fallback("r")),
        "sql" => Some(Language::Fallback("sql")),
        "graphql" | "gql" => Some(Language::Fallback("graphql")),
        "proto" => Some(Language::Fallback("protobuf")),
        "vue" => Some(Language::Fallback("vue")),
        "svelte" => Some(Language::Fallback("svelte")),
        "tf" => Some(Language::Fallback("terraform")),
        "md" | "mdx" => Some(Language::Fallback("markdown")),
        "css" | "scss" => Some(Language::Fallback("css")),
        "json" => Some(Language::Fallback("json")),
        "toml" => Some(Language::Fallback("toml")),
        "yaml" | "yml" => Some(Language::Fallback("yaml")),
        "html" | "htm" => Some(Language::Fallback("html")),
        _ => None,
    }
}

/// An unresolved import extracted from a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawImport {
    /// Module specifier or path (`tinydb.btree`, `./utils`, `crate::store`).
    pub module: String,
    /// Number of leading dots for Python relative imports (`0` for non-relative).
    pub relative_dots: usize,
    /// Imported symbol bindings as `(remote_name, local_alias)`.
    pub names: Vec<(String, String)>,
    /// Optional module-level alias (`import foo as bar`, `import * as ns from './m'`).
    pub module_alias: Option<String>,
    /// True for wildcard imports (`from x import *`, `use foo::*`, `export * from './m'`).
    pub wildcard: bool,
}

/// An unresolved inheritance or implementation relation extracted from a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawRelation {
    pub from_id: String,
    pub target: String,
    pub kind: EdgeKind,
}

/// An unresolved call site extracted from a function, method, or module body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCall {
    pub from_id: String,
    /// Receiver expression (`self`, `this`, `storage`, `BTree`, `crate::mod`), if any.
    pub receiver: Option<String>,
    /// Target symbol/method name.
    pub callee: String,
    /// Enclosing class/struct/trait qualified name when inside a method.
    pub enclosing_type: Option<String>,
    /// Inferred receiver type name from local annotations or constructors, if known.
    pub receiver_type: Option<String>,
}

/// Intermediate AST extraction for a single file before cross-file resolution.
#[derive(Debug, Clone)]
pub struct ParsedFile {
    pub path: String,
    pub lang: String,
    pub blob: String,
    pub file_id: String,
    pub nodes: Vec<Node>,
    pub imports: Vec<RawImport>,
    pub relations: Vec<RawRelation>,
    pub calls: Vec<RawCall>,
}

thread_local! {
    static DEEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Room for a syntax tree as deep as a whole file. Only what is used costs memory.
const DEEP_STACK: usize = 512 << 20;

/// Run `work` where walking a very deep syntax tree cannot end the process. The walks call themselves for each level,
/// and one generated file with a long chain of `+` is thousands of levels deep, more than a server's threads can hold.
/// Wrap a loop over many files in it, so that they share one thread.
pub fn with_deep_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    if DEEP.get() {
        return work();
    }
    let run = || {
        DEEP.set(true);
        work()
    };
    std::thread::scope(|scope| match std::thread::Builder::new().name("flow-parse".into()).stack_size(DEEP_STACK).spawn_scoped(scope, run) {
        Ok(thread) => thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(err) => panic!("no thread to read source files with: {err}"),
    })
}

/// Parse one source file into its `ParsedFile` representation.
/// Returns `None` if the extension is not a recognized source language.
pub fn parse_file(rel_path: &str, source: &str) -> Option<ParsedFile> {
    detect_language(rel_path)?;
    with_deep_stack(|| parse_here(rel_path, source))
}

fn parse_here(rel_path: &str, source: &str) -> Option<ParsedFile> {
    let lang = detect_language(rel_path)?;
    let path = normalize_rel_path(rel_path);
    let blob = git_blob_sha(source.as_bytes());
    let mut parsed = match lang {
        #[cfg(feature = "python")]
        Language::Python => python::parse(&path, source, &blob),
        #[cfg(not(feature = "python"))]
        Language::Python => fallback::parse(&path, "python", source, &blob),

        #[cfg(feature = "typescript")]
        Language::TypeScript => typescript::parse(&path, "typescript", typescript::Dialect::Ts, source, &blob),
        #[cfg(not(feature = "typescript"))]
        Language::TypeScript => fallback::parse(&path, "typescript", source, &blob),

        #[cfg(feature = "typescript")]
        Language::Tsx => typescript::parse(&path, "tsx", typescript::Dialect::Tsx, source, &blob),
        #[cfg(not(feature = "typescript"))]
        Language::Tsx => fallback::parse(&path, "tsx", source, &blob),

        #[cfg(feature = "typescript")]
        Language::JavaScript => typescript::parse(&path, "javascript", typescript::Dialect::Js, source, &blob),
        #[cfg(not(feature = "typescript"))]
        Language::JavaScript => fallback::parse(&path, "javascript", source, &blob),

        #[cfg(feature = "typescript")]
        Language::Jsx => typescript::parse(&path, "jsx", typescript::Dialect::Js, source, &blob),
        #[cfg(not(feature = "typescript"))]
        Language::Jsx => fallback::parse(&path, "jsx", source, &blob),

        #[cfg(feature = "rust")]
        Language::Rust => rust::parse(&path, source, &blob),
        #[cfg(not(feature = "rust"))]
        Language::Rust => fallback::parse(&path, "rust", source, &blob),

        Language::Fallback(name) => fallback::parse(&path, name, source, &blob),
    };
    populate_node_anchors(&mut parsed.nodes, source);
    Some(parsed)
}

fn populate_node_anchors(nodes: &mut [Node], source: &str) {
    let lines: Vec<&str> = source.lines().collect();
    if lines.is_empty() {
        return;
    }
    for n in nodes {
        if n.kind == NodeKind::File || n.kind == NodeKind::Unit || n.anchors.is_some() {
            continue;
        }
        n.anchors = extract_high_signal_anchors(&lines, n.span);
    }
}

fn extract_high_signal_anchors(lines: &[&str], span: [u32; 2]) -> Option<String> {
    if span[0] == 0 || span[1] < span[0] {
        return None;
    }
    let start = (span[0] as usize).saturating_sub(1).min(lines.len());
    let end = (span[1] as usize).min(lines.len()).min(start + 180);
    if start >= end {
        return None;
    }

    let mut anchors: BTreeSet<String> = BTreeSet::new();
    let mut in_triple = false;

    for line in &lines[start..end] {
        let trimmed = line.trim();
        if trimmed.contains("\"\"\"") || trimmed.contains("'''") {
            let count = trimmed.matches("\"\"\"").count() + trimmed.matches("'''").count();
            if count % 2 == 1 {
                in_triple = !in_triple;
            }
            continue;
        }
        if in_triple || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }

        // 1. Extract meaningful quoted string literals (CLI flags, error strings, keys, codes).
        let bytes = trimmed.as_bytes();
        let mut idx = 0usize;
        while idx < bytes.len() {
            let q = bytes[idx];
            if (q == b'"' || q == b'\'' || q == b'`')
                && let Some(rel_end) = trimmed[idx + 1..].find(q as char)
            {
                let lit = trimmed[idx + 1..idx + 1 + rel_end].trim();
                if (3..=56).contains(&lit.len())
                    && !lit.contains("http://")
                    && !lit.contains("https://")
                    && lit.chars().any(|c| c.is_ascii_alphabetic())
                {
                    for tok in lit.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-') {
                        if tok.len() >= 3 && !is_anchor_noise(tok) {
                            anchors.insert(tok.to_string());
                            if anchors.len() >= 24 {
                                break;
                            }
                        }
                    }
                }
                idx += rel_end + 2;
                continue;
            }
            idx += 1;
        }
        if anchors.len() >= 24 {
            break;
        }

        // 2. Extract high-signal code identifiers (PascalCase types/errors, ALL_CAPS, multi-part snake_case).
        for tok in trimmed.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            if tok.len() < 4 || is_anchor_noise(tok) {
                continue;
            }
            let has_upper_mid = tok.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && tok.chars().any(|c| c.is_ascii_lowercase());
            let all_caps = tok.len() >= 4
                && tok.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())
                && tok.chars().any(|c| c.is_ascii_uppercase());
            let long_snake = tok.len() >= 9 && tok.contains('_');
            if has_upper_mid || all_caps || long_snake {
                anchors.insert(tok.to_string());
                if anchors.len() >= 24 {
                    break;
                }
            }
        }
        if anchors.len() >= 24 {
            break;
        }
    }

    if anchors.is_empty() {
        return None;
    }
    let mut joined = String::new();
    for a in anchors {
        if joined.len() + a.len() + 1 > 240 {
            break;
        }
        if !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(&a);
    }
    (!joined.is_empty()).then_some(joined)
}

fn is_anchor_noise(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "self" | "cls" | "none" | "true" | "false" | "return" | "value" | "values"
            | "args" | "kwargs" | "item" | "items" | "data" | "result" | "name" | "names"
            | "path" | "file" | "line" | "text" | "error" | "assert" | "raise" | "except"
            | "import" | "from" | "with" | "async" | "await" | "class" | "function" | "struct"
            | "impl" | "pub" | "let" | "mut" | "const" | "static" | "type" | "string"
            | "option" | "vec" | "str" | "int" | "bool" | "dict" | "list" | "tuple"
            | "default" | "object" | "index" | "count" | "size" | "info" | "warn"
    )
}

/// Tracks duplicate qualified names in source order to assign stable `~n` suffixes.
#[derive(Default)]
pub(crate) struct NameCounter {
    counts: HashMap<String, usize>,
}

impl NameCounter {
    pub(crate) fn next_id(&mut self, lang: &str, path: &str, qualified: &str) -> String {
        let count = self.counts.entry(qualified.to_string()).or_insert(0);
        *count += 1;
        symbol_node_id(lang, path, qualified, *count)
    }
}

/// Build the synthetic `file` node for a parsed file.
pub(crate) fn make_file_node(lang: &str, path: &str, source: &str, doc: Option<String>) -> Node {
    let lines = source.lines().count().max(1) as u32;
    let id = file_node_id(lang, path);
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string();
    Node {
        id,
        kind: NodeKind::File,
        name,
        path: path.to_string(),
        parent: None,
        span: [1, lines],
        sig: path.to_string(),
        sig_hash: sig_hash(path),
        body_hash: body_hash(source),
        exported: true,
        doc,
        anchors: None,
        owner: None,
        status: NodeStatus::Built,
    }
}

/// Collapse a multi-line header signature into one tidy line, capped at 220 chars.
pub(crate) fn clean_signature(raw: &str) -> String {
    let joined: String = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::with_capacity(joined.len().min(220));
    let mut prev_space = false;
    for ch in joined.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.len() >= 220 {
            break;
        }
    }
    out.trim().to_string()
}

/// Extract the first meaningful line from a doc comment or docstring, capped at 160 chars.
#[cfg(any(feature = "python", feature = "typescript", feature = "rust"))]
pub(crate) fn clean_doc_line(raw: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches("/**")
            .trim_start_matches("/*!")
            .trim_start_matches("/*")
            .trim_start_matches("///")
            .trim_start_matches("//!")
            .trim_start_matches("//")
            .trim_start_matches('*')
            .trim_end_matches("*/")
            .trim();
        if !trimmed.is_empty() && !trimmed.starts_with('@') {
            let line: String = trimmed.chars().take(160).collect();
            return Some(line);
        }
    }
    None
}

/// Strip leading/trailing Python string quotes (`"""`, `'''`, `"`, `'`, optional `r`/`u`/`f` prefix).
#[cfg(feature = "python")]
pub(crate) fn strip_python_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let s = trimmed.trim_start_matches(['r', 'R', 'u', 'U', 'b', 'B', 'f', 'F']);
    let inner = if let Some(rest) = s.strip_prefix("\"\"\"").and_then(|x| x.strip_suffix("\"\"\"")) {
        rest
    } else if let Some(rest) = s.strip_prefix("'''").and_then(|x| x.strip_suffix("'''")) {
        rest
    } else if let Some(rest) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        rest
    } else {
        s.strip_prefix('\'').and_then(|x| x.strip_suffix('\''))?
    };
    clean_doc_line(inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_very_deep_file_does_not_end_the_process() {
        let sum = vec!["1"; 40_000].join(" + ");
        let files = [("a.py", format!("def f():\n    return {sum}\n")), ("a.ts", format!("export function f() {{ return {sum}; }}\n")), ("a.rs", format!("pub fn f() -> u64 {{ {sum} }}\n"))];
        // As little room as a server's worker has.
        std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(move || {
                for (path, source) in files {
                    assert!(parse_file(path, &source).unwrap().nodes.iter().any(|n| n.name == "f"), "{path}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
