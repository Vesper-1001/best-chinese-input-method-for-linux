//! The Pinyin input state machine.
//!
//! Frontends feed key events in and read a preedit buffer plus a ranked list of
//! candidates out. The engine is deliberately synchronous and UI-agnostic.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::dict::Dictionary;
use crate::double_pinyin::{DecodedInput, DoublePinyinScheme};
use crate::fuzzy::FuzzyInput;
use crate::user::UserModel;

/// Default number of candidates shown on one page.
pub const DEFAULT_PAGE_SIZE: usize = 5;

/// Hard cap on generated candidates.
pub const MAX_CANDIDATES: usize = 96;

/// Beam width of the sentence search.
const BEAM: usize = 24;

/// Longest accepted Pinyin buffer, in bytes.
const MAX_BUFFER_LEN: usize = 128;

/// Persist the user model after this many selections, not on every keypress.
const SAVE_EVERY: u32 = 32;

/// Ranking penalty for matching an erhua input through its `-er` form.
const ERHUA_PENALTY: f64 = 1.0;

/// Ranking penalty for a candidate that needed fuzzy Pinyin folding.
const FUZZY_PENALTY: f64 = 4.0;

/// Each unconsumed input byte is a strong signal that the candidate is not
/// what the user meant. Keep `你好` selectable for `nihaom` without letting a
/// rare full-buffer character win.
const COVERAGE_PENALTY: f64 = 6.0;

/// Cap dictionary matches considered at one input position. The full trie can
/// return 900+ entries for syllables like `yi`; the top candidates never come
/// from that tail, and cloning it dominates keystroke latency.
const MATCH_LIMIT: usize = 128;

/// Word insertion penalty. Subtracting `ln(total_freq)` per token (the old
/// model) over-penalized common multi-word segmentations and let rare
/// frequency-1 phrases win by tens of points. A fixed penalty is easier to
/// calibrate and is the stopgap until a real LM lands.
const WORD_INSERTION_PENALTY: f64 = 14.0;

