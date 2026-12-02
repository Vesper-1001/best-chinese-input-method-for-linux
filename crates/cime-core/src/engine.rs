//! The Pinyin input state machine.
//!
//! Frontends feed key events in and read a preedit buffer plus a ranked list of
//! candidates out. The engine is deliberately synchronous and UI-agnostic.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::dict::Dictionary;
use crate::user::UserModel;

/// Default number of candidates shown on one page.
pub const DEFAULT_PAGE_SIZE: usize = 5;

/// Hard cap on generated candidates.
pub const MAX_CANDIDATES: usize = 96;

/// Beam width of the sentence search.
const BEAM: usize = 24;

/// Longest accepted Pinyin buffer, in bytes.
const MAX_BUFFER_LEN: usize = 64;

/// A ranked Chinese candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Text that would be committed.
    pub text: String,
    /// Number of input bytes this candidate consumed.
    pub consumed: usize,
    /// Internal ranking score (higher is better).
    pub score: f64,
}

/// The result of committing a candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub text: String,
    /// Number of Pinyin bytes consumed by this selection.
    pub consumed: usize,
}

#[derive(Debug, Clone)]
struct Hypothesis {
    score: f64,
    text: String,
    end: usize,
}

/// A Pinyin input session.
pub struct Engine {
    dict: Arc<Dictionary>,
    user: Arc<Mutex<UserModel>>,
    buffer: String,
    candidates: Vec<Candidate>,
    selected: usize,
    page_size: usize,
    max_candidates: usize,
}

impl Engine {
    pub fn new(dict: Arc<Dictionary>, user: Arc<Mutex<UserModel>>) -> Self {
        Self {
            dict,
            user,
            buffer: String::new(),
            candidates: Vec::new(),
            selected: 0,
            page_size: DEFAULT_PAGE_SIZE,
            max_candidates: MAX_CANDIDATES,
        }
    }

    /// The raw (normalized) Pinyin buffer, shown as preedit.
    pub fn buffer(&self) -> &str {
        &self.buffer
    }

    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn page_size(&self) -> usize {
        self.page_size
    }

    pub fn set_page_size(&mut self, size: usize) {
        self.page_size = size.clamp(1, 16);
        self.selected = self.selected.min(self.candidates.len().saturating_sub(1));
    }

    pub fn is_composing(&self) -> bool {
        !self.buffer.is_empty()
    }

    /// Index of the first candidate on the currently selected page.
    pub fn page_start(&self) -> usize {
        if self.candidates.is_empty() {
            0
        } else {
            (self.selected / self.page_size) * self.page_size
        }
    }

    /// Append one character. Returns whether the engine consumed it.
    pub fn push_char(&mut self, c: char) -> bool {
        if !c.is_ascii_alphabetic() {
            // Apostrophes are optional syllable hints; silently ignore them.
            return c == '\'' || c == ' ';
        }
        if self.buffer.len() >= MAX_BUFFER_LEN {
            return false;
        }

        self.buffer.push(c.to_ascii_lowercase());
        self.recompute();
        true
    }

    /// Append a whole string, ignoring characters the engine does not accept.
    pub fn push_str(&mut self, input: &str) {
        for c in input.chars() {
            self.push_char(c);
        }
    }

