//! Default data locations, shared by every frontend.

use std::env;
use std::path::PathBuf;

/// Per-user data directory (`$XDG_DATA_HOME` or the platform equivalent).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }

    #[cfg(windows)]
    {
        env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    #[cfg(not(windows))]
    {
        env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| PathBuf::from(home).join(".local/share"))
    }
}

/// `$XDG_DATA_HOME/cime/user.tsv` (or the platform equivalent).
pub fn default_user_path() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("cime").join("user.tsv"))
}

/// Candidate dictionary paths, in priority order.
///
/// Frontends try each path until one exists. `CIME_DICT` always wins.
pub fn default_dict_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    if let Some(path) = env::var_os("CIME_DICT").filter(|v| !v.is_empty()) {
        paths.push(PathBuf::from(path));
    }

    if let Some(dir) = data_dir() {
        paths.push(dir.join("cime").join("dict.idx"));
        paths.push(dir.join("cime").join("dict.tsv"));
    }
    // The installer writes to /usr/local, so prefer it over a distro copy.
    paths.push(PathBuf::from("/usr/local/share/cime/dict.idx"));
    paths.push(PathBuf::from("/usr/local/share/cime/dict.tsv"));
    paths.push(PathBuf::from("/usr/share/cime/dict.idx"));
    paths.push(PathBuf::from("/usr/share/cime/dict.tsv"));

    // Development checkouts and `cargo run` from the workspace root.
    paths.push(PathBuf::from("data/dict.idx"));
    paths.push(PathBuf::from("data/dict.tsv"));
    paths.push(PathBuf::from("data/seed.tsv"));

    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        paths.push(dir.join("../share/cime/dict.idx"));
        paths.push(dir.join("../share/cime/dict.tsv"));
        paths.push(dir.join("data/dict.idx"));
        paths.push(dir.join("data/dict.tsv"));
        paths.push(dir.join("data/seed.tsv"));
    }

    paths
}
