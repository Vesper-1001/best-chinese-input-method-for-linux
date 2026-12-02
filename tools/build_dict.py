#!/usr/bin/env python3
"""Build CIME's Pinyin dictionary from MIT-licensed open data.

Sources:
  * phrase-pinyin-data  (MIT) - phrase -> Pinyin
  * pinyin-data         (MIT) - character -> Pinyin readings
  * jieba               (MIT) - word frequencies
  * data/boost.tsv      (Apache-2.0) - curated sentence-level phrases

The output is a UTF-8 TSV with three columns: text, toneless Pinyin, frequency.
"""

from __future__ import annotations

import argparse
import io
import sys
import unicodedata
import urllib.request
from pathlib import Path

PHRASE_URL = (
    "https://raw.githubusercontent.com/mozillazg/phrase-pinyin-data/master/large_pinyin.txt"
)
CHAR_URL = "https://raw.githubusercontent.com/mozillazg/pinyin-data/master/pinyin.txt"
FREQ_URL = "https://raw.githubusercontent.com/fxsjy/jieba/master/jieba/dict.txt"

CJK_RANGES = (
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF900, 0xFAFF),
    (0x20000, 0x2FA1F),
    (0x3007, 0x3007),
)

# Tone-marked vowels that NFD does not reduce to the plain letter we want.
SPECIAL = {
    "ü": "v",
    "ǖ": "v",
    "ǘ": "v",
    "ǚ": "v",
    "ǜ": "v",
    "ê": "e",
    "ń": "n",
    "ň": "n",
    "ǹ": "n",
    "ḿ": "m",
}


def is_cjk(ch: str) -> bool:
    code = ord(ch)
    return any(start <= code <= end for start, end in CJK_RANGES)


def is_cjk_word(word: str) -> bool:
    return bool(word) and all(is_cjk(ch) for ch in word)


def toneless(pinyin: str) -> str:
    """Convert tone-marked Pinyin to the engine's toneless ASCII alphabet."""
    out: list[str] = []
    for ch in pinyin.lower():
        if ch in SPECIAL:
            out.append(SPECIAL[ch])
            continue
        decomposed = unicodedata.normalize("NFD", ch)
        base = "".join(c for c in decomposed if not unicodedata.combining(c))
        for c in base:
            if "a" <= c <= "z":
                out.append(c)
            elif c == "ü":
                out.append("v")
    return "".join(out)


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8-sig")


def download(url: str, path: Path) -> Path:
    if path.exists() and path.stat().st_size > 0:
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    print(f"downloading {url}")
    with urllib.request.urlopen(url, timeout=120) as response:
        path.write_bytes(response.read())
    return path


def load_phrases(path: Path) -> dict[str, str]:
    phrases: dict[str, str] = {}
    for line in read_text(path).splitlines():
        line = line.strip()
        if not line or line.startswith("#") or ": " not in line:
            continue
        word, pinyin = line.split(": ", 1)
        word = word.strip()
        if not is_cjk_word(word):
            continue
        py = toneless(pinyin)
        if py and py.isascii() and py.isalpha() and word not in phrases:
            phrases[word] = py
    return phrases


def load_char_readings(path: Path) -> dict[str, list[str]]:
    readings: dict[str, list[str]] = {}
    for line in read_text(path).splitlines():
        line = line.strip()
        if not line.startswith("U+"):
            continue
        left, _, _comment = line.partition("#")
        code_part, _, pinyin_part = left.partition(":")
        try:
            code = int(code_part.strip()[2:], 16)
        except ValueError:
            continue
        ch = chr(code)
        if not is_cjk(ch):
            continue
        values: list[str] = []
        for item in pinyin_part.split(","):
            py = toneless(item.strip())
            if py and py.isascii() and py.isalpha() and py not in values:
                values.append(py)
        if values:
            readings[ch] = values
    return readings


def load_boost(path: Path) -> list[tuple[str, str, int]]:
    rows: list[tuple[str, str, int]] = []
    for line in read_text(path).splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < 3:
            print(f"warning: bad boost row: {line}", file=sys.stderr)
            continue
        word = parts[0].strip()
        pinyin = toneless(parts[1])
        try:
            freq = int(parts[2])
        except ValueError:
            continue
        if is_cjk_word(word) and pinyin and freq > 0:
            rows.append((word, pinyin, freq))
    return rows


def load_frequencies(path: Path) -> list[tuple[str, int]]:
    words: list[tuple[str, int]] = []
    for line in read_text(path).splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        word = parts[0]
        try:
            freq = int(parts[1])
        except ValueError:
            continue
        if freq <= 0 or not is_cjk_word(word):
            continue
        words.append((word, freq))
    words.sort(key=lambda item: item[1], reverse=True)
    return words


