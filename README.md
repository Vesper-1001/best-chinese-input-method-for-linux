# CIME — a modern Chinese input method for Linux

**English** | [简体中文](README.zh-CN.md)

> The best Chinese input method for Linux does not exist yet. CIME is a
> serious attempt to build it: a fast, private, hackable Pinyin engine that
> runs natively on GNOME and other IBus desktops, with no C dependencies and
> no framework switch.

**Status: early MVP (v0.1).** The engine works end to end. Input quality is
not yet competitive with RIME or IBus-Libpinyin; see the [roadmap](docs/roadmap.md).

## Why another input method?

Most Linux Chinese input stacks are excellent but old, large, and hard to
extend. CIME starts from a different baseline:

- **Pure Rust IBus engine.** It speaks the D-Bus protocol directly through
  `zbus`. No `libibus`, no GObject, no C++ framework dependency.
- **One small core, many frontends.** The same engine powers the CLI and the
  IBus adapter. Fcitx5 and native Wayland adapters can reuse it.
- **Local by default.** No cloud, no telemetry, no account. User learning is a
  plain TSV file under `~/.local/share/cime/`.
- **Hackable.** A 500k-entry dictionary in a simple TSV format, a readable
  beam-search ranker, and Apache-2.0 code.
- **GNOME-native.** IBus is already the default on Ubuntu and GNOME. CIME
  registers as an IBus component, so no GTK/Qt input-module variables are
  needed. Some systems need one logout/login after installation.

## What works today

- Pinyin → Chinese with **~500k dictionary entries** (words, phrases, and all
  character readings available from pinyin-data).
- **Sentence composition** with a beam search over dictionary matches, so
  `woaini` → 我爱你 and `nihaoma` → 你好吗.
- **Opt-in fuzzy Pinyin**: z/zh, c/ch, s/sh, n/l, an/ang, en/eng, in/ing,
  with exact matches ranked first. Enable it with `cime --fuzzy` or
  `CIME_FUZZY=1` in the IBus daemon environment.
- **Table-driven double Pinyin**: 自然码, 小鹤, 微软 and ABC. Use
  `cime --double-pinyin flypy`, or `CIME_DOUBLE_PINYIN=flypy` for IBus.
  Raw-code consumption and decoded syllable boundaries are preserved.
- **User learning**: chosen candidates rise in the ranking and are persisted.
- **Prebuilt dictionary index**: the 499k-entry trie can be serialized to a
  compact binary file. Cold start drops from ~1.7 s (TSV parse) to ~0.16 s on
  the development machine. `cime --build-index` creates one; the installer
  builds and uses it automatically, and the TSV remains the fallback.
- **IBus engine** for GNOME/Wayland and X11, with preedit, candidate window,
  paging, number selection, and Chinese punctuation.
- **CLI frontend** for debugging and scripting.
- A test suite that runs on Linux and Windows, plus IBus protocol smoke-test
  scripts (`tools/*-smoke-test.sh`).

Not there yet: syllable-aware fuzzy Pinyin, Wubi, bigram/trigram language
models, Fcitx5, custom candidate themes, and distro packages.

## Install (Linux)

Requirements: Rust 1.89+, IBus, and a GNOME/IBus desktop.

```bash
git clone https://github.com/Vesper-1001/best-chinese-input-method-for-linux.git
cd best-chinese-input-method-for-linux

# Optional: regenerate the dictionary from pinned open data
# python3 tools/build_dict.py

# Recommended: system-wide install (reliable when a system IBus cache exists)
cargo build --release --locked -p cime-ibus
sudo bash scripts/install.sh --system --no-build

# Or per-user, no sudo:
# bash scripts/install.sh
```

Then open **Settings → Keyboard → Input Sources → + → Chinese → CIME 拼音**.
Switch with `Super+Space`.

The installer detects a system IBus registry cache and warns when a user-local
component may be ignored; use `--system` on Fedora and other machines where
that cache exists. User mode may need one logout/login so the daemon reads the
new component path. It also builds `dict.idx` next to the installed dictionary;
if the build fails, the engine falls back to parsing the TSV.

