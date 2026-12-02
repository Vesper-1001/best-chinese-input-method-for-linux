# Contributing to CIME

Thanks for helping. The project is an early MVP, so small, focused changes are
much easier to review than large rewrites.

## Development setup

```bash
git clone https://github.com/Vesper-1001/best-chinese-input-method-for-linux.git
cd best-chinese-input-method-for-linux
cargo test --workspace
```

Requirements:

- Rust 1.89+ (edition 2024).
- Linux for the IBus engine. On Windows/macOS the `cime-ibus` crate builds a
  stub, so the workspace still compiles.
- For the Linux runtime tests: `ibus`, `dbus-x11`, `xvfb`, and
  `libglib2.0-bin`.

Useful commands:

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p cime-cli -- --dict data/seed.tsv --interactive
cargo run --release -p cime-core --example bench -- data/dict.tsv
cargo run -p cime-cli -- --dict data/seed.tsv --fuzzy zongguo
cargo run -p cime-cli -- --dict data/seed.tsv --double-pinyin flypy nihc
cargo run -p cime-cli -- --dict data/dict.tsv --build-index data/dict.idx
```

## Where to start

Good first contributions:

- Add a failing sentence to `crates/cime-core` tests and fix the ranking.
- Improve the dictionary pipeline in `tools/build_dict.py`.
- Make fuzzy Pinyin syllable-aware, or add another double-Pinyin scheme
  (open an issue first; it touches the matcher and the dictionary).
- Test the installer on a distribution we have not covered.
- Improve Chinese documentation or error messages.

Ranking bugs are especially useful. Include the exact Pinyin, the current
candidates, the expected candidate, and (if possible) why the expected one is
more common in context.

## Dictionary changes

`data/dict.tsv` is generated; do not edit it by hand. Change
`tools/build_dict.py` and regenerate:

```bash
python3 tools/build_dict.py
```

The script downloads pinned upstream files (commit + SHA-256) into
`data/_sources/` (gitignored). If you add a new data source, document its
license, commit, and hash in `data/SOURCES.md` and `data/NOTICE.md`. The
generated dictionary is distributed under CC BY-SA 4.0 because it includes
CC-CEDICT-derived material; do not reintroduce an MIT-only claim.

After regenerating `data/dict.tsv`, rebuild the local index so it is not
stale: `cargo run -p cime-cli -- --dict data/dict.tsv --build-index data/dict.idx`.
`data/dict.idx` is generated and gitignored.

## Code style

- Keep the core dependency-free. New dependencies need a clear justification.
- Prefer small modules and explicit names over clever abstractions.
- Add a test for every ranking or parsing behavior change.
- Run `cargo fmt --all` and
  `cargo clippy --workspace --all-targets -- -D warnings` before opening a PR.
- Comments should explain *why*, not restate the code.
- UI code must not panic on malformed input. The engine is on the critical
  path of every keystroke.

## Pull requests

- One logical change per PR.
- Describe the user-visible behavior and how you tested it.
- If the change affects ranking, include before/after CLI output for a few
  queries.
- If the change affects IBus, mention which desktop/framework you tested
  (GNOME Wayland, GNOME X11, KDE + IBus, ...).
- By contributing, you agree that your code is licensed under Apache-2.0 and
  that generated dictionary data remains under CC BY-SA 4.0 with the
  attribution in `data/SOURCES.md`.

## Reporting bugs

Please include:

- Distribution and desktop (`Ubuntu 26.04`, `GNOME 50 Wayland`, ...).
- IBus version (`ibus version`).
- The Pinyin typed, the candidates shown, and the expected result.
- Relevant logs (`journalctl --user -u org.freedesktop.IBus.session.GNOME`,
  or run `cime-ibus` in a terminal with `RUST_LOG=debug`).
- Whether the bug reproduces in `cime-cli` (that isolates the engine from
  IBus).
