use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::RunEvent;

use super::Forward;
use super::feedback::issue_comment_feedback_id;
use super::progress::step_text;

use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;

#[derive(Debug, Default)]
pub(super) struct Delivered {
    items: BTreeSet<String>,
    body_edits: BTreeSet<String>,
}

impl Delivered {
    pub(super) fn by_every_run(events: &[RunEvent]) -> Delivered {
        let mut delivered = Delivered::default();
        let mut runs: BTreeMap<_, Launch> = BTreeMap::new();
        for event in events {
            let launch = runs.entry(&event.run).or_default();
            delivered.prove(launch, event);
        }
        delivered
    }

    pub(super) fn item(&self, id: &str) -> bool {
        self.items.contains(id)
    }

    pub(super) fn comment(&self, id: &str) -> bool {
        self.item(&issue_comment_feedback_id(id))
    }

    pub(super) fn body_edit(&self, edited_at: &str) -> bool {
        self.body_edits.contains(edited_at)
    }

    fn prove(&mut self, launch: &mut Launch, event: &RunEvent) {
        if let Some(text) = step_text(event) {
            match Step::parse(&text) {
                Step::SendTyped { key } => self.forwarded(Forward::of_key(&key)),
                Step::BodyEditForwarded { edited_at } => {
                    self.forwarded(Some(Forward::BodyEdit(edited_at)));
                }
                Step::TurnRead { .. } => self.items.append(&mut launch.given),
                _ => {}
            }
            return;
        }
        match event.event.as_str() {
            names::SESSION_LAUNCHED => {
                launch.started = true;
                launch.given = std::mem::take(&mut launch.owed);
            }
            names::REGATE_RELAUNCHING => launch.lost(),
            _ => match Event::from_parts(&event.event, &event.data) {
                Some(Event::CommentForwarded { comment_id }) if launch.started => {
                    self.forwarded(Some(Forward::Comment(comment_id)));
                }
                Some(Event::CommentForwarded { comment_id }) => {
                    launch.owed.insert(issue_comment_feedback_id(&comment_id));
                }
                Some(Event::FeedbackRelaunching { items, .. }) => {
                    launch.owed = items.into_iter().collect();
                }
                Some(Event::StateChanged { to, .. }) if to != State::Building => launch.lost(),
                _ => {}
            },
        }
    }

    fn forwarded(&mut self, forward: Option<Forward>) {
        match forward {
            Some(Forward::Comment(id)) => self.items.insert(issue_comment_feedback_id(&id)),
            Some(Forward::BodyEdit(edited_at)) => self.body_edits.insert(edited_at),
            None => false,
        };
    }
}

#[derive(Default)]
struct Launch {
    started: bool,
    owed: BTreeSet<String>,
    given: BTreeSet<String>,
}

impl Launch {
    fn lost(&mut self) {
        self.owed.clear();
        self.given.clear();
    }
}
