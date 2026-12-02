//! Local-only, per-user frequency learning.
//!
//! Every time a candidate is committed we bump its count. The count is used as
//! a ranking bonus, so frequently chosen words rise to the top. Nothing leaves
//! the machine.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_SAVED_ENTRIES: usize = 20_000;
const BONUS_WEIGHT: f64 = 3.0;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn read_counts(path: &Path) -> io::Result<HashMap<String, u64>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error),
    };

    let mut counts = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let mut columns = line.splitn(2, '\t');
        let text = columns.next().unwrap_or("").trim();
        let count = columns
            .next()
            .unwrap_or("0")
            .trim()
            .parse::<u64>()
            .unwrap_or(0);
        if text.is_empty() || count == 0 {
            continue;
        }
        counts
            .entry(text.to_owned())
            .and_modify(|current: &mut u64| *current = (*current).max(count))
            .or_insert(count);
    }
    Ok(counts)
}

fn top_counts(counts: &mut HashMap<String, u64>, limit: usize) {
    if counts.len() <= limit {
        return;
    }
    let mut items: Vec<(String, u64)> = counts.drain().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items.truncate(limit);
    *counts = items.into_iter().collect();
}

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
        let counts = read_counts(&path).unwrap_or_default();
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
        top_counts(&mut self.counts, MAX_SAVED_ENTRIES * 2);
    }

    /// Persist the model, if it has a path and changed.
    ///
    /// Saves merge with the file on disk by taking the larger count. That keeps
    /// two engine processes from destroying each other's learning, at the cost
    /// of occasionally under-counting a simultaneous increment.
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

        let mut merged = read_counts(path)?;
        for (text, count) in &self.counts {
            merged
                .entry(text.clone())
                .and_modify(|current| *current = (*current).max(*count))
                .or_insert(*count);
        }
        top_counts(&mut merged, MAX_SAVED_ENTRIES);
        self.counts = merged;

        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(
            "{}.{}.{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("user"),
            std::process::id(),
            unique
        ));

        {
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options.open(&tmp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
            }

            let mut writer = BufWriter::new(file);
            let mut items: Vec<(&String, &u64)> = self.counts.iter().collect();
            items.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            for (text, count) in items {
                writeln!(writer, "{text}\t{count}")?;
            }
            writer.flush()?;
            writer.get_ref().sync_all()?;
        }

        replace_file(&tmp, path)?;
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

fn replace_file(tmp: &Path, path: &Path) -> io::Result<()> {
    match fs::rename(tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            if !path.exists() {
                return Err(first);
            }
            // Windows can refuse to replace an open file. Move the old file
            // aside, install the new one, and restore the old one if that
            // fails. Never delete the only good copy.
            let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let backup = path.with_file_name(format!(
                "{}.{}.{}.bak",
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("user"),
                std::process::id(),
                unique
            ));
            fs::rename(path, &backup)?;
            match fs::rename(tmp, path) {
                Ok(()) => {
                    let _ = fs::remove_file(&backup);
                    Ok(())
                }
                Err(second) => {
                    let _ = fs::rename(&backup, path);
                    Err(second)
                }
            }
        }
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
    fn merges_duplicate_lines() {
        let dir = std::env::temp_dir().join(format!("cime-user-dupes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("user.tsv");
        fs::write(&path, "甲\t2\n甲\t3\nbad line\n乙\t1\n").unwrap();

        let model = UserModel::load(&path);
        assert_eq!(model.count("甲"), 3);
        assert_eq!(model.count("乙"), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_preserves_other_process_entries() {
        let dir = std::env::temp_dir().join(format!("cime-user-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("user.tsv");

        let mut first = UserModel::load(&path);
        first.record("甲");
        first.save().unwrap();

        let mut second = UserModel::load(&path);
        second.record("乙");
        second.save().unwrap();

        let merged = UserModel::load(&path);
        assert_eq!(merged.count("甲"), 1);
        assert_eq!(merged.count("乙"), 1);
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
