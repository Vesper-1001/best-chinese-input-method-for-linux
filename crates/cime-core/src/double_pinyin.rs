//! Table-driven double Pinyin decoding.
//!
//! Four schemes are supported: 自然码, 小鹤, 微软 and ABC. The tables are
//! independently authored from public scheme descriptions (initial/final
//! keys); no GPL Rime schema text is copied.
//!
//! Double Pinyin input is decoded into full Pinyin first. The decoded syllable
//! boundaries are mandatory boundaries for dictionary entries, so `xiaj`
//! (xi + an) can select 西安 but not the single-syllable 先.

use std::collections::{HashMap, HashSet};

use crate::dict::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoublePinyinScheme {
    Ziranma,
    Flypy,
    Mspy,
    Abc,
}

impl DoublePinyinScheme {
    pub fn from_name(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "ziranma" | "zrm" | "natural" => Some(Self::Ziranma),
            "flypy" | "xiaohe" | "xh" => Some(Self::Flypy),
            "mspy" | "microsoft" | "ms" => Some(Self::Mspy),
            "abc" => Some(Self::Abc),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ziranma => "ziranma",
            Self::Flypy => "flypy",
            Self::Mspy => "mspy",
            Self::Abc => "abc",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Ziranma => 0,
            Self::Flypy => 1,
            Self::Mspy => 2,
            Self::Abc => 3,
        }
    }
}

#[derive(Debug)]
pub struct DoublePinyinTable {
    codes: HashMap<u16, Vec<String>>,
}

impl DoublePinyinTable {
    pub fn build(entries: &[Entry], scheme: DoublePinyinScheme) -> Self {
        let mut weights: HashMap<String, u64> = HashMap::new();

        for entry in entries {
            let Some(boundaries) = &entry.boundaries else {
                continue;
            };
            let mut start = 0usize;
            for end in boundaries
                .iter()
                .map(|&boundary| boundary as usize)
                .chain(std::iter::once(entry.pinyin.len()))
            {
                if end <= start || end > entry.pinyin.len() {
                    continue;
                }
                let syllable = &entry.pinyin[start..end];
                let weight = entry.freq.max(1.0) as u64;
                weights
                    .entry(syllable.to_owned())
                    .and_modify(|current| *current = (*current).max(weight))
                    .or_insert(weight);
                start = end;
            }
        }

        let mut grouped: HashMap<u16, Vec<(String, u64)>> = HashMap::new();
        for (syllable, weight) in weights {
            let Some(code) = encode_syllable(scheme, &syllable) else {
                continue;
            };
            grouped
                .entry(u16::from_be_bytes(code))
                .or_default()
                .push((syllable, weight));
        }

        let mut codes = HashMap::with_capacity(grouped.len());
        for (key, mut values) in grouped {
            values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let mut seen = HashSet::new();
            let values = values
                .into_iter()
                .filter(|(syllable, _)| seen.insert(syllable.clone()))
                .map(|(syllable, _)| syllable)
                .collect();
            codes.insert(key, values);
        }

        Self { codes }
    }

    pub fn decode(&self, first: u8, second: u8) -> Option<&str> {
        self.codes
            .get(&u16::from_be_bytes([first, second]))
            .and_then(|values| values.first())
            .map(String::as_str)
    }
}

/// Decoded full Pinyin plus the mapping back to raw code bytes.
#[derive(Debug)]
pub struct DecodedInput {
    pub bytes: Vec<u8>,
    /// Decoded byte offset → raw code offset, only at syllable ends.
    pub raw_end: Vec<usize>,
    /// Decoded syllable ends (all mandatory entry boundaries).
    pub boundaries: Vec<usize>,
    /// Only syllable ends are legal DP start/end positions.
    pub aligned: Vec<bool>,
}

impl DecodedInput {
    pub fn new(raw: &[u8], table: &DoublePinyinTable) -> Self {
        let mut bytes = Vec::with_capacity(raw.len() * 2);
        let mut raw_end = vec![0];
        let mut boundaries = Vec::new();

        let mut index = 0;
        while index + 1 < raw.len() {
            let Some(syllable) = table.decode(raw[index], raw[index + 1]) else {
                break;
            };
            for &byte in syllable.as_bytes() {
                bytes.push(byte);
                raw_end.push(0);
            }
            let end = bytes.len();
            raw_end[end] = index + 2;
            boundaries.push(end);
            index += 2;
        }

        let mut aligned = vec![false; bytes.len() + 1];
        aligned[0] = true;
        for &boundary in &boundaries {
            aligned[boundary] = true;
        }

        Self {
            bytes,
            raw_end,
            boundaries,
            aligned,
        }
    }
}

