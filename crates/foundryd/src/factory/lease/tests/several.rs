use super::*;
use crate::factory::lease::issues::{IssuesRef, Joined, Removed};

fn git_calls(machine: &Machine) -> Vec<String> {
    let calls = fs::read_to_string(machine.at("calls")).unwrap_or_default();
    let _ = fs::remove_file(machine.at("calls"));
    let known = [
        "init",
        "config",
        "ls-remote",
        "cat-file",
        "fetch",
        "rev-parse",
        "hash-object",
        "commit-tree",
        "push",
        "update-ref",
        "gc",
    ];
    calls
        .lines()
        .filter_map(|line| {
            let (_, args) = line.split_once("| ")?;
            args.split(' ')
                .find(|word| known.contains(word))
                .map(str::to_owned)
        })
        .collect()
}

const STEP: Duration = Duration::from_secs(10);

const TAKE: [&str; 8] = [
    "ls-remote",
    "hash-object",
    "commit-tree",
    "push",
    "update-ref",
    "rev-parse",
    "cat-file",
    "gc",
];

const TO_A_TRACKER: &str =
    "this repo takes its issues from a tracker, because refs/factory/issues is there";
const TRACKER_LEASES_FRESH: &str =
    "waiting until every lease under refs/factory/leases/ has gone 3 minutes with no renewal";
const GITHUB_LEASE_FRESH: &str =
    "waiting until refs/factory/lease has gone 3 minutes with no renewal";
const ISSUES_GONE: &str =
    "refs/factory/issues is gone, so this project's tracker does not feed the repo";

fn other() -> TrackerIssues {
    TrackerIssues::new("https://other.example.com", "OPS").unwrap()
}

fn why(state: &LeaseState) -> &str {
    match state {
        LeaseState::Unknown { reason } => reason,
        other => panic!("not Unknown: {other:?}"),
    }
}

fn pass(machines: &[&Machine], by: Duration) {
    for machine in machines {
        machine.advance(by);
    }
}

struct Settings {
    issues: IssuesRef,
    fake: Arc<FakeClock>,
    marks: PathBuf,
}

impl Rig {
    fn github(&self) -> Machine {
        self.on(LeaseRef::GitHub)
    }

    fn tracker(&self, connection: Uuid) -> Machine {
        self.on(LeaseRef::Tracker(connection))
    }

    fn on(&self, on: LeaseRef) -> Machine {
        self.kind.set(Kind { on, settled: false });
        self.machine()
    }

    fn settled_tracker(&self, connection: Uuid) -> Machine {
        self.kind.set(Kind {
            on: LeaseRef::Tracker(connection),
            settled: true,
        });
        self.machine()
    }

    fn settings(&self) -> Settings {
        let (marks, wrapper) = self.wrapped();
        let fake = Arc::new(FakeClock::new());
        let secrets = MemorySecrets::default();
        secrets.set("github:tester", TOKEN).unwrap();
        let root = self.dir.path().to_path_buf();
        let source: AuthSource =
            Arc::new(move || GitAuth::for_login(&secrets, "tester", &root).ok());
        let issues = IssuesRef::new(
            self.remote.url(),
            source,
            fake.clone(),
            marks.with_extension("issues"),
        )
        .with_git(wrapper);
        Settings {
            issues,
            fake,
            marks,
        }
    }
}

fn lease_of(connection: Uuid) -> String {
    format!("refs/factory/leases/{connection}")
}

mod the_ref {
    use super::*;

    #[test]
    fn a_github_lease_and_a_connections_lease_each_name_their_own_ref() {
        let connection: Uuid = "7d1c2f0e-6c0b-4a4e-9a57-0d8c8b1f2a33".parse().unwrap();
        assert_eq!(LeaseRef::GitHub.name(), "refs/factory/lease");
        assert_eq!(
            LeaseRef::Tracker(connection).name(),
            "refs/factory/leases/7d1c2f0e-6c0b-4a4e-9a57-0d8c8b1f2a33"
        );
    }

