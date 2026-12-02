# CIME data notices

CIME contains two kinds of material with different licenses:

1. **Source code** — Apache-2.0 (root `LICENSE`).
2. **Generated dictionary data** (`data/dict.tsv`, `data/seed.tsv`) —
   **CC BY-SA 4.0** (`data/LICENSE-CC-BY-SA-4.0`) because it includes
   CC-CEDICT-derived data. See `data/SOURCES.md` for pinned sources, hashes,
   and attributions.

The original CIME data files (`data/boost.tsv`, `data/ranking-cases.tsv`) are
licensed under Apache-2.0.

## Upstream attributions

- **phrase-pinyin-data** — Copyright (c) 2017 mozillazg — MIT repository;
  aggregates CC-CEDICT, 汉典 (zdic), and other sources.
- **pinyin-data** — Copyright (c) 2016 mozillazg — MIT repository; includes
  Unihan (Unicode License V3) and CC-CEDICT.
- **jieba** — Copyright (c) 2013 Sun Junyi — MIT.
- **CC-CEDICT** — https://cc-cedict.org/ — CC BY-SA 4.0.
- **Unicode Unihan Database** — https://www.unicode.org/ — Unicode License V3.

The MIT text for the three permissively licensed upstream projects:

```
Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

This notice is not legal advice; see `data/SOURCES.md` for the full provenance
and review the upstream notices before commercial redistribution.
