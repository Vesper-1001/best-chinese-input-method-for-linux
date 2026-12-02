//! Dictionary storage and prefix matching.
//!
//! A dictionary is a UTF-8 TSV file with three or four columns:
//!
//! ```text
//! 你好    nihao    50000    ni hao
//! 中国    zhongguo 45000    zhong guo
//! ```
//!
//! The third column is a usage frequency. The optional fourth column lists the
//! original syllables (space-separated); the loader derives boundary offsets
//! from it. Those boundaries let an apostrophe in the input force a syllable
//! break (`xi'an` cannot be 先) without a full syllable rewrite.
//!
//! Entries are indexed in a byte trie keyed by toneless Pinyin, which lets the
//! engine find *every* dictionary word starting at a position in one pass.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::sync::OnceLock;

use crate::double_pinyin::{DoublePinyinScheme, DoublePinyinTable};
use crate::fuzzy::FuzzyIndex;
use crate::pinyin::normalize_input;

/// One dictionary entry.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The Chinese text that is committed when this entry is selected.
    pub text: String,
    /// Toneless, concatenated Pinyin, e.g. `nihao`.
    pub pinyin: String,
    /// Corpus frequency (larger is more common).
    pub freq: f64,
    /// `ln(freq)`, precomputed.
    pub log_freq: f64,
    /// Number of Chinese characters in `text`.
    pub char_len: u32,
    /// Byte offsets in `pinyin` where a new syllable starts, if known.
    pub boundaries: Option<Vec<u16>>,
}

impl Entry {
    pub fn new(text: String, pinyin: String, freq: f64) -> Self {
        let char_len = text.chars().count() as u32;
        let freq = if freq.is_finite() && freq > 0.0 {
            freq
        } else {
            1.0
        };
        Self {
            text,
            pinyin,
            freq,
            log_freq: freq.ln(),
            char_len,
            boundaries: None,
        }
    }

    pub fn with_boundaries(mut self, boundaries: Vec<u16>) -> Self {
        self.boundaries = Some(boundaries);
        self
    }

    /// Whether this entry's syllable boundaries are compatible with the
    /// apostrophes inside `start..end` of the cleaned input.
    ///
    /// An apostrophe is a syllable separator, not a word separator: a word may
    /// span it (西安 = xi + an), but only if the entry actually has a syllable
    /// boundary there. Unknown boundaries (legacy dictionaries) are accepted.
    pub fn allows_boundaries(&self, apostrophes: &[usize], start: usize, end: usize) -> bool {
        let Some(boundaries) = &self.boundaries else {
            return true;
        };

        apostrophes
            .iter()
            .copied()
            .filter(|&position| position > start && position < end)
            .all(|position| {
                let relative = (position - start) as u16;
                boundaries.binary_search(&relative).is_ok()
            })
    }

    /// Ranking hint used to order matches inside a trie node.
    fn score_hint(&self) -> f64 {
        self.log_freq + 0.12 * f64::from(self.char_len)
    }
}

/// Errors produced while loading a dictionary.
#[derive(Debug)]
pub enum DictError {
    Io(io::Error),
    Empty,
}

impl fmt::Display for DictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DictError::Io(e) => write!(f, "could not read dictionary: {e}"),
            DictError::Empty => write!(f, "dictionary contains no usable entries"),
        }
    }
}

impl std::error::Error for DictError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DictError::Io(e) => Some(e),
            DictError::Empty => None,
        }
    }
}

impl From<io::Error> for DictError {
    fn from(value: io::Error) -> Self {
        DictError::Io(value)
    }
}

#[derive(Debug, Default)]
struct Node {
    /// Indices into `Dictionary::entries`, best first.
    words: Vec<u32>,
}

/// An immutable, prefix-indexed Pinyin dictionary.
#[derive(Debug)]
pub struct Dictionary {
    entries: Vec<Entry>,
    nodes: Vec<Node>,
    /// `(node << 8) | byte` -> child node.
    edges: HashMap<u64, u32>,
    max_key_len: usize,
    total_freq: f64,
    fuzzy: OnceLock<FuzzyIndex>,
    double_tables: [OnceLock<DoublePinyinTable>; 4],
}

