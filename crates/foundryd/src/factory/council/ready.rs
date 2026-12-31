use std::collections::BTreeSet;

use foundry_proto::ids::MachineId;
use foundry_proto::settings::{CouncilSeat, SharedSettings};

use crate::factory::worker::FleetView;

pub fn ready_on(
    _list: &[&CouncilSeat],
    _settings: &SharedSettings,
    _view: &dyn FleetView,
) -> BTreeSet<MachineId> {
    BTreeSet::new()
}

pub fn can_answer(
    _members: &[CouncilSeat],
    _settings: &SharedSettings,
    _view: &dyn FleetView,
) -> bool {
    false
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
