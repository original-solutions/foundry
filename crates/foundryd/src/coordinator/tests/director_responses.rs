use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::DIRECTOR_RESPONSES_SINCE;
use foundry_proto::settings::{
    DirectorResponses, DisputedFindingMode, ProjectNeedsInfo, StuckRetryMode,
};

use super::director_login_older::{acting_peer, factory, portal, sent_edits};
use super::*;

const BEFORE: u16 = DIRECTOR_RESPONSES_SINCE - 1;
const SAVED: &str = "Waits for m1 to update before portal can have its own Director responses.";

fn needs_info(word: ProjectNeedsInfo) -> DirectorResponses {
    DirectorResponses {
        needs_info: Some(word),
        ..DirectorResponses::default()
    }
}

fn off() -> DirectorResponses {
    needs_info(ProjectNeedsInfo::Off)
}

fn draft() -> DirectorResponses {
    needs_info(ProjectNeedsInfo::Draft)
}

fn every() -> DirectorResponses {
    DirectorResponses {
        needs_info: Some(ProjectNeedsInfo::Draft),
        stuck_retry: Some(StuckRetryMode::Send),
        disputed_finding: Some(DisputedFindingMode::Rule),
    }
}

fn with(director_responses: DirectorResponses) -> ProjectFactory {
    ProjectFactory {
        director_responses,
        ..factory(&["builder"], "", "boss")
    }
}

fn paused(director_responses: DirectorResponses) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..with(director_responses)
    }
}

fn naming(fields: &[&str], factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: fields.iter().map(|field| (*field).to_owned()).collect(),
        keeps: KeptFactory::default(),
    }
}

fn whole(responses: DirectorResponses) -> Edit {
    naming(&ProjectFactory::RESPONSES, with(responses))
}

fn cleared() -> Edit {
    whole(DirectorResponses::default())
}

fn fleet() -> SharedSettings {
    SharedSettings {
        projects: vec![portal()],
        ..base()
    }
}

fn held() -> SharedSettings {
    numbered(&fleet(), &whole(off()), id(A))
}

fn without_responses(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE);
    for factory in copy.project_factory.values_mut() {
        factory.director_responses = DirectorResponses::default();
    }
    copy.director_stamps.clear();
    copy
}

fn responses_of(settings: &SharedSettings) -> DirectorResponses {
    settings.project_factory[&portal().id].director_responses
}

fn met(a: &SharedSettings, b: &SharedSettings) -> [SharedSettings; 2] {
    [
        with_copy(a, DIRECTOR_RESPONSES_SINCE, b.clone()),
        with_copy(b, DIRECTOR_RESPONSES_SINCE, a.clone()),
    ]
}

fn judged(
    held: &SharedSettings,
    edit: &Edit,
    protocols: &[(u128, u16)],
) -> Result<(), (String, Option<&'static str>)> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    let facts = Facts {
        me: id(A),
        protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
        now: 0,
        vims: None,
        sender_speaks: None,
    };
    match breaks(&store, held, edit, &facts).unwrap() {
        Verdict::Holds(_) => Ok(()),
        Verdict::Breaks(refusal) => Err((refusal.why, refusal.field)),
        Verdict::Ask(_) | Verdict::Removes { .. } => panic!("asked for more"),
    }
}

#[test]
fn a_word_is_not_saved_while_a_listed_machine_is_too_old_or_unknown() {
    for protocols in [&[(B, BEFORE)][..], &[]] {
        for (before, edit) in [
            (fleet(), whole(off())),
            (held(), whole(draft())),
            (held(), whole(every())),
        ] {
            let refused = judged(&before, &edit, protocols).unwrap_err();
            assert_eq!(refused, (SAVED.to_owned(), Some("director_responses")));
        }
    }
    for edit in [whole(off()), whole(every())] {
        assert_eq!(
            judged(&fleet(), &edit, &[(B, DIRECTOR_RESPONSES_SINCE)]),
            Ok(())
        );
    }
}

#[test]
fn a_word_left_as_it_is_or_cleared_is_saved_beside_an_older_machine() {
    let all = numbered(&fleet(), &whole(every()), id(A));
    let one_less = DirectorResponses {
        stuck_retry: None,
        ..every()
    };
    for (before, edit) in [
        (held(), whole(off())),
        (held(), cleared()),
        (held(), naming(&[], paused(draft()))),
        (all, whole(one_less)),
    ] {
        assert_eq!(judged(&before, &edit, &[(B, BEFORE)]), Ok(()), "{edit:?}");
    }
}

#[test]
fn only_an_edit_that_changes_a_word_is_held_back_from_an_acting_machine_too_old_for_it() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE);
    let held = held();
    let ask = |edit: Edit| coordinator.uncarried(id(B), &edit, Held::of(&held, &edit));
    assert_eq!(ask(naming(&[], paused(DirectorResponses::default()))), None);
    assert_eq!(ask(naming(&[], paused(draft()))), None);
    assert_eq!(ask(whole(off())), None);
    for edit in [whole(draft()), whole(every()), cleared()] {
        assert_eq!(ask(edit), Some(BEFORE));
    }
    lock(&coordinator.speaks).insert(id(B), DIRECTOR_RESPONSES_SINCE);
    assert_eq!(ask(whole(draft())), None);
}