    #[test]
    fn two_ids_are_held_at_once_and_neither_touches_the_other() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let (one, two) = (Uuid::new_v4(), Uuid::new_v4());
        let a = rig.settled_tracker(one);
        let b = rig.settled_tracker(two);
        let c = rig.settled_tracker(two);
        assert_eq!(a.tick(0), held(1));
        let first = rig.remote.sha_at(&lease_of(one));
        assert_eq!(b.tick(4), held(5));
        assert_eq!(rig.remote.sha_at(&lease_of(one)), first);
        assert_eq!(a.tick(0), held(1));
        assert_eq!((a.check(), b.check()), (Ok(1), Ok(5)));

        let second = rig.remote.sha_at(&lease_of(two));
        a.advance(RENEW_AFTER);
        assert_eq!(a.tick(0), held(1));
        assert_ne!(rig.remote.sha_at(&lease_of(one)), first);
        assert_eq!(rig.remote.sha_at(&lease_of(two)), second);

        let first = rig.remote.sha_at(&lease_of(one));
        assert_eq!(c.tick(0), b.held_by(5));
        c.advance(TAKE_OVER_AFTER);
        assert_eq!(c.tick(0), held(6));
        assert_eq!(rig.remote.sha_at(&lease_of(one)), first);
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        assert_eq!(rig.remote.sha_at(REF), None);
    }

    #[test]
    fn two_machines_with_one_id_have_one_holder() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let connection = Uuid::new_v4();
        let a = rig.settled_tracker(connection);
        let b = rig.settled_tracker(connection);
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        never_both(&a, &b);
    }

    #[test]
    fn a_push_whose_lease_another_machine_then_takes_gives_no_hold() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let connection = Uuid::new_v4();
        let a = rig.settled_tracker(connection);
        let b = rig.settled_tracker(connection);
        a.mark("after");
        let ticking = a.spawn_tick(0);
        wait_for(&a.at("landed"));
        rig.remote.delete(&lease_of(connection));
        assert_eq!(b.tick(0), held(1));
        a.mark("go");
        assert_eq!(answer(&ticking), b.held_by(1));
        assert!(a.check().is_err());
        assert_eq!(b.check(), Ok(1));
    }

    #[test]
    fn a_tracker_lease_the_rules_refuse_says_which_ref_could_not_be_pushed() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let connection = Uuid::new_v4();
        let a = rig.settled_tracker(connection);
        a.mark("reject");
        assert_eq!(
            why(&a.tick(0)),
            format!("{NOT_TAKEN} ({})", lease_of(connection))
        );
        rig.remote.put(&lease_of(connection), "somebody else's");
        a.tick(0);
        a.advance(TAKE_OVER_AFTER);
        assert_eq!(
            why(&a.tick(0)),
            format!("{NOT_PUSHED} ({})", lease_of(connection))
        );
    }
}

mod with_no_issues_ref {
    use super::*;

    #[test]
    fn a_take_a_renewal_a_look_and_a_take_over_run_the_git_calls_they_always_ran() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        let made = ["init", "config", "config", "config", "config"];
        assert_eq!(a.tick(0), held(1));
        assert_eq!(git_calls(&a), [&made[..], &TAKE[..]].concat());
        assert_eq!(a.tick(0), held(1));
        assert_eq!(git_calls(&a), ["ls-remote"]);
        a.advance(RENEW_AFTER);
        assert_eq!(a.tick(0), held(1));
        assert_eq!(git_calls(&a), TAKE);
        assert_eq!(b.tick(0), a.held_by(1));
        let watched = [
            "ls-remote",
            "cat-file",
            "fetch",
            "rev-parse",
            "cat-file",
            "rev-parse",
            "cat-file",
            "gc",
        ];
        assert_eq!(git_calls(&b), [&made[..], &watched[..]].concat());
        assert_eq!(b.tick(0), a.held_by(1));
        assert_eq!(git_calls(&b), ["ls-remote"]);
        b.advance(TAKE_OVER_AFTER);
        assert_eq!(b.tick(0), held(2));
        assert_eq!(
            git_calls(&b),
            [&["ls-remote", "update-ref", "gc"], &TAKE[1..]].concat()
        );
    }

    #[test]
    fn the_lease_commit_says_what_it_always_said() {
        let rig = Rig::new();
        let a = rig.machine();
        a.tick(0);
        let commit = git_text(&rig.remote.path, &["cat-file", "commit", &rig.remote.sha()]);
        assert_eq!(
            commit.split_once("\n\n").unwrap().1,
            lease_message(a.me, "1", "0").trim_end()
        );
    }
}

