use foundry_proto::hex::Hex;
use foundry_proto::messages::{PIECES_SINCE, PeerMessage};
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use tokio::sync::mpsc::Sender;
use tokio::task::JoinError;

use super::link::{send_message, send_text};

const PIECE_BYTES: usize = 2 << 10;

const WHOLE_UP_TO: usize = PIECE_BYTES * 2;

const MOST: usize = 64 << 20;

const DEFLATE_LEVEL: u8 = 6;

const PIECE_STARTS: &str = r#"{"type":"piece""#;

pub(super) async fn deflate(
    bytes: impl AsRef<[u8]> + Send + 'static,
) -> Result<Vec<u8>, JoinError> {
    tokio::task::spawn_blocking(move || compress_to_vec(bytes.as_ref(), DEFLATE_LEVEL)).await
}

pub(super) async fn send(send: &Sender<String>, speak: u16, text: String) -> bool {
    send_counted(send, speak, text).await.is_some()
}

pub(super) async fn send_counted(send: &Sender<String>, speak: u16, text: String) -> Option<usize> {
    if speak < PIECES_SINCE || text.len() <= WHOLE_UP_TO {
        return send_text(send, text).await.then_some(1);
    }
    let deflated = match deflate(text).await {
        Ok(deflated) => deflated,
        Err(error) => {
            tracing::warn!("sync: a message could not be deflated, so its link closes: {error}");
            return None;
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
            return None;
        }
    }
    Some(count)
}

#[derive(Default)]
pub(super) struct Assembling {
    deflated: Vec<u8>,
    skipping: bool,
}

impl Assembling {
    pub(super) fn skipping(&self) -> bool {
        self.skipping
    }

    fn skip(&mut self, why: String) -> Result<Option<String>, String> {
        self.deflated = Vec::new();
        if std::mem::replace(&mut self.skipping, true) {
            return Ok(None);
        }
        Err(why)
    }

    pub(super) fn take(&mut self, text: String) -> Result<Option<String>, String> {
        if !text.starts_with(PIECE_STARTS) {
            return Ok(Some(text));
        }
        let (bytes, last) = match serde_json::from_str(&text) {
            Ok(PeerMessage::Piece { bytes, last, .. }) => (bytes, last),
            Ok(_) => return Ok(Some(text)),
            Err(error) => return self.skip(error.to_string()),
        };
        if self.skipping {
            self.skipping = !last;
            return Ok(None);
        }
        let bytes = bytes.bytes();
        if self.deflated.len() + bytes.len() > MOST {
            let skipped = self.skip(format!("its pieces come to more than {MOST} bytes"));
            self.skipping = !last;
            return skipped;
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
        let heartbeat = format!(r#"{{"type":"records","protocol":{PIECES_SINCE},"records":[]}}"#);
        let (last, first) = messages.split_last().unwrap();
        for piece in first {
            assert_eq!(assembling.take(piece.clone()), Ok(None));
            assert_eq!(
                assembling.take(heartbeat.clone()),
                Ok(Some(heartbeat.clone()))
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

    #[tokio::test]
    async fn it_counts_the_messages_it_queued_not_the_ones_the_text_would_fill() {
        let compressible = "the same words again and again ".repeat(1_000);
        let small = varied(WHOLE_UP_TO);
        let large = varied(100_000);
        for (speak, text, queued) in [
            (PIECES_SINCE, &small, Some(1)),
            (PIECES_SINCE, &compressible, Some(1)),
            (PIECES_SINCE, &large, None),
            (PIECES_SINCE - 1, &large, Some(1)),
        ] {
            let (to, from) = tokio::sync::mpsc::channel(1024);

            let counted = send_counted(&to, speak, text.clone()).await;

            assert_eq!(counted, Some(from.len()));
            assert!(queued.is_none_or(|queued| queued == from.len()));
            assert!(queued.is_some() || from.len() > 1);
        }
    }

    fn piece(bytes: &[u8], last: bool) -> String {
        serde_json::to_string(&PeerMessage::Piece {
            protocol: PIECES_SINCE,
            bytes: Hex::of(bytes),
            last,
        })
        .unwrap()
    }

    async fn taken_whole(assembling: &mut Assembling) -> bool {
        let text = varied(100_000);
        let mut whole = None;
        for piece in sent(PIECES_SINCE, &text).await {
            whole = assembling.take(piece).unwrap();
        }
        whole == Some(text)
    }

    #[tokio::test]
    async fn pieces_that_do_not_inflate_are_an_error_and_the_next_message_is_whole() {
        let broken = piece(b"not deflated", true);
        let mut assembling = Assembling::default();

        assert!(broken.starts_with(PIECE_STARTS));
        assert!(assembling.take(broken).is_err());
        assert!(!assembling.skipping());
        assert!(taken_whole(&mut assembling).await);
    }

    #[tokio::test]
    async fn an_unreadable_piece_is_one_error_and_costs_only_its_own_message() {
        let mut assembling = Assembling::default();
        let unreadable =
            format!(r#"{PIECE_STARTS},"protocol":{PIECES_SINCE},"bytes":"0","last":false}}"#);

        assert_eq!(assembling.take(piece(b"a", false)), Ok(None));
        assert!(assembling.take(unreadable.clone()).is_err());
        assert!(assembling.skipping());
        assert_eq!(assembling.take(unreadable), Ok(None));
        assert_eq!(assembling.take(piece(b"b", false)), Ok(None));
        assert_eq!(assembling.take(piece(b"c", true)), Ok(None));
        assert!(!assembling.skipping());
        assert!(taken_whole(&mut assembling).await);
    }

    #[tokio::test]
    async fn pieces_past_the_limit_are_one_error_are_not_kept_and_cost_only_their_message() {
        let mut assembling = Assembling {
            deflated: vec![0; MOST],
            skipping: false,
        };

        assert!(assembling.take(piece(b"a", false)).is_err());
        assert_eq!(assembling.deflated.capacity(), 0);
        assert_eq!(assembling.take(piece(b"b", false)), Ok(None));
        assert_eq!(assembling.take(piece(b"c", true)), Ok(None));
        assert!(taken_whole(&mut assembling).await);
    }

    #[test]
    fn a_small_message_that_inflates_past_the_limit_is_an_error() {
        let deflated = compress_to_vec(&vec![0; MOST + 1], DEFLATE_LEVEL);

        assert!(deflated.len() < MOST / 100);
        assert!(Assembling::default().take(piece(&deflated, true)).is_err());
    }
}
