//! JavaScript string semantics the TypeScript core relies on: `\s` (which
//! includes U+FEFF), `String.prototype.trim`, and UTF-16 column arithmetic
//! (LSP positions are UTF-16 code units).

/// JavaScript `\s` as a regex character class body (without the brackets).
pub(crate) const WS_CLASS: &str = r"\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// JavaScript `\s` as a ready-to-use regex character class.
pub(crate) fn ws_class() -> String {
    format!("[{WS_CLASS}]")
}

pub(crate) fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

pub(crate) fn trim(s: &str) -> &str {
    trim_end(trim_start(s))
}

pub(crate) fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_whitespace)
}

pub(crate) fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_whitespace)
}

/// Length in UTF-16 code units, i.e. JavaScript `String.prototype.length`.
pub(crate) fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s.slice(utf16_start)` for a start offset that lands on a char boundary.
pub(crate) fn slice_from_utf16(s: &str, utf16_start: usize) -> &str {
    let mut units = 0;
    for (byte, ch) in s.char_indices() {
        if units >= utf16_start {
            return &s[byte..];
        }
        units += ch.len_utf16();
    }
    ""
}

/// `text.split(/\r?\n/)`.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_counts_surrogate_pairs_as_two() {
        assert_eq!(utf16_len("ab"), 2);
        assert_eq!(utf16_len("😀"), 2);
        assert_eq!(slice_from_utf16("a😀b", 3), "b");
        assert_eq!(slice_from_utf16("a😀b", 1), "😀b");
    }

    #[test]
    fn trim_matches_javascript_whitespace() {
        assert_eq!(trim("\u{feff} x \u{3000}"), "x");
        assert_eq!(trim_start("\u{a0}x"), "x");
    }

    #[test]
    fn split_lines_strips_carriage_returns() {
        assert_eq!(split_lines("a\r\nb\nc"), vec!["a", "b", "c"]);
    }
}
