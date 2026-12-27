//! "Talk from anywhere": one key in the desktop's own shortcut list that starts this app with `--talk`.
//!
//! A Wayland app cannot listen for keys while another window has them, so the desktop has to do it.
//! GNOME keeps such shortcuts in gsettings. Nothing is written until the person turns it on.

use std::path::Path;

const LIST: [&str; 2] = ["org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings"];
const OURS: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/taskmaster-talk/";
const KEYS: &str = "<Super>j";

/// Runs `gsettings` with these words and gives back what it printed.
pub type Run<'a> = &'a dyn Fn(&[&str]) -> Option<String>;

pub fn gsettings(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("gsettings").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The paths in `['/a/', '/b/']` or `@as []`.
fn paths(list: &str) -> Vec<String> {
    list.split('\'').skip(1).step_by(2).map(str::to_string).collect()
}

fn as_list(paths: &[String]) -> String {
    format!("[{}]", paths.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(", "))
}

fn ours() -> String {
    format!("{}.custom-keybinding:{OURS}", LIST[0])
}

/// The keys as a person reads them: `<Super>j` is "Super + J".
fn readable(keys: &str) -> String {
    let (mods, key) = keys.rsplit_once('>').unwrap_or(("", keys));
    let mut parts: Vec<String> = mods.split(['<', '>']).filter(|m| !m.is_empty()).map(str::to_string).collect();
    let mut key = key.to_string();
    if key.chars().count() == 1 {
        key = key.to_uppercase();
    }
    parts.push(key);
    parts.join(" + ")
}

#[derive(serde::Serialize, Debug, PartialEq, Eq)]
pub struct TalkShortcut {
    pub supported: bool,
    pub enabled: bool,
    pub keys: String,
}

pub fn state(run: Run) -> TalkShortcut {
    let list = run(&["get", LIST[0], LIST[1]]);
    let enabled = list.as_deref().is_some_and(|l| paths(l).iter().any(|p| p == OURS));
    // The person may have picked other keys in the desktop's own settings.
    let set = enabled.then(|| run(&["get", &ours(), "binding"])).flatten().map(|k| k.trim_matches('\'').to_string());
    TalkShortcut { supported: list.is_some(), enabled, keys: readable(set.as_deref().filter(|k| !k.is_empty()).unwrap_or(KEYS)) }
}

pub fn set(run: Run, enabled: bool, exe: &Path) -> Result<TalkShortcut, String> {
    let failed = || "The desktop did not take the shortcut.".to_string();
    // Without the list as it is now, other shortcuts would be lost.
    let mut all = paths(&run(&["get", LIST[0], LIST[1]]).ok_or_else(failed)?);
    let had = all.iter().any(|p| p == OURS);
    let ours = ours();
    if enabled {
        // An app that was updated while it ran is known by its old name with this at the end.
        let exe = exe.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        if exe.contains(['\'', '"', '\\']) {
            return Err(failed());
        }
        run(&["set", &ours, "name", "Talk to Taskmaster"]).ok_or_else(failed)?;
        run(&["set", &ours, "command", &format!("\"{exe}\" --talk")]).ok_or_else(failed)?;
        if !had {
            run(&["set", &ours, "binding", KEYS]).ok_or_else(failed)?;
            all.push(OURS.into());
            run(&["set", LIST[0], LIST[1], &as_list(&all)]).ok_or_else(failed)?;
        }
    } else if had {
        all.retain(|p| p != OURS);
        run(&["set", LIST[0], LIST[1], &as_list(&all)]).ok_or_else(failed)?;
        run(&["reset-recursively", &ours]);
    }
    Ok(state(run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Stands in for `gsettings`, so no test touches the real desktop.
    fn fake(kept: &RefCell<HashMap<String, String>>, args: &[&str]) -> Option<String> {
        let mut kept = kept.borrow_mut();
        match args {
            ["get", schema, key] => Some(kept.get(&format!("{schema} {key}")).cloned().unwrap_or("''".into())),
            ["set", schema, key, value] => {
                kept.insert(format!("{schema} {key}"), value.to_string());
                Some(String::new())
            }
            ["reset-recursively", schema] => {
                kept.retain(|k, _| !k.starts_with(&format!("{schema} ")));
                Some(String::new())
            }
            _ => None,
        }
    }

    #[test]
    fn the_shortcut_is_added_beside_the_persons_own_and_taken_away_alone() {
        let list = format!("{} {}", LIST[0], LIST[1]);
        let kept = RefCell::new(HashMap::from([(list.clone(), "['/mine/custom0/']".to_string())]));
        let run = |args: &[&str]| fake(&kept, args);
        assert_eq!(state(&run), TalkShortcut { supported: true, enabled: false, keys: "Super + J".into() });

        let on = set(&run, true, Path::new("/home/a b/taskmaster-desktop (deleted)")).unwrap();
        assert!(on.enabled);
        assert_eq!(kept.borrow()[&list], format!("['/mine/custom0/', '{OURS}']"));
        assert_eq!(kept.borrow()[&format!("{} command", ours())], "\"/home/a b/taskmaster-desktop\" --talk");

        // Keys chosen in the desktop's settings stay when it is turned on again.
        kept.borrow_mut().insert(format!("{} binding", ours()), "'<Control><Alt>space'".into());
        assert_eq!(set(&run, true, Path::new("/x/taskmaster-desktop")).unwrap().keys, "Control + Alt + space");
        assert_eq!(paths(&kept.borrow()[&list]).len(), 2);

        assert!(!set(&run, false, Path::new("/x")).unwrap().enabled);
        assert_eq!(kept.borrow()[&list], "['/mine/custom0/']");
        assert_eq!(kept.borrow().len(), 1, "nothing is left behind");
    }

    #[test]
    fn without_gnome_nothing_is_offered_or_written() {
        let none = |_: &[&str]| None;
        assert!(!state(&none).supported);
        assert!(set(&none, true, Path::new("/x")).is_err());
        assert!(paths("@as []").is_empty());
    }
}
