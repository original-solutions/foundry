//! Base64 as GitHub speaks it: the standard alphabet, wrapped and padded, as its contents API
//! writes a file and as a PEM key holds its bytes, and base64url without padding, as a JSON Web
//! Token's parts are written.

/// Standard base64 as GitHub's contents API writes it: wrapped with newlines, padded with `=`.
/// `None` for anything else, including data after padding and padding that does not fit the
/// length.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bits: u32 = 0;
    let mut have: u32 = 0;
    let mut padding = 0;
    for c in text.chars() {
        let value = match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '+' => 62,
            '/' => 63,
            '=' => {
                padding += 1;
                continue;
            }
            '\n' | '\r' => continue,
            _ => return None,
        };
        // Nothing may follow padding.
        if padding > 0 {
            return None;
        }
        bits = (bits << 6) | value;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push(((bits >> have) & 0xff) as u8);
            bits &= (1 << have) - 1;
        }
    }
    // What is left over is padding bits, which must be zero, and the padding must fit.
    let fits =
        (have == 0 && padding == 0) || (have == 4 && padding == 2) || (have == 2 && padding == 1);
    (fits && bits == 0).then_some(out)
}

/// `bytes` as base64url without padding (RFC 4648 section 5), as a JSON Web Token's header,
/// claims and signature are written.
pub fn encode_url(bytes: &[u8]) -> String {
    encode_in(
        bytes,
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_",
    )
}

pub fn encode(bytes: &[u8]) -> String {
    let mut out = encode_in(
        bytes,
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/",
    );
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

fn encode_in(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk.iter().enumerate().fold(0u32, |group, (i, byte)| {
            group | u32::from(*byte) << (16 - 8 * i)
        });
        // Three bytes are four characters; one or two are two or three, with no padding.
        for i in 0..=chunk.len() {
            out.push(char::from(
                alphabet[(group >> (18 - 6 * i) & 0x3f) as usize],
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_reads_wrapped_padded_base64() {
        assert_eq!(decode("Zm9v\nYmFy").as_deref(), Some(&b"foobar"[..]));
        assert_eq!(decode("Zm9vYg==\r\n").as_deref(), Some(&b"foob"[..]));
        assert_eq!(decode("Zm9vYmE=").as_deref(), Some(&b"fooba"[..]));
    }

    #[test]
    fn decode_refuses_what_is_not_base64() {
        assert_eq!(decode("Zm9v YmFy"), None);
        assert_eq!(decode("Zg==Zg"), None);
        assert_eq!(decode("YR=="), None);
        assert_eq!(decode("-_8"), None);
    }

    #[test]
    fn encode_url_is_rfc_4648_base64url_without_padding() {
        for (bytes, encoded) in [
            (&b""[..], ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg"),
            (b"fooba", "Zm9vYmE"),
            (b"foobar", "Zm9vYmFy"),
            // `+` and `/` in standard base64 are `-` and `_` here.
            (&[0xfb, 0xff][..], "-_8"),
            (&[0xff, 0xfe, 0xfd][..], "__79"),
        ] {
            assert_eq!(encode_url(bytes), encoded, "{bytes:?}");
        }
    }

    #[test]
    fn a_jwt_header_encodes_as_githubs_example() {
        assert_eq!(
            encode_url(br#"{"alg":"RS256","typ":"JWT"}"#),
            "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9"
        );
    }

    mod standard_encoding {
        use super::*;

        #[test]
        fn encode_is_padded_rfc_4648_base64() {
            for (bytes, encoded) in [
                (&b""[..], ""),
                (b"f", "Zg=="),
                (b"fo", "Zm8="),
                (b"foo", "Zm9v"),
                (b"foobar", "Zm9vYmFy"),
                (&[0xfb, 0xff][..], "+/8="),
                (&[0xff, 0xfe, 0xfd][..], "//79"),
            ] {
                assert_eq!(encode(bytes), encoded, "{bytes:?}");
                assert_eq!(decode(&encode(bytes)).as_deref(), Some(bytes));
            }
        }
    }
}
