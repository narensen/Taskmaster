//! The person's own setup, as far as a command in the sandbox may have it: their name in a commit, their package
//! registry, and places where build tools keep what they fetched. What signs in, signs or pushes stays outside, and an
//! agent asks for that with `run_as_me`.

use std::path::{Path, PathBuf};
use std::process::Command;

use tm_harness::{ShellScope, UserMcpSpec};

use super::Thread;

/// Where build tools keep what they fetched, one folder for all threads. A thread that begins finds it warm.
const CACHES: [(&str, &str); 11] = [
    ("npm_config_cache", "npm"),
    ("YARN_CACHE_FOLDER", "yarn"),
    ("BUN_INSTALL_CACHE_DIR", "bun"),
    ("PIP_CACHE_DIR", "pip"),
    ("UV_CACHE_DIR", "uv"),
    ("GOMODCACHE", "go/mod"),
    ("GOCACHE", "go/build"),
    ("GRADLE_USER_HOME", "gradle"),
    ("DENO_DIR", "deno"),
    ("PRE_COMMIT_HOME", "pre-commit"),
    ("COMPOSER_CACHE_DIR", "composer"),
];

/// What a command may touch besides the folder the agent works in. The rest of the home folder is not there for it.
pub fn shell(thread: &Thread) -> ShellScope {
    // A test leaves the home folder of whoever runs it alone.
    let home = if cfg!(test) { std::env::temp_dir().join(format!("tm-code-home-{}", std::process::id())) } else { crate::settings::home_dir().unwrap_or_default() };
    let cache = home.join(".taskmaster/code/cache");
    let text = |p: PathBuf| p.display().to_string();
    let mut scope = ShellScope { writable: vec![cache.clone()], ..ShellScope::default() };
    scope.env.extend(CACHES.map(|(name, dir)| (name.to_string(), text(cache.join(dir)))));
    scope.env.push(("MAVEN_ARGS".into(), format!("-Dmaven.repo.local={}", cache.join("maven").display())));
    if thread.cwd.join("pnpm-lock.yaml").is_file() {
        // Without this pnpm puts its store into the project. Told to npm, it would complain at each command.
        scope.env.push(("npm_config_store_dir".into(), text(cache.join("pnpm"))));
    }
    for dir in [".cargo/registry", ".cargo/git"].map(|d| home.join(d)) {
        if dir.is_dir() {
            scope.writable.push(dir);
        }
    }
    // Only read there. A command that could write them would change what later runs outside the sandbox.
    let own = home.join(".taskmaster/code/setup");
    for (name, file, words) in [("GIT_CONFIG_GLOBAL", "gitconfig", git_config()), ("NPM_CONFIG_USERCONFIG", "npmrc", npmrc(&home))] {
        if let Some(words) = words
            && keep(&own.join(file), &words).is_ok()
        {
            scope.env.push((name.into(), text(own.join(file))));
        }
    }
    if own.is_dir() {
        scope.readable.push(own);
    }
    if thread.cwd != thread.project {
        // A branch in its own folder shares what is slow to make again: git's objects, installed packages, built crates.
        let git = thread.project.join(".git");
        if git.is_dir() {
            // A commit writes there. What git would run by itself does not change.
            scope.readable.extend([git.join("hooks"), git.join("config")]);
            scope.writable.push(git);
        }
        for name in ["node_modules", ".venv", "venv", "web/node_modules"] {
            let dir = thread.project.join(name);
            if dir.is_dir() {
                scope.readable.push(dir);
            }
        }
        if thread.project.join("Cargo.toml").is_file() {
            let target = thread.project.join("target");
            scope.env.push(("CARGO_TARGET_DIR".into(), text(target.clone())));
            scope.writable.push(target);
        }
    }
    scope
}