/// A ranked Chinese candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Text that would be committed.
    pub text: String,
    /// Number of input bytes this candidate consumed.
    pub consumed: usize,
    /// Internal ranking score (higher is better).
    pub score: f64,
    /// Dictionary entry indices used to build this candidate. Frontends
    /// should ignore this; it lets user learning credit composed sentences.
    #[doc(hidden)]
    pub parts: Vec<u32>,
    /// True when at least one component came from the fuzzy-Pinyin trie.
    #[doc(hidden)]
    pub fuzzy: bool,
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
    /// Dictionary entry indices, in order.
    parts: Vec<u32>,
    fuzzy: bool,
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
    selections_since_save: u32,
    fuzzy: bool,
    double_pinyin: Option<DoublePinyinScheme>,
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
            selections_since_save: 0,
            fuzzy: false,
            double_pinyin: None,
        }
    }

    /// Switch between full Pinyin (None) and a double-Pinyin scheme.
    pub fn set_double_pinyin(&mut self, scheme: Option<DoublePinyinScheme>) {
        if self.double_pinyin != scheme {
            self.double_pinyin = scheme;
            self.recompute();
        }
    }

    pub fn double_pinyin_scheme(&self) -> Option<DoublePinyinScheme> {
        self.double_pinyin
    }

    /// Enable or disable the opt-in fuzzy-Pinyin trie. The trie is built
    /// lazily on the next query, so fuzzy-off engines pay nothing.
    pub fn set_fuzzy(&mut self, enabled: bool) {
        if self.fuzzy != enabled {
            self.fuzzy = enabled;
            self.recompute();
        }
    }

    pub fn fuzzy_enabled(&self) -> bool {
        self.fuzzy
    }

    /// Lock the user model without panicking if another engine panicked while
    /// holding the lock.
    fn user(&self) -> MutexGuard<'_, UserModel> {
        self.user
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
    ///
    /// Apostrophes are kept: they are syllable hints that `xi'an` uses to
    /// exclude 先 in favour of 西安. A leading, doubled or trailing apostrophe
    /// is ignored.
    pub fn push_char(&mut self, c: char) -> bool {
        if c == '\'' {
            if self.buffer.is_empty()
                || self.buffer.ends_with('\'')
                || self.buffer.len() >= MAX_BUFFER_LEN
            {
                return true;
            }
            self.buffer.push('\'');
            self.recompute();
            return true;
        }

        // Microsoft double Pinyin uses `;` as the final key for `ing`.
        if c == ';' {
            if self.double_pinyin.is_none() {
                return false;
            }
            if self.buffer.len() >= MAX_BUFFER_LEN {
                return false;
            }
            self.buffer.push(';');
            self.recompute();
            return true;
        }

        // `lu:` is the common ASCII spelling of `lü`. The colon arrives as a
        // separate key event, so rewrite the trailing `u` in place.
        if c == ':' {
            if self.buffer.ends_with('u') {
                self.buffer.pop();
                self.buffer.push('v');
                self.recompute();
            }
            return true;
        }

        if c == ' ' {
            return true;
        }
        if self.buffer.len() >= MAX_BUFFER_LEN {
            return false;
        }

        if c.is_ascii_alphabetic() {
            self.buffer.push(c.to_ascii_lowercase());
            self.recompute();
            return true;
        }

        // ü, tone-marked vowels, and other Unicode input are normalized to the
        // small ASCII alphabet before entering the buffer.
        let normalized = crate::pinyin::normalize_input(&c.to_string());
        if normalized.is_empty() {
            return false;
        }
        for letter in normalized.chars() {
            if self.buffer.len() >= MAX_BUFFER_LEN {
                break;
            }
            self.buffer.push(letter);
        }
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

        self.selections_since_save = self.selections_since_save.saturating_add(1);
        let should_save = self.selections_since_save >= SAVE_EVERY;
        {
            let mut user = self.user();
            if candidate.parts.is_empty() {
                user.record(&candidate.text);
            } else {
                for part in &candidate.parts {
                    if let Some(entry) = self.dict.entries().get(*part as usize) {
                        user.record(&entry.text);
                    }
                }
            }
            if should_save {
                let _ = user.save();
            }
        }
        if should_save {
            self.selections_since_save = 0;
        }

        // Keep a trailing incomplete syllable so typing does not lose input.
        self.buffer = self.buffer[consumed..].to_owned();
        self.recompute();

        Some(Selection {
            text: candidate.text,
            consumed,
        })
    }

    /// Persist learning immediately. Frontends should call this on focus out,
    /// disable, or shutdown; `select` only saves every `SAVE_EVERY` choices.
    pub fn flush_user(&mut self) -> std::io::Result<()> {
        let result = {
            let mut user = self.user();
            user.save()
        };
        if result.is_ok() {
            self.selections_since_save = 0;
        }
        result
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
        if self.buffer.is_empty() {
            return Vec::new();
        }

        let clean = CleanInput::new(&self.buffer);
        let input = if let Some(scheme) = self.double_pinyin {
            let decoded = DecodedInput::new(self.buffer.as_bytes(), self.dict.double_table(scheme));
            MatchInput {
                bytes: decoded.bytes,
                raw_end: decoded.raw_end,
                boundaries: decoded.boundaries,
                aligned: decoded.aligned,
            }
        } else {
            clean.to_match_input()
        };
        if input.bytes.is_empty() {
            return Vec::new();
        }

        let mut candidates = self.generate_for(&input);

        // Erhua: `nar`, `yidianr` and similar inputs should also try the
        // explicit `-er` form (`naer`, `yidianer`). Only full Pinyin inputs
        // use this rewrite; double Pinyin users type the `er` code directly.
        if self.double_pinyin.is_none() && clean.bytes.len() > 1 && clean.bytes.ends_with(b"r") {
            let mut alternate = clean.bytes.clone();
            alternate.insert(alternate.len() - 1, b'e');
            let alternate = CleanInput::from_clean_bytes(alternate);
            let alternate_len = alternate.bytes.len();
            let alternate_input = alternate.to_match_input();

            for mut candidate in self.generate_for(&alternate_input) {
                if candidate.consumed == alternate_len {
                    candidate.consumed = self.buffer.len();
                    candidate.score -= ERHUA_PENALTY;
                    candidates.push(candidate);
                }
            }
        }

        candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
        let mut seen = HashSet::with_capacity(candidates.len());
        candidates.retain(|candidate| seen.insert(candidate.text.clone()));
        candidates.truncate(self.max_candidates);
        candidates
    }

    fn generate_for(&self, matched: &MatchInput) -> Vec<Candidate> {
        let input = matched.bytes.as_slice();
        let n = input.len();
        if n == 0 {
            return Vec::new();
        }

        let mut dp: Vec<Vec<Hypothesis>> = vec![Vec::new(); n + 1];
        dp[0].push(Hypothesis {
            score: 0.0,
            parts: Vec::new(),
            fuzzy: false,
        });

        let user = self.user();
        let fuzzy_input =
            if self.fuzzy && self.double_pinyin.is_none() && matched.boundaries.is_empty() {
                Some(FuzzyInput::new(input))
            } else {
                None
            };

        for i in 0..n {
            if !matched.aligned[i] || dp[i].is_empty() {
                continue;
            }
            prune(&mut dp[i], BEAM);
            let current = dp[i].clone();

            let mut scored: Vec<(usize, u32, f64, bool)> = self
                .dict
                .matches_at(input, i)
                .into_iter()
                .filter_map(|(end, entry_index)| {
                    if !matched.aligned[end] {
                        return None;
                    }
                    let entry = &self.dict.entries()[entry_index as usize];
                    if !entry.allows_boundaries(&matched.boundaries, i, end) {
                        return None;
                    }
                    let word_score = entry.log_freq - WORD_INSERTION_PENALTY
                        + user.bonus(&entry.text)
                        + 0.12 * f64::from(entry.char_len)
                        - if entry.char_len == 1 { 0.35 } else { 0.0 };
                    Some((end, entry_index, word_score, false))
                })
                .collect();

            if let Some(folded) = &fuzzy_input
                && let Some(canon_start) = folded.clean_to_canon.get(i).copied().flatten()
            {
                for (canon_end, entry_index) in
                    self.dict.fuzzy_matches_at(&folded.bytes, canon_start)
                {
                    let Some(clean_end) = folded.canon_to_clean.get(canon_end).copied().flatten()
                    else {
                        continue;
                    };
                    if clean_end <= i || !matched.aligned[clean_end] {
                        continue;
                    }
                    let entry = &self.dict.entries()[entry_index as usize];
                    let word_score = entry.log_freq - WORD_INSERTION_PENALTY
                        + user.bonus(&entry.text)
                        + 0.12 * f64::from(entry.char_len)
                        - if entry.char_len == 1 { 0.35 } else { 0.0 }
                        - FUZZY_PENALTY;
                    scored.push((clean_end, entry_index, word_score, true));
                }
            }

            scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(Ordering::Equal));
            let mut seen = HashSet::with_capacity(scored.len());
            scored.retain(|(end, entry_index, _, _)| seen.insert((*end, *entry_index)));
            scored.truncate(MATCH_LIMIT);

            let mut incoming: Vec<(usize, Vec<Hypothesis>)> = Vec::with_capacity(scored.len());
            for (end, entry_index, word_score, from_fuzzy) in scored {
                let mut hypotheses = Vec::with_capacity(current.len());
                for previous in &current {
                    let mut parts = previous.parts.clone();
                    parts.push(entry_index);
                    hypotheses.push(Hypothesis {
                        score: previous.score + word_score,
                        parts,
                        fuzzy: previous.fuzzy || from_fuzzy,
                    });
                }
                incoming.push((end, hypotheses));
            }

            for (end, hypotheses) in incoming {
                dp[end].extend(hypotheses);
                let limit = if end == n { self.max_candidates } else { BEAM };
                prune(&mut dp[end], limit);
            }
        }

        // Every reachable end is a candidate source. Shorter ends remain
        // selectable but pay a coverage penalty, so `nihaom` keeps 你好 and
        // `xmj` keeps 先 while a trailing incomplete double-Pinyin code stays.
        let raw_len = self.buffer.len();
        let mut out = Vec::new();
        for (end, hypotheses) in dp.iter().enumerate().skip(1) {
            if hypotheses.is_empty() || !matched.aligned[end] {
                continue;
            }
            let consumed = matched.raw_end[end];
            if consumed == 0 {
                continue;
            }
            let coverage = COVERAGE_PENALTY * raw_len.saturating_sub(consumed) as f64;
            for hypothesis in hypotheses {
                let mut text = String::new();
                for part in &hypothesis.parts {
                    text.push_str(&self.dict.entries()[*part as usize].text);
                }
                out.push(Candidate {
                    text,
                    consumed,
                    score: hypothesis.score - coverage,
                    parts: hypothesis.parts.clone(),
                    fuzzy: hypothesis.fuzzy,
                });
            }
        }
        out
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.flush_user();
    }
}

