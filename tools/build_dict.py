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
import hashlib
import io
import os
import sys
import unicodedata
import urllib.request
from pathlib import Path

PHRASE_COMMIT = "99b9fa87503f6598c94dd7c083c170b71675410b"
CHAR_COMMIT = "056e333e26926c3f532519264ec32a6c71aafed2"
FREQ_COMMIT = "67fa2e36e72f69d9134b8a1037b83fbb070b9775"

PHRASE_URL = (
    f"https://raw.githubusercontent.com/mozillazg/phrase-pinyin-data/"
    f"{PHRASE_COMMIT}/large_pinyin.txt"
)
CHAR_URL = (
    f"https://raw.githubusercontent.com/mozillazg/pinyin-data/"
    f"{CHAR_COMMIT}/pinyin.txt"
)
FREQ_URL = (
    f"https://raw.githubusercontent.com/fxsjy/jieba/"
    f"{FREQ_COMMIT}/jieba/dict.txt"
)

EXPECTED_SHA256 = {
    PHRASE_URL: "6d88cd05ad11fcd4f855eea2a5a9c639a3c2edc3ea754d2ab402ba128dbe3d2b",
    CHAR_URL: "57f110a03bf8f67a445fc3be2f61dad87bef172f2e9a73ebc3519a2e938d6d0f",
    FREQ_URL: "7197c3211ddd98962b036cdf40324d1ea2bfaa12bd028e68faa70111a88e12a8",
}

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


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, path: Path, force: bool = False) -> Path:
    expected = EXPECTED_SHA256.get(url)
    if not force and path.exists() and (expected is None or sha256(path) == expected):
        return path

    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".download")
    print(f"downloading {url}")
    try:
        with urllib.request.urlopen(url, timeout=120) as response:
            tmp.write_bytes(response.read())
        actual = sha256(tmp)
        if expected is not None and actual != expected:
            raise SystemExit(
                f"error: checksum mismatch for {url}: {actual} != {expected}"
            )
        os.replace(tmp, path)
    finally:
        if tmp.exists():
            tmp.unlink()
    return path


def load_phrases(path: Path) -> dict[str, tuple[str, tuple[str, ...]]]:
    phrases: dict[str, tuple[str, tuple[str, ...]]] = {}
    for line in read_text(path).splitlines():
        line = line.strip()
        if not line or line.startswith("#") or ": " not in line:
            continue
        word, pinyin = line.split(": ", 1)
        word = word.strip()
        if not is_cjk_word(word):
            continue
        syllables = tuple(
            part for part in (toneless(item) for item in pinyin.split()) if part
        )
        if not syllables:
            continue
        py = "".join(syllables)
        if py.isascii() and py.isalpha() and word not in phrases:
            phrases[word] = (py, syllables)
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
        try:
            ch = chr(code)
        except (ValueError, OverflowError):
            continue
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


def load_boost(path: Path) -> list[tuple[str, str, tuple[str, ...], int]]:
    rows: list[tuple[str, str, tuple[str, ...], int]] = []
    for line in read_text(path).splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < 3:
            print(f"warning: bad boost row: {line}", file=sys.stderr)
            continue
        word = parts[0].strip()
        syllables = tuple(
            part for part in (toneless(item) for item in parts[1].split()) if part
        )
        pinyin = "".join(syllables)
        try:
            freq = int(parts[2])
        except ValueError:
            continue
        if is_cjk_word(word) and pinyin and syllables and freq > 0:
            rows.append((word, pinyin, syllables, freq))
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


def compose_from_chars(
    word: str, readings: dict[str, list[str]]
) -> tuple[str, tuple[str, ...]] | None:
    parts: list[str] = []
    for ch in word:
        values = readings.get(ch)
        if not values:
            return None
        parts.append(values[0])
    return "".join(parts), tuple(parts)


