//! The real path of a file or folder, in the form other programs take.
//!
//! Windows answers `\\?\C:\work`. `cmd.exe` refuses to start in such a folder, git and node trip over it,
//! and nobody wants to read it, so the short form is used wherever it means the same thing.

use std::path::{Path, PathBuf};

/// `std::fs::canonicalize` without the `\\?\` of Windows.
pub fn canonicalize(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    Ok(if cfg!(windows) { real.to_str().and_then(short).map(PathBuf::from).unwrap_or(real) } else { real })
}

/// `path.real_path()`: [`canonicalize`] as a method.
pub trait RealPath {
    fn real_path(&self) -> std::io::Result<PathBuf>;
}

impl RealPath for Path {
    fn real_path(&self) -> std::io::Result<PathBuf> {
        canonicalize(self)
    }
}

/// The short form of a Windows path, or nothing when only the long form is right: a long path, a
/// device, or a name that Windows would change (`aux`, `name.`).
fn short(real: &str) -> Option<String> {
    let rest = real.strip_prefix(r"\\?\")?;
    let plain = match rest.strip_prefix(r"UNC\") {
        Some(share) => format!(r"\\{share}"),
        None if rest.as_bytes().get(1..3) == Some(br":\") => rest.to_string(),
        None => return None,
    };
    let reserved = |part: &str| {
        let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
        let numbered = |kind: &str| stem.strip_prefix(kind).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
        part.ends_with(['.', ' ']) || matches!(stem.as_str(), "AUX" | "CON" | "NUL" | "PRN") || numbered("COM") || numbered("LPT")
    };
    (plain.len() < 248 && !rest.split('\\').any(reserved)).then_some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_path_is_short_when_it_means_the_same() {
        assert_eq!(short(r"\\?\C:\Users\me\game").as_deref(), Some(r"C:\Users\me\game"));
        assert_eq!(short(r"\\?\C:\").as_deref(), Some(r"C:\"));
        assert_eq!(short(r"\\?\UNC\nas\work").as_deref(), Some(r"\\nas\work"));
        assert_eq!(short(r"\\?\Volume{1}\x"), None);
        assert_eq!(short(r"\\?\C:\a\nul.txt"), None);
        assert_eq!(short(r"\\?\C:\a\name."), None);
        assert_eq!(short(&format!(r"\\?\C:\{}", "a".repeat(300))), None);
        assert_eq!(short("/home/me"), None);
    }

    #[test]
    fn a_path_resolves_like_std() {
        let dir = std::env::temp_dir();
        #[cfg(unix)]
        assert_eq!(dir.real_path().unwrap(), std::fs::canonicalize(&dir).unwrap());
        assert!(dir.join("not-here-at-all").real_path().is_err());
    }
}
