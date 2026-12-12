//! One check for "a plain positive whole number": digits only, no sign, no
//! leading zero, at most `max_len` digits (V-054).

/// The number in `text`, or `None` if it is not plain.
#[must_use]
pub fn positive(text: &str, max_len: usize) -> Option<u64> {
    let plain = (1..=max_len).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_digit())
        && !text.starts_with('0');
    plain.then(|| text.parse().ok()).flatten()
}

/// `text` without its last character, and that character. Splits on a
/// character boundary, so a multi-byte ending cannot panic (R-005).
#[must_use]
pub fn split_last(text: &str) -> (&str, &str) {
    let cut = text.char_indices().next_back().map_or(0, |(i, _)| i);
    text.split_at(cut)
}

#[cfg(test)]
mod tests {
    use super::{positive, split_last};

    #[test]
    fn split_last_keeps_character_boundaries() {
        assert_eq!(split_last("10m"), ("10", "m"));
        assert_eq!(split_last("m"), ("", "m"));
        assert_eq!(split_last(""), ("", ""));
        assert_eq!(split_last("5ä"), ("5", "ä"));
        assert_eq!(split_last("😀"), ("", "😀"));
    }

    #[test]
    fn only_plain_numbers_pass() {
        assert_eq!(positive("7", 5), Some(7));
        assert_eq!(positive("99999", 5), Some(99_999));
        for bad in ["", "0", "07", "-1", "+1", "1x", "100000", " 1", "١"] {
            assert_eq!(positive(bad, 5), None, "{bad:?}");
        }
    }
}