mod the_issues_ref {
    use super::*;

    #[test]
    fn it_is_made_with_the_trackers_address_and_scope() {
        let rig = Rig::new();
        let settings = rig.settings();
        assert_eq!(settings.issues.join(&linear()), Joined::Made);
        let sha = rig.remote.sha_at(ISSUES_REF).unwrap();
        let commit = git_text(&rig.remote.path, &["cat-file", "commit", &sha]);
        let message = commit.split_once("\n\n").unwrap().1;
        assert!(
            message.starts_with(
                "foundry issues\n\ntracker: https://roadmap.example.com\nscope: FAC\nmade: "
            ),
            "{message}"
        );
        assert_eq!(rig.remote.parents(&sha), 0);
    }

    #[test]
    fn one_that_says_the_same_is_joined_and_left_as_it_is() {
        let rig = Rig::new();
        assert_eq!(rig.settings().issues.join(&linear()), Joined::Made);
        let sha = rig.remote.sha_at(ISSUES_REF);
        let slash = TrackerIssues::new(" https://roadmap.example.com/ ", "FAC").unwrap();
        assert_eq!(rig.settings().issues.join(&slash), Joined::Same);
        assert_eq!(rig.remote.sha_at(ISSUES_REF), sha);
    }

    #[test]
    fn one_that_says_another_tracker_or_scope_is_refused_with_what_it_says() {
        let rig = Rig::new();
        let sha = rig.remote.put_issues(&linear());
        let scope = TrackerIssues::new("https://roadmap.example.com", "OPS").unwrap();
        for wanted in [other(), scope] {
            let joined = rig.settings().issues.join(&wanted);
            assert_eq!(
                joined,
                Joined::Another {
                    says: Some(linear())
                }
            );
        }
        assert_eq!(rig.remote.sha_at(ISSUES_REF), Some(sha));
        assert_eq!(
            linear().to_string(),
            "https://roadmap.example.com, scope FAC"
        );
    }

    #[test]
    fn one_foundryd_did_not_write_is_refused() {
        let rig = Rig::new();
        rig.remote.put(ISSUES_REF, "something else");
        assert_eq!(
            rig.settings().issues.join(&linear()),
            Joined::Another { says: None }
        );
    }

    #[test]
    fn two_that_make_it_at_once_leave_the_first_ones_words() {
        let rig = Rig::new();
        let settings = rig.settings();
        fs::write(settings.marks.join("hold"), "").unwrap();
        thread::scope(|scope| {
            let joining = scope.spawn(|| settings.issues.join(&linear()));
            wait_for(&settings.marks.join("pushing"));
            rig.remote.put_issues(&other());
            fs::write(settings.marks.join("go"), "").unwrap();
            assert_eq!(
                joining.join().unwrap(),
                Joined::Another {
                    says: Some(other())
                }
            );
        });
    }

    #[test]
    fn a_push_the_rules_refuse_says_the_refs_own_name() {
        let rig = Rig::new();
        let settings = rig.settings();
        fs::write(settings.marks.join("reject"), "").unwrap();
        let reason = "refs/factory/issues could not be pushed".to_owned();
        assert_eq!(
            settings.issues.join(&linear()),
            Joined::Failed {
                reason: reason.clone()
            }
        );
        assert_eq!(rig.remote.sha_at(ISSUES_REF), None);
        rig.remote.put_issues(&linear());
        assert_eq!(settings.issues.remove(), Removed::Failed { reason });
        assert!(rig.remote.sha_at(ISSUES_REF).is_some());
    }

