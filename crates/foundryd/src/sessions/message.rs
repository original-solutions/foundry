use crate::tail::tail_bytes;

pub const LINE_LIMIT: usize = 800;

pub const BODY_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub line: String,
    pub body: Option<String>,
}

impl Message {
    pub fn new(line: String, body: String) -> Message {
        let body = if body.len() > BODY_LIMIT {
            tail_bytes(&body, BODY_LIMIT).to_string()
        } else {
            body
        };
        Message {
            line,
            body: Some(body),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_over_64_kb_is_cut_to_its_tail() {
        assert_eq!(BODY_LIMIT, 64 * 1024);
        let within = "a".repeat(BODY_LIMIT);
        assert_eq!(
            Message::new("l".to_string(), within.clone()).body.unwrap(),
            within
        );
        let over = format!("head{}€tail", "é".repeat(BODY_LIMIT / 2));
        let cut = Message::new("l".to_string(), over.clone()).body.unwrap();
        assert!(cut.len() <= BODY_LIMIT, "{}", cut.len());
        assert!(over.ends_with(&cut));
        assert!(cut.ends_with("é€tail"));
        assert!(!cut.contains("head"));
    }
}