impl Dictionary {
    /// Load a dictionary from a TSV file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, DictError> {
        let file = File::open(path)?;
        Self::from_reader(BufReader::new(file))
    }

    /// Parse a dictionary from any buffered reader.
    pub fn from_reader<R: BufRead>(reader: R) -> Result<Self, DictError> {
        let mut entries = Vec::new();

        for line in reader.lines() {
            let line = line?;
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            let mut columns = line.split('\t');
            let Some(text) = columns.next().map(str::trim) else {
                continue;
            };
            let Some(pinyin) = columns.next().map(str::trim) else {
                continue;
            };
            let freq = columns
                .next()
                .and_then(|f| f.trim().parse::<f64>().ok())
                .unwrap_or(1.0);
            let syllables = columns.next().map(str::trim).unwrap_or("");

            if text.is_empty() {
                continue;
            }

            let pinyin = normalize_input(pinyin);
            if pinyin.is_empty() || !pinyin.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }

            let mut entry = Entry::new(text.to_owned(), pinyin.clone(), freq);
            if let Some(boundaries) = parse_boundaries(&pinyin, syllables) {
                entry = entry.with_boundaries(boundaries);
            }
            entries.push(entry);
        }

        if entries.is_empty() {
            return Err(DictError::Empty);
        }

        Ok(Self::from_entries(entries))
    }

    /// Build a dictionary from entries, deduplicating `(text, pinyin)` pairs.
    pub fn from_entries(entries: Vec<Entry>) -> Self {
        let mut best: HashMap<(String, String), usize> = HashMap::with_capacity(entries.len());
        let mut deduped: Vec<Entry> = Vec::with_capacity(entries.len());

        for entry in entries {
            let key = (entry.text.clone(), entry.pinyin.clone());
            match best.get(&key) {
                Some(&index) if deduped[index].freq >= entry.freq => {
                    if deduped[index].boundaries.is_none() {
                        deduped[index].boundaries = entry.boundaries;
                    }
                }
                Some(&index) => {
                    let previous = deduped[index].boundaries.take();
                    let mut replacement = entry;
                    if replacement.boundaries.is_none() {
                        replacement.boundaries = previous;
                    }
                    deduped[index] = replacement;
                }
                None => {
                    best.insert(key, deduped.len());
                    deduped.push(entry);
                }
            }
        }

        let mut nodes = vec![Node::default()];
        let mut edges: HashMap<u64, u32> = HashMap::new();
        let mut max_key_len = 0;
        let mut total_freq = 0.0;

        for (index, entry) in deduped.iter().enumerate() {
            max_key_len = max_key_len.max(entry.pinyin.len());
            total_freq += entry.freq;

            let mut node = 0u32;
            for byte in entry.pinyin.bytes() {
                let key = (u64::from(node) << 8) | u64::from(byte);
                node = match edges.get(&key) {
                    Some(&next) => next,
                    None => {
                        let next = nodes.len() as u32;
                        nodes.push(Node::default());
                        edges.insert(key, next);
                        next
                    }
                };
            }
            nodes[node as usize].words.push(index as u32);
        }

        for node in &mut nodes {
            node.words.sort_by(|&a, &b| {
                deduped[b as usize]
                    .score_hint()
                    .partial_cmp(&deduped[a as usize].score_hint())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            node.words.dedup();
        }

        Self {
            entries: deduped,
            nodes,
            edges,
            max_key_len,
            total_freq,
            fuzzy: OnceLock::new(),
            double_tables: std::array::from_fn(|_| OnceLock::new()),
        }
    }

    /// Folded-Pinyin matches. The fuzzy trie is built on first use so the
    /// default (fuzzy-off) engine pays no memory or startup cost.
    pub fn fuzzy_matches_at(&self, input: &[u8], start: usize) -> Vec<(usize, u32)> {
        self.fuzzy
            .get_or_init(|| FuzzyIndex::build(&self.entries))
            .matches_at(input, start)
    }

    /// Per-scheme double-Pinyin tables, built lazily on first use.
    pub fn double_table(&self, scheme: DoublePinyinScheme) -> &DoublePinyinTable {
        self.double_tables[scheme.index()]
            .get_or_init(|| DoublePinyinTable::build(&self.entries, scheme))
    }

    /// All entries whose Pinyin starts at `start` and ends at or before the
    /// end of `input`. Returns `(end_byte_index, entry_index)` pairs.
    pub fn matches_at(&self, input: &[u8], start: usize) -> Vec<(usize, u32)> {
        let mut matches = Vec::new();
        if start >= input.len() {
            return matches;
        }

        let mut node = 0u32;
        let limit = (start + self.max_key_len).min(input.len());

        for (offset, &byte) in input[start..limit].iter().enumerate() {
            let key = (u64::from(node) << 8) | u64::from(byte);
            let Some(&next) = self.edges.get(&key) else {
                break;
            };
            node = next;

            for &word in &self.nodes[node as usize].words {
                matches.push((start + offset + 1, word));
            }
        }

        matches
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_freq(&self) -> f64 {
        self.total_freq
    }

    pub fn max_key_len(&self) -> usize {
        self.max_key_len
    }
}

fn parse_boundaries(pinyin: &str, syllables: &str) -> Option<Vec<u16>> {
    if syllables.is_empty() {
        return None;
    }

    let mut offset = 0usize;
    let mut boundaries = Vec::new();
    let mut saw_syllable = false;

    for syllable in syllables.split_whitespace() {
        let syllable = normalize_input(syllable);
        if syllable.is_empty() {
            return None;
        }
        if saw_syllable {
            boundaries.push(u16::try_from(offset).ok()?);
        }
        offset = offset.checked_add(syllable.len())?;
        saw_syllable = true;
    }

    if !saw_syllable || offset != pinyin.len() {
        return None;
    }

    Some(boundaries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample() -> Dictionary {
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
";
        Dictionary::from_reader(Cursor::new(data)).unwrap()
    }

    #[test]
    fn finds_exact_words_and_single_characters() {
        let dict = sample();
        let matches = dict.matches_at(b"nihao", 0);
        let texts: Vec<&str> = matches
            .iter()
            .map(|&(_, i)| dict.entries()[i as usize].text.as_str())
            .collect();
        assert!(texts.contains(&"你"));
        assert!(texts.contains(&"你好"));
    }

    #[test]
    fn finds_matches_at_offsets() {
        let dict = sample();
        let matches = dict.matches_at(b"woaini", 2);
        let texts: Vec<&str> = matches
            .iter()
            .map(|&(_, i)| dict.entries()[i as usize].text.as_str())
            .collect();
        assert!(texts.contains(&"爱"));
        assert!(!texts.contains(&"爱你")); // not in the sample
    }

    #[test]
    fn deduplicates_identical_entries() {
        let data = "你\tni\t10\n你\tni\t20\n";
        let dict = Dictionary::from_reader(Cursor::new(data)).unwrap();
        assert_eq!(dict.len(), 1);
        assert_eq!(dict.entries()[0].freq, 20.0);
    }

    #[test]
    fn parses_syllable_boundaries() {
        let data = "西安\txian\t18000\txi an\n先\txian\t30000\txian\n";
        let dict = Dictionary::from_reader(Cursor::new(data)).unwrap();

        let xi_an = dict
            .entries()
            .iter()
            .find(|entry| entry.text == "西安")
            .unwrap();
        assert_eq!(xi_an.boundaries, Some(vec![2]));

        let xian = dict
            .entries()
            .iter()
            .find(|entry| entry.text == "先")
            .unwrap();
        assert_eq!(xian.boundaries, Some(vec![]));
    }

    #[test]
    fn apostrophe_filter_uses_syllable_boundaries() {
        let data = "西安\txian\t18000\txi an\n先\txian\t30000\txian\n";
        let dict = Dictionary::from_reader(Cursor::new(data)).unwrap();
        let xi_an = dict
            .entries()
            .iter()
            .find(|entry| entry.text == "西安")
            .unwrap();
        let xian = dict
            .entries()
            .iter()
            .find(|entry| entry.text == "先")
            .unwrap();

        // xi'an: the apostrophe is a syllable boundary at offset 2.
        assert!(xi_an.allows_boundaries(&[2], 0, 4));
        assert!(!xian.allows_boundaries(&[2], 0, 4));

        // Legacy entries without the fourth column remain accepted.
        let legacy = Entry::new("象".to_owned(), "xiang".to_owned(), 1.0);
        assert!(legacy.allows_boundaries(&[2], 0, 5));
    }

    #[test]
    fn rejects_empty_dictionary() {
        assert!(matches!(
            Dictionary::from_reader(Cursor::new("# only comments\n")),
            Err(DictError::Empty)
        ));
    }
}
