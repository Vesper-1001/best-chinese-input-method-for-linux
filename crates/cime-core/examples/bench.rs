//! Keystroke latency smoke benchmark.
//!
//! ```bash
//! cargo run --release -p cime-core --example bench -- data/dict.tsv
//! ```

use std::sync::{Arc, Mutex};
use std::time::Instant;

use cime_core::{Dictionary, Engine, UserModel};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "data/dict.tsv".to_owned());
    let load_start = Instant::now();
    let dictionary = Arc::new(Dictionary::load(&path)?);
    println!(
        "dictionary: {} entries ({}), loaded in {:?}",
        dictionary.len(),
        path,
        load_start.elapsed()
    );

    for (label, input) in [
        ("short", "xian"),
        ("word", "zhonghuarenmingongheguo"),
        ("sentence", "dangguanbuweiminzuozhuburuhuijiamaihongshu"),
        (
            "repeated",
            "shishishishishishishishishishishishishishishishi",
        ),
    ] {
        let mut engine = Engine::new(
            Arc::clone(&dictionary),
            Arc::new(Mutex::new(UserModel::in_memory())),
        );

        let start = Instant::now();
        for c in input.chars() {
            engine.push_char(c);
        }
        let elapsed = start.elapsed();
        println!(
            "{label:10} {:>3} keys: total {:>10?}, per key {:>10?}, {} candidates",
            input.len(),
            elapsed,
            elapsed / input.len() as u32,
            engine.candidates().len()
        );
    }

    Ok(())
}