/// Encode one full Pinyin syllable into the scheme's two-key code.
pub fn encode_syllable(scheme: DoublePinyinScheme, syllable: &str) -> Option<[u8; 2]> {
    let (initial, rest) = split_initial(syllable);
    if initial.is_empty() {
        return zero_code(scheme, rest);
    }

    let logical_final = match (initial, rest) {
        ("j" | "q" | "x" | "y", "u") => "v",
        ("j" | "q" | "x" | "y", "ue") => "ve",
        ("j" | "q" | "x" | "y", "uan") => "van",
        ("j" | "q" | "x" | "y", "un") => "vn",
        ("l" | "n", "ue") => "ve",
        _ => rest,
    };

    let final_key = final_key(scheme, logical_final)?;
    Some([initial_key(scheme, initial), final_key])
}

fn split_initial(syllable: &str) -> (&str, &str) {
    for initial in ["zh", "ch", "sh"] {
        if let Some(rest) = syllable.strip_prefix(initial) {
            return (initial, rest);
        }
    }

    if let Some(first) = syllable.chars().next()
        && "bpmfdtnlgkhjqxrzcsyw".contains(first)
    {
        let length = first.len_utf8();
        return (&syllable[..length], &syllable[length..]);
    }

    ("", syllable)
}

fn initial_key(scheme: DoublePinyinScheme, initial: &str) -> u8 {
    match initial {
        "zh" => {
            if scheme == DoublePinyinScheme::Abc {
                b'a'
            } else {
                b'v'
            }
        }
        "ch" => {
            if scheme == DoublePinyinScheme::Abc {
                b'e'
            } else {
                b'i'
            }
        }
        "sh" => {
            if scheme == DoublePinyinScheme::Abc {
                b'v'
            } else {
                b'u'
            }
        }
        other => other.as_bytes()[0],
    }
}

fn final_key(scheme: DoublePinyinScheme, final_: &str) -> Option<u8> {
    Some(match scheme {
        DoublePinyinScheme::Ziranma => match final_ {
            "a" => b'a',
            "o" => b'o',
            "e" => b'e',
            "i" => b'i',
            "u" => b'u',
            "v" => b'v',
            "ai" => b'l',
            "ei" => b'z',
            "ao" => b'k',
            "ou" => b'b',
            "an" => b'j',
            "en" => b'f',
            "ang" => b'h',
            "eng" => b'g',
            "er" => b'r',
            "ia" => b'w',
            "ie" => b'x',
            "iao" => b'c',
            "iu" => b'q',
            "ian" => b'm',
            "in" => b'n',
            "iang" => b'd',
            "ing" => b'y',
            "iong" => b's',
            "ua" => b'w',
            "uo" => b'o',
            "uai" => b'y',
            "ui" => b'v',
            "uan" => b'r',
            "un" => b'p',
            "uang" => b'd',
            "ong" => b's',
            "ve" => b't',
            "van" => b'r',
            "vn" => b'p',
            _ => return None,
        },
        DoublePinyinScheme::Flypy => match final_ {
            "a" => b'a',
            "o" => b'o',
            "e" => b'e',
            "i" => b'i',
            "u" => b'u',
            "v" => b'v',
            "ai" => b'd',
            "ei" => b'w',
            "ao" => b'c',
            "ou" => b'z',
            "an" => b'j',
            "en" => b'f',
            "ang" => b'h',
            "eng" => b'g',
            "er" => b'r',
            "ia" => b'x',
            "ie" => b'p',
            "iao" => b'n',
            "iu" => b'q',
            "ian" => b'm',
            "in" => b'b',
            "iang" => b'l',
            "ing" => b'k',
            "iong" => b's',
            "ua" => b'x',
            "uo" => b'o',
            "uai" => b'k',
            "ui" => b'v',
            "uan" => b'r',
            "un" => b'y',
            "uang" => b'l',
            "ong" => b's',
            "ve" => b't',
            "van" => b'r',
            "vn" => b'y',
            _ => return None,
        },
        DoublePinyinScheme::Mspy => match final_ {
            "a" => b'a',
            "o" => b'o',
            "e" => b'e',
            "i" => b'i',
            "u" => b'u',
            "v" => b'y',
            "ai" => b'l',
            "ei" => b'z',
            "ao" => b'k',
            "ou" => b'b',
            "an" => b'j',
            "en" => b'f',
            "ang" => b'h',
            "eng" => b'g',
            "er" => b'r',
            "ia" => b'w',
            "ie" => b'x',
            "iao" => b'c',
            "iu" => b'q',
            "ian" => b'm',
            "in" => b'n',
            "iang" => b'd',
            "ing" => b';',
            "iong" => b's',
            "ua" => b'w',
            "uo" => b'o',
            "uai" => b'y',
            "ui" => b'v',
            "uan" => b'r',
            "un" => b'p',
            "uang" => b'd',
            "ong" => b's',
            "ve" => b't',
            "van" => b'r',
            "vn" => b'p',
            _ => return None,
        },
        DoublePinyinScheme::Abc => match final_ {
            "a" => b'a',
            "o" => b'o',
            "e" => b'e',
            "i" => b'i',
            "u" => b'u',
            "v" => b'v',
            "ai" => b'l',
            "ei" => b'q',
            "ao" => b'k',
            "ou" => b'b',
            "an" => b'j',
            "en" => b'f',
            "ang" => b'h',
            "eng" => b'g',
            "er" => b'r',
            "ia" => b'd',
            "ie" => b'x',
            "iao" => b'z',
            "iu" => b'r',
            "ian" => b'w',
            "in" => b'c',
            "iang" => b't',
            "ing" => b'y',
            "iong" => b's',
            "ua" => b'd',
            "uo" => b'o',
            "uai" => b'c',
            "ui" => b'm',
            "uan" => b'p',
            "un" => b'n',
            "uang" => b't',
            "ong" => b's',
            "ve" => b'm',
            "van" => b'p',
            "vn" => b'n',
            _ => return None,
        },
    })
}

