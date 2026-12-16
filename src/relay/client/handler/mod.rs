pub mod matched;
pub mod text;

pub use text::handle_text_frame;

/// Returns up to `max_chars` Unicode scalar values from `s` without panicking on multi-byte UTF-8 boundaries.
pub(super) fn safe_str_prefix(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::safe_str_prefix;

    #[test]
    fn test_safe_str_prefix_handles_multibyte_utf8_boundaries() {
        let s = "1234567🦀rest";
        assert_eq!(safe_str_prefix(s, 8), "1234567🦀");
        assert_eq!(safe_str_prefix("abcdef😀", 7), "abcdef😀");
        assert_eq!(safe_str_prefix("abc", 8), "abc");
        assert_eq!(safe_str_prefix("", 8), "");
    }
}