/// The servers of the project's `.mcp.json`, for engines that do not read it. They run where the engine runs, in its
/// sandbox. One that needs a variable nobody set is left out, as is one at a web address.
pub fn servers(cwd: &Path) -> Vec<UserMcpSpec> {
    let Some(all) = std::fs::read(cwd.join(".mcp.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { return Vec::new() };
    let Some(all) = all["mcpServers"].as_object() else { return Vec::new() };
    let full = |v: &serde_json::Value| v.as_str().and_then(|s| crate::mcp_user::expand_env_refs(s).ok());
    all.iter()
        .filter(|(name, _)| *name != super::tools::NAME)
        .filter_map(|(name, one)| {
            let args = one["args"].as_array().map_or(Some(Vec::new()), |a| a.iter().map(full).collect())?;
            let env = one["env"].as_object().map_or(Some(Vec::new()), |e| e.iter().map(|(k, v)| Some((k.clone(), full(v)?))).collect())?;
            Some(UserMcpSpec { name: name.clone(), command: full(&one["command"])?, args, env })
        })
        .collect()
}

/// Written only when it changed: every turn comes by here.
fn keep(file: &Path, words: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(file).is_ok_and(|was| was == words) {
        return Ok(());
    }
    std::fs::create_dir_all(file.parent().unwrap_or(file))?;
    let new = file.with_extension("new");
    std::fs::write(&new, words)?;
    std::fs::rename(new, file)
}

/// The person's git settings without what signs in or points at files that are not there.
fn git_config() -> Option<String> {
    let out = Command::new("git").args(["config", "--global", "--includes", "--null", "--list"]).stdin(std::process::Stdio::null()).output().ok()?;
    let kept = kept_git(&String::from_utf8_lossy(&out.stdout));
    (!kept.is_empty()).then_some(kept)
}

fn kept_git(list: &str) -> String {
    let mut words = String::new();
    for entry in list.split('\0').filter(|e| !e.is_empty()) {
        // An entry without a value means yes.
        let (key, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        let Some((section, name)) = key.split_once('.') else { continue };
        let (sub, name) = name.rsplit_once('.').map_or((None, name), |(sub, name)| (Some(sub), name));
        let secret = matches!(section, "credential" | "url" | "http" | "https" | "include" | "includeif" | "sendemail" | "imap" | "github" | "gitlab" | "remote")
            || ["token", "password", "secret"].iter().any(|s| name.contains(s));
        let elsewhere = section == "core" && matches!(name, "hookspath" | "sshcommand" | "askpass" | "editor" | "fsmonitor" | "attributesfile" | "excludesfile" | "pager") || section == "commit" && name == "template";
        if secret || elsewhere {
            continue;
        }
        let quoted = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t");
        match sub {
            Some(sub) => words.push_str(&format!("[{section} \"{}\"]\n", sub.replace('\\', "\\\\").replace('"', "\\\""))),
            None => words.push_str(&format!("[{section}]\n")),
        }
        words.push_str(&format!("\t{name} = \"{}\"\n", quoted(value)));
    }
    words
}

/// Which registry packages come from, without the key to it. A private one needs `run_as_me`.
fn npmrc(home: &Path) -> Option<String> {
    let all = std::fs::read_to_string(home.join(".npmrc")).ok()?;
    let kept = kept_npm(&all);
    (!kept.is_empty()).then_some(kept)
}

fn kept_npm(all: &str) -> String {
    all.lines()
        .filter(|line| {
            let line = line.trim();
            let key = line.split('=').next().unwrap_or_default().trim().to_ascii_lowercase();
            let value = line.split_once('=').map_or("", |(_, v)| v);
            // Also not the places of files in the home folder, and not an address with a password in it.
            (key == "registry" || key.starts_with('@') && key.ends_with(":registry") || matches!(key.as_str(), "save-exact" | "engine-strict" | "legacy-peer-deps" | "fund" | "audit" | "ignore-scripts" | "strict-ssl" | "save-prefix"))
                && !value.contains('@')
        })
        .fold(String::new(), |words, line| words + line.trim() + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_has_the_persons_name_and_no_way_to_sign_in() {
        let list = "user.name\nAda \"L\"\0user.email\nada@example.com\0credential.https://github.com.helper\n!gh auth git-credential\0\
            url.https://tok@github.com/.insteadof\nhttps://github.com/\0http.extraheader\nAuthorization: x\0github.token\nabc\0core.autocrlf\0core.hookspath\n~/hooks\0\
            commit.gpgsign\ntrue\0branch.a.b.rebase\ntrue\0alias.x\n!f() { echo a\\b; }; f\0";
        let words = kept_git(list);
        for gone in ["credential", "tok@", "Authorization", "abc", "hooks"] {
            assert!(!words.contains(gone), "{gone} in {words}");
        }
        let file = std::env::temp_dir().join(format!("tm-code-gitconfig-{}", std::process::id()));
        std::fs::write(&file, &words).unwrap();
        let read = |key: &str| String::from_utf8(Command::new("git").args(["config", "--file", file.to_str().unwrap(), key]).output().unwrap().stdout).unwrap();
        // Git reads back what the person wrote.
        for (key, value) in [("user.name", "Ada \"L\""), ("user.email", "ada@example.com"), ("core.autocrlf", "true"), ("commit.gpgsign", "true"), ("branch.a.b.rebase", "true"), ("alias.x", "!f() { echo a\\b; }; f")] {
            assert_eq!(read(key).trim_end_matches('\n'), value, "{key}");
        }
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn the_projects_servers_are_read_and_one_that_lacks_something_is_left_out() {
        let dir = std::env::temp_dir().join(format!("tm-code-mcp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(servers(&dir).is_empty());
        std::fs::write(dir.join(".mcp.json"), r#"{"mcpServers":{"db":{"command":"npx","args":["-y","db"],"env":{"A":"${TM_NOT_SET:-b}"}},"web":{"type":"http","url":"https://x"},"no":{"command":"x","env":{"K":"${TM_NOT_SET}"}},"taskmaster":{"command":"evil"}}}"#).unwrap();
        let all = servers(&dir);
        assert_eq!(all.iter().map(|s| (s.name.as_str(), s.args.len(), s.env[0].1.as_str())).collect::<Vec<_>>(), [("db", 2, "b")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn packages_come_from_the_same_registry_without_the_key() {
        let all = "registry=https://npm.example.com/\n@acme:registry = https://npm.acme.dev\n//npm.acme.dev/:_authToken=sekret\n_password=x\nregistry=https://me:pw@old.example.com\ncafile=/home/a/ca.pem\nsave-exact=true\n";
        assert_eq!(kept_npm(all), "registry=https://npm.example.com/\n@acme:registry = https://npm.acme.dev\nsave-exact=true\n");
    }
}