/// Decoded/cleaned bytes plus the offset and boundary information the matcher
/// needs.
struct MatchInput {
    bytes: Vec<u8>,
    raw_end: Vec<usize>,
    /// Mandatory entry boundaries: apostrophes for full Pinyin, decoded
    /// syllable ends for double Pinyin.
    boundaries: Vec<usize>,
    /// Legal DP start/end positions. All positions for full Pinyin; only
    /// syllable ends for double Pinyin.
    aligned: Vec<bool>,
}

/// The buffer without apostrophes, plus the information needed to map clean
/// offsets back to raw offsets and to enforce apostrophe boundaries.
struct CleanInput {
    bytes: Vec<u8>,
    /// `raw_end[i]` is the raw byte offset after the first `i` clean bytes.
    raw_end: Vec<usize>,
    /// Clean offsets at which the user typed an apostrophe.
    apostrophes: Vec<usize>,
}

impl CleanInput {
    fn new(raw: &str) -> Self {
        let mut bytes = Vec::with_capacity(raw.len());
        let mut raw_end = Vec::with_capacity(raw.len() + 1);
        let mut apostrophes = Vec::new();
        raw_end.push(0);

        for (index, byte) in raw.bytes().enumerate() {
            if byte == b'\'' {
                apostrophes.push(bytes.len());
                if let Some(last) = raw_end.last_mut() {
                    *last = index + 1;
                }
            } else if byte.is_ascii_lowercase() {
                bytes.push(byte);
                raw_end.push(index + 1);
            }
        }

        Self {
            bytes,
            raw_end,
            apostrophes,
        }
    }

