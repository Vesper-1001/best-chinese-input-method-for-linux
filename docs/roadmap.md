# Roadmap

“Best” is not a feeling. The project needs measurable goals, or it will keep
adding features without getting better at typing.

## How we will measure “best”

| Dimension | Metric | v0.1 | v1.0 target |
| --- | --- | --- | --- |
| Top-1 accuracy | first candidate correct on a held-out sentence corpus | 34/34 curated cases | ≥ 92% on a held-out corpus |
| Keystroke latency | key event → candidate table emitted (p95) | 0.45–6.7 ms/key (bench example) | < 15 ms |
| Startup | process start → factory ready | ~1.0–1.3 s | < 100 ms |
| Memory | RSS with full dictionary | ~108 MB steady / 187 MB peak | < 150 MB |
| Coverage | common-word top-1 on a 10k-word list | not measured | ≥ 98% |
| Install success | fresh Ubuntu/Fedora/Arch VM | manual only | automated matrix |
| Stability | crashes per 10k sessions | unknown | 0 |

The corpus and benchmark harness will be added in v0.2. Until then, treat
quality claims as provisional.

## v0.1 — foundation (current)

- [x] Dependency-free Pinyin core.
- [x] ~500k-entry dictionary from pinned open data (CC BY-SA 4.0 due to CC-CEDICT).
- [x] Beam-search sentence composition.
- [x] User frequency learning.
- [x] Pure-Rust IBus engine.
- [x] CLI frontend.
- [x] Test suite on Linux/Windows and IBus protocol smoke-test scripts.
- [ ] Enable the GitHub Actions workflow (needs a token with `workflow` scope).
- [x] User-local installer.

## v0.2 — input quality

- [ ] Bigger, cleaner dictionary; remove archaic/duplicate entries.
- [x] Basic fuzzy Pinyin (folded trie, opt-in; `z/zh`, `c/ch`, `s/sh`, `n/l`,
      `an/ang`, `en/eng`, `in/ing`) with exact-first ranking.
- [ ] Syllable-aware fuzzy closure to remove cross-syllable false positives.
- [x] Table-driven double Pinyin (自然码, 小鹤, 微软, ABC) with raw-code
      consumption and decoded syllable boundaries.
- [ ] Decoded-Pinyin preedit and double-Pinyin erhua aliases.
- [ ] Better punctuation and full-width/half-width toggle.
- [ ] Candidate paging settings and a settings file.
- [ ] A reproducible ranking benchmark with a public sentence corpus.
- [x] Keystroke benchmark (`cargo run --release -p cime-core --example bench`).
- [x] Packed CSR trie and prebuilt binary dictionary index
      (`cime --build-index`); cold load drops from ~1.7 s to ~0.16 s.
- [ ] Memory-mapped zero-copy index (currently the index is read into owned
      buffers, so steady RSS is still ~96 MB).

## v0.3 — language model

- [ ] Bigram language model trained on open text.
- [ ] Context-aware segmentation (previous word matters).
- [ ] Personal phrase extraction from committed text.
- [ ] Optional tone input (`ni3hao3`) and tone-aware ranking.
- [ ] Traditional/Simplified output toggle via OpenCC-compatible tables.

## v0.4 — more desktops

- [ ] Fcitx5 addon. The core stays Rust; the adapter can be a thin C++/FFI
      layer or a separate D-Bus service.
- [ ] Native Wayland `zwp_input_method_v2` frontend for compositors that
      support it (Sway, Hyprland, KDE).
- [ ] X11 fallback / XIM only if it can be maintained cheaply.
- [ ] Packaging: `.deb`, `.rpm`, AUR, Flatpak, and a Nix flake.

## v0.5 — intelligence (optional, local-first)

- [ ] On-device small-model re-ranking, opt-in and bounded in latency.
- [ ] Learning from editing behavior (what the user corrected).
- [ ] Encrypted sync between the user's machines; no server-side plaintext.
- [ ] Emoji and symbol input.

## v1.0 — product

- [ ] Settings UI (GTK4/Qt) with a live candidate preview.
- [ ] Themes and candidate-window layout options.
- [ ] Automated install tests across Ubuntu, Fedora, Arch, Debian, openSUSE.
- [ ] Accessibility audit (screen readers, high contrast, keyboard-only).
- [ ] Documentation in Chinese and English.
- [ ] A stable dictionary format and migration policy.

## Non-goals

- Cloud input and vendor accounts. CIME is local-first.
- Ads, bundled software, or telemetry.
- Reimplementing every shape-based input method. RIME integration may be a
  better answer for Wubi/Cangjie users; CIME can import RIME dictionaries.
- A custom compositor. CIME integrates with existing input-method frameworks.
