use super::*;

#[test]
fn a_foreign_claim_is_listed_and_its_issue_untouched() {
    let mut rig = Rig::new();
    rig.hub.issue(4, &["factory:building"]);
    rig.hub
        .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        4,
        LOGIN,
        "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
    );
    let report = rig.pass();
    assert_eq!(
        report.foreign,
        vec![ForeignClaim {
            issue: 4.into(),
            title: "Issue 4".into(),
            state: "building".into(),
        }]
    );
    assert_eq!(rig.status().foreign, report.foreign);
    assert!(
        rig.hub
            .writes()
            .iter()
            .all(|w| !w.contains(" 4 ") && !w.contains("/4/")),
        "{:?}",
        rig.hub.writes()
    );
    assert!(rig.creates().is_empty());
}

#[test]
fn a_foundry_claim_naming_another_issue_or_repo_is_foreign() {
    for named in [
        RunId::new(REPO, 9, 1).unwrap(),
        RunId::new("rawphp/elsewhere", 5, 1).unwrap(),
    ] {
        let mut rig = Rig::new();
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub
            .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
        rig.hub.comment_as(
            5,
            LOGIN,
            &crate::factory::github::claim_comment(&named, &Target::Machine(builder_machine())),
        );
        let report = rig.pass();
        assert_eq!(report.failed, None, "{named}: {report:?}");
        assert_eq!(
            report.foreign.iter().map(|c| c.issue).collect::<Vec<_>>(),
            vec![5],
            "{named}"
        );
        assert!(rig.ledger.read(&named).unwrap().is_empty(), "{named}");
        assert!(
            rig.ledger
                .read(&RunId::new(REPO, 5, 1).unwrap())
                .unwrap()
                .is_empty(),
            "{named}"
        );
        assert!(rig.creates().is_empty(), "{named}: {:?}", rig.creates());
        assert!(
            rig.hub.writes().iter().all(|w| !w.contains(" 5 ")),
            "{named}: {:?}",
            rig.hub.writes()
        );
    }
}

#[test]
fn a_foundry_claim_at_a_host_is_foreign() {
    let mut rig = Rig::new();
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        5,
        LOGIN,
        &crate::factory::github::claim_comment(
            &run,
            &Target::Host(foundry_proto::factory::HostKind::Vims),
        ),
    );
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        report.foreign,
        vec![ForeignClaim {
            issue: 5.into(),
            title: "Issue 5".into(),
            state: "triage".into(),
        }]
    );
    assert!(rig.ledger.read(&run).unwrap().is_empty());
    assert!(rig.creates().is_empty(), "{:?}", rig.creates());
    assert!(
        rig.hub.writes().iter().all(|w| !w.contains(" 5 ")),
        "{:?}",
        rig.hub.writes()
    );
}

#[test]
fn a_foundry_claim_at_the_projects_own_host_is_not_foreign() {
    let mut rig = Rig::new();
    rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        5,
        LOGIN,
        &crate::factory::github::claim_comment(
            &run,
            &Target::Host(foundry_proto::factory::HostKind::Vims),
        ),
    );
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(report.foreign, vec![], "{report:?}");
}

#[test]
fn a_vims_projects_own_claim_at_a_machine_is_its_own_and_carried_on_there() {
    let mut rig = Rig::new();
    rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
    rig.host_online = Some(true);
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        5,
        LOGIN,
        &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
    );
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(report.foreign, vec![], "{report:?}");
    let targets: Vec<Target> = rig
        .worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Create { target, .. } => Some(target),
            _ => None,
        })
        .collect();
    assert_eq!(
        targets,
        vec![Target::Machine(builder_machine())],
        "{report:?}"
    );
}

#[test]
fn a_fleet_project_still_reads_a_claim_at_a_host_as_foreign() {
    let mut rig = Rig::new();
    assert_eq!(rig.project.host, None);
    let run = RunId::new(REPO, 5, 1).unwrap();
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        5,
        LOGIN,
        &crate::factory::github::claim_comment(
            &run,
            &Target::Host(foundry_proto::factory::HostKind::Vims),
        ),
    );
    let report = rig.pass();
    assert_eq!(report.foreign.len(), 1, "{report:?}");
}

#[test]
fn an_overflowing_project_with_no_machine_claims_at_vims_with_no_placement() {
    let mut rig = Rig::new();
    super::overflow::overflowing(&mut rig);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5], "{:?}", rig.hub.writes());
    assert_eq!(report.claimed.len(), 1);
    let claim: Vec<String> = rig
        .hub
        .writes()
        .into_iter()
        .filter(|w| w.contains("foundry:claim"))
        .collect();
    assert!(claim.iter().all(|w| w.contains(" vims -->")), "{claim:?}");
    let machine = builder_machine().to_string();
    assert!(
        rig.hub.writes().iter().all(|w| !w.contains(&machine)),
        "{:?}",
        rig.hub.writes()
    );
}

#[test]
fn a_paused_vims_project_claims_nothing_and_says_why() {
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
    let mut rig = Rig::new();
    rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
    rig.host_online = Some(true);
    rig.shared.project_host.insert(
        project_id(),
        ProjectHost {
            on: true,
            paused: true,
            login: LOGIN.into(),
            options: HostOptions::Vims(VimsOptions::default()),
        },
    );
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty());
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some("claims are paused for this project")
    );
}

#[test]
fn a_fleet_project_with_no_machine_still_claims_nothing() {
    let mut rig = Rig::new();
    rig.view = StoreView::default();
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn a_claim_comment_the_projects_app_bot_posted_is_found_as_the_logins_own() {
    const BOT: &str = "original-solutions-foundry[bot]";
    let run = RunId::new(REPO, 5, 1).unwrap();
    let claim = |rig: &Rig| {
        rig.hub.issue(5, &["factory:triage"]);
        rig.hub.issue(4, &["factory:building"]);
        for number in [4, 5] {
            rig.hub
                .edit(number, |issue| issue.assignees = vec![LOGIN.into()]);
        }
        rig.hub.comment_as(
            5,
            BOT,
            &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
        );
        rig.hub.comment_as(
            4,
            BOT,
            "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
        );
    };
    let mut rig = Rig::new();
    rig.project.bot = Some(BOT.into());
    claim(&rig);
    let report = rig.pass();
    assert_eq!(
        report.foreign.iter().map(|f| f.issue).collect::<Vec<_>>(),
        vec![4]
    );
    assert!(!rig.ledger.read(&run).unwrap().is_empty());

    let mut rig = Rig::new();
    claim(&rig);
    let report = rig.pass();
    assert!(report.foreign.is_empty(), "{:?}", report.foreign);
    assert!(rig.ledger.read(&run).unwrap().is_empty());
}

#[test]
fn a_claim_marker_in_another_logins_comment_is_no_claim_of_ours() {
    let mut rig = Rig::new();
    let run = RunId::new(REPO, 4, 1).unwrap();
    rig.hub.issue(4, &["factory:triage"]);
    rig.hub.comment_as(
        4,
        "mallory",
        &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
    );
    let report = rig.pass();
    assert!(report.foreign.is_empty());
    assert!(rig.ledger.read(&run).unwrap().is_empty());
    assert!(rig.creates().is_empty());
}