Fuzzy Pinyin is opt-in. For the IBus engine, add
`Environment="CIME_FUZZY=1"` to the IBus systemd drop-in (or export it in the
daemon environment) and restart IBus. The CLI uses `--fuzzy`.

Double Pinyin is also opt-in: set `CIME_DOUBLE_PINYIN=flypy` (or `ziranma`,
`mspy`, `abc`) for IBus, or run `cime --double-pinyin flypy nihc`.

Uninstall system-wide with `sudo bash scripts/uninstall.sh --system`. For a
per-user install use `bash scripts/uninstall.sh --purge` (`--purge` also
removes the dictionary and learning data; omit it to keep learning data).

## Try the engine without IBus

```bash
cargo run -p cime-cli -- --dict data/seed.tsv nihao
cargo run -p cime-cli -- --dict data/seed.tsv --interactive
cargo run -p cime-cli -- --dict data/seed.tsv --double-pinyin flypy nihc
cargo run -p cime-cli -- --dict data/dict.tsv --build-index data/dict.idx
cargo run -p cime-cli -- --dict data/dict.idx nihao
```

The CLI is also useful for checking ranking changes:

```text
buffer: nihao
page 1/20:
> 1. 你好           score   -4.66 consumed 5
  2. 你号           score   -5.39 consumed 5
  ...
```

## Architecture

```text
                +-------------------+
                |    cime-core      |
  keys ───────► | buffer → ranker   | ───────► candidates
                | dictionary + user |
                +---------+---------+
                          │
          +---------------+---------------+
          │                               │
   cime-cli (debug)                cime-ibus (Linux)
                                   zbus → org.freedesktop.IBus
```

- `crates/cime-core`: dependency-free Pinyin engine. A packed byte trie finds
  every dictionary match starting at each input position; a k-best beam search
  picks the best sentence. See [docs/architecture.md](docs/architecture.md).
- `crates/cime-cli`: terminal frontend.
- `crates/cime-ibus`: a pure-Rust IBus engine. It implements
  `org.freedesktop.IBus.Factory` and `org.freedesktop.IBus.Engine` on the IBus
  private bus, and serializes `IBusText` / `IBusLookupTable` directly.
- `data/dict.tsv`: generated from pinned open data; the combined data is
  CC BY-SA 4.0 because it includes CC-CEDICT. See
  [provenance](data/SOURCES.md) and [attribution](data/NOTICE.md).
- `tools/build_dict.py`: reproducible dictionary pipeline with pinned commits
  and SHA-256 verification.
- `scripts/install.sh`: user-local and system-wide install, component
  registration, IBus cache handling, and systemd/environment.d persistence.

## Roadmap

The short version:

1. **v0.2 — input quality**: full dictionary tuning, fuzzy Pinyin, double
   Pinyin, better punctuation, candidate frequency calibration.
2. **v0.3 — language model**: bigram/trigram ranking and context-aware
   sentence segmentation.
3. **v0.4 — reach**: Fcitx5 addon and native Wayland `input-method-v2`
   (for compositors that support it).
4. **v0.5 — intelligence**: optional on-device model re-ranking, personal
   phrase extraction, sync between machines.
5. **v1.0 — product**: deb/rpm/AUR/Flatpak, settings UI, themes, benchmarks.

See [docs/roadmap.md](docs/roadmap.md) for details and success metrics.

## Contributing

Contributions are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), or
open an issue with a sentence, a screenshot, or a corpus sample that ranks
badly. Ranking bugs are especially valuable.

## License

Source code: [Apache-2.0](LICENSE). Generated dictionary data:
[CC BY-SA 4.0](data/LICENSE-CC-BY-SA-4.0), because it includes CC-CEDICT-derived
material. Provenance and attribution: [data/SOURCES.md](data/SOURCES.md) and
[data/NOTICE.md](data/NOTICE.md).
