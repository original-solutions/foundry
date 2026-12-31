use foundry_proto::messages::FLEET_LIMITS_SINCE;

use super::*;

fn held() -> SharedSettings {
    numbered(
        &base(),
        &Edit::SetFleetLimits {
            limits: Some(limits(3)),
        },
        id(A),
    )
}

fn stamp(settings: &SharedSettings) -> Option<&Stamp> {
    settings
        .stamps
        .get(&StampKey::Setting(SettingKey::FleetLimits))
}

#[test]
fn a_copy_from_a_machine_below_fleet_limits_since_keeps_the_held_fleet_limits() {
    let held = held();
    assert!(stamp(&held).is_some());
    let mut copy = held.for_protocol(FLEET_LIMITS_SINCE - 1);
    assert_eq!(copy.fleet_limits, None);
    copy.seq = held.seq + 5;
    let out = with_copy(&held, FLEET_LIMITS_SINCE - 1, copy);
    assert_eq!(out.fleet_limits, Some(limits(3)));
    assert_eq!(out.fleet_limits_seen, held.fleet_limits_seen);
    assert_eq!(stamp(&out), stamp(&held));
}

#[test]
fn a_copy_at_fleet_limits_since_is_taken_as_sent() {
    let held = held();
    let cleared = numbered(&held, &Edit::SetFleetLimits { limits: None }, id(B));
    let out = with_copy(&held, FLEET_LIMITS_SINCE, cleared);
    assert_eq!(out.fleet_limits, None);
}