    #[test]
    fn one_that_cannot_be_read_is_neither_joined_nor_removed() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let settings = rig.settings();
        fs::write(settings.marks.join("readfail"), "").unwrap();
        let reason = "refs/factory/issues could not be read".to_owned();
        assert_eq!(
            settings.issues.join(&linear()),
            Joined::Failed {
                reason: reason.clone()
            }
        );
        assert_eq!(settings.issues.remove(), Removed::Failed { reason });
        fs::remove_file(settings.marks.join("readfail")).unwrap();
        fs::write(settings.marks.join("fetchfail"), "").unwrap();
        assert!(matches!(
            settings.issues.join(&linear()),
            Joined::Failed { .. }
        ));
    }

    #[test]
    fn an_address_or_scope_that_cannot_be_written_down_is_refused() {
        for (address, scope) in [
            ("", "FAC"),
            ("https://a.example.com", " "),
            ("https://a.example.com\nscope: X", "FAC"),
            ("https://a.example.com", "FAC\nmade: x"),
            ("https://me:secret@a.example.com", "FAC"),
            ("https://a.example.com", &"x".repeat(501)),
        ] {
            assert!(
                TrackerIssues::new(address, scope).is_none(),
                "{address:?} {scope:?}"
            );
        }
    }

    #[test]
    fn it_is_not_removed_while_a_lease_under_the_trackers_is_fresh() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let (one, two) = (Uuid::new_v4(), Uuid::new_v4());
        rig.remote.put(&lease_of(one), "one");
        rig.remote.put(&lease_of(two), "two");
        let settings = rig.settings();
        let mut both = vec![lease_of(one), lease_of(two)];
        both.sort();
        assert_eq!(
            settings.issues.remove(),
            Removed::Fresh {
                leases: both.clone()
            }
        );
        settings.fake.advance(secs(170));
        rig.remote.put(&lease_of(two), "two, renewed");
        assert_eq!(settings.issues.remove(), Removed::Fresh { leases: both });
        settings.fake.advance(STEP);
        assert_eq!(
            settings.issues.remove(),
            Removed::Fresh {
                leases: vec![lease_of(two)]
            }
        );
        assert!(rig.remote.sha_at(ISSUES_REF).is_some());
        settings.fake.advance(secs(170));
        assert_eq!(settings.issues.remove(), Removed::Removed);
        assert_eq!(rig.remote.sha_at(ISSUES_REF), None);
        assert!(rig.remote.sha_at(&lease_of(one)).is_some());
        assert_eq!(settings.issues.remove(), Removed::Gone);
    }

    #[test]
    fn one_changed_under_a_removal_stays() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let settings = rig.settings();
        fs::write(settings.marks.join("hold"), "").unwrap();
        thread::scope(|scope| {
            let removing = scope.spawn(|| settings.issues.remove());
            wait_for(&settings.marks.join("pushing"));
            let remade = rig.remote.put_issues(&linear());
            fs::write(settings.marks.join("go"), "").unwrap();
            assert!(matches!(removing.join().unwrap(), Removed::Failed { .. }));
            assert_eq!(rig.remote.sha_at(ISSUES_REF), Some(remade));
        });
    }
}

mod a_github_project {
    use super::*;

    #[test]
    fn stops_when_the_issues_ref_is_there_in_the_one_read_it_always_made() {
        let rig = Rig::new();
        let a = rig.github();
        assert_eq!(a.tick(0), held(1));
        let lease = rig.remote.sha_at(REF);
        rig.remote.put_issues(&linear());
        git_calls(&a);
        a.advance(RENEW_AFTER);
        assert_eq!(why(&a.tick(0)), TO_A_TRACKER);
        assert_eq!(git_calls(&a), ["ls-remote"]);
        assert!(a.check().is_err());
        a.advance(TAKE_OVER_AFTER);
        assert_eq!(why(&a.tick(0)), TO_A_TRACKER);
        assert_eq!(rig.remote.sha_at(REF), lease);
    }