def write_rows(path: Path, rows: list[tuple[str, str, int, tuple[str, ...]]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    with io.open(tmp, "w", encoding="utf-8", newline="\n") as handle:
        handle.write("# CIME dictionary; generated by tools/build_dict.py\n")
        for word, pinyin, freq, syllables in rows:
            handle.write(f"{word}\t{pinyin}\t{freq}\t{' '.join(syllables)}\n")
    os.replace(tmp, path)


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
    if not boost_path.exists():
        print(f"error: required boost file missing: {boost_path}", file=sys.stderr)
        raise SystemExit(1)
    boosts = load_boost(boost_path)

    print(
        f"loaded {len(phrases):,} phrases, {len(readings):,} characters, "
        f"{len(frequencies):,} frequency rows, {len(boosts):,} boost rows"
    )

    entries: dict[tuple[str, str], tuple[int, tuple[str, ...]]] = {}

    def add(word: str, pinyin: str, syllables: tuple[str, ...], freq: int) -> None:
        if "".join(syllables) != pinyin:
            print(
                f"warning: syllable mismatch for {word}: {syllables} != {pinyin}",
                file=sys.stderr,
            )
            syllables = ()
        key = (word, pinyin)
        current = entries.get(key)
        if current is None or current[0] < freq:
            entries[key] = (freq, syllables)
        elif not current[1] and syllables:
            entries[key] = (current[0], syllables)

    # Frequent corpus words with a known or composable Pinyin.
    seen_words: set[str] = set()
    for word, freq in frequencies[:top]:
        found = phrases.get(word)
        if found is None:
            found = compose_from_chars(word, readings)
        if found is None:
            continue
        pinyin, syllables = found
        add(word, pinyin, syllables, freq)
        seen_words.add(word)

    # Long-tail phrases that never made it into the frequency list still help
    # coverage; they rank below corpus words because of their low count.
    for word, (pinyin, syllables) in phrases.items():
        if word not in seen_words:
            add(word, pinyin, syllables, 1)

    # Curated sentence-level patterns. These are intentionally synthetic:
    # a unigram corpus cannot rank "你好吗" above "你 + 号码" without them.
    for word, pinyin, syllables, freq in boosts:
        add(word, pinyin, syllables, freq)

    # `lue`/`nue` are common ASCII spellings of lüe/nüe. Keep the exact form
    # and add a lower-frequency alias so both inputs work.
    aliases: list[tuple[str, str, tuple[str, ...], int]] = []
    for (word, pinyin), (freq, syllables) in entries.items():
        alias_syllables = tuple(
            "lue" if syllable == "lve" else "nue" if syllable == "nve" else syllable
            for syllable in syllables
        )
        alias = "".join(alias_syllables)
        if alias != pinyin:
            aliases.append((word, alias, alias_syllables, max(1, freq // 2)))
    for word, pinyin, syllables, freq in aliases:
        add(word, pinyin, syllables, freq)

    # Every character reading, so rare characters are reachable too.
    char_freq: dict[str, int] = {}
    for word, freq in frequencies:
        if len(word) == 1:
            char_freq[word] = max(char_freq.get(word, 0), freq)
    for ch, values in readings.items():
        base_freq = char_freq.get(ch, 1)
        for index, pinyin in enumerate(values):
            # For characters with no corpus presence, secondary readings add
            # noise without useful frequency information.
            if index > 0 and base_freq <= 1:
                continue
            # Only the primary reading may inherit the full character
            # frequency. Secondary readings are real but rare; without this
            # downweight, e.g. 见 (jiàn, xiàn) would win every "xian" query.
            freq = base_freq if index == 0 else max(1, base_freq // 200)
            add(ch, pinyin, (pinyin,), freq)

    rows = sorted(
        (
            (word, pinyin, freq, syllables)
            for (word, pinyin), (freq, syllables) in entries.items()
        ),
        key=lambda row: (-row[2], -len(row[0]), row[0], row[1]),
    )

    write_rows(out_path, rows)
    seed_rows = rows[:seed_size]
    write_rows(seed_path, seed_rows)

    print(
        f"wrote {len(rows):,} entries -> {out_path} "
        f"({out_path.stat().st_size / 1e6:.1f} MB)"
    )
    print(
        f"wrote {len(seed_rows):,} entries -> {seed_path} "
        f"({seed_path.stat().st_size / 1e6:.1f} MB)"
    )

    # These are correctness requirements, not warnings: an install without
    # them is broken.
    sample = {(word, pinyin) for word, pinyin, _, _ in rows}
    missing = [
        (word, expected)
        for word, expected in [
            ("你好", "nihao"),
            ("中国", "zhongguo"),
            ("西安", "xian"),
            ("你好吗", "nihaoma"),
        ]
        if (word, expected) not in sample
    ]
    if missing:
        print(f"error: required entries missing: {missing}", file=sys.stderr)
        raise SystemExit(1)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--phrase-file", type=Path)
    parser.add_argument("--char-file", type=Path)
    parser.add_argument("--freq-file", type=Path)
    parser.add_argument("--boost-file", type=Path, default=Path("data/boost.tsv"))
    parser.add_argument("--out", type=Path, default=Path("data/dict.tsv"))
    parser.add_argument("--seed-out", type=Path, default=Path("data/seed.tsv"))
    parser.add_argument("--top", type=int, default=120_000)
    parser.add_argument("--seed-size", type=int, default=20_000)
    parser.add_argument("--refresh", action="store_true", help="re-download sources")
    args = parser.parse_args()
    if args.top <= 0 or args.seed_size <= 0:
        parser.error("--top and --seed-size must be positive")

    cache = Path("data/_sources")
    phrase_path = args.phrase_file or download(
        PHRASE_URL, cache / "large_pinyin.txt", args.refresh
    )
    char_path = args.char_file or download(CHAR_URL, cache / "pinyin.txt", args.refresh)
    freq_path = args.freq_file or download(
        FREQ_URL, cache / "jieba_dict.txt", args.refresh
    )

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
