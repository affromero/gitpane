pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        encoded.push(char::from(DIGITS[usize::from(byte >> 4)]));
        encoded.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    encoded
}

/// Whether `value` is a 64-character lowercase SHA-256 hex digest.
pub(crate) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && is_lower_hex(value)
}

/// Whether `value` is a 40-character lowercase Git SHA-1 object ID.
pub(crate) fn is_lower_oid_hex(value: &str) -> bool {
    value.len() == 40 && is_lower_hex(value)
}

/// Whether `value` is a 40-character ASCII hex Git SHA-1 object ID (any case).
pub(crate) fn is_oid_hex(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::{hex, is_lower_oid_hex, is_oid_hex, is_sha256_hex};

    #[test]
    fn preserves_lowercase_and_leading_zero_bytes() {
        for (bytes, expected) in [
            (&[][..], ""),
            (&[0, 1, 15, 16, 127, 128, 255][..], "00010f107f80ff"),
        ] {
            assert_eq!(hex(bytes), expected);
        }
    }

    #[test]
    fn validates_sha256_and_oid_hex_lengths_and_casing() {
        assert!(is_sha256_hex(&"0123456789abcdef".repeat(4)));
        assert!(!is_sha256_hex(&"A".repeat(64)));
        assert!(!is_sha256_hex(&"0".repeat(63)));
        assert!(is_lower_oid_hex(&"a".repeat(40)));
        assert!(!is_lower_oid_hex(&"A".repeat(40)));
        assert!(is_oid_hex(&"A".repeat(40)));
        assert!(!is_oid_hex(&"g".repeat(40)));
    }
}