def compose_from_chars(word: str, readings: dict[str, list[str]]) -> str | None:
    parts: list[str] = []
    for ch in word:
        values = readings.get(ch)
        if not values:
            return None
        parts.append(values[0])
    return "".join(parts)


def build(
    phrase_path: Path,
    char_path: Path,
    freq_path: Path,
    boost_path: Path,
    out_path: Path,
    seed_path: Path,
    top: int,
    seed_size: int,
) -> None:
    phrases = load_phrases(phrase_path)
    readings = load_char_readings(char_path)
    frequencies = load_frequencies(freq_path)
    boosts = load_boost(boost_path) if boost_path.exists() else []

    print(
        f"loaded {len(phrases):,} phrases, {len(readings):,} characters, "
        f"{len(frequencies):,} frequency rows"
    )

    entries: dict[tuple[str, str], int] = {}

    def add(word: str, pinyin: str, freq: int) -> None:
        key = (word, pinyin)
        if entries.get(key, 0) < freq:
            entries[key] = freq

    # Frequent corpus words with a known or composable Pinyin.
    seen_words: set[str] = set()
    for word, freq in frequencies[:top]:
        pinyin = phrases.get(word) or compose_from_chars(word, readings)
        if not pinyin:
            continue
        add(word, pinyin, freq)
        seen_words.add(word)

    # Long-tail phrases that never made it into the frequency list still help
    # coverage; they rank below corpus words because of their low count.
    for word, pinyin in phrases.items():
        if word not in seen_words:
            add(word, pinyin, 1)

    # Curated sentence-level patterns. These are intentionally synthetic:
    # a unigram corpus cannot rank "你好吗" above "你 + 号码" without them.
    for word, pinyin, freq in boosts:
        add(word, pinyin, freq)

    # Every character reading, so rare characters are reachable too.
    char_freq = {word: freq for word, freq in frequencies if len(word) == 1}
    for ch, values in readings.items():
        base_freq = char_freq.get(ch, 1)
        for index, pinyin in enumerate(values):
            # Only the primary reading may inherit the full character
            # frequency. Secondary readings are real but rare; without this
            # downweight, e.g. 见 (jiàn, xiàn) would win every "xian" query.
            freq = base_freq if index == 0 else max(1, base_freq // 200)
            add(ch, pinyin, freq)

    rows = sorted(
        ((word, pinyin, freq) for (word, pinyin), freq in entries.items()),
        key=lambda row: (-row[2], -len(row[0]), row[0], row[1]),
    )

    out_path.parent.mkdir(parents=True, exist_ok=True)
    with io.open(out_path, "w", encoding="utf-8", newline="\n") as handle:
        for word, pinyin, freq in rows:
            handle.write(f"{word}\t{pinyin}\t{freq}\n")

    seed_rows = rows[:seed_size]
    with io.open(seed_path, "w", encoding="utf-8", newline="\n") as handle:
        for word, pinyin, freq in seed_rows:
            handle.write(f"{word}\t{pinyin}\t{freq}\n")

    print(f"wrote {len(rows):,} entries -> {out_path} ({out_path.stat().st_size / 1e6:.1f} MB)")
    print(f"wrote {len(seed_rows):,} entries -> {seed_path} ({seed_path.stat().st_size / 1e6:.1f} MB)")

    # A few sanity checks that catch silent data-pipeline regressions.
    sample = dict(((w, p), f) for w, p, f in rows)
    for word, expected in [("你好", "nihao"), ("中国", "zhongguo"), ("西安", "xian")]:
        if (word, expected) not in sample:
            print(f"warning: expected {word} ({expected}) missing", file=sys.stderr)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--phrase-file", type=Path)
    parser.add_argument("--char-file", type=Path)
    parser.add_argument("--freq-file", type=Path)
    parser.add_argument("--boost-file", type=Path, default=Path("data/boost.tsv"))
    parser.add_argument("--out", type=Path, default=Path("data/dict.tsv"))
    parser.add_argument("--seed-out", type=Path, default=Path("data/seed.tsv"))
    parser.add_argument("--top", type=int, default=120_000)
    parser.add_argument("--seed-size", type=int, default=6_000)
    args = parser.parse_args()

    cache = Path("data/_sources")
    phrase_path = args.phrase_file or download(PHRASE_URL, cache / "large_pinyin.txt")
    char_path = args.char_file or download(CHAR_URL, cache / "pinyin.txt")
    freq_path = args.freq_file or download(FREQ_URL, cache / "jieba_dict.txt")

    build(
        phrase_path=phrase_path,
        char_path=char_path,
        freq_path=freq_path,
        boost_path=args.boost_file,
        out_path=args.out,
        seed_path=args.seed_out,
        top=args.top,
        seed_size=args.seed_size,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
