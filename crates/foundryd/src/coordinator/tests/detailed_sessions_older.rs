use foundry_proto::messages::DETAILED_SESSIONS_SINCE;

use super::*;

fn held() -> SharedSettings {
    numbered(&base(), &Edit::SetDetailedSessions { on: true }, id(A))
}

fn stamp(settings: &SharedSettings) -> Option<&Stamp> {
    settings
        .stamps
        .get(&StampKey::Setting(SettingKey::DetailedSessions))
}

#[test]
fn a_copy_from_a_machine_below_detailed_sessions_since_keeps_the_held_switch() {
    let held = held();
    assert!(stamp(&held).is_some());
    let mut copy = held.for_protocol(DETAILED_SESSIONS_SINCE - 1);
    assert!(!copy.detailed_sessions);
    copy.seq = held.seq + 5;
    let out = with_copy(&held, DETAILED_SESSIONS_SINCE - 1, copy);
    assert!(out.detailed_sessions);
    assert_eq!(out.detailed_sessions_seen, held.detailed_sessions_seen);
    assert_eq!(stamp(&out), stamp(&held));
}

#[test]
fn a_copy_at_detailed_sessions_since_is_taken_as_sent() {
    let held = held();
    let off = numbered(&held, &Edit::SetDetailedSessions { on: false }, id(B));
    let out = with_copy(&held, DETAILED_SESSIONS_SINCE, off);
    assert!(!out.detailed_sessions);
}
