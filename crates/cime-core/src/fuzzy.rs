//! Opt-in fuzzy Pinyin matching.
//!
//! The exact byte trie remains authoritative. When fuzzy mode is enabled we
//! lazily build a second trie over folded Pinyin:
//!
//! * `zh/ch/sh` → `z/c/s`
//! * `ang/eng/ing` → `an/en/in`
//! * `l` → `n`
//!
//! This is deliberately an approximation, not a syllable-aware model. It is
//! opt-in; exact candidates always receive a better score, and inputs with
//! apostrophes stay on the exact path so explicit `xi'an` boundaries are not
//! weakened.

use std::collections::HashMap;

use crate::dict::Entry;

#[derive(Debug, Default)]
struct Node {
    words: Vec<u32>,
}

/// A lazily-built folded Pinyin trie sharing the dictionary entry indices.
#[derive(Debug)]
pub struct FuzzyIndex {
    nodes: Vec<Node>,
    edges: HashMap<u64, u32>,
    max_key_len: usize,
}

impl FuzzyIndex {
    pub fn build(entries: &[Entry]) -> Self {
        let mut nodes = vec![Node::default()];
        let mut edges: HashMap<u64, u32> = HashMap::new();
        let mut max_key_len = 0;

        for (index, entry) in entries.iter().enumerate() {
            let key = canonicalize_key(&entry.pinyin);
            if key.is_empty() {
                continue;
            }
            max_key_len = max_key_len.max(key.len());

            let mut node = 0u32;
            for byte in key.bytes() {
                let edge = (u64::from(node) << 8) | u64::from(byte);
                node = match edges.get(&edge) {
                    Some(&next) => next,
                    None => {
                        let next = nodes.len() as u32;
                        nodes.push(Node::default());
                        edges.insert(edge, next);
                        next
                    }
                };
            }
            nodes[node as usize].words.push(index as u32);
        }

        for node in &mut nodes {
            node.words.sort_by(|&a, &b| {
                entries[b as usize]
                    .log_freq
                    .partial_cmp(&entries[a as usize].log_freq)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        Self {
            nodes,
            edges,
            max_key_len,
        }
    }

    pub fn matches_at(&self, input: &[u8], start: usize) -> Vec<(usize, u32)> {
        let mut matches = Vec::new();
        if start >= input.len() {
            return matches;
        }

        let mut node = 0u32;
        let limit = (start + self.max_key_len).min(input.len());
        for (offset, &byte) in input[start..limit].iter().enumerate() {
            let edge = (u64::from(node) << 8) | u64::from(byte);
            let Some(&next) = self.edges.get(&edge) else {
                break;
            };
            node = next;
            for &word in &self.nodes[node as usize].words {
                matches.push((start + offset + 1, word));
            }
        }
        matches
    }
}

/// The cleaned input after folding, with mapping back to clean offsets.
pub struct FuzzyInput {
    pub bytes: Vec<u8>,
    /// Clean offset → folded offset, only at rule boundaries.
    pub clean_to_canon: Vec<Option<usize>>,
    /// Folded offset → clean offset, only after complete rule output.
    pub canon_to_clean: Vec<Option<usize>>,
}

impl FuzzyInput {
    pub fn new(input: &[u8]) -> Self {
        let (bytes, clean_to_canon, canon_to_clean, _changed) = canonicalize(input);
        Self {
            bytes,
            clean_to_canon,
            canon_to_clean,
        }
    }
}

/// Fold a dictionary key. The result is ASCII and never empty for valid input.
pub fn canonicalize_key(input: &str) -> String {
    let (bytes, _, _, _) = canonicalize(input.as_bytes());
    String::from_utf8(bytes).expect("canonical Pinyin is ASCII")
}

type Folded = (Vec<u8>, Vec<Option<usize>>, Vec<Option<usize>>, bool);

fn canonicalize(input: &[u8]) -> Folded {
    let mut bytes = Vec::with_capacity(input.len());
    let mut clean_to_canon = vec![None; input.len() + 1];
    let mut canon_to_clean = vec![Some(0)];
    clean_to_canon[0] = Some(0);

    let mut index = 0;
    let mut changed = false;

    while index < input.len() {
        let rest = &input[index..];
        let (consumed, emitted): (usize, &[u8]) = if rest.starts_with(b"zh") {
            changed = true;
            (2, b"z")
        } else if rest.starts_with(b"ch") {
            changed = true;
            (2, b"c")
        } else if rest.starts_with(b"sh") {
            changed = true;
            (2, b"s")
        } else if rest.starts_with(b"ang") {
            changed = true;
            (3, b"an")
        } else if rest.starts_with(b"eng") {
            changed = true;
            (3, b"en")
        } else if rest.starts_with(b"ing") {
            changed = true;
            (3, b"in")
        } else if rest[0] == b'l' {
            changed = true;
            (1, b"n")
        } else {
            (1, &rest[..1])
        };

        for (offset, &byte) in emitted.iter().enumerate() {
            bytes.push(byte);
            if offset + 1 == emitted.len() {
                canon_to_clean.push(Some(index + consumed));
            } else {
                canon_to_clean.push(None);
            }
        }

        index += consumed;
        clean_to_canon[index] = Some(bytes.len());
    }

    (bytes, clean_to_canon, canon_to_clean, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_initials_and_finals() {
        assert_eq!(canonicalize_key("zhongguo"), "zongguo");
        assert_eq!(canonicalize_key("changcheng"), "cancen");
        assert_eq!(canonicalize_key("shishi"), "sisi");
        assert_eq!(canonicalize_key("ling"), "nin");
        assert_eq!(canonicalize_key("feng"), "fen");
        assert_eq!(canonicalize_key("jing"), "jin");
    }

    #[test]
    fn maps_folded_offsets_back_to_clean_offsets() {
        let input = FuzzyInput::new(b"zhang");
        assert_eq!(input.bytes, b"zan");
        assert_eq!(input.clean_to_canon[0], Some(0));
        assert_eq!(input.clean_to_canon[2], Some(1));
        assert_eq!(input.clean_to_canon[5], Some(3));
        assert_eq!(input.canon_to_clean[0], Some(0));
        assert_eq!(input.canon_to_clean[1], Some(2));
        assert_eq!(input.canon_to_clean[2], None);
        assert_eq!(input.canon_to_clean[3], Some(5));
    }

    #[test]
    fn leaves_unfolded_input_unchanged() {
        let input = FuzzyInput::new(b"nihao");
        assert_eq!(input.bytes, b"nihao");
    }
}