    #[test]
    fn a_repo_with_only_the_issues_ref_reads_as_having_no_lease() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let a = rig.github();
        assert_eq!(why(&a.tick(0)), TO_A_TRACKER);
        assert!(a.lease.shared.state().seen.is_none());
        assert_eq!(rig.remote.sha_at(REF), None);
        rig.remote.delete(ISSUES_REF);
        assert_eq!(a.tick(0), held(1));
    }

    #[test]
    fn starts_after_the_ref_is_removed_only_when_every_tracker_lease_has_gone_quiet() {
        let rig = Rig::new();
        let (one, two) = (Uuid::new_v4(), Uuid::new_v4());
        rig.remote.put(&lease_of(one), "one");
        rig.remote.put(&lease_of(two), "two");
        let a = rig.github();
        assert_eq!(why(&a.tick(0)), TRACKER_LEASES_FRESH);
        a.advance(secs(170));
        rig.remote.put(&lease_of(two), "two, renewed");
        assert_eq!(why(&a.tick(0)), TRACKER_LEASES_FRESH);
        a.advance(STEP);
        assert_eq!(why(&a.tick(0)), TRACKER_LEASES_FRESH);
        a.advance(secs(169));
        assert_eq!(why(&a.tick(0)), TRACKER_LEASES_FRESH);
        assert_eq!(rig.remote.sha_at(REF), None);
        a.advance(secs(1));
        assert_eq!(a.tick(0), held(1));
    }

    #[test]
    fn a_restart_or_a_watcher_beside_old_tracker_leases_does_not_wait_again() {
        let rig = Rig::new();
        rig.remote.put(&lease_of(Uuid::new_v4()), "one");
        let a = rig.github();
        a.tick(0);
        a.advance(TAKE_OVER_AFTER);
        assert_eq!(a.tick(0), held(1));
        let again = rig.machine_as(a.me);
        assert_eq!(again.tick(0), held(1));
        assert_eq!(rig.github().tick(0), a.held_by(1));
        rig.remote.put(&lease_of(Uuid::new_v4()), "two");
        assert_eq!(why(&again.tick(0)), TRACKER_LEASES_FRESH);
        assert!(again.check().is_err());
        assert_eq!(why(&rig.machine_as(a.me).tick(0)), TRACKER_LEASES_FRESH);
    }

    #[test]
    fn a_push_that_starts_180_seconds_after_its_read_gives_no_hold() {
        for (late, holds) in [(secs(179), true), (TAKE_OVER_AFTER, false)] {
            let rig = Rig::new();
            let fake = Arc::new(FakeClock::new());
            let calls: Arc<Mutex<Option<PathBuf>>> = Arc::default();
            let secrets = MemorySecrets::default();
            secrets.set("github:tester", TOKEN).unwrap();
            let root = rig.dir.path().to_path_buf();
            let (clock, watched) = (fake.clone(), calls.clone());
            *rig.source.borrow_mut() = Some(Arc::new(move || {
                let mut calls = lock(&watched);
                let written = calls
                    .as_ref()
                    .and_then(|calls| fs::read_to_string(calls).ok())
                    .is_some_and(|calls| calls.contains("commit-tree"));
                if written {
                    *calls = None;
                    clock.advance(late);
                }
                GitAuth::for_login(&secrets, "tester", &root).ok()
            }));
            let a = rig.machine_with(MachineId::random(), fake.clone(), fake, true);
            *lock(&calls) = Some(a.at("calls"));
            assert_eq!(a.tick(0) == held(1), holds);
            assert_eq!(a.check().is_ok(), holds);
            assert!(rig.remote.sha_at(REF).is_some());
            a.advance(RENEW_AFTER);
            assert_eq!(a.tick(0), held(1));
        }
    }

    #[test]
    fn a_refused_renewal_does_not_give_back_the_hold_once_the_issues_ref_is_there() {
        let rig = Rig::new();
        let a = rig.github();
        assert_eq!(a.tick(0), held(1));
        let before = rig.remote.sha_at(REF);
        a.advance(RENEW_AFTER);
        a.mark("hold");
        a.mark("reject");
        let ticking = a.spawn_tick(0);
        wait_for(&a.at("pushing"));
        rig.remote.put_issues(&linear());
        a.mark("go");
        assert_eq!(why(&answer(&ticking)), TO_A_TRACKER);
        assert!(a.check().is_err());
        assert_eq!(rig.remote.sha_at(REF), before);
    }

    #[test]
    fn a_list_of_refs_too_long_to_read_whole_is_a_failed_read() {
        let rig = Rig::new();
        let a = rig.github();
        a.mark("flood");
        assert_eq!(why(&a.tick(0)), NOT_READ);
        assert!(a.check().is_err());
        assert!(!git_calls(&a).contains(&"push".to_owned()));
        assert_eq!(rig.remote.sha_at(REF), None);

        let made = rig.remote.put_issues(&linear());
        let settings = rig.settings();
        fs::write(settings.marks.join("flood"), "").unwrap();
        assert_eq!(
            settings.issues.remove(),
            Removed::Failed {
                reason: "refs/factory/issues could not be read".into()
            }
        );
        assert_eq!(rig.remote.sha_at(ISSUES_REF), Some(made));
    }

    #[test]
    fn a_failed_read_keeps_the_hold_and_says_the_lease_could_not_be_read() {
        let rig = Rig::new();
        let a = rig.github();
        a.tick(0);
        rig.remote.put_issues(&linear());
        a.mark("readfail");
        a.advance(secs(110));
        assert_eq!(a.tick(0), held(1));
        a.advance(STEP);
        assert_eq!(why(&a.tick(0)), NOT_READ);
    }
}

