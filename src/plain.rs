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

#[cfg(test)]
mod tests {
    use super::positive;

    #[test]
    fn only_plain_numbers_pass() {
        assert_eq!(positive("7", 5), Some(7));
        assert_eq!(positive("99999", 5), Some(99_999));
        for bad in ["", "0", "07", "-1", "+1", "1x", "100000", " 1", "١"] {
            assert_eq!(positive(bad, 5), None, "{bad:?}");
        }
    }
}
