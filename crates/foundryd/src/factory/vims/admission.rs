use std::collections::{HashMap, HashSet};
use std::time::Duration;

use foundry_proto::factory::Power;

pub const GRANT_LAPSE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AskKind {
    Wake,
    Gate,
    Resume,
    Feedback,
    TerminalOpen,
    ManualCreate,
    Claim,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomAsk {
    pub key: String,
    pub kind: AskKind,
    pub vcpu: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub key: String,
    pub vcpu: u32,
    pub given: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub key: String,
    pub workspace: String,
    pub vcpu: u32,
    pub settled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub workspace: String,
    pub vcpu: u32,
    pub power: Power,
    pub last: Power,
}

impl Grant {
    pub fn lapsed(&self, now: Duration) -> bool {
        now.saturating_sub(self.given) >= GRANT_LAPSE
    }
}

impl Placed {
    fn runs(&self) -> bool {
        match self.power {
            Power::Running => true,
            Power::Paused | Power::Asleep | Power::Stopped => false,
            Power::Unknown => match self.last {
                Power::Running | Power::Unknown => true,
                Power::Paused | Power::Asleep | Power::Stopped => false,
            },
        }
    }
}

pub fn admit(
    asks: &[RoomAsk],
    grants: &[Grant],
    sent: &[Sent],
    workspaces: &[Placed],
    vcpu_limit: u32,
    now: Duration,
) -> Vec<Grant> {
    let calls: HashSet<&str> = sent.iter().map(|call| call.key.as_str()).collect();
    let mut standing: HashMap<&str, u32> = HashMap::new();
    for grant in grants {
        if !grant.lapsed(now) && !calls.contains(grant.key.as_str()) {
            standing.entry(grant.key.as_str()).or_insert(grant.vcpu);
        }
    }
    let mut starting: HashMap<&str, u32> = HashMap::new();
    for call in sent.iter().filter(|call| !call.settled) {
        let vcpu = starting.entry(call.workspace.as_str()).or_default();
        *vcpu = (*vcpu).max(call.vcpu);
    }
    let mut running: HashMap<&str, u32> = HashMap::new();
    for workspace in workspaces {
        if workspace.runs() && !starting.contains_key(workspace.workspace.as_str()) {
            running
                .entry(workspace.workspace.as_str())
                .or_insert(workspace.vcpu);
        }
    }
    let mut used: u64 = [&standing, &starting, &running]
        .into_iter()
        .flat_map(HashMap::values)
        .map(|vcpu| u64::from(*vcpu))
        .sum();

    let mut ordered: Vec<&RoomAsk> = asks.iter().collect();
    ordered.sort_by_key(|ask| ask.kind);
    let mut given: Vec<Grant> = Vec::new();
    for ask in ordered {
        let key = ask.key.as_str();
        if ask.vcpu > vcpu_limit
            || calls.contains(key)
            || standing.contains_key(key)
            || given.iter().any(|g| g.key == key)
        {
            continue;
        }
        if used + u64::from(ask.vcpu) > u64::from(vcpu_limit) {
            break;
        }
        used += u64::from(ask.vcpu);
        given.push(Grant {
            key: ask.key.clone(),
            vcpu: ask.vcpu,
            given: now,
        });
    }
    given
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_secs(1_000);

    fn ask(key: &str, kind: AskKind, vcpu: u32) -> RoomAsk {
        RoomAsk {
            key: key.into(),
            kind,
            vcpu,
        }
    }

    fn placed(workspace: &str, vcpu: u32, power: Power) -> Placed {
        Placed {
            workspace: workspace.into(),
            vcpu,
            power,
            last: power,
        }
    }

    fn sent(key: &str, workspace: &str, vcpu: u32) -> Sent {
        Sent {
            key: key.into(),
            workspace: workspace.into(),
            vcpu,
            settled: false,
        }
    }

    fn settled(key: &str, workspace: &str, vcpu: u32) -> Sent {
        Sent {
            settled: true,
            ..sent(key, workspace, vcpu)
        }
    }

    fn grant(key: &str, vcpu: u32, given: Duration) -> Grant {
        Grant {
            key: key.into(),
            vcpu,
            given,
        }
    }

    fn keys(grants: &[Grant]) -> Vec<&str> {
        grants.iter().map(|g| g.key.as_str()).collect()
    }

    fn room_for_four(workspaces: &[Placed], sent: &[Sent], grants: &[Grant]) -> bool {
        let given = admit(
            &[ask("k/next", AskKind::Claim, 4)],
            grants,
            sent,
            workspaces,
            8,
            NOW,
        );
        !given.is_empty()
    }

    #[test]
    fn a_grant_carries_the_ask_s_key_its_vcpu_and_the_time_it_was_given() {
        let given = admit(&[ask("k/a", AskKind::Wake, 4)], &[], &[], &[], 8, NOW);
        assert_eq!(given, [grant("k/a", 4, NOW)]);
    }

    #[test]
    fn each_row_of_the_admission_table() {
        assert!(
            !room_for_four(&[], &[sent("k/c", "w1", 8)], &[]),
            "a create sent and not settled counts"
        );
        assert!(
            !room_for_four(&[placed("w1", 6, Power::Running)], &[], &[]),
            "running counts"
        );
        assert!(
            room_for_four(&[placed("w1", 8, Power::Paused)], &[], &[]),
            "paused, once the pause is done, does not count"
        );
        assert!(
            room_for_four(&[placed("w1", 8, Power::Asleep)], &[], &[]),
            "asleep does not count"
        );
        assert!(
            room_for_four(&[placed("w1", 8, Power::Stopped)], &[], &[]),
            "stopped, once the stop is done, does not count"
        );
        let unknown = |last| Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Unknown,
            last,
        };
        assert!(
            !room_for_four(&[unknown(Power::Running)], &[], &[]),
            "unknown counts as it last counted: running"
        );
        assert!(
            room_for_four(&[unknown(Power::Asleep)], &[], &[]),
            "unknown counts as it last counted: asleep"
        );
    }

    #[test]
    fn a_pause_not_yet_done_counts_as_the_workspace_last_counted() {
        let pausing = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Unknown,
            last: Power::Running,
        };
        assert!(!room_for_four(&[pausing], &[], &[]));
    }

    #[test]
    fn a_workspace_whose_power_was_never_read_counts() {
        let never = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Unknown,
            last: Power::Unknown,
        };
        assert!(!room_for_four(&[never], &[], &[]));
    }

    #[test]
    fn room_goes_to_wakes_gates_resumes_feedback_terminals_manual_creates_then_claims() {
        let asks = [
            ask("k/claim", AskKind::Claim, 1),
            ask("k/manual", AskKind::ManualCreate, 1),
            ask("k/terminal", AskKind::TerminalOpen, 1),
            ask("k/feedback", AskKind::Feedback, 1),
            ask("k/resume", AskKind::Resume, 1),
            ask("k/gate", AskKind::Gate, 1),
            ask("k/wake", AskKind::Wake, 1),
        ];
        for room in 0..=7 {
            let given = admit(&asks, &[], &[], &[], room, NOW);
            let order = [
                "k/wake",
                "k/gate",
                "k/resume",
                "k/feedback",
                "k/terminal",
                "k/manual",
                "k/claim",
            ];
            assert_eq!(keys(&given), order[..room as usize], "room for {room}");
        }
    }

    #[test]
    fn asks_of_one_kind_are_given_room_in_the_order_they_came() {
        let asks = [
            ask("k/first", AskKind::Gate, 4),
            ask("k/second", AskKind::Gate, 4),
        ];
        let given = admit(&asks, &[], &[], &[], 4, NOW);
        assert_eq!(keys(&given), ["k/first"]);
    }

    #[test]
    fn an_ask_that_does_not_fit_holds_back_every_ask_after_it() {
        let asks = [
            ask("k/wake", AskKind::Wake, 8),
            ask("k/claim", AskKind::Claim, 2),
        ];
        let given = admit(&asks, &[], &[], &[placed("w1", 4, Power::Running)], 8, NOW);
        assert!(given.is_empty(), "{given:?}");
    }

    #[test]
    fn an_ask_larger_than_the_limit_holds_back_no_ask_after_it() {
        let asks = [
            ask("k/huge", AskKind::Wake, 8),
            ask("k/claim", AskKind::Claim, 2),
        ];
        let given = admit(&asks, &[], &[], &[], 4, NOW);
        assert_eq!(keys(&given), ["k/claim"]);
    }

    #[test]
    fn a_manual_create_and_a_claim_with_room_for_one_where_the_claim_waits() {
        let asks = [
            ask("k/claim", AskKind::Claim, 4),
            ask("k/manual", AskKind::ManualCreate, 4),
        ];
        let given = admit(&asks, &[], &[], &[placed("w1", 4, Power::Running)], 8, NOW);
        assert_eq!(keys(&given), ["k/manual"]);
    }

    #[test]
    fn two_projects_whose_templates_differ_in_size_are_counted_by_each_workspace_s_own_vcpu() {
        let workspaces = [
            placed("acme-widgets-build", 2, Power::Running),
            placed("acme-gadgets-build", 4, Power::Running),
        ];
        let asks = [ask("k/two", AskKind::Claim, 2)];
        assert_eq!(
            keys(&admit(&asks, &[], &[], &workspaces, 8, NOW)),
            ["k/two"]
        );
        let asks = [ask("k/three", AskKind::Claim, 3)];
        assert!(admit(&asks, &[], &[], &workspaces, 8, NOW).is_empty());
    }

    #[test]
    fn a_workspace_counts_once_by_its_grant_then_its_sent_call_then_its_power() {
        let asleep = [placed("w1", 4, Power::Asleep)];
        let woken = [placed("w1", 4, Power::Running)];
        let granted = [grant("k/wake", 4, NOW)];
        let start = [sent("k/wake", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 4)];

        let by_grant = admit(&asks, &granted, &[], &asleep, 8, NOW);
        assert_eq!(keys(&by_grant), ["k/next"], "the grant counts 4 of 8");
        let full = [ask("k/next", AskKind::Claim, 5)];
        assert!(admit(&full, &granted, &[], &asleep, 8, NOW).is_empty());

        let by_call = admit(&asks, &granted, &start, &woken, 8, NOW);
        assert_eq!(
            keys(&by_call),
            ["k/next"],
            "the grant, the sent call and the running workspace count once"
        );
        assert!(admit(&full, &granted, &start, &woken, 8, NOW).is_empty());

        let done = [settled("k/wake", "w1", 4)];
        let later = NOW + Duration::from_secs(10);
        let by_power = admit(&asks, &granted, &done, &woken, 8, later);
        assert_eq!(
            keys(&by_power),
            ["k/next"],
            "a grant whose call settled inside its 60 seconds does not count beside the power"
        );
        assert!(admit(&full, &granted, &done, &woken, 8, later).is_empty());
    }

    #[test]
    fn a_settled_call_counts_by_the_workspace_s_power_not_by_itself() {
        let done = [settled("k/wake", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 8)];
        let asleep = [placed("w1", 4, Power::Asleep)];
        assert_eq!(keys(&admit(&asks, &[], &done, &asleep, 8, NOW)), ["k/next"]);
        let running = [placed("w1", 4, Power::Running)];
        assert!(admit(&asks, &[], &done, &running, 8, NOW).is_empty());
    }

    #[test]
    fn a_settled_call_does_not_hide_another_unsettled_call_for_its_workspace() {
        let asks = [ask("k/next", AskKind::Claim, 5)];
        let asleep = [placed("w1", 4, Power::Asleep)];
        let calls = [settled("k/create/1", "w1", 4), sent("k/create/2", "w1", 4)];
        assert!(admit(&asks, &[], &calls, &asleep, 8, NOW).is_empty());
        let calls = [sent("k/create/2", "w1", 4), settled("k/create/1", "w1", 4)];
        assert!(admit(&asks, &[], &calls, &asleep, 8, NOW).is_empty());
    }

    #[test]
    fn a_grant_whose_call_is_never_sent_lapses_after_sixty_seconds() {
        let granted = [grant(
            "k/old",
            8,
            NOW - GRANT_LAPSE + Duration::from_secs(1),
        )];
        let asks = [ask("k/next", AskKind::Claim, 4)];
        assert!(admit(&asks, &granted, &[], &[], 8, NOW).is_empty());
        let lapsed = [grant("k/old", 8, NOW - GRANT_LAPSE)];
        assert_eq!(keys(&admit(&asks, &lapsed, &[], &[], 8, NOW)), ["k/next"]);
    }

    #[test]
    fn a_call_sent_and_unsettled_counts_however_old_its_grant() {
        let granted = [grant("k/old", 8, NOW - GRANT_LAPSE * 10)];
        let create = [sent("k/old", "w1", 8)];
        let asks = [ask("k/next", AskKind::Claim, 4)];
        assert!(admit(&asks, &granted, &create, &[], 8, NOW).is_empty());
    }

    #[test]
    fn two_unsettled_calls_for_one_workspace_count_it_once() {
        let calls = [sent("k/create/1", "w1", 4), sent("k/create/2", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 4)];
        assert_eq!(keys(&admit(&asks, &[], &calls, &[], 8, NOW)), ["k/next"]);
    }

    #[test]
    fn a_start_accepted_and_not_settled_counts_while_the_listing_still_shows_the_workspace_asleep()
    {
        let asleep = [placed("w1", 4, Power::Asleep)];
        let start = [sent("k/wake", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 5)];
        assert!(admit(&asks, &[], &start, &asleep, 8, NOW).is_empty());
    }

    #[test]
    fn power_unknown_is_counted_as_it_last_counted() {
        let was_running = Placed {
            workspace: "w1".into(),
            vcpu: 4,
            power: Power::Unknown,
            last: Power::Running,
        };
        let was_asleep = Placed {
            last: Power::Asleep,
            ..was_running.clone()
        };
        let asks = [ask("k/next", AskKind::Claim, 5)];
        assert!(admit(&asks, &[], &[], &[was_running], 8, NOW).is_empty());
        assert_eq!(
            keys(&admit(&asks, &[], &[], &[was_asleep], 8, NOW)),
            ["k/next"]
        );
    }

    #[test]
    fn a_known_power_counts_by_itself_whatever_the_power_last_known() {
        let now_asleep = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Asleep,
            last: Power::Running,
        };
        assert!(room_for_four(&[now_asleep], &[], &[]));
        let now_running = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Running,
            last: Power::Asleep,
        };
        assert!(!room_for_four(&[now_running], &[], &[]));
    }

    #[test]
    fn an_ask_already_granted_or_sent_is_not_granted_again_and_takes_no_more_room() {
        let granted = [grant("k/a", 4, NOW)];
        let asks = [ask("k/a", AskKind::Wake, 4), ask("k/b", AskKind::Claim, 4)];
        assert_eq!(keys(&admit(&asks, &granted, &[], &[], 8, NOW)), ["k/b"]);
        let start = [sent("k/a", "w1", 4)];
        assert_eq!(keys(&admit(&asks, &[], &start, &[], 8, NOW)), ["k/b"]);
        let done = [settled("k/a", "w1", 4)];
        let woken = [placed("w1", 4, Power::Running)];
        assert_eq!(keys(&admit(&asks, &[], &done, &woken, 8, NOW)), ["k/b"]);
    }

    #[test]
    fn an_ask_whose_grant_lapsed_is_granted_again() {
        let lapsed = [grant("k/a", 4, NOW - GRANT_LAPSE)];
        let asks = [ask("k/a", AskKind::Wake, 4)];
        assert_eq!(
            admit(&asks, &lapsed, &[], &[], 8, NOW),
            [grant("k/a", 4, NOW)]
        );
    }

    #[test]
    fn one_ask_sent_twice_in_a_pass_is_granted_once() {
        let asks = [ask("k/a", AskKind::Wake, 4), ask("k/a", AskKind::Wake, 4)];
        assert_eq!(keys(&admit(&asks, &[], &[], &[], 8, NOW)), ["k/a"]);
    }

    #[test]
    fn nothing_is_granted_while_the_count_is_over_the_limit() {
        let workspaces = [
            placed("w1", 8, Power::Running),
            placed("w2", 4, Power::Running),
        ];
        let asks = [ask("k/next", AskKind::Wake, 0)];
        assert!(admit(&asks, &[], &[], &workspaces, 8, NOW).is_empty());
    }
}
