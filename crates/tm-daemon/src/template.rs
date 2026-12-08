//! A starting point for a new project.
//!
//! A template is a set of shared files plus a note for the planner. The files are written
//! when the contracts are locked, and a file the project already has is left alone. The
//! note, `TEMPLATE.md`, says where pages live and what they may import; it is given to the
//! planner and is not copied into the project.
//!
//! `next` is built in. Any other name is a directory laid out the same way.

use std::path::Path;

use anyhow::{Context, bail};
use tm_core::ContractFile;

const GUIDE: &str = "TEMPLATE.md";
const MAX_FILES: usize = 200;
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub name: String,
    /// What the planner is told about the layout. Empty when the template has no note.
    pub guide: String,
    pub files: Vec<ContractFile>,
}

const NEXT: [(&str, &str); 7] = [
    ("package.json", include_str!("../templates/next/package.json")),
    ("tsconfig.json", include_str!("../templates/next/tsconfig.json")),
    ("next-env.d.ts", include_str!("../templates/next/next-env.d.ts")),
    ("next.config.mjs", include_str!("../templates/next/next.config.mjs")),
    // Stored without the dot so the template's own ignore file does not act on this repo.
    (".gitignore", include_str!("../templates/next/gitignore")),
    ("app/layout.tsx", include_str!("../templates/next/app/layout.tsx")),
    ("app/globals.css", include_str!("../templates/next/app/globals.css")),
];

const VITE_REACT: [(&str, &str); 7] = [
    ("package.json", include_str!("../templates/vite-react/package.json")),
    ("tsconfig.json", include_str!("../templates/vite-react/tsconfig.json")),
    ("index.html", include_str!("../templates/vite-react/index.html")),
    (".gitignore", include_str!("../templates/vite-react/gitignore")),
    ("src/main.tsx", include_str!("../templates/vite-react/src/main.tsx")),
    ("src/App.tsx", include_str!("../templates/vite-react/src/App.tsx")),
    ("src/styles.css", include_str!("../templates/vite-react/src/styles.css")),
];

const LANDING: [(&str, &str); 3] = [
    ("index.html", include_str!("../templates/landing/index.html")),
    ("styles.css", include_str!("../templates/landing/styles.css")),
    ("app.js", include_str!("../templates/landing/app.js")),
];

const FASTAPI: [(&str, &str); 3] = [
    ("pyproject.toml", include_str!("../templates/fastapi/pyproject.toml")),
    ("app/main.py", include_str!("../templates/fastapi/app/main.py")),
    ("tests/test_health.py", include_str!("../templates/fastapi/tests/test_health.py")),
];

const EXTENSION: [(&str, &str); 4] = [
    ("manifest.json", include_str!("../templates/extension/manifest.json")),
    ("popup.html", include_str!("../templates/extension/popup.html")),
    ("popup.css", include_str!("../templates/extension/popup.css")),
    ("popup.js", include_str!("../templates/extension/popup.js")),
];

/// The templates every daemon has. Any directory with the same layout works too.
pub const BUILT_IN: [&str; 5] = ["next", "vite-react", "landing", "fastapi", "extension"];

fn builtin(name: &str, guide: &str, pairs: &[(&str, &str)]) -> Template {
    Template {
        name: name.into(),
        guide: guide.trim().to_string(),
        files: pairs
            .iter()
            .map(|(path, content)| ContractFile {
                path: (*path).into(),
                content: (*content).into(),
                phase: 0,
            })
            .collect(),
    }
}

pub fn load(name: &str) -> anyhow::Result<Template> {
    match name {
        "next" => return Ok(builtin(name, include_str!("../templates/next/TEMPLATE.md"), &NEXT)),
        "vite-react" => return Ok(builtin(name, include_str!("../templates/vite-react/TEMPLATE.md"), &VITE_REACT)),
        "landing" => return Ok(builtin(name, include_str!("../templates/landing/TEMPLATE.md"), &LANDING)),
        "fastapi" => return Ok(builtin(name, include_str!("../templates/fastapi/TEMPLATE.md"), &FASTAPI)),
        "extension" => return Ok(builtin(name, include_str!("../templates/extension/TEMPLATE.md"), &EXTENSION)),
        _ => {}
    }
    let root = Path::new(name);
    if !root.is_dir() {
        bail!("no template `{name}`: use `next` or a directory");
    }
    let mut files = Vec::new();
    collect(root, root, &mut files)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let guide = match files.iter().position(|file| file.path == GUIDE) {
        Some(index) => files.remove(index).content.trim().to_string(),
        None => String::new(),
    };
    Ok(Template { name: name.into(), guide, files })
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<ContractFile>) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if name != ".git" && name != "node_modules" {
                collect(root, &path, out)?;
            }
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        if entry.metadata()?.len() > MAX_BYTES {
            bail!("template file {} is larger than {} KB", path.display(), MAX_BYTES / 1024);
        }
        // A template is source text. A file that is not UTF-8 is not part of one.
        let Ok(content) = std::fs::read_to_string(&path) else { continue };
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        out.push(ContractFile { path: rel, content, phase: 0 });
        if out.len() > MAX_FILES {
            bail!("template {} has more than {MAX_FILES} files", root.display());
        }
    }
    Ok(())
}

impl Template {
    /// The part of the planner's brief that describes this template.
    pub fn brief(&self) -> String {
        let mut out = format!("\nThe project starts from the `{}` template. These files will exist and are shared:\n", self.name);
        for file in &self.files {
            out.push_str(&format!("- `{}`\n", file.path));
        }
        if !self.guide.is_empty() {
            out.push_str(&format!("\n{}\n", self.guide));
        }
        out.push_str("Do not repeat a template file as a contract unless its content must change.\n");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_is_built_in_and_tells_the_planner_where_pages_go() {
        let next = load("next").unwrap();
        assert!(next.files.iter().any(|file| file.path == "package.json"));
        assert!(next.files.iter().any(|file| file.path == ".gitignore" && file.content.contains("node_modules")));
        assert!(!next.files.iter().any(|file| file.path == GUIDE));
        let brief = next.brief();
        assert!(brief.contains("`app/layout.tsx`") && brief.contains("app/<page id>/page.tsx"), "{brief}");
        assert!(load("no-such-template").is_err());
    }

    #[test]
    fn all_builtin_templates_load_cleanly() {
        for name in BUILT_IN {
            let tpl = load(name).unwrap();
            assert_eq!(tpl.name, name);
            assert!(!tpl.files.is_empty(), "{name} should have files");
            assert!(!tpl.guide.is_empty(), "{name} should have TEMPLATE.md guide");
        }
    }

    #[test]
    fn a_directory_is_a_template_and_its_note_stays_out_of_the_project() {
        let dir = std::env::temp_dir().join(format!("tm-template-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("src/main.py"), "print('hi')\n").unwrap();
        std::fs::write(dir.join("node_modules/x/index.js"), "x").unwrap();
        std::fs::write(dir.join(GUIDE), "Pages live in `src/<id>/`.\n").unwrap();
        let template = load(dir.to_str().unwrap()).unwrap();
        assert_eq!(template.files.len(), 1);
        assert_eq!(template.files[0].path, "src/main.py");
        assert_eq!(template.guide, "Pages live in `src/<id>/`.");
        let _ = std::fs::remove_dir_all(dir);
    }
}