    fn from_clean_bytes(bytes: Vec<u8>) -> Self {
        let raw_end = (0..=bytes.len()).collect();
        Self {
            bytes,
            raw_end,
            apostrophes: Vec::new(),
        }
    }

    fn to_match_input(&self) -> MatchInput {
        MatchInput {
            bytes: self.bytes.clone(),
            raw_end: self.raw_end.clone(),
            boundaries: self.apostrophes.clone(),
            aligned: vec![true; self.bytes.len() + 1],
        }
    }
}

fn prune(hypotheses: &mut Vec<Hypothesis>, limit: usize) {
    hypotheses.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    hypotheses.truncate(limit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn engine() -> Engine {
        let data = "\
你\tni\t100000\tni
好\thao\t80000\thao
你好\tnihao\t50000\tni hao
我\two\t90000\two
爱\tai\t40000\tai
我爱你\twoaini\t20000\two ai ni
中\tzhong\t70000\tzhong
国\tguo\t60000\tguo
中国\tzhongguo\t45000\tzhong guo
先\txian\t30000\txian
西\txi\t25000\txi
安\tan\t20000\tan
西安\txian\t18000\txi an
吗\tma\t60000\tma
你好吗\tnihaoma\t12000\tni hao ma
那\tna\t90000\tna
儿\ter\t10000\ter
哪儿\tnaer\t5000\tna er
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
    fn normalizes_typed_pinyin() {
        let mut engine = engine();

        engine.push_str("lü");
        assert_eq!(engine.buffer(), "lv");
        engine.clear();

        engine.push_str("lu:");
        assert_eq!(engine.buffer(), "lv");
        engine.clear();

        engine.push_str("nǚ");
        assert_eq!(engine.buffer(), "nv");
        engine.clear();

        engine.push_str("zhōng");
        assert_eq!(engine.buffer(), "zhong");
        engine.clear();

        engine.push_str("Xi'An");
        assert_eq!(engine.buffer(), "xi'an");
    }

    #[test]
    fn apostrophe_forces_a_syllable_boundary() {
        let mut engine = engine();
        engine.push_str("xi'an");
        let texts: Vec<&str> = engine
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(engine.candidates()[0].text, "西安");
        assert!(!texts.contains(&"先"));
    }

    #[test]
    fn erhua_tries_the_explicit_er_form() {
        let mut engine = engine();
        engine.push_str("nar");
        assert_eq!(engine.candidates()[0].text, "哪儿");
        assert_eq!(engine.buffer(), "nar");
    }

    fn fuzzy_engine() -> Engine {
        let data = "\
中国\tzhongguo\t50000\tzhong guo
长城\tchangcheng\t20000\tchang cheng
蓝\tlan\t1000\tlan
南\tnan\t5000\tnan
分\tfen\t5000\tfen
风\tfeng\t3000\tfeng
金\tjin\t5000\tjin
京\tjing\t3000\tjing
";
        let dict = Arc::new(Dictionary::from_reader(Cursor::new(data)).unwrap());
        let user = Arc::new(Mutex::new(UserModel::in_memory()));
        Engine::new(dict, user)
    }

    fn double_engine(scheme: DoublePinyinScheme) -> Engine {
        let data = "\
你\tni\t100000\tni
好\thao\t80000\thao
你好\tnihao\t50000\tni hao
中\tzhong\t70000\tzhong
国\tguo\t60000\tguo
中国\tzhongguo\t45000\tzhong guo
西\txi\t25000\txi
安\tan\t20000\tan
西安\txian\t18000\txi an
先\txian\t30000\txian
北\tbei\t30000\tbei
京\tjing\t30000\tjing
北京\tbeijing\t20000\tbei jing
天\ttian\t30000\ttian
门\tmen\t30000\tmen
天安门\ttiananmen\t10000\ttian an men
";
        let dict = Arc::new(Dictionary::from_reader(Cursor::new(data)).unwrap());
        let user = Arc::new(Mutex::new(UserModel::in_memory()));
        let mut engine = Engine::new(dict, user);
        engine.set_double_pinyin(Some(scheme));
        engine
    }

    #[test]
    fn double_pinyin_decodes_all_four_schemes() {
        let mut flypy = double_engine(DoublePinyinScheme::Flypy);
        flypy.push_str("nihc");
        assert_eq!(flypy.candidates()[0].text, "你好");
        assert_eq!(flypy.candidates()[0].consumed, 4);
        flypy.clear();
        flypy.push_str("vsgo");
        assert_eq!(flypy.candidates()[0].text, "中国");
        flypy.clear();
        flypy.push_str("xm");
        assert_eq!(flypy.candidates()[0].text, "先");
        flypy.clear();
        flypy.push_str("xiaj");
        assert_eq!(flypy.candidates()[0].text, "西安");
        assert!(!flypy.candidates().iter().any(|c| c.text == "先"));
        flypy.clear();
        flypy.push_str("bwjk");
        assert_eq!(flypy.candidates()[0].text, "北京");
        flypy.clear();
        flypy.push_str("tmajmf");
        assert_eq!(flypy.candidates()[0].text, "天安门");

        let mut zrm = double_engine(DoublePinyinScheme::Ziranma);
        zrm.push_str("nihk");
        assert_eq!(zrm.candidates()[0].text, "你好");
        zrm.clear();
        zrm.push_str("bzjy");
        assert_eq!(zrm.candidates()[0].text, "北京");

        let mut ms = double_engine(DoublePinyinScheme::Mspy);
        ms.push_str("bzj;");
        assert_eq!(ms.buffer(), "bzj;");
        assert_eq!(ms.candidates()[0].text, "北京");
        ms.clear();
        ms.push_str("xioj");
        assert_eq!(ms.candidates()[0].text, "西安");

        let mut abc = double_engine(DoublePinyinScheme::Abc);
        abc.push_str("asgo");
        assert_eq!(abc.candidates()[0].text, "中国");
        abc.clear();
        abc.push_str("bqjy");
        assert_eq!(abc.candidates()[0].text, "北京");
    }

    #[test]
    fn double_pinyin_is_opt_in() {
        let mut engine = double_engine(DoublePinyinScheme::Flypy);
        engine.set_double_pinyin(None);
        engine.push_str("nihc");
        assert!(!engine.candidates().iter().any(|c| c.text == "你好"));
    }

    #[test]
    fn fuzzy_is_opt_in_and_off_by_default() {
        let mut engine = fuzzy_engine();
        engine.push_str("zongguo");
        assert!(!engine.candidates().iter().any(|c| c.text == "中国"));
        assert!(!engine.fuzzy_enabled());
    }

    #[test]
    fn fuzzy_matches_initials_and_finals() {
        let mut engine = fuzzy_engine();
        engine.set_fuzzy(true);
        engine.push_str("zongguo");
        assert_eq!(engine.candidates()[0].text, "中国");
        assert!(engine.candidates()[0].fuzzy);

        engine.clear();
        engine.push_str("cangcheng");
        assert_eq!(engine.candidates()[0].text, "长城");
    }

    #[test]
    fn fuzzy_keeps_exact_spellings_first() {
        let mut engine = fuzzy_engine();
        engine.set_fuzzy(true);

        engine.push_str("lan");
        assert_eq!(engine.candidates()[0].text, "蓝");
        assert!(engine.candidates().iter().any(|c| c.text == "南"));

        engine.clear();
        engine.push_str("fen");
        assert_eq!(engine.candidates()[0].text, "分");
        assert!(engine.candidates().iter().any(|c| c.text == "风"));

        engine.clear();
        engine.push_str("jin");
        assert_eq!(engine.candidates()[0].text, "金");
        assert!(engine.candidates().iter().any(|c| c.text == "京"));

        engine.clear();
        engine.push_str("zhongguo");
        assert_eq!(engine.candidates()[0].text, "中国");
        assert!(!engine.candidates()[0].fuzzy);
    }

    #[test]
    fn fuzzy_does_not_override_explicit_apostrophes() {
        let mut engine = fuzzy_engine();
        engine.set_fuzzy(true);
        engine.push_str("zhong'guo");
        assert_eq!(engine.candidates()[0].text, "中国");
        assert!(!engine.candidates()[0].fuzzy);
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