#[tokio::test]
async fn a_save_of_a_word_while_an_older_machine_acts_is_refused_and_says_what_it_needs() {
    for forwarded in [false, true] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, DIRECTOR_RESPONSES_SINCE);
        }
        let made = coordinator
            .edit_from(from, Instant::now(), EditId::random(), whole(off()))
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        let needs = format!(
            "cannot pass a project's Director responses on to {acting}, the acting coordinator, \
             which speaks protocol {BEFORE}: a project's Director responses need protocol \
             {DIRECTOR_RESPONSES_SINCE}"
        );
        assert!(reason.ends_with(&needs), "{reason}");
        assert_eq!(field, None);
        assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
    }
}

async fn taken_from(speaks: Option<u16>, sent: Edit) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let peer = MachineId::random();
    if let Some(speaks) = speaks {
        lock(&coordinator.speaks).insert(peer, speaks);
    }
    for (from, edit) in [(None, whole(every())), (Some(peer), sent)] {
        coordinator
            .edit_from(from, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    coordinator.held().await.unwrap().project_factory[&portal().id].clone()
}

#[tokio::test]
async fn a_save_that_leaves_out_every_word_or_one_keeps_what_is_stored_and_takes_the_rest() {
    let speaks = Some(DIRECTOR_RESPONSES_SINCE);
    let sent = naming(&[], paused(DirectorResponses::default()));
    assert_eq!(taken_from(speaks, sent).await, paused(every()));
    let one = naming(
        &[ProjectFactory::RESPONSE_NEEDS_INFO],
        paused(DirectorResponses::default()),
    );
    let rest = DirectorResponses {
        needs_info: None,
        ..every()
    };
    assert_eq!(taken_from(speaks, one).await, paused(rest));
    let all = naming(
        &ProjectFactory::RESPONSES,
        paused(DirectorResponses::default()),
    );
    assert_eq!(
        taken_from(speaks, all).await,
        paused(DirectorResponses::default())
    );
}

#[tokio::test]
async fn an_edit_an_older_machine_passed_on_without_the_words_it_names_removes_none() {
    for speaks in [None, Some(BEFORE)] {
        let sent = naming(
            &ProjectFactory::RESPONSES,
            paused(DirectorResponses::default()),
        );
        let taken = taken_from(speaks, sent).await;
        let kept = speaks.is_some().then(every).unwrap_or_default();
        assert_eq!(taken, paused(kept), "{speaks:?}");
    }
}

fn listing(protocol: Option<u16>) -> Edit {
    Edit::SetMachine {
        machine: Machine {
            id: id(0x77),
            name: "studio-mac".into(),
            address: "100.64.0.7".into(),
            key: Hex::default(),
        },
        protocol,
    }
}

#[tokio::test]
async fn a_machine_too_old_for_a_projects_words_is_not_listed_while_one_is_stored() {
    let current = Some(DIRECTOR_RESPONSES_SINCE);
    let older = "studio-mac runs an older Foundry. Update it, then add it again.";
    for (stored, protocol, listed) in [
        (whole(off()), Some(BEFORE), false),
        (whole(off()), None, false),
        (whole(off()), current, true),
        (cleared(), Some(BEFORE), true),
    ] {
        let (_dir, coordinator) = alone_with(&[portal()]);
        let take = |edit| coordinator.edit_from(None, Instant::now(), EditId::random(), edit);
        take(whole(draft())).await.unwrap();
        take(stored.clone()).await.unwrap();
        match take(listing(protocol)).await {
            Ok(_) => assert!(listed, "{protocol:?} {stored:?}"),
            Err(error) => {
                assert!(!listed, "{protocol:?} {stored:?}: {error}");
                assert!(error.to_string().ends_with(older), "{error}");
            }
        }
    }
}

#[tokio::test]
async fn a_removed_projects_words_keep_no_older_machine_out() {
    let (_dir, coordinator) = alone_with(&[portal()]);
    let take = |edit| coordinator.edit_from(None, Instant::now(), EditId::random(), edit);
    take(whole(draft())).await.unwrap();
    take(listing(Some(BEFORE))).await.unwrap_err();
    take(Edit::RemoveProject { id: portal().id }).await.unwrap();
    take(listing(Some(BEFORE))).await.unwrap();
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_words_and_takes_the_rest() {
    let held = held();
    let sent = naming(&[], paused(DirectorResponses::default()));
    let older = numbered(&without_responses(&held), &sent, id(B));
    let speaks = BTreeMap::from([(id(A), DIRECTOR_RESPONSES_SINCE), (id(B), BEFORE)]);
    let (out, refused) = with_copy_among(&held, BEFORE, older.clone(), &speaks);
    assert_eq!(out.seq, older.seq);
    assert_eq!(out.project_factory[&portal().id], paused(off()));
    assert_eq!(out.director_stamps, held.director_stamps);
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn a_word_turned_off_is_not_lost_when_an_older_machine_passes_the_copy_on() {
    let stale = numbered(&fleet(), &whole(draft()), id(A));
    let at_a = numbered(&stale, &whole(off()), id(A));
    let (at_c, refused) =
        with_copy_among(&stale, BEFORE, without_responses(&at_a), &BTreeMap::new());
    assert_eq!(responses_of(&at_c), draft());
    assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
    for out in met(&at_c, &at_a) {
        assert_eq!(responses_of(&out), off());
    }
}

#[test]
fn words_lost_on_the_way_through_an_older_machine_come_back_with_the_same_change() {
    let at_a = held();
    let (lost, refused) =
        with_copy_among(&fleet(), BEFORE, without_responses(&at_a), &BTreeMap::new());
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(responses_of(&lost), DirectorResponses::default());
    for out in met(&lost, &at_a) {
        assert_eq!(responses_of(&out), off());
    }
}

#[test]
fn copies_passed_to_and_from_a_machine_too_old_for_the_words_keep_their_number() {
    let held = held();
    let (mut newer, mut older) = (held.clone(), without_responses(&held));
    for exchange in 0..5 {
        older = without_responses(&merge(&older, &without_responses(&newer)));
        newer = with_copy(&newer, BEFORE, older.clone());
        assert_eq!(newer, held, "exchange {exchange}");
        assert_eq!(older.seq, held.seq, "exchange {exchange}");
    }
}

#[test]
fn words_an_older_build_dropped_come_back_after_a_later_save_of_the_project() {
    let at_a = held();
    let sent = naming(&[], paused(DirectorResponses::default()));
    let saved = numbered(&without_responses(&at_a), &sent, id(B));
    for out in met(&at_a, &saved) {
        assert_eq!(out.project_factory[&portal().id], paused(off()));
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
}

#[test]
fn a_clearing_made_later_wins_over_the_words_it_cleared() {
    let at_a = held();
    let removed = numbered(&at_a, &cleared(), id(B));
    assert!(removed.director_stamps[&portal().id] > at_a.director_stamps[&portal().id]);
    let resaved = numbered(&at_a, &naming(&[], paused(off())), id(A));
    let resaved = numbered(&resaved, &naming(&[], with(off())), id(A));
    let resaved = numbered(&resaved, &naming(&[], paused(off())), id(A));
    for held in [&at_a, &resaved] {
        for out in met(held, &removed) {
            assert_eq!(responses_of(&out), DirectorResponses::default());
        }
    }
}

#[test]
fn two_choices_made_apart_keep_the_later_one_and_show_the_other_as_lost() {
    let apart = held();
    let first = numbered(&apart, &whole(draft()), id(A));
    let second = numbered(&apart, &naming(&[], paused(off())), id(B));
    let second = numbered(
        &second,
        &naming(&ProjectFactory::RESPONSES, paused(every())),
        id(B),
    );
    for out in met(&first, &second) {
        assert_eq!(responses_of(&out), every());
        let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
        let Some(SettingValue::ProjectFactory(lost)) = &item.lost else {
            panic!("{item:?}");
        };
        assert_eq!(lost.director_responses, draft());
    }
}

fn orders(copies: &[SharedSettings]) -> Vec<Vec<SharedSettings>> {
    if copies.len() < 2 {
        return vec![copies.to_vec()];
    }
    (0..copies.len())
        .flat_map(|first| {
            let mut rest = copies.to_vec();
            let first = rest.remove(first);
            orders(&rest).into_iter().map(move |mut order| {
                order.insert(0, first.clone());
                order
            })
        })
        .collect()
}

#[test]
fn copies_merged_in_every_order_give_one_result() {
    let words = [
        DirectorResponses::default(),
        off(),
        draft(),
        DirectorResponses {
            stuck_retry: Some(StuckRetryMode::Off),
            ..DirectorResponses::default()
        },
        every(),
    ];
    for seed in 0..words.len().pow(3) {
        let pick = |place: usize| words[seed / words.len().pow(place as u32) % words.len()];
        let start = held();
        let one = numbered(&start, &whole(pick(0)), id(A));
        let two = numbered(&start, &naming(&[], paused(off())), id(B));
        let two = numbered(
            &two,
            &naming(&ProjectFactory::RESPONSES, paused(pick(1))),
            id(B),
        );
        let three = numbered(&one, &whole(pick(2)), id(0xc));
        let three = numbered(&three, &naming(&[], paused(pick(2))), id(0xc));
        let copies = [start, one, two, three];
        let highest = copies
            .iter()
            .max_by_key(|copy| copy.director_stamps[&portal().id])
            .unwrap();
        for order in orders(&copies) {
            let merged = order[1..]
                .iter()
                .fold(order[0].clone(), |held, copy| merge(&held, copy));
            assert_eq!(responses_of(&merged), responses_of(highest), "{seed}");
            assert_eq!(merged.director_stamps, highest.director_stamps, "{seed}");
            assert!(merged.project_factory[&portal().id].paused, "{seed}");
        }
    }
}
