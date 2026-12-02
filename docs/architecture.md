# Architecture

CIME is split into a platform-independent core and thin frontends.

```text
crates/
  cime-core/   Pinyin parsing, dictionary, ranking, user model
  cime-cli/    terminal frontend for debugging and scripting
  cime-ibus/   Linux IBus engine (pure Rust D-Bus)
data/
  dict.tsv     generated 500k-entry dictionary
  seed.tsv     20k-entry subset for tests and quick demos
  boost.tsv    curated sentence-level phrases (Apache-2.0)
tools/
  build_dict.py        open-data → TSV pipeline
  engine-smoke-test.sh direct D-Bus protocol test
  ibus-smoke-test.sh   IBus daemon discovery test
scripts/
  install.sh / uninstall.sh
```

## Input pipeline

1. **Buffer.** The frontend sends ASCII letters. `normalize_input` lowercases
   them, maps `ü` / `u:` to `v`, and drops apostrophes and spaces.
2. **Match.** `Dictionary::matches_at(input, i)` walks a byte trie keyed by
   toneless Pinyin. Every node that ends a word yields `(end, entry)`, so the
   engine discovers all possible word boundaries without a separate syllable
   segmenter. This handles `xian` as both `xian` (先) and `xi'an` (西安).
3. **Rank.** A k-best beam search over positions composes the input into a
   sentence. The state at position `i` keeps the best `BEAM` hypotheses. Each
   dictionary match extends every hypothesis; the resulting list is sorted,
   deduplicated by text, and truncated.
4. **Select.** The frontend shows the current page. Selecting a candidate
   records it in the user model and keeps any unconsumed trailing input in the
   buffer, so an incomplete final syllable is never lost.

## Dictionary

The TSV format is deliberately boring:

```text
text<TAB>toneless-pinyin<TAB>frequency
```

`tools/build_dict.py` combines:

- **phrase-pinyin-data** (MIT): phrase → Pinyin.
- **pinyin-data** (MIT): character → readings.
- **jieba** (MIT): word frequencies.

Phrases without a corpus frequency are added with frequency 1 for coverage.
For single characters, only the primary reading inherits the character's full
frequency; secondary readings are divided by 200. Without that adjustment,
rare readings such as 见 (`jiàn`, `xiàn`) would dominate common queries.

The trie is rebuilt at process start. A 500k-entry dictionary currently takes
roughly 0.5–0.9 s in a release build and tens of megabytes of RAM. Replacing
this with a memory-mapped, prebuilt index is a planned optimization.

## Ranking

For a word `w`:

```text
score(w) = ln(freq(w)) - ln(total_freq)
         + user_bonus(w)
         + 0.12 * chars(w)
         - 0.35 if chars(w) == 1
```

`user_bonus(w) = 3 * ln(1 + selections(w))`.

The log-frequency term is a unigram language model. The length bonus mildly
prefers words over character-by-character spellings; the single-character
penalty prevents a common character from beating an equally plausible word.
This is intentionally simple and easy to tune. A bigram model and a
context-aware segmenter are the next quality step.

A small, auditable boost list (`data/boost.tsv`) adds sentence-level patterns
that a unigram corpus cannot rank correctly. For example, without it `nihaoma`
is segmented as 你 + 号码 because 号码 is a common two-character word. The
boost list is deliberately tiny and versioned; it is not a substitute for a
proper language model.

The longest coverable prefix is used when the buffer ends in an incomplete
syllable. For example, `nihaoz` yields 你好 with `consumed = 5`; selecting it
leaves `z` in the buffer.

## User model

`UserModel` is a `HashMap<String, u64>` persisted as `text<TAB>count`. It is
capped at 20,000 entries on save, written to a temporary file, and renamed
atomically. All engine objects in one process share it through
`Arc<Mutex<UserModel>>`.

## IBus adapter

`cime-ibus` implements two D-Bus interfaces on the IBus daemon's private bus:

- `org.freedesktop.IBus.Factory` at `/org/freedesktop/IBus/Factory`.
  `CreateEngine(name)` registers a new `CimeEngine` object at
  `/org/freedesktop/IBus/Engine/{id}` and returns its path.
- `org.freedesktop.IBus.Engine`. Key events arrive through
  `ProcessKeyEvent(keyval, keycode, state)`. The engine emits `CommitText`,
  `UpdatePreeditText`, and `UpdateLookupTable`.

The process finds the bus address from `IBUS_ADDRESS`, `IBUS_ADDRESS_FILE`, or
the per-display file under `~/.config/ibus/bus/`. It requests the well-known
name `io.github.vesper.CIME`, which must match the top-level `<name>` in the
component XML.

IBus serializes objects as nested variants. CIME builds them directly:

- `IBusText` = `(s a{sv} s v)`
- `IBusLookupTable` = `(s a{sv} u u b b i av av)`

Only the current page is sent to the panel, so number keys and paging are
owned by the engine and never disagree with the visible page.

### Key handling

| Key | Behavior |
| --- | --- |
| `a`–`z` | append to buffer, recompute |
| `Backspace` | delete one letter |
| `Space` / `Enter` | commit selection, else raw buffer |
| `1`–`9` | commit candidate on current page |
| `←` `→` `↑` `↓` | move selection |
| `PageUp` / `PageDown` | move by one page |
| `Esc` | clear |
| `, . ? ! ; : ( ) [ ] < > \ ~` | commit Chinese punctuation |

Ctrl/Alt/Super combinations are passed through to the application so shortcuts
keep working.

## Install layout

User-local install (`scripts/install.sh`):

```text
~/.local/bin/cime-ibus
~/.local/share/cime/dict.tsv
~/.local/share/cime/user.tsv
~/.local/share/ibus/component/cime.xml
```

IBus does not scan the user component directory by default. The installer
prepends it to `IBUS_COMPONENT_PATH`, refreshes the registry cache, and
persists the variable through a systemd user drop-in (or
`~/.config/environment.d/90-cime.conf` as a fallback).

## Tests

- `cargo test --workspace`: core ranking, normalization, persistence; Windows
  and Linux.
- `tools/engine-smoke-test.sh`: starts a private D-Bus session, runs the
  engine, creates an engine through the factory, types `nihao`, and asserts
  that `CommitText` contains 你好.
- `tools/ibus-smoke-test.sh`: starts a private IBus daemon under Xvfb and
  checks that the component is discovered and the engine activates.
