//! End-to-end checks against the dictionary that ships with the repository.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cime_core::{Dictionary, Engine, UserModel};

fn seed_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/seed.tsv")
}

#[test]
fn seed_dictionary_ranks_common_phrases() {
    let path = seed_path();
    if !path.exists() {
        eprintln!("skipping: {} is not present", path.display());
        return;
    }

    let dictionary = Arc::new(Dictionary::load(&path).expect("seed dictionary should load"));
    let user = Arc::new(Mutex::new(UserModel::in_memory()));

    for (input, expected) in [
        ("nihao", "你好"),
        ("zhongguo", "中国"),
        ("woaini", "我爱你"),
        ("nihaoma", "你好吗"),
    ] {
        let mut engine = Engine::new(Arc::clone(&dictionary), Arc::clone(&user));
        engine.push_str(input);
        let top = engine
            .candidates()
            .first()
            .map(|candidate| candidate.text.as_str())
            .unwrap_or("");
        assert_eq!(top, expected, "input: {input}");
    }
}