    /// Delete the last character. Returns whether anything changed.
    pub fn backspace(&mut self) -> bool {
        if self.buffer.pop().is_some() {
            self.recompute();
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.candidates.clear();
        self.selected = 0;
    }

    /// Move the highlight by `delta` candidates.
    pub fn move_selection(&mut self, delta: isize) -> bool {
        if self.candidates.is_empty() {
            return false;
        }
        let max = self.candidates.len() - 1;
        let next = (self.selected as isize + delta).clamp(0, max as isize) as usize;
        let changed = next != self.selected;
        self.selected = next;
        changed
    }

    /// Move by one page.
    pub fn move_page(&mut self, delta: isize) -> bool {
        if self.candidates.is_empty() {
            return false;
        }
        let page = self.page_size.max(1);
        let current_page = self.selected / page;
        let max_page = (self.candidates.len() - 1) / page;
        let next_page = (current_page as isize + delta).clamp(0, max_page as isize) as usize;
        let next = (next_page * page).min(self.candidates.len() - 1);
        let changed = next != self.selected;
        self.selected = next;
        changed
    }

    /// Select an absolute candidate index. Records the choice and keeps any
    /// unconsumed Pinyin in the buffer.
    pub fn select(&mut self, index: usize) -> Option<Selection> {
        let candidate = self.candidates.get(index)?.clone();
        let consumed = candidate.consumed.min(self.buffer.len());

        if let Ok(mut user) = self.user.lock() {
            user.record(&candidate.text);
            let _ = user.save();
        }

        // Keep a trailing incomplete syllable so typing does not lose input.
        self.buffer = self.buffer[consumed..].to_owned();
        self.recompute();

        Some(Selection {
            text: candidate.text,
            consumed,
        })
    }

    /// Select a candidate by its position on the current page (0-based).
    ///
    /// Indices outside the page are rejected: IBus sends number keys for the
    /// visible page only, and selecting a hidden next-page candidate would be
    /// surprising.
    pub fn select_in_page(&mut self, index_in_page: usize) -> Option<Selection> {
        if index_in_page >= self.page_size {
            return None;
        }
        let index = self.page_start() + index_in_page;
        self.select(index)
    }

    /// Select the highlighted candidate.
    pub fn commit_selected(&mut self) -> Option<Selection> {
        self.select(self.selected)
    }

    /// Commit the raw buffer (for example when the user presses Enter with no
    /// usable candidate).
    pub fn commit_raw(&mut self) -> Option<Selection> {
        if self.buffer.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.buffer);
        let consumed = text.len();
        self.candidates.clear();
        self.selected = 0;
        Some(Selection { text, consumed })
    }

    fn recompute(&mut self) {
        self.selected = 0;
        self.candidates = self.generate();
    }

    fn generate(&self) -> Vec<Candidate> {
        let input = self.buffer.as_bytes();
        let n = input.len();
        if n == 0 {
            return Vec::new();
        }

        let mut dp: Vec<Vec<Hypothesis>> = vec![Vec::new(); n + 1];
        dp[0].push(Hypothesis {
            score: 0.0,
            text: String::new(),
            end: 0,
        });

        let total_ln = self.dict.total_freq().max(1.0).ln();
        let user = self.user.lock().unwrap();

        for i in 0..n {
            if dp[i].is_empty() {
                continue;
            }
            prune(&mut dp[i], BEAM);
            let current = dp[i].clone();

            // Collect first, then extend `dp[end]`, to keep the borrow checker
            // and the beam pruning simple.
            let mut incoming: Vec<(usize, Vec<Hypothesis>)> = Vec::new();
            for (end, entry_index) in self.dict.matches_at(input, i) {
                let entry = &self.dict.entries()[entry_index as usize];
                let word_score = entry.log_freq - total_ln
                    + user.bonus(&entry.text)
                    + 0.12 * f64::from(entry.char_len)
                    - if entry.char_len == 1 { 0.35 } else { 0.0 };

                let mut hypotheses = Vec::with_capacity(current.len());
                for previous in &current {
                    let mut text = String::with_capacity(previous.text.len() + entry.text.len());
                    text.push_str(&previous.text);
                    text.push_str(&entry.text);
                    hypotheses.push(Hypothesis {
                        score: previous.score + word_score,
                        text,
                        end,
                    });
                }
                incoming.push((end, hypotheses));
            }

            for (end, hypotheses) in incoming {
                dp[end].extend(hypotheses);
                prune(&mut dp[end], BEAM);
            }
        }

        // Prefer the full input. If the trailing syllable is incomplete, fall
        // back to the longest prefix we can cover; the remainder stays in the
        // buffer after a selection.
        let end = (0..=n).rev().find(|&i| !dp[i].is_empty()).unwrap_or(0);
        if end == 0 {
            return Vec::new();
        }

        let mut best = dp[end].clone();
        prune(&mut best, self.max_candidates);

        let mut seen = HashSet::with_capacity(best.len());
        best.into_iter()
            .filter(|h| seen.insert(h.text.clone()))
            .map(|h| Candidate {
                text: h.text,
                consumed: end,
                score: h.score,
            })
            .collect()
    }
}

