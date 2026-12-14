use foundry_proto::factory::RunEvent;

use super::super::ledger::steps::{Ruled, Step};
use super::progress::step_text;

pub fn arbiter_settled(events: &[RunEvent], round: u32) -> u64 {
    let mut settled = 0;
    for step in events.iter().filter_map(step_text).map(|text| Step::parse(&text)) {
        match step {
            Step::ReviewSaved { k, .. } if k != round => settled = 0,
            Step::RulingSaved {
                comment: Some(_),
                rulings,
                ..
            } if !rulings.iter().any(|ruling| ruling.ruling == Ruled::Unsure) => {
                settled += rulings
                    .iter()
                    .filter(|ruling| ruling.ruling == Ruled::Wrong)
                    .count() as u64;
            }
            _ => {}
        }
    }
    settled
}
