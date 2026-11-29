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
}
