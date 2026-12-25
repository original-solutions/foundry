use foundry_proto::hex::Hex;
use foundry_proto::messages::{PIECES_SINCE, PeerMessage};
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use tokio::sync::mpsc::Sender;

use super::link::{send_message, send_text};

const PIECE_BYTES: usize = 2 << 10;

const WHOLE_UP_TO: usize = PIECE_BYTES * 2;

const MOST: usize = 64 << 20;

const DEFLATE_LEVEL: u8 = 6;

const PIECE_STARTS: &str = r#"{"type":"piece""#;

pub(super) async fn send(send: &Sender<String>, speak: u16, text: String) -> bool {
    if speak < PIECES_SINCE || text.len() <= WHOLE_UP_TO {
        return send_text(send, text).await;
    }
    let deflating =
        tokio::task::spawn_blocking(move || compress_to_vec(text.as_bytes(), DEFLATE_LEVEL));
    let deflated = match deflating.await {
        Ok(deflated) => deflated,
        Err(error) => {
            tracing::warn!("sync: a message could not be deflated, so its link closes: {error}");
            return false;
        }
    };
    let count = deflated.len().div_ceil(PIECE_BYTES);
    for (n, piece) in deflated.chunks(PIECE_BYTES).enumerate() {
        let message = PeerMessage::Piece {
            protocol: speak,
            bytes: Hex::of(piece),
            last: n + 1 == count,
        };
        if !send_message(send, &message).await {
            return false;
        }
    }
    true
}

#[derive(Default)]
pub(super) struct Assembling {
    deflated: Vec<u8>,
}

impl Assembling {
    pub(super) fn take(&mut self, text: String) -> Result<Option<String>, String> {
        if !text.starts_with(PIECE_STARTS) {
            return Ok(Some(text));
        }
        let (bytes, last) = match serde_json::from_str(&text) {
            Ok(PeerMessage::Piece { bytes, last, .. }) => (bytes, last),
            Ok(_) => return Ok(Some(text)),
            Err(error) => return Err(error.to_string()),
        };
        let bytes = bytes.bytes();
        if self.deflated.len() + bytes.len() > MOST {
            return Err(format!("its pieces come to more than {MOST} bytes"));
        }
        self.deflated.extend_from_slice(&bytes);
        if !last {
            return Ok(None);
        }
        let deflated = std::mem::take(&mut self.deflated);
        let whole =
            decompress_to_vec_with_limit(&deflated, MOST).map_err(|error| error.to_string())?;
        String::from_utf8(whole)
            .map(Some)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn sent(speak: u16, text: &str) -> Vec<String> {
        let (to, mut from) = tokio::sync::mpsc::channel(1024);
        assert!(send(&to, speak, text.to_owned()).await);
        drop(to);
        let mut messages = Vec::new();
        while let Some(message) = from.recv().await {
            messages.push(message);
        }
        messages
    }

    fn varied(bytes: usize) -> String {
        let mut state = 7_u32;
        (0..bytes)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                char::from(b'a' + u8::try_from((state >> 16) % 26).unwrap())
            })
            .collect()
    }

    #[tokio::test]
    async fn a_large_message_goes_in_small_pieces_and_comes_back_whole() {
        let text = varied(100_000);

        let messages = sent(PIECES_SINCE, &text).await;

        assert!(messages.len() > 1);
        assert!(messages.iter().all(|m| m.len() <= WHOLE_UP_TO + 100));
        let mut assembling = Assembling::default();
        let heartbeat = r#"{"type":"records","protocol":62,"records":[]}"#;
        let (last, first) = messages.split_last().unwrap();
        for piece in first {
            assert_eq!(assembling.take(piece.clone()), Ok(None));
            assert_eq!(
                assembling.take(heartbeat.to_owned()),
                Ok(Some(heartbeat.to_owned()))
            );
        }
        assert_eq!(assembling.take(last.clone()), Ok(Some(text)));
    }

    #[tokio::test]
    async fn a_small_message_and_one_to_an_older_peer_go_as_they_are() {
        let (small, large) = (varied(WHOLE_UP_TO), varied(100_000));

        assert_eq!(sent(PIECES_SINCE, &small).await, [small]);
        assert_eq!(sent(PIECES_SINCE - 1, &large).await, [large]);
    }

    #[test]
    fn pieces_that_do_not_inflate_are_an_error() {
        let piece = serde_json::to_string(&PeerMessage::Piece {
            protocol: PIECES_SINCE,
            bytes: Hex::of(b"not deflated"),
            last: true,
        })
        .unwrap();

        assert!(piece.starts_with(PIECE_STARTS));
        assert!(Assembling::default().take(piece).is_err());
    }
}
