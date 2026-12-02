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
use std::io::{self, BufRead, BufReader, Read, Write};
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
    InvalidIndex(String),
}

impl fmt::Display for DictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DictError::Io(e) => write!(f, "could not read dictionary: {e}"),
            DictError::Empty => write!(f, "dictionary contains no usable entries"),
            DictError::InvalidIndex(message) => write!(f, "invalid dictionary index: {message}"),
        }
    }
}

impl std::error::Error for DictError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DictError::Io(e) => Some(e),
            DictError::Empty | DictError::InvalidIndex(_) => None,
        }
    }
}

impl From<io::Error> for DictError {
    fn from(value: io::Error) -> Self {
        DictError::Io(value)
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Node {
    words_start: u32,
    words_len: u32,
    edges_start: u32,
    edges_len: u32,
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    byte: u8,
    child: u32,
}

/// Binary index format. The layout is little-endian and fixed-width:
///
/// ```text
/// magic[8] version u32 reserved u32
/// entry_count u32 node_count u32 word_count u32 edge_count u32
/// max_key_len u32 total_freq f64
/// text_len u32 pinyin_len u32 boundary_count u32
/// entries[entry_count] nodes[node_count] words[word_count]
/// edges[edge_count] boundaries[boundary_count]
/// text_blob[text_len] pinyin_blob[pinyin_len]
/// ```
///
/// Serialising the packed trie means a cold start only has to read and
/// validate arrays instead of parsing 500k TSV lines and rebuilding a hash
/// map.
const INDEX_MAGIC: &[u8; 8] = b"CIMEIDX\0";
const INDEX_VERSION: u32 = 1;
const INDEX_HEADER_BYTES: usize = 8 + 4 + 4 + 5 * 4 + 8 + 3 * 4;
const INDEX_ENTRY_BYTES: usize = 32;
const INDEX_NODE_BYTES: usize = 16;
const INDEX_WORD_BYTES: usize = 4;
const INDEX_EDGE_BYTES: usize = 8;
const INDEX_BOUNDARY_BYTES: usize = 2;

/// An immutable, prefix-indexed Pinyin dictionary.
#[derive(Debug)]
pub struct Dictionary {
    entries: Vec<Entry>,
    nodes: Vec<Node>,
    words: Vec<u32>,
    edges: Vec<Edge>,
    max_key_len: usize,
    total_freq: f64,
    fuzzy: OnceLock<FuzzyIndex>,
    double_tables: [OnceLock<DoublePinyinTable>; 4],
}

impl Dictionary {
    /// Load a dictionary from a TSV file or a prebuilt binary index.
    ///
    /// The format is detected from the file magic, so `--dict dict.idx` and
    /// `--dict dict.tsv` are interchangeable.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, DictError> {
        let file = File::open(path)?;
        let mut reader = BufReader::new(file);
        if reader.fill_buf()?.starts_with(INDEX_MAGIC) {
            Self::from_index_reader(reader)
        } else {
            Self::from_reader(reader)
        }
    }

    /// Load a prebuilt binary index.
    pub fn load_index(path: impl AsRef<Path>) -> Result<Self, DictError> {
        let file = File::open(path)?;
        Self::from_index_reader(BufReader::new(file))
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

    /// Write this dictionary as a prebuilt binary index.
    pub fn write_index(&self, path: impl AsRef<Path>) -> Result<(), DictError> {
        let file = File::create(path)?;
        let mut writer = io::BufWriter::new(file);
        self.write_index_to(&mut writer)?;
        writer.flush()?;
        Ok(())
    }

    /// Serialise this dictionary to any writer using the binary index format.
    pub fn write_index_to<W: Write>(&self, writer: &mut W) -> Result<(), DictError> {
        let mut text_blob = Vec::new();
        let mut pinyin_blob = Vec::new();
        let mut boundaries = Vec::new();
        let mut meta = Vec::with_capacity(self.entries.len());

        for entry in &self.entries {
            let text_off = u32::try_from(text_blob.len()).map_err(|_| index_too_large("text"))?;
            let text_len = u32::try_from(entry.text.len()).map_err(|_| index_too_large("text"))?;
            text_blob.extend_from_slice(entry.text.as_bytes());

            let pinyin_off =
                u32::try_from(pinyin_blob.len()).map_err(|_| index_too_large("pinyin"))?;
            let pinyin_len =
                u32::try_from(entry.pinyin.len()).map_err(|_| index_too_large("pinyin"))?;
            pinyin_blob.extend_from_slice(entry.pinyin.as_bytes());

            let (boundary_start, boundary_len) = match &entry.boundaries {
                None => (u32::MAX, 0),
                Some(values) => {
                    let start = u32::try_from(boundaries.len())
                        .map_err(|_| index_too_large("boundaries"))?;
                    boundaries.extend_from_slice(values);
                    let len =
                        u32::try_from(values.len()).map_err(|_| index_too_large("boundaries"))?;
                    (start, len)
                }
            };

            meta.push((
                text_off,
                text_len,
                pinyin_off,
                pinyin_len,
                entry.freq,
                boundary_start,
                boundary_len,
            ));
        }

        let count =
            |value: usize, what: &str| u32::try_from(value).map_err(|_| index_too_large(what));
        let max_key_len = count(self.max_key_len, "keys")?;

        writer.write_all(INDEX_MAGIC)?;
        write_u32(writer, INDEX_VERSION)?;
        write_u32(writer, 0)?;
        write_u32(writer, count(self.entries.len(), "entries")?)?;
        write_u32(writer, count(self.nodes.len(), "nodes")?)?;
        write_u32(writer, count(self.words.len(), "words")?)?;
        write_u32(writer, count(self.edges.len(), "edges")?)?;
        write_u32(writer, max_key_len)?;
        writer.write_all(&self.total_freq.to_le_bytes())?;
        write_u32(writer, count(text_blob.len(), "text blob")?)?;
        write_u32(writer, count(pinyin_blob.len(), "pinyin blob")?)?;
        write_u32(writer, count(boundaries.len(), "boundary table")?)?;

        for (text_off, text_len, pinyin_off, pinyin_len, freq, boundary_start, boundary_len) in meta
        {
            write_u32(writer, text_off)?;
            write_u32(writer, text_len)?;
            write_u32(writer, pinyin_off)?;
            write_u32(writer, pinyin_len)?;
            writer.write_all(&freq.to_le_bytes())?;
            write_u32(writer, boundary_start)?;
            write_u32(writer, boundary_len)?;
        }

        for node in &self.nodes {
            write_u32(writer, node.words_start)?;
            write_u32(writer, node.words_len)?;
            write_u32(writer, node.edges_start)?;
            write_u32(writer, node.edges_len)?;
        }
        for &word in &self.words {
            write_u32(writer, word)?;
        }
        for edge in &self.edges {
            writer.write_all(&[edge.byte, 0, 0, 0])?;
            write_u32(writer, edge.child)?;
        }
        for &boundary in &boundaries {
            writer.write_all(&boundary.to_le_bytes())?;
        }

        writer.write_all(&text_blob)?;
        writer.write_all(&pinyin_blob)?;
        Ok(())
    }

    /// Parse a binary index from any reader.
    pub fn from_index_reader<R: Read>(mut reader: R) -> Result<Self, DictError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Self::from_index_bytes(&bytes)
    }

    /// Parse a binary index from a byte slice.
    pub fn from_index_bytes(bytes: &[u8]) -> Result<Self, DictError> {
        if !bytes.starts_with(INDEX_MAGIC) {
            return Err(invalid_index("missing CIMEIDX magic"));
        }
        if bytes.len() < INDEX_HEADER_BYTES {
            return Err(invalid_index("truncated header"));
        }

        let version = read_u32_at(bytes, 8);
        if version != INDEX_VERSION {
            return Err(invalid_index(format!(
                "unsupported version {version}, expected {INDEX_VERSION}"
            )));
        }

        let entry_count = read_u32_at(bytes, 16) as usize;
        let node_count = read_u32_at(bytes, 20) as usize;
        let word_count = read_u32_at(bytes, 24) as usize;
        let edge_count = read_u32_at(bytes, 28) as usize;
        let max_key_len = read_u32_at(bytes, 32) as usize;
        let total_freq = read_f64_at(bytes, 36);
        let text_len = read_u32_at(bytes, 44) as usize;
        let pinyin_len = read_u32_at(bytes, 48) as usize;
        let boundary_count = read_u32_at(bytes, 52) as usize;

        if entry_count == 0 || node_count == 0 {
            return Err(DictError::Empty);
        }
        if max_key_len == 0 || !total_freq.is_finite() || total_freq <= 0.0 {
            return Err(invalid_index("invalid header values"));
        }

        let table_len = |count: usize, width: usize| {
            count
                .checked_mul(width)
                .ok_or_else(|| invalid_index("table size overflow"))
        };
        let entry_bytes = table_len(entry_count, INDEX_ENTRY_BYTES)?;
        let node_bytes = table_len(node_count, INDEX_NODE_BYTES)?;
        let word_bytes = table_len(word_count, INDEX_WORD_BYTES)?;
        let edge_bytes = table_len(edge_count, INDEX_EDGE_BYTES)?;
        let boundary_bytes = table_len(boundary_count, INDEX_BOUNDARY_BYTES)?;
        let text_start = INDEX_HEADER_BYTES
            .checked_add(entry_bytes)
            .and_then(|n| n.checked_add(node_bytes))
            .and_then(|n| n.checked_add(word_bytes))
            .and_then(|n| n.checked_add(edge_bytes))
            .and_then(|n| n.checked_add(boundary_bytes))
            .ok_or_else(|| invalid_index("file size overflow"))?;
        let text_end = text_start
            .checked_add(text_len)
            .ok_or_else(|| invalid_index("text blob size overflow"))?;
        let pinyin_start = text_end;
        let pinyin_end = pinyin_start
            .checked_add(pinyin_len)
            .ok_or_else(|| invalid_index("pinyin blob size overflow"))?;
        if pinyin_end != bytes.len() {
            return Err(invalid_index(format!(
                "size mismatch: header describes {pinyin_end} bytes, file has {}",
                bytes.len()
            )));
        }

        let entry_table = &bytes[INDEX_HEADER_BYTES..INDEX_HEADER_BYTES + entry_bytes];
        let mut offset = INDEX_HEADER_BYTES + entry_bytes;
        let node_table = &bytes[offset..offset + node_bytes];
        offset += node_bytes;
        let word_table = &bytes[offset..offset + word_bytes];
        offset += word_bytes;
        let edge_table = &bytes[offset..offset + edge_bytes];
        offset += edge_bytes;
        let boundary_table = &bytes[offset..offset + boundary_bytes];
        let text_blob = &bytes[text_start..text_end];
        let pinyin_blob = &bytes[pinyin_start..pinyin_end];

        let mut all_boundaries = Vec::with_capacity(boundary_count);
        for chunk in boundary_table.chunks_exact(INDEX_BOUNDARY_BYTES) {
            all_boundaries.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }

        let mut entries = Vec::with_capacity(entry_count);
        for chunk in entry_table.chunks_exact(INDEX_ENTRY_BYTES) {
            let text_off = read_u32_at(chunk, 0) as usize;
            let text_len = read_u32_at(chunk, 4) as usize;
            let pinyin_off = read_u32_at(chunk, 8) as usize;
            let pinyin_len = read_u32_at(chunk, 12) as usize;
            let freq = read_f64_at(chunk, 16);
            let boundary_start = read_u32_at(chunk, 24);
            let boundary_len = read_u32_at(chunk, 28) as usize;

            let text_end = text_off
                .checked_add(text_len)
                .filter(|&end| end <= text_blob.len())
                .ok_or_else(|| invalid_index("text range out of bounds"))?;
            let pinyin_end = pinyin_off
                .checked_add(pinyin_len)
                .filter(|&end| end <= pinyin_blob.len())
                .ok_or_else(|| invalid_index("pinyin range out of bounds"))?;
            let text = std::str::from_utf8(&text_blob[text_off..text_end])
                .map_err(|_| invalid_index("text is not UTF-8"))?
                .to_owned();
            let pinyin = std::str::from_utf8(&pinyin_blob[pinyin_off..pinyin_end])
                .map_err(|_| invalid_index("pinyin is not UTF-8"))?
                .to_owned();

            if text.is_empty()
                || pinyin.is_empty()
                || !pinyin.bytes().all(|byte| byte.is_ascii_lowercase())
            {
                return Err(invalid_index("invalid entry text or pinyin"));
            }
            if !freq.is_finite() || freq <= 0.0 {
                return Err(invalid_index("invalid entry frequency"));
            }

            let boundaries = if boundary_start == u32::MAX {
                None
            } else {
                let start = boundary_start as usize;
                let end = start
                    .checked_add(boundary_len)
                    .filter(|&end| end <= all_boundaries.len())
                    .ok_or_else(|| invalid_index("boundary range out of bounds"))?;
                let values = &all_boundaries[start..end];
                if values.contains(&0)
                    || values.windows(2).any(|pair| pair[0] >= pair[1])
                    || values
                        .last()
                        .is_some_and(|&last| usize::from(last) >= pinyin.len())
                {
                    return Err(invalid_index("invalid syllable boundaries"));
                }
                Some(values.to_vec())
            };

            entries.push(Entry {
                char_len: text.chars().count() as u32,
                text,
                pinyin,
                freq,
                log_freq: freq.ln(),
                boundaries,
            });
        }

        let mut nodes = Vec::with_capacity(node_count);
        for chunk in node_table.chunks_exact(INDEX_NODE_BYTES) {
            let node = Node {
                words_start: read_u32_at(chunk, 0),
                words_len: read_u32_at(chunk, 4),
                edges_start: read_u32_at(chunk, 8),
                edges_len: read_u32_at(chunk, 12),
            };
            (node.words_start as usize)
                .checked_add(node.words_len as usize)
                .filter(|&end| end <= word_count)
                .ok_or_else(|| invalid_index("node word range out of bounds"))?;
            (node.edges_start as usize)
                .checked_add(node.edges_len as usize)
                .filter(|&end| end <= edge_count)
                .ok_or_else(|| invalid_index("node edge range out of bounds"))?;
            nodes.push(node);
        }

        let mut words = Vec::with_capacity(word_count);
        for chunk in word_table.chunks_exact(INDEX_WORD_BYTES) {
            let word = read_u32_at(chunk, 0);
            if word as usize >= entry_count {
                return Err(invalid_index("word index out of bounds"));
            }
            words.push(word);
        }

        let mut edges = Vec::with_capacity(edge_count);
        for chunk in edge_table.chunks_exact(INDEX_EDGE_BYTES) {
            let byte = chunk[0];
            if chunk[1..4] != [0, 0, 0] || !byte.is_ascii_lowercase() {
                return Err(invalid_index("invalid edge record"));
            }
            let child = read_u32_at(chunk, 4);
            if child as usize >= node_count {
                return Err(invalid_index("edge child out of bounds"));
            }
            edges.push(Edge { byte, child });
        }

        for node in &nodes {
            let from = node.edges_start as usize;
            let to = from + node.edges_len as usize;
            if edges[from..to]
                .windows(2)
                .any(|pair| pair[0].byte >= pair[1].byte)
            {
                return Err(invalid_index("edge table is not sorted"));
            }
        }

        Ok(Self {
            entries,
            nodes,
            words,
            edges,
            max_key_len,
            total_freq,
            fuzzy: OnceLock::new(),
            double_tables: std::array::from_fn(|_| OnceLock::new()),
        })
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

        // Build a temporary adjacency structure first. Flattening it into
        // packed arrays afterwards makes lookups cache-friendly and lets the
        // whole dictionary be serialised without pointer fixups.
        #[derive(Default)]
        struct BuildNode {
            words: Vec<u32>,
            edges: Vec<(u8, u32)>,
        }

        let mut build = vec![BuildNode::default()];
        let mut edge_index: HashMap<(u32, u8), u32> = HashMap::new();
        let mut max_key_len = 0;
        let mut total_freq = 0.0;

        for (index, entry) in deduped.iter().enumerate() {
            max_key_len = max_key_len.max(entry.pinyin.len());
            total_freq += entry.freq;

            let mut node = 0u32;
            for byte in entry.pinyin.bytes() {
                node = match edge_index.get(&(node, byte)) {
                    Some(&next) => next,
                    None => {
                        let next = build.len() as u32;
                        build.push(BuildNode::default());
                        build[node as usize].edges.push((byte, next));
                        edge_index.insert((node, byte), next);
                        next
                    }
                };
            }
            build[node as usize].words.push(index as u32);
        }
        drop(edge_index);

        for node in &mut build {
            node.words.sort_by(|&a, &b| {
                deduped[b as usize]
                    .score_hint()
                    .partial_cmp(&deduped[a as usize].score_hint())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            node.words.dedup();
            node.edges.sort_unstable_by_key(|&(byte, _)| byte);
        }

        let total_words: usize = build.iter().map(|node| node.words.len()).sum();
        let total_edges: usize = build.iter().map(|node| node.edges.len()).sum();
        let mut nodes = Vec::with_capacity(build.len());
        let mut words = Vec::with_capacity(total_words);
        let mut edges = Vec::with_capacity(total_edges);

        for node in build {
            let words_start = words.len() as u32;
            words.extend_from_slice(&node.words);
            let edges_start = edges.len() as u32;
            edges.extend(
                node.edges
                    .into_iter()
                    .map(|(byte, child)| Edge { byte, child }),
            );
            nodes.push(Node {
                words_start,
                words_len: words.len() as u32 - words_start,
                edges_start,
                edges_len: edges.len() as u32 - edges_start,
            });
        }

        Self {
            entries: deduped,
            nodes,
            words,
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
            let Some(next) = self.child(node, byte) else {
                break;
            };
            node = next;

            let node = &self.nodes[node as usize];
            let from = node.words_start as usize;
            let to = from + node.words_len as usize;
            for &word in &self.words[from..to] {
                matches.push((start + offset + 1, word));
            }
        }

        matches
    }

    fn child(&self, node: u32, byte: u8) -> Option<u32> {
        let node = &self.nodes[node as usize];
        let from = node.edges_start as usize;
        let to = from + node.edges_len as usize;
        let edges = &self.edges[from..to];
        edges
            .binary_search_by_key(&byte, |edge| edge.byte)
            .ok()
            .map(|index| edges[index].child)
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

fn invalid_index(message: impl Into<String>) -> DictError {
    DictError::InvalidIndex(message.into())
}

fn index_too_large(what: &str) -> DictError {
    DictError::Io(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("dictionary is too large to index: {what}"),
    ))
}

fn write_u32<W: Write>(writer: &mut W, value: u32) -> io::Result<()> {
    writer.write_all(&value.to_le_bytes())
}

fn read_u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("caller checked the slice length"),
    )
}

fn read_f64_at(bytes: &[u8], offset: usize) -> f64 {
    f64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("caller checked the slice length"),
    )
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

    fn with_boundaries() -> Dictionary {
        let data = "\
你\tni\t100000\tni
好\thao\t80000\thao
你好\tnihao\t50000\tni hao
先\txian\t30000\txian
西\txi\t25000\txi
安\tan\t20000\tan
西安\txian\t18000\txi an
";
        Dictionary::from_reader(Cursor::new(data)).unwrap()
    }

    #[test]
    fn index_round_trip_preserves_entries_and_lookups() {
        let dict = with_boundaries();
        let mut bytes = Vec::new();
        dict.write_index_to(&mut bytes).unwrap();
        assert!(bytes.starts_with(INDEX_MAGIC));

        let loaded = Dictionary::from_index_bytes(&bytes).unwrap();
        assert_eq!(loaded.len(), dict.len());
        assert_eq!(loaded.max_key_len(), dict.max_key_len());
        assert!((loaded.total_freq() - dict.total_freq()).abs() < f64::EPSILON);

        for input in [b"nihao".as_slice(), b"ni", b"xian", b"hao"] {
            let before: Vec<(usize, &str)> = dict
                .matches_at(input, 0)
                .into_iter()
                .map(|(end, index)| (end, dict.entries()[index as usize].text.as_str()))
                .collect();
            let after: Vec<(usize, &str)> = loaded
                .matches_at(input, 0)
                .into_iter()
                .map(|(end, index)| (end, loaded.entries()[index as usize].text.as_str()))
                .collect();
            assert_eq!(before, after, "matches differ for {input:?}");
        }

        let xi_an = loaded
            .entries()
            .iter()
            .find(|entry| entry.text == "西安")
            .unwrap();
        assert_eq!(xi_an.boundaries.as_deref(), Some(&[2u16][..]));
        let xian = loaded
            .entries()
            .iter()
            .find(|entry| entry.text == "先")
            .unwrap();
        assert_eq!(xian.boundaries.as_deref(), Some(&[][..]));
    }

    #[test]
    fn index_loads_from_a_file_and_is_auto_detected() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cime-index-test-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tsv_path = dir.join("dict.tsv");
        let idx_path = dir.join("dict.idx");
        std::fs::write(
            &tsv_path,
            "你\tni\t100000\tni\n好\thao\t80000\thao\n你好\tnihao\t50000\tni hao\n",
        )
        .unwrap();

        let from_tsv = Dictionary::load(&tsv_path).unwrap();
        from_tsv.write_index(&idx_path).unwrap();

        let from_idx = Dictionary::load(&idx_path).unwrap();
        assert_eq!(from_idx.len(), from_tsv.len());
        assert_eq!(from_idx.matches_at(b"nihao", 0).len(), 2);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn index_rejects_corrupt_input() {
        assert!(matches!(
            Dictionary::from_index_bytes(b"not an index"),
            Err(DictError::InvalidIndex(_))
        ));

        let dict = with_boundaries();
        let mut bytes = Vec::new();
        dict.write_index_to(&mut bytes).unwrap();

        let mut bad_version = bytes.clone();
        bad_version[8..12].copy_from_slice(&99u32.to_le_bytes());
        assert!(matches!(
            Dictionary::from_index_bytes(&bad_version),
            Err(DictError::InvalidIndex(_))
        ));

        assert!(matches!(
            Dictionary::from_index_bytes(&bytes[..bytes.len() - 1]),
            Err(DictError::InvalidIndex(_))
        ));
    }
}
