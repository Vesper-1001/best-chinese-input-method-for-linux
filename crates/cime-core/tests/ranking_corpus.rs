//! Top-1 regression checks against the full dictionary.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cime_core::{Dictionary, Engine, UserModel};

fn data_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data")
        .join(name)
}

fn load_cases() -> Vec<(String, String)> {
    let path = data_path("ranking-cases.tsv");
    let file = File::open(&path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut cases = Vec::new();

    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut columns = line.split('\t');
        let pinyin = columns.next().unwrap_or("").trim();
        let expected = columns.next().unwrap_or("").trim();
        assert!(
            !pinyin.is_empty() && !expected.is_empty(),
            "bad case: {line}"
        );
        cases.push((pinyin.to_owned(), expected.to_owned()));
    }

    assert!(!cases.is_empty(), "ranking corpus is empty");
    cases
}

#[test]
fn full_dictionary_index_top1() {
    let dict_path = data_path("dict.idx");
    if !dict_path.exists() {
        eprintln!(
            "skipping: {} is not present (build it with --build-index)",
            dict_path.display()
        );
        return;
    }

    let dictionary = Arc::new(Dictionary::load(&dict_path).expect("dictionary index should load"));

    let mut failures = Vec::new();
    for (pinyin, expected) in load_cases() {
        let user = Arc::new(Mutex::new(UserModel::in_memory()));
        let mut engine = Engine::new(Arc::clone(&dictionary), user);
        engine.push_str(&pinyin);
        let top = engine
            .candidates()
            .first()
            .map(|candidate| candidate.text.as_str())
            .unwrap_or("<none>");
        if top != expected {
            failures.push(format!("{pinyin}: expected {expected:?}, got {top:?}"));
        }
    }

    assert!(
        failures.is_empty(),
        "index ranking regressions:\n{}",
        failures.join("\n")
    );
}

#[test]
fn full_dictionary_top1() {
    let dict_path = data_path("dict.tsv");
    if !dict_path.exists() {
        eprintln!("skipping: {} is not present", dict_path.display());
        return;
    }

    let dictionary = Arc::new(Dictionary::load(&dict_path).expect("full dictionary should load"));
    let mut failures = Vec::new();

    for (pinyin, expected) in load_cases() {
        let user = Arc::new(Mutex::new(UserModel::in_memory()));
        let mut engine = Engine::new(Arc::clone(&dictionary), user);
        engine.push_str(&pinyin);
        let top = engine
            .candidates()
            .first()
            .map(|candidate| candidate.text.as_str())
            .unwrap_or("<none>");
        if top != expected {
            failures.push(format!("{pinyin}: expected {expected:?}, got {top:?}"));
        }
    }

    assert!(
        failures.is_empty(),
        "ranking regressions:\n{}",
        failures.join("\n")
    );
}
