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

- **Pure Rust, zero C dependencies.** The IBus engine speaks the D-Bus
  protocol directly through `zbus`. No `libibus`, no GObject.
- **One small core, many frontends.** The same engine powers the CLI and the
  IBus adapter. Fcitx5 and native Wayland adapters can reuse it.
- **Local by default.** No cloud, no telemetry, no account. User learning is a
  plain TSV file under `~/.local/share/cime/`.
- **Hackable.** A 500k-entry dictionary in a simple TSV format, a readable
  beam-search ranker, and Apache-2.0 code.
- **GNOME-native.** IBus is already the default on Ubuntu and GNOME. There is
  no environment-variable surgery and no logout dance just to type Chinese.

## What works today

- Pinyin → Chinese with **503k dictionary entries** (words, phrases, and every
  character reading).
- **Sentence composition** with a beam search over dictionary matches, so
  `woaini` → 我爱你 and `nihaoma` → 你好吗.
- **User learning**: chosen candidates rise in the ranking and are persisted.
- **IBus engine** for GNOME/Wayland and X11, with preedit, candidate window,
  paging, number selection, and Chinese punctuation.
- **CLI frontend** for debugging and scripting.
- A test suite that runs on Linux and Windows, plus IBus protocol smoke-test
  scripts (`tools/*-smoke-test.sh`).

Not there yet: fuzzy Pinyin, double Pinyin, Wubi, bigram/trigram language
models, Fcitx5, custom candidate themes, and distro packages.

## Install (Linux)

Requirements: Rust 1.85+, IBus, and a GNOME/IBus desktop.

```bash
git clone https://github.com/Vesper-1001/best-chinese-input-method-for-linux.git
cd best-chinese-input-method-for-linux

# Optional: regenerate the dictionary from open data
python3 tools/build_dict.py

# Build and install for the current user (no sudo)
bash scripts/install.sh
```

Then open **Settings → Keyboard → Input Sources → + → Chinese → CIME 拼音**.
Switch with `Super+Space`.

If CIME does not appear, log out and back in once. IBus caches components, and
the installer has to add the user component directory to the daemon's
`IBUS_COMPONENT_PATH`.

Uninstall with `bash scripts/uninstall.sh` (`--purge` also removes learning
data).

## Try the engine without IBus

```bash
cargo run -p cime-cli -- --dict data/seed.tsv nihao
cargo run -p cime-cli -- --dict data/seed.tsv --interactive
```

The CLI is also useful for checking ranking changes:

```text
buffer: nihao
page 1/5:
> 1. 你好           score  -11.08 consumed 5
  2. 你号           score  -13.20 consumed 5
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

- `crates/cime-core`: dependency-free Pinyin engine. A byte trie finds every
  dictionary match starting at each input position; a k-best beam search picks
  the best sentence. See [docs/architecture.md](docs/architecture.md).
- `crates/cime-cli`: terminal frontend.
- `crates/cime-ibus`: a pure-Rust IBus engine. It implements
  `org.freedesktop.IBus.Factory` and `org.freedesktop.IBus.Engine` on the IBus
  private bus, and serializes `IBusText` / `IBusLookupTable` directly.
- `data/dict.tsv`: generated from MIT-licensed open data
  ([attribution](data/NOTICE.md)).
- `tools/build_dict.py`: reproducible dictionary pipeline.
- `scripts/install.sh`: user-local install, component registration, IBus cache
  refresh, and systemd/environment.d persistence.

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

Source code: [Apache-2.0](LICENSE). Dictionary data: MIT, with attribution in
[data/NOTICE.md](data/NOTICE.md).