mod a_tracker_project {
    use super::*;

    #[test]
    fn waits_a_full_take_over_time_when_the_github_lease_is_gone() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let connection = Uuid::new_v4();
        let a = rig.tracker(connection);
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
        a.advance(secs(179));
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
        assert_eq!(rig.remote.sha_at(&lease_of(connection)), None);
        a.advance(secs(1));
        assert_eq!(a.tick(0), held(1));
    }

    #[test]
    fn a_renewed_github_lease_starts_the_wait_again() {
        let rig = Rig::new();
        rig.remote.put(REF, "one");
        rig.remote.put_issues(&linear());
        let a = rig.tracker(Uuid::new_v4());
        a.tick(0);
        a.advance(secs(170));
        rig.remote.put(REF, "two");
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
        a.advance(secs(179));
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
        a.advance(secs(1));
        assert_eq!(a.tick(0), held(1));
        rig.remote.put(REF, "a Foundry that does not look");
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
        assert!(a.check().is_err());
    }

    #[test]
    fn stops_when_the_issues_ref_is_gone_or_says_another() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let a = rig.settled_tracker(Uuid::new_v4());
        assert_eq!(a.tick(0), held(1));
        rig.remote.put_issues(&other());
        assert_eq!(
            why(&a.tick(0)),
            "refs/factory/issues names another tracker: https://other.example.com, scope OPS"
        );
        assert!(a.check().is_err());
        rig.remote.put(ISSUES_REF, "something else");
        assert_eq!(
            why(&a.tick(0)),
            "refs/factory/issues holds a commit foundryd did not write"
        );
        rig.remote.delete(ISSUES_REF);
        assert_eq!(why(&a.tick(0)), ISSUES_GONE);
        rig.remote.put_issues(&linear());
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
    }

    #[test]
    fn stops_while_what_the_issues_ref_says_cannot_be_read() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let a = rig.settled_tracker(Uuid::new_v4());
        assert_eq!(a.tick(0), held(1));
        rig.remote.put_issues(&linear());
        a.mark("fetchfail");
        assert_eq!(why(&a.tick(0)), "refs/factory/issues could not be read");
        assert!(a.check().is_err());
        a.unmark("fetchfail");
        assert_eq!(why(&a.tick(0)), GITHUB_LEASE_FRESH);
    }

    #[test]
    fn a_restart_or_a_watcher_does_not_wait_again() {
        let rig = Rig::new();
        rig.remote.put(REF, "old");
        rig.remote.put_issues(&linear());
        let connection = Uuid::new_v4();
        let a = rig.tracker(connection);
        a.tick(0);
        a.advance(TAKE_OVER_AFTER);
        assert_eq!(a.tick(0), held(1));
        let again = rig.machine_as(a.me);
        assert_eq!(again.tick(0), held(1));
        assert_eq!(rig.tracker(connection).tick(0), a.held_by(1));
        let refs = git_text(&again.dir, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs, lease_of(connection));
    }

    #[test]
    fn a_push_it_cannot_confirm_gives_no_new_hold() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let a = rig.settled_tracker(Uuid::new_v4());
        a.mark("after");
        let ticking = a.spawn_tick(0);
        wait_for(&a.at("landed"));
        a.mark("readfail");
        a.mark("go");
        assert!(!matches!(answer(&ticking), LeaseState::Held { .. }));
        assert!(a.check().is_err());
        a.unmark("after");
        a.unmark("readfail");
        assert_eq!(a.tick(0), held(1));
    }
}

mod the_race {
    use super::*;

