//! Pinyin buffer normalization.
//!
//! The engine works on a deliberately small alphabet: ASCII `a`..`z`, where
//! `v` represents `ü`. Tones are not part of the input buffer; the dictionary
//! stores toneless Pinyin.

/// Normalize a raw Pinyin buffer into the dictionary alphabet.
///
/// * lowercases ASCII letters
/// * maps `ü`, `u:`, `u` + combining diaeresis, and tone-marked `ü` to `v`
/// * strips tone marks from `a/e/i/o/u` and maps `ê`, `ń`, `ň`, `ǹ`, `ḿ`
/// * drops apostrophes, spaces, BOMs and every other character
///
/// The result only contains `a`..`z`.
pub fn normalize_input(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        if c == 'u' || c == 'U' {
            if matches!(chars.peek(), Some(':') | Some('\u{308}')) {
                chars.next();
                out.push('v');
            } else {
                out.push('u');
            }
            continue;
        }

        if let Some(base) = tone_base(c) {
            out.push(base);
            continue;
        }

        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }

        if c.is_ascii_alphabetic() {
            out.push(c.to_ascii_lowercase());
        }
    }

    out
}

/// Map a precomposed tone-marked letter to its toneless base.
fn tone_base(c: char) -> Option<char> {
    Some(match c.to_lowercase().next().unwrap_or(c) {
        'ā' | 'á' | 'ǎ' | 'à' => 'a',
        'ē' | 'é' | 'ě' | 'è' => 'e',
        'ī' | 'í' | 'ǐ' | 'ì' => 'i',
        'ō' | 'ó' | 'ǒ' | 'ò' => 'o',
        'ū' | 'ú' | 'ǔ' | 'ù' => 'u',
        'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ü' => 'v',
        'ê' => 'e',
        'ń' | 'ň' | 'ǹ' => 'n',
        'ḿ' => 'm',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercases_and_keeps_letters() {
        assert_eq!(normalize_input("NiHao"), "nihao");
    }

    #[test]
    fn maps_umlaut_forms_to_v() {
        assert_eq!(normalize_input("lü"), "lv");
        assert_eq!(normalize_input("lu:"), "lv");
        assert_eq!(normalize_input("NÜE"), "nve");
        assert_eq!(normalize_input("nǚ"), "nv");
        assert_eq!(normalize_input("lǜ"), "lv");
        assert_eq!(normalize_input("lu\u{308}"), "lv");
    }

    #[test]
    fn strips_tone_marks() {
        assert_eq!(normalize_input("zhōng"), "zhong");
        assert_eq!(normalize_input("nǐ hǎo"), "nihao");
        assert_eq!(normalize_input("n\u{30c}i"), "ni");
    }

    #[test]
    fn drops_apostrophes_spaces_bom_and_punctuation() {
        assert_eq!(normalize_input("xi'an"), "xian");
        assert_eq!(normalize_input("\u{feff}ni hao!"), "nihao");
    }

    #[test]
    fn handles_empty_and_non_ascii() {
        assert_eq!(normalize_input(""), "");
        assert_eq!(normalize_input("你好"), "");
    }
}
