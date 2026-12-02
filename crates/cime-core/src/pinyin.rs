//! Pinyin buffer normalization.
//!
//! The engine works on a deliberately small alphabet: ASCII `a`..`z`, where
//! `v` represents `ü`. Tones are not part of the input buffer; the dictionary
//! stores toneless Pinyin.

/// Normalize a raw Pinyin buffer into the dictionary alphabet.
///
/// * lowercases ASCII letters
/// * maps `ü` and `u:` to `v`
/// * drops apostrophes, spaces, tones and every other character
///
/// The result only contains `a`..`z`.
pub fn normalize_input(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            'u' | 'U' if matches!(chars.peek(), Some(':')) => {
                chars.next();
                out.push('v');
            }
            'ü' | 'Ü' => out.push('v'),
            c if c.is_ascii_alphabetic() => out.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercases_and_keeps_letters() {
        assert_eq!(normalize_input("NiHao"), "nihao");
    }

    #[test]
    fn maps_umlaut_and_u_colon_to_v() {
        assert_eq!(normalize_input("lü"), "lv");
        assert_eq!(normalize_input("lu:"), "lv");
        assert_eq!(normalize_input("NÜE"), "nve");
    }

    #[test]
    fn drops_apostrophes_spaces_and_punctuation() {
        assert_eq!(normalize_input("xi'an"), "xian");
        assert_eq!(normalize_input("ni hao!"), "nihao");
        assert_eq!(normalize_input("zhōng"), "zhng");
    }

    #[test]
    fn handles_empty_and_non_ascii() {
        assert_eq!(normalize_input(""), "");
        assert_eq!(normalize_input("你好"), "");
    }
}
