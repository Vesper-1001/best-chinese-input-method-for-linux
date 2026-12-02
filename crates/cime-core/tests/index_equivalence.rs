//! Full-dictionary equivalence between the TSV source and the binary index.
//!
//! The index test is skipped when `data/dict.idx` has not been built.

use std::path::PathBuf;

use cime_core::Dictionary;

fn data_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data")
        .join(name)
}

fn sorted_matches(dict: &Dictionary, pinyin: &str) -> Vec<(usize, String)> {
    let mut matches: Vec<(usize, String)> = dict
        .matches_at(pinyin.as_bytes(), 0)
        .into_iter()
        .map(|(end, index)| (end, dict.entries()[index as usize].text.clone()))
        .collect();
    matches.sort();
    matches
}

#[test]
fn full_dictionary_index_is_equivalent_to_tsv() {
    let tsv_path = data_path("dict.tsv");
    let idx_path = data_path("dict.idx");
    if !tsv_path.exists() || !idx_path.exists() {
        eprintln!(
            "skipping: need both {} and {} (build the index with --build-index)",
            tsv_path.display(),
            idx_path.display()
        );
        return;
    }

    let tsv = Dictionary::load(&tsv_path).expect("TSV dictionary should load");
    let index = Dictionary::load(&idx_path).expect("binary index should load");

    assert_eq!(index.len(), tsv.len(), "entry count differs");
    assert_eq!(
        index.max_key_len(),
        tsv.max_key_len(),
        "max key length differs"
    );
    assert!(
        (index.total_freq() - tsv.total_freq()).abs() < f64::EPSILON,
        "total frequency differs"
    );

    // Re-serialising both sides covers every entry field and every packed
    // node/word/edge array. Byte equality is a strong round-trip guarantee.
    let mut tsv_bytes = Vec::new();
    tsv.write_index_to(&mut tsv_bytes).unwrap();
    let mut index_bytes = Vec::new();
    index.write_index_to(&mut index_bytes).unwrap();
    assert_eq!(
        tsv_bytes, index_bytes,
        "loading the index and writing it again is not byte-identical to the TSV build"
    );

    // Spot-check the trie at regular intervals across the entry table, plus
    // prefix behaviour for every sampled entry.
    for entry in tsv.entries().iter().step_by(4999) {
        assert_eq!(
            sorted_matches(&index, &entry.pinyin),
            sorted_matches(&tsv, &entry.pinyin),
            "matches differ for {} ({})",
            entry.text,
            entry.pinyin
        );
        for end in 1..entry.pinyin.len() {
            let prefix = &entry.pinyin[..end];
            assert_eq!(
                sorted_matches(&index, prefix),
                sorted_matches(&tsv, prefix),
                "prefix matches differ for {prefix:?}"
            );
        }
    }
}