fn prune(hypotheses: &mut Vec<Hypothesis>, limit: usize) {
    hypotheses.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| b.end.cmp(&a.end))
    });
    let mut seen = HashSet::with_capacity(hypotheses.len());
    hypotheses.retain(|h| seen.insert(h.text.clone()));
    hypotheses.truncate(limit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn engine() -> Engine {
        let data = "\
你\tni\t100000
好\thao\t80000
你好\tnihao\t50000
我\two\t90000
爱\tai\t40000
我爱你\twoaini\t20000
中\tzhong\t70000
国\tguo\t60000
中国\tzhongguo\t45000
先\txian\t30000
西\txi\t25000
安\tan\t20000
西安\txian\t18000
吗\tma\t60000
你好吗\tnihaoma\t12000
";
        let dict = Arc::new(Dictionary::from_reader(Cursor::new(data)).unwrap());
        let user = Arc::new(Mutex::new(UserModel::in_memory()));
        Engine::new(dict, user)
    }

    fn top(engine: &mut Engine, input: &str) -> String {
        engine.clear();
        engine.push_str(input);
        engine
            .candidates()
            .first()
            .map(|c| c.text.clone())
            .unwrap_or_default()
    }

    #[test]
    fn ranks_common_words_first() {
        assert_eq!(top(&mut engine(), "nihao"), "你好");
        assert_eq!(top(&mut engine(), "zhongguo"), "中国");
    }

    #[test]
    fn composes_sentences() {
        assert_eq!(top(&mut engine(), "woaini"), "我爱你");
        assert_eq!(top(&mut engine(), "nihaoma"), "你好吗");
    }

    #[test]
    fn keeps_ambiguous_readings() {
        let mut engine = engine();
        engine.push_str("xian");
        let texts: Vec<&str> = engine
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert!(texts.contains(&"先"));
        assert!(texts.contains(&"西安"));
    }

    #[test]
    fn learns_user_choices() {
        let mut engine = engine();
        engine.push_str("xian");
        let index = engine
            .candidates()
            .iter()
            .position(|c| c.text == "西安")
            .expect("西安 should be a candidate");
        engine.select(index).unwrap();
        engine.clear();
        engine.push_str("xian");
        assert_eq!(engine.candidates()[0].text, "西安");
    }

    #[test]
    fn falls_back_to_longest_coverable_prefix() {
        let mut engine = engine();
        engine.push_str("nihaoz"); // trailing z cannot be consumed
        let candidate = engine.candidates().first().expect("prefix candidate");
        assert_eq!(candidate.text, "你好");
        assert_eq!(candidate.consumed, 5);

        let selection = engine.select(0).unwrap();
        assert_eq!(selection.text, "你好");
        assert_eq!(engine.buffer(), "z");
    }

    #[test]
    fn select_in_page_rejects_indices_outside_the_page() {
        let mut engine = engine();
        engine.push_str("ni");
        let page_size = engine.page_size();
        assert!(engine.select_in_page(page_size).is_none());
    }

    #[test]
    fn raw_commit_preserves_input() {
        let mut engine = engine();
        engine.push_str("abc");
        let selection = engine.commit_raw().unwrap();
        assert_eq!(selection.text, "abc");
        assert!(!engine.is_composing());
    }

    #[test]
    fn backspace_recomputes() {
        let mut engine = engine();
        engine.push_str("nihao");
        assert_eq!(engine.candidates()[0].text, "你好");
        engine.backspace();
        assert_eq!(engine.buffer(), "niha");
        assert!(engine.candidates().iter().any(|c| c.text == "你"));
    }
}