fn zero_code(scheme: DoublePinyinScheme, final_: &str) -> Option<[u8; 2]> {
    Some(match scheme {
        DoublePinyinScheme::Ziranma => match final_ {
            "a" => *b"aa",
            "ai" => *b"al",
            "an" => *b"aj",
            "ang" => *b"ah",
            "ao" => *b"ak",
            "e" => *b"ee",
            "ei" => *b"ez",
            "en" => *b"ef",
            "eng" => *b"eg",
            "er" => *b"er",
            "o" => *b"oo",
            "ou" => *b"ob",
            _ => return None,
        },
        DoublePinyinScheme::Flypy => match final_ {
            "a" => *b"aa",
            "ai" => *b"ad",
            "an" => *b"aj",
            "ang" => *b"ah",
            "ao" => *b"ac",
            "e" => *b"ee",
            "ei" => *b"ew",
            "en" => *b"ef",
            "eng" => *b"eg",
            "er" => *b"er",
            "o" => *b"oo",
            "ou" => *b"oz",
            _ => return None,
        },
        DoublePinyinScheme::Mspy => match final_ {
            "a" => *b"oa",
            "ai" => *b"ol",
            "an" => *b"oj",
            "ang" => *b"oh",
            "ao" => *b"ok",
            "e" => *b"oe",
            "ei" => *b"oz",
            "en" => *b"of",
            "eng" => *b"og",
            "er" => *b"or",
            "o" => *b"oo",
            "ou" => *b"ob",
            _ => return None,
        },
        DoublePinyinScheme::Abc => match final_ {
            "a" => *b"oa",
            "ai" => *b"ol",
            "an" => *b"oj",
            "ang" => *b"oh",
            "ao" => *b"ok",
            "e" => *b"oe",
            "ei" => *b"oq",
            "en" => *b"of",
            "eng" => *b"og",
            "er" => *b"or",
            "o" => *b"oo",
            "ou" => *b"ob",
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::Dictionary;
    use std::io::Cursor;

    fn dictionary() -> Dictionary {
        let data = "\
你\tni\t100000\tni
好\thao\t80000\thao
你好\tnihao\t50000\tni hao
中\tzhong\t70000\tzhong
国\tguo\t60000\tguo
中国\tzhongguo\t45000\tzhong guo
西\txi\t25000\txi
安\tan\t20000\tan
西安\txian\t18000\txi an
先\txian\t30000\txian
北\tbei\t30000\tbei
京\tjing\t30000\tjing
北京\tbeijing\t20000\tbei jing
天\ttian\t30000\ttian
门\tmen\t30000\tmen
天安门\ttiananmen\t10000\ttian an men
居\tju\t1000\tju
决\tjue\t1000\tjue
卷\tjuan\t1000\tjuan
军\tjun\t1000\tjun
鱼\tyu\t1000\tyu
月\tyue\t1000\tyue
远\tyuan\t1000\tyuan
云\tyun\t1000\tyun
绿\tlv\t1000\tlv
略\tlve\t1000\tlve
";
        Dictionary::from_reader(Cursor::new(data)).unwrap()
    }

    fn table(scheme: DoublePinyinScheme) -> DoublePinyinTable {
        DoublePinyinTable::build(dictionary().entries(), scheme)
    }

    #[test]
    fn encodes_scheme_examples() {
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Flypy, "ni"),
            Some(*b"ni")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Flypy, "hao"),
            Some(*b"hc")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Flypy, "zhong"),
            Some(*b"vs")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Flypy, "guo"),
            Some(*b"go")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Flypy, "xian"),
            Some(*b"xm")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Ziranma, "jing"),
            Some(*b"jy")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Mspy, "jing"),
            Some(*b"j;")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Abc, "zhong"),
            Some(*b"as")
        );
        assert_eq!(
            encode_syllable(DoublePinyinScheme::Abc, "jing"),
            Some(*b"jy")
        );
    }

    #[test]
    fn handles_u_umlaut_spellings() {
        let get = |scheme, syllable| encode_syllable(scheme, syllable);
        assert_eq!(get(DoublePinyinScheme::Flypy, "ju"), Some(*b"jv"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "jue"), Some(*b"jt"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "juan"), Some(*b"jr"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "jun"), Some(*b"jy"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "yu"), Some(*b"yv"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "yue"), Some(*b"yt"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "yuan"), Some(*b"yr"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "yun"), Some(*b"yy"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "lv"), Some(*b"lv"));
        assert_eq!(get(DoublePinyinScheme::Flypy, "lve"), Some(*b"lt"));
    }

    #[test]
    fn decodes_known_words() {
        let flypy = table(DoublePinyinScheme::Flypy);
        assert_eq!(flypy.decode(b'n', b'i'), Some("ni"));
        assert_eq!(flypy.decode(b'h', b'c'), Some("hao"));
        assert_eq!(flypy.decode(b'v', b's'), Some("zhong"));
        assert_eq!(flypy.decode(b'x', b'm'), Some("xian"));
        assert_eq!(flypy.decode(b'a', b'j'), Some("an"));

        let zrm = table(DoublePinyinScheme::Ziranma);
        assert_eq!(zrm.decode(b'b', b'z'), Some("bei"));
        assert_eq!(zrm.decode(b'j', b'y'), Some("jing"));

        let ms = table(DoublePinyinScheme::Mspy);
        assert_eq!(ms.decode(b'j', b';'), Some("jing"));
        assert_eq!(ms.decode(b'o', b'j'), Some("an"));

        let abc = table(DoublePinyinScheme::Abc);
        assert_eq!(abc.decode(b'a', b's'), Some("zhong"));
        assert_eq!(abc.decode(b'b', b'q'), Some("bei"));
    }

    #[test]
    fn decoded_input_maps_raw_offsets_and_boundaries() {
        let flypy = table(DoublePinyinScheme::Flypy);
        let decoded = DecodedInput::new(b"nihc", &flypy);
        assert_eq!(decoded.bytes, b"nihao");
        assert_eq!(decoded.boundaries, vec![2, 5]);
        assert!(decoded.aligned[0] && decoded.aligned[2] && decoded.aligned[5]);
        assert!(!decoded.aligned[1]);
        assert_eq!(decoded.raw_end[2], 2);
        assert_eq!(decoded.raw_end[5], 4);

        let xiaj = DecodedInput::new(b"xiaj", &flypy);
        assert_eq!(xiaj.bytes, b"xian");
        assert_eq!(xiaj.boundaries, vec![2, 4]);
        assert_eq!(xiaj.raw_end[2], 2);
        assert_eq!(xiaj.raw_end[4], 4);
    }

    #[test]
    fn incomplete_code_keeps_a_prefix() {
        let flypy = table(DoublePinyinScheme::Flypy);
        let decoded = DecodedInput::new(b"nih", &flypy);
        assert_eq!(decoded.bytes, b"ni");
        assert_eq!(decoded.raw_end[2], 2);
    }
}
