//! Local-only, per-user frequency learning.
//!
//! Every time a candidate is committed we bump its count. The count is used as
//! a ranking bonus, so frequently chosen words rise to the top. Nothing leaves
//! the machine.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

const MAX_SAVED_ENTRIES: usize = 20_000;
const BONUS_WEIGHT: f64 = 3.0;

/// User-selected candidate counts.
#[derive(Debug)]
pub struct UserModel {
    counts: HashMap<String, u64>,
    path: Option<PathBuf>,
    dirty: bool,
}

impl UserModel {
    /// A model that is never persisted. Useful for tests and one-shot CLI calls.
    pub fn in_memory() -> Self {
        Self {
            counts: HashMap::new(),
            path: None,
            dirty: false,
        }
    }

    /// Load a model from `path`. A missing file is treated as an empty model.
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut counts = HashMap::new();

        if let Ok(file) = File::open(&path) {
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                let mut columns = line.splitn(2, '\t');
                let text = columns.next().unwrap_or("").trim();
                let count = columns
                    .next()
                    .unwrap_or("0")
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(0);

                if !text.is_empty() && count > 0 {
                    counts.insert(text.to_owned(), count);
                }
            }
        }

        Self {
            counts,
            path: Some(path),
            dirty: false,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Ranking bonus for `text`: logarithmic, so a word cannot run away.
    pub fn bonus(&self, text: &str) -> f64 {
        let count = self.counts.get(text).copied().unwrap_or(0);
        ((1 + count) as f64).ln() * BONUS_WEIGHT
    }

    pub fn count(&self, text: &str) -> u64 {
        self.counts.get(text).copied().unwrap_or(0)
    }

    /// Record that the user committed `text`.
    pub fn record(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let count = self.counts.entry(text.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        self.dirty = true;
    }

    /// Persist the model, if it has a path and changed.
    pub fn save(&mut self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if !self.dirty {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut items: Vec<(&String, &u64)> = self.counts.iter().collect();
        items.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));

        let tmp = path.with_extension("tmp");
        {
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
            }
            for (text, count) in items.into_iter().take(MAX_SAVED_ENTRIES) {
                writeln!(file, "{text}\t{count}")?;
            }
        }

        // `rename` replaces atomically on Unix, but not on Windows.
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path)?;
        }

        self.dirty = false;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.counts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_boosts() {
        let mut model = UserModel::in_memory();
        assert_eq!(model.bonus("你好"), 0.0);
        model.record("你好");
        model.record("你好");
        assert!(model.bonus("你好") > 1.0);
        assert_eq!(model.count("你好"), 2);
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("cime-user-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("user.tsv");

        let mut model = UserModel::load(&path);
        model.record("你好");
        model.save().unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_and_reloads() {
        let dir = std::env::temp_dir().join(format!("cime-user-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("user.tsv");

        let mut model = UserModel::load(&path);
        model.record("中国");
        model.save().unwrap();
        drop(model);

        let model = UserModel::load(&path);
        assert_eq!(model.count("中国"), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