    #[test]
    fn a_tracker_that_joins_over_a_github_holder_never_acts_beside_it() {
        for cut_off in [false, true] {
            let rig = Rig::new();
            let g = rig.github();
            assert_eq!(g.tick(0), held(1));
            assert_eq!(rig.settings().issues.join(&linear()), Joined::Made);
            let t = rig.tracker(Uuid::new_v4());
            if cut_off {
                g.mark("readfail");
            } else {
                assert_eq!(why(&g.tick(0)), TO_A_TRACKER);
            }
            let mut waited = Duration::ZERO;
            while t.check().is_err() {
                assert!(waited <= secs(200), "the tracker never started");
                t.tick(0);
                never_both(&g, &t);
                g.tick(0);
                never_both(&g, &t);
                pass(&[&g, &t], STEP);
                waited += STEP;
                never_both(&g, &t);
            }
            assert_eq!(waited, secs(190));
        }
    }

    #[test]
    fn a_github_push_in_flight_while_a_tracker_joins_is_waited_out() {
        for late in [false, true] {
            let rig = Rig::new();
            let g = rig.github();
            let t = rig.tracker(Uuid::new_v4());
            g.mark("hold");
            let taking = g.spawn_tick(0);
            wait_for(&g.at("pushing"));
            assert_eq!(rig.settings().issues.join(&linear()), Joined::Made);
            assert_eq!(why(&t.tick(0)), GITHUB_LEASE_FRESH);
            let apart = if late { TAKE_OVER_AFTER } else { secs(20) };
            pass(&[&g, &t], apart);
            if late {
                assert_eq!(t.tick(0), held(1));
            }
            g.mark("go");
            let taken = answer(&taking);
            assert_eq!(taken == held(1), !late, "{taken:?}");
            never_both(&g, &t);
            for _ in 0..13 {
                t.tick(0);
                never_both(&g, &t);
                pass(&[&g, &t], STEP);
            }
            assert_eq!(why(&g.tick(0)), TO_A_TRACKER);
        }
    }

    #[test]
    fn a_github_project_that_starts_after_a_removal_never_acts_beside_a_tracker() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let t = rig.settled_tracker(Uuid::new_v4());
        let g = rig.github();
        assert_eq!(t.tick(0), held(1));
        assert_eq!(why(&g.tick(0)), TO_A_TRACKER);
        rig.remote.delete(ISSUES_REF);
        t.mark("readfail");
        let mut waited = Duration::ZERO;
        while g.check().is_err() {
            assert!(waited <= secs(200), "GitHub never started");
            g.tick(0);
            never_both(&g, &t);
            t.tick(0);
            never_both(&g, &t);
            pass(&[&g, &t], STEP);
            waited += STEP;
            never_both(&g, &t);
        }
        t.unmark("readfail");
        assert_eq!(why(&t.tick(0)), ISSUES_GONE);
    }

    #[test]
    fn a_tracker_push_in_flight_while_the_ref_is_removed_gives_it_no_hold() {
        for (marker, at) in [("hold", "pushing"), ("after", "landed")] {
            let rig = Rig::new();
            rig.remote.put_issues(&linear());
            let t = rig.settled_tracker(Uuid::new_v4());
            let g = rig.github();
            assert_eq!(why(&g.tick(0)), TO_A_TRACKER);
            t.mark(marker);
            let joining = t.spawn_tick(0);
            wait_for(&t.at(at));
            let settings = rig.settings();
            let removed = settings.issues.remove();
            if marker == "hold" {
                assert_eq!(removed, Removed::Removed);
                assert_eq!(g.tick(0), held(1));
            } else {
                assert!(matches!(removed, Removed::Fresh { .. }));
                rig.remote.delete(ISSUES_REF);
                assert_eq!(why(&g.tick(0)), TRACKER_LEASES_FRESH);
            }
            t.mark("go");
            assert_eq!(why(&answer(&joining)), ISSUES_GONE);
            assert!(t.check().is_err());
            never_both(&g, &t);
            assert_eq!(why(&t.tick(0)), ISSUES_GONE);
        }
    }

    #[test]
    fn a_ref_removed_and_made_again_between_two_looks_starts_the_trackers_wait_again() {
        let rig = Rig::new();
        rig.remote.put_issues(&linear());
        let t = rig.settled_tracker(Uuid::new_v4());
        t.tick(0);
        rig.remote.delete(ISSUES_REF);
        assert_eq!(rig.settings().issues.join(&linear()), Joined::Made);
        assert_eq!(why(&t.tick(0)), GITHUB_LEASE_FRESH);
        assert!(t.check().is_err());
    }
}
