use std::sync::Arc;
use std::time::Duration;

use super::ReviewSettle;
use crate::clock::Clock;
use crate::review_prompts::Prompts;

pub struct Ask<'a> {
    pub repo: &'a str,
    pub pr: u64,
    pub head: &'a str,
    pub login: &'a str,
    pub token: &'a str,
    pub settles: &'a [ReviewSettle],
    pub prompts: &'a Prompts,
    pub clock: Arc<dyn Clock>,
    pub within: Duration,
    pub until: Duration,
}

pub struct Before {
    pub read: Vec<u8>,
    pub past: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    HandedOff,
    Stale,
    Unreadable,
    TimedOut,
    Failed,
}

pub struct NotDone {
    pub refused: Refused,
    pub why: String,
}

pub trait BuiltInSteps: Send + Sync {
    fn before(&self, ask: &Ask<'_>) -> Result<Before, NotDone>;

    fn verdict(&self, ask: &Ask<'_>, past: &[u8], found: &[u8]) -> Result<Vec<u8>, NotDone>;

    fn post(&self, ask: &Ask<'_>, past: &[u8], found: &[u8]) -> Result<(String, bool), NotDone>;
}
