//! `cime` — a small CLI frontend used to test and demo the engine.
//!
//! ```text
//! cime nihao
//! cime --interactive
//! ```

use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cime_core::{
    DEFAULT_PAGE_SIZE, Dictionary, DoublePinyinScheme, Engine, Selection, UserModel,
    default_dict_candidates, default_user_path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut dict_path: Option<PathBuf> = None;
    let mut interactive = false;
    let mut learn = false;
    let mut fuzzy = false;
    let mut double_pinyin: Option<DoublePinyinScheme> = None;
    let mut build_index: Option<PathBuf> = None;
    let mut query: Vec<String> = Vec::new();

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dict" | "-d" => {
                dict_path = args.next().map(PathBuf::from);
                if dict_path.is_none() {
                    return fail("--dict requires a path");
                }
            }
            "--interactive" | "-i" => interactive = true,
            "--learn" => learn = true,
            "--fuzzy" => fuzzy = true,
            "--build-index" => {
                build_index = Some(
                    args.next()
                        .map(PathBuf::from)
                        .ok_or("--build-index requires an output path")?,
                );
            }
            "--double-pinyin" => {
                let value = args.next().ok_or("--double-pinyin requires a scheme")?;
                double_pinyin = Some(
                    DoublePinyinScheme::from_name(&value)
                        .ok_or("scheme must be ziranma, flypy, mspy, or abc")?,
                );
            }
            "--help" | "-h" => {
                usage();
                return Ok(());
            }
            "--version" | "-V" => {
                println!("cime {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other if other.starts_with('-') => {
                return fail(&format!("unknown option: {other}"));
            }
            other => query.push(other.to_owned()),
        }
    }

    if !interactive && query.is_empty() && build_index.is_none() {
        usage();
        return Ok(());
    }

    let dict_path = dict_path
        .or_else(|| {
            default_dict_candidates()
                .into_iter()
                .find(|path| path.is_file())
        })
        .ok_or("dictionary not found; pass --dict PATH")?;

    let load_start = Instant::now();
    let dictionary = Arc::new(Dictionary::load(&dict_path)?);
    let load_elapsed = load_start.elapsed();
    if env::var_os("CIME_TIMING").is_some() {
        eprintln!(
            "cime: loaded {} entries from {} in {:.3}s",
            dictionary.len(),
            dict_path.display(),
            load_elapsed.as_secs_f64()
        );
    }

    if let Some(output) = build_index {
        let build_start = Instant::now();
        dictionary.write_index(&output)?;
        let size = std::fs::metadata(&output)?.len();
        println!(
            "loaded {} entries from {} in {:.3}s",
            dictionary.len(),
            dict_path.display(),
            load_elapsed.as_secs_f64()
        );
        println!(
            "wrote {} ({:.1} MiB) in {:.3}s",
            output.display(),
            size as f64 / (1024.0 * 1024.0),
            build_start.elapsed().as_secs_f64()
        );
        return Ok(());
    }
    let user = if learn {
        match default_user_path() {
            Some(path) => UserModel::load(path),
            None => UserModel::in_memory(),
        }
    } else {
        UserModel::in_memory()
    };

    let mut engine = Engine::new(dictionary, Arc::new(Mutex::new(user)));
    engine.set_page_size(DEFAULT_PAGE_SIZE);
    engine.set_double_pinyin(double_pinyin);
    engine.set_fuzzy(fuzzy);

    if interactive {
        repl(engine)?;
    } else {
        let input = query.join(" ");
        engine.push_str(&input);
        if !engine.is_composing() {
            return fail("no Pinyin letters in input");
        }
        print_state(&engine);
    }

    Ok(())
}

fn repl(mut engine: Engine) -> Result<(), Box<dyn std::error::Error>> {
    let stdin = io::stdin();
    println!("CIME {} — type Pinyin, or :help", env!("CARGO_PKG_VERSION"));
    println!();

    loop {
        print!("pinyin> ");
        io::stdout().flush()?;

        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim();

        match line {
            "" => continue,
            ":q" | ":quit" | ":exit" => break,
            ":help" | ":h" => {
                println!("  :select N   commit candidate N");
                println!("  :raw        commit the raw buffer");
                println!("  :clear      clear the buffer");
                println!("  :page N     jump to page N (0-based)");
                println!("  :q          quit");
                println!("  anything else starts a new Pinyin query");
            }
            ":clear" => {
                engine.clear();
                println!("(cleared)");
            }
            ":raw" => match engine.commit_raw() {
                Some(selection) => print_selection(&selection),
                None => println!("(buffer is empty)"),
            },
            _ if line.starts_with(":select ") => {
                let index = line[8..].trim().parse::<usize>().unwrap_or(0);
                if index == 0 {
                    println!("(candidates are 1-based)");
                    continue;
                }
                match engine.select_in_page(index - 1) {
                    Some(selection) => print_selection(&selection),
                    None => println!("(no such candidate)"),
                }
            }
            _ if line.starts_with(":page ") => {
                let page = line[6..].trim().parse::<usize>().unwrap_or(usize::MAX);
                let target = page.checked_mul(engine.page_size());
                if let Some(target) = target.filter(|&t| t < engine.candidates().len()) {
                    while engine.selected() < target && engine.move_selection(1) {}
                    while engine.selected() > target && engine.move_selection(-1) {}
                    print_state(&engine);
                } else {
                    println!("(no such page)");
                }
            }
            _ => {
                engine.clear();
                engine.push_str(line);
                if engine.is_composing() {
                    print_state(&engine);
                } else {
                    println!("(no Pinyin letters in input)");
                }
            }
        }
    }

    Ok(())
}

fn print_state(engine: &Engine) {
    println!("buffer: {}", engine.buffer());
    if engine.candidates().is_empty() {
        println!("(no candidates)");
        return;
    }

    let page_start = engine.page_start();
    let page_end = (page_start + engine.page_size()).min(engine.candidates().len());
    println!(
        "page {}/{}:",
        page_start / engine.page_size() + 1,
        engine.candidates().len().div_ceil(engine.page_size())
    );

    for (offset, candidate) in engine.candidates()[page_start..page_end].iter().enumerate() {
        let marker = if page_start + offset == engine.selected() {
            ">"
        } else {
            " "
        };
        println!(
            "{marker} {}. {:<12} score {:>7.2} consumed {}",
            offset + 1,
            candidate.text,
            candidate.score,
            candidate.consumed
        );
    }

    let hidden = engine.candidates().len().saturating_sub(page_end);
    if hidden > 0 {
        println!("  ... {hidden} more");
    }
}

fn print_selection(selection: &Selection) {
    println!(
        "committed: {} (consumed {})",
        selection.text, selection.consumed
    );
}

fn usage() {
    println!("cime {}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("USAGE:");
    println!("    cime [OPTIONS] <PINYIN>");
    println!("    cime --interactive");
    println!();
    println!("OPTIONS:");
    println!("    -d, --dict PATH    dictionary TSV or prebuilt .idx to use");
    println!("    -i, --interactive  start a query REPL");
    println!("        --learn        persist selected candidates");
    println!("        --fuzzy        enable fuzzy Pinyin (z/zh, n/l, an/ang, ...)");
    println!("        --double-pinyin SCHEME  ziranma | flypy | mspy | abc");
    println!("        --build-index PATH  write a prebuilt binary index and exit");
    println!("    -h, --help         show this help");
    println!("    -V, --version      show the version");
}

fn fail(message: &str) -> Result<(), Box<dyn std::error::Error>> {
    eprintln!("error: {message}");
    std::process::exit(2);
}
