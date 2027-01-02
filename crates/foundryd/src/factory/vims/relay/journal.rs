use foundry_proto::factory::OpenMessage;
use foundry_proto::state::SessionState;
use serde::Deserialize;
use serde_json::Value;

use super::hook::JournalLine;
use crate::sessions::state::{Event, Hook, next_state};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub offset: u64,
    pub state: SessionState,
    pub prompts: u64,
    pub open: Option<OpenMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageResult {
    pub n: u64,
    pub message: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalRead {
    pub position: Position,
    pub results: Vec<MessageResult>,
    pub moved: bool,
}

pub fn read(from: Position, journal: &str) -> JournalRead {
    let whole = journal.rfind('\n').map_or(0, |end| end + 1);
    let mut position = Position {
        offset: from.offset + whole as u64,
        ..from
    };
    let mut moved = false;
    let results = journal[..whole]
        .split('\n')
        .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter_map(|payload| {
            let before = position.state;
            let result = apply(&mut position, &payload);
            moved |= position.state != before;
            result
        })
        .collect();
    JournalRead {
        position,
        results,
        moved,
    }
}

fn apply(position: &mut Position, payload: &Value) -> Option<MessageResult> {
    let line = JournalLine::deserialize(payload).ok()?;
    let hook = Hook::from_payload(payload)?;
    if hook == Hook::PostToolUseFailure && position.state == SessionState::Idle {
        return None;
    }
    position.state = next_state(position.state, Event::Hook(hook));
    match hook {
        Hook::UserPromptSubmit => {
            position.prompts += 1;
            match line.marker {
                _ if line.task_notification => {}
                Some(n) => {
                    position.open = Some(OpenMessage {
                        n: u64::from(n),
                        ended: false,
                    });
                }
                None => {
                    if let Some(open) = position.open.as_mut() {
                        open.ended = true;
                    }
                }
            }
            None
        }
        Hook::Stop | Hook::StopFailure => {
            let open = position.open.as_mut().filter(|open| !open.ended)?;
            open.ended = true;
            Some(MessageResult {
                n: open.n,
                message: line.last_assistant_message.clone().unwrap_or_default(),
                error: (hook == Hook::StopFailure)
                    .then(|| line.error.clone().unwrap_or_else(|| "unknown".to_owned())),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
