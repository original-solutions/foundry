//! The idempotency key of each `vims` call that makes or changes something (P2c, "Keys").
//!
//! A key is made only from the run, which names the repo, the workspace's role and round, the
//! step and the attempt, so a new lease holder can work out every key the one before it could
//! have sent. It reads `foundry:<run>:<role>:<step>:<attempt>`, for example
//! `foundry:trilogy-care__tc-supplier-portal-v2__1680__2:build:provision:3:1`. The attempt is
//! last and is a number, so no two calls share a key even when a step carries an operation id.
//! Vims takes only a key matching `^[A-Za-z0-9:._-]{8,128}$`. P2c "Keys" says when a key names its
//! run, or a cancel its operation id, by `h` and the first 32 hex digits of its SHA-256.

use std::collections::BTreeMap;
use std::fmt;

use foundry_proto::factory::RunId;

/// A workspace's role in its run, and its round: the one type a `host_run` record stores, so the
/// role a new lease holder reads back names the key the old holder built.
pub use foundry_proto::factory::WorkspaceRole as Role;

/// One step done to a workspace. Anything done more than once to one workspace has its count in
/// the step, so no two actions share a key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// `vims new`: `create`.
    Create,
    /// The fetch of the repo: `fetch`.
    Fetch,
    /// The checkout of the branch or commit: `checkout`.
    Checkout,
    /// The i-th `provision` command: `provision:<i>`.
    Provision(usize),
    /// The i-th `gate` command: `gate:<i>`.
    Gate(usize),
    /// The body written for turn n: `body:<n>`.
    Body(u32),
    /// The launch of turn n: `turn:<n>`.
    Turn(u32),
    /// The gate's read-only grant: `grant`.
    Grant,
    /// The grant taken away: `ungrant`.
    Ungrant,
    /// The workspace's k-th pause: `pause:<k>`.
    Pause(u32),
    /// The workspace's k-th start: `start:<k>`.
    Start(u32),
    /// The cancel of an operation: `cancel:<operation>`.
    Cancel(String),
    /// The end of turn n: `end-turn:<n>`.
    EndTurn(u32),
    /// `vims stop`: `stop`.
    Stop,
    /// `vims remove`: `remove`.
    Remove,
    Skills,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Create => f.write_str("create"),
            Step::Fetch => f.write_str("fetch"),
            Step::Checkout => f.write_str("checkout"),
            Step::Provision(i) => write!(f, "provision:{i}"),
            Step::Gate(i) => write!(f, "gate:{i}"),
            Step::Body(n) => write!(f, "body:{n}"),
            Step::Turn(n) => write!(f, "turn:{n}"),
            Step::Grant => f.write_str("grant"),
            Step::Ungrant => f.write_str("ungrant"),
            Step::Pause(k) => write!(f, "pause:{k}"),
            Step::Start(k) => write!(f, "start:{k}"),
            Step::Cancel(operation) => write!(f, "cancel:{operation}"),
            Step::EndTurn(n) => write!(f, "end-turn:{n}"),
            Step::Stop => f.write_str("stop"),
            Step::Remove => f.write_str("remove"),
            Step::Skills => f.write_str("skills"),
        }
    }
}

impl Step {
    /// The step a name written by [`Step`]'s `Display` names, as a record holds it: `None` for
    /// any other text. The one reader of those names, so the two cannot drift apart.
    pub fn parse(name: &str) -> Option<Step> {
        let plain = match name {
            "create" => Some(Step::Create),
            "fetch" => Some(Step::Fetch),
            "checkout" => Some(Step::Checkout),
            "grant" => Some(Step::Grant),
            "ungrant" => Some(Step::Ungrant),
            "stop" => Some(Step::Stop),
            "remove" => Some(Step::Remove),
            "skills" => Some(Step::Skills),
            _ => None,
        };
        if plain.is_some() {
            return plain;
        }
        let (kind, rest) = name.split_once(':')?;
        if kind == "cancel" {
            return (!rest.is_empty()).then(|| Step::Cancel(rest.to_owned()));
        }
        let n: u32 = rest.parse().ok()?;
        let i = || usize::try_from(n).ok();
        match kind {
            "provision" => Some(Step::Provision(i()?)),
            "gate" => Some(Step::Gate(i()?)),
            "body" => Some(Step::Body(n)),
            "turn" => Some(Step::Turn(n)),
            "pause" => Some(Step::Pause(n)),
            "start" => Some(Step::Start(n)),
            "end-turn" => Some(Step::EndTurn(n)),
            _ => None,
        }
    }
}

/// The idempotency key of `step` on the workspace of `role` in `run`, at `attempt` (the first
/// is 1). The run names the repo, the issue and the run's own attempt.
pub fn key(run: &RunId, role: Role, step: &Step, attempt: u32) -> String {
    let joined = |run: &dyn fmt::Display, step: &dyn fmt::Display, attempt: u32| {
        format!("{ROOT}{SEPARATOR}{run}{SEPARATOR}{role}{SEPARATOR}{step}{SEPARATOR}{attempt}")
    };
    let run_hashed = hashed(&run.to_string());
    let step_hashed = match step {
        Step::Cancel(operation) => format!("cancel{SEPARATOR}{}", hashed(operation)),
        other => other.to_string(),
    };
    let forms: [(&dyn fmt::Display, &dyn fmt::Display); 3] =
        [(run, step), (run, &step_hashed), (&run_hashed, step)];
    let (run, step) = forms
        .into_iter()
        .find(|(run, step)| accepted(&joined(*run, *step, u32::MAX)))
        .unwrap_or((&run_hashed, &step_hashed));
    joined(run, step, attempt)
}

pub const ROOT: &str = "foundry";
pub const SEPARATOR: char = ':';
const LONGEST: usize = 128;

pub fn accepted(key: &str) -> bool {
    (8..=LONGEST).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'_' | b'-'))
}

fn hashed(text: &str) -> String {
    format!("h{}", &crate::factory::text::sha256(text)[..32])
}

pub(super) fn attempt_held(attempts: &BTreeMap<String, u32>, step: &impl fmt::Display) -> u32 {
    attempts.get(&step.to_string()).copied().unwrap_or(1)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::factory::RunId;

    use super::*;

    fn run() -> RunId {
        RunId::new("Trilogy-Care/tc-supplier-portal-v2", 1680, 2).unwrap()
    }

    fn build(step: Step) -> String {
        key(&run(), Role::Build, &step, 1)
    }

    #[test]
    fn every_step_reads_back_from_the_name_it_is_written_as() {
        for step in [
            Step::Create,
            Step::Fetch,
            Step::Checkout,
            Step::Provision(2),
            Step::Gate(3),
            Step::Body(4),
            Step::Turn(5),
            Step::Grant,
            Step::Ungrant,
            Step::Pause(6),
            Step::Start(7),
            Step::Cancel("op_1".into()),
            Step::EndTurn(8),
            Step::Stop,
            Step::Remove,
            Step::Skills,
        ] {
            assert_eq!(Step::parse(&step.to_string()), Some(step.clone()), "{step}");
        }
        for name in [
            "", "turn", "turn:", "turn:x", "end-turn", "start:-1", "nope:1",
        ] {
            assert_eq!(Step::parse(name), None, "{name}");
        }
    }

    const RUN: &str = "trilogy-care__tc-supplier-portal-v2__1680__2";

    #[test]
    fn create() {
        assert_eq!(build(Step::Create), format!("foundry:{RUN}:build:create:1"));
    }

    #[test]
    fn fetch() {
        assert_eq!(build(Step::Fetch), format!("foundry:{RUN}:build:fetch:1"));
    }

    #[test]
    fn checkout() {
        assert_eq!(
            build(Step::Checkout),
            format!("foundry:{RUN}:build:checkout:1")
        );
    }

    #[test]
    fn provision_carries_the_command_s_number() {
        assert_eq!(
            build(Step::Provision(3)),
            format!("foundry:{RUN}:build:provision:3:1")
        );
    }

    #[test]
    fn gate_carries_the_command_s_number() {
        assert_eq!(
            key(&run(), Role::Gate(1), &Step::Gate(2), 1),
            format!("foundry:{RUN}:g1:gate:2:1")
        );
    }

    #[test]
    fn body_carries_the_turn() {
        assert_eq!(
            build(Step::Body(2)),
            format!("foundry:{RUN}:build:body:2:1")
        );
    }

    #[test]
    fn turn_carries_its_number() {
        assert_eq!(
            build(Step::Turn(1)),
            format!("foundry:{RUN}:build:turn:1:1")
        );
    }

    #[test]
    fn grant() {
        assert_eq!(
            key(&run(), Role::Gate(2), &Step::Grant, 1),
            format!("foundry:{RUN}:g2:grant:1")
        );
    }

    #[test]
    fn ungrant() {
        assert_eq!(
            key(&run(), Role::Gate(2), &Step::Ungrant, 1),
            format!("foundry:{RUN}:g2:ungrant:1")
        );
    }

    #[test]
    fn pause_carries_its_count() {
        assert_eq!(
            build(Step::Pause(2)),
            format!("foundry:{RUN}:build:pause:2:1")
        );
    }

    #[test]
    fn start_carries_its_count() {
        assert_eq!(
            build(Step::Start(1)),
            format!("foundry:{RUN}:build:start:1:1")
        );
    }

    #[test]
    fn cancel_carries_the_operation() {
        assert_eq!(
            build(Step::Cancel("op_8f2k".into())),
            format!("foundry:{RUN}:build:cancel:op_8f2k:1")
        );
    }

    #[test]
    fn end_turn_carries_the_turn() {
        assert_eq!(
            build(Step::EndTurn(3)),
            format!("foundry:{RUN}:build:end-turn:3:1")
        );
    }

    #[test]
    fn stop() {
        assert_eq!(build(Step::Stop), format!("foundry:{RUN}:build:stop:1"));
    }

    #[test]
    fn remove() {
        assert_eq!(build(Step::Remove), format!("foundry:{RUN}:build:remove:1"));
    }

    #[test]
    fn skills() {
        assert_eq!(build(Step::Skills), format!("foundry:{RUN}:build:skills:1"));
    }

    #[test]
    fn each_role_and_round_is_its_own() {
        let keys: Vec<String> = [
            Role::Build,
            Role::Gate(1),
            Role::Gate(2),
            Role::Resume(1),
            Role::Feedback(1),
        ]
        .into_iter()
        .map(|role| key(&run(), role, &Step::Create, 1))
        .collect();
        assert_eq!(
            keys,
            [
                format!("foundry:{RUN}:build:create:1"),
                format!("foundry:{RUN}:g1:create:1"),
                format!("foundry:{RUN}:g2:create:1"),
                format!("foundry:{RUN}:r1:create:1"),
                format!("foundry:{RUN}:f1:create:1"),
            ]
        );
    }

    #[test]
    fn the_attempt_is_last() {
        assert_eq!(
            key(&run(), Role::Build, &Step::Create, 3),
            format!("foundry:{RUN}:build:create:3")
        );
    }

    #[test]
    fn the_repo_and_the_run_are_in_the_key() {
        let other_issue = RunId::new("Trilogy-Care/tc-supplier-portal-v2", 1681, 2).unwrap();
        let other_attempt = RunId::new("Trilogy-Care/tc-supplier-portal-v2", 1680, 3).unwrap();
        let other_repo = RunId::new("Trilogy-Care/tc-people", 1680, 2).unwrap();
        let mine = key(&run(), Role::Build, &Step::Create, 1);
        for other in [other_issue, other_attempt, other_repo] {
            assert_ne!(key(&other, Role::Build, &Step::Create, 1), mine);
        }
    }

    mod vims_rule {
        use foundry_proto::factory::RunId;

        use super::super::*;

        #[test]
        fn accepted_is_the_rule_vims_was_probed_with() {
            let eight = "foundry1";
            assert!(accepted(eight));
            assert!(accepted(&"a".repeat(128)));
            assert!(accepted("foundry:a.b_c-D9"));
            assert!(!accepted(&eight[..7]));
            assert!(!accepted(&"a".repeat(129)));
            for refused in ['/', '=', '+', '~', '@', ' ', 'é'] {
                let key = format!("foundry:{refused}:1");
                assert!(!accepted(&key), "{key}");
            }
        }

        fn longest_run() -> RunId {
            let repo = format!("{}/{}", "o".repeat(39), "r".repeat(100));
            RunId::new(&repo, u64::MAX, u32::MAX).unwrap()
        }

        fn every_step_at_its_longest() -> Vec<Step> {
            let steps = vec![
                Step::Create,
                Step::Fetch,
                Step::Checkout,
                Step::Provision(usize::MAX),
                Step::Gate(usize::MAX),
                Step::Body(u32::MAX),
                Step::Turn(u32::MAX),
                Step::Grant,
                Step::Ungrant,
                Step::Pause(u32::MAX),
                Step::Start(u32::MAX),
                Step::Cancel("op_01M8WM7A34HVNK2R3VWJFTFB53".into()),
                Step::EndTurn(u32::MAX),
                Step::Stop,
                Step::Remove,
                Step::Skills,
            ];
            for step in &steps {
                match step {
                    Step::Create
                    | Step::Fetch
                    | Step::Checkout
                    | Step::Provision(_)
                    | Step::Gate(_)
                    | Step::Body(_)
                    | Step::Turn(_)
                    | Step::Grant
                    | Step::Ungrant
                    | Step::Pause(_)
                    | Step::Start(_)
                    | Step::Cancel(_)
                    | Step::EndTurn(_)
                    | Step::Stop
                    | Step::Remove
                    | Step::Skills => {}
                }
            }
            steps
        }

        fn every_role_at_its_longest() -> Vec<Role> {
            let roles = vec![
                Role::Build,
                Role::Gate(u32::MAX),
                Role::Resume(u32::MAX),
                Role::Feedback(u32::MAX),
            ];
            for role in &roles {
                match role {
                    Role::Build | Role::Gate(_) | Role::Resume(_) | Role::Feedback(_) => {}
                }
            }
            roles
        }

        #[test]
        fn the_longest_key_of_every_step_and_role_is_one_vims_accepts() {
            for role in every_role_at_its_longest() {
                for step in every_step_at_its_longest() {
                    let key = key(&longest_run(), role, &step, u32::MAX);
                    assert!(accepted(&key), "{key} ({} chars)", key.len());
                }
            }
        }

        #[test]
        fn a_cancel_of_an_operation_id_vims_would_not_take_in_a_key_names_it_by_its_hash() {
            let long = format!("op_{}", "x".repeat(200));
            for operation in [long.as_str(), "op/1", "op=1", "op 1", "opé1"] {
                let step = Step::Cancel(operation.to_owned());
                for role in every_role_at_its_longest() {
                    for run in [longest_run(), RunId::new("acme/widgets", 7, 1).unwrap()] {
                        let first = key(&run, role, &step, 1);
                        let last = key(&run, role, &step, u32::MAX);
                        assert!(accepted(&first), "{first}");
                        assert!(accepted(&last), "{last}");
                        assert_eq!(base(&first), base(&last));
                    }
                }
            }
            let run = RunId::new("acme/widgets", 7, 1).unwrap();
            let cancel =
                |operation: &str| key(&run, Role::Build, &Step::Cancel(operation.to_owned()), 1);
            assert_eq!(
                cancel("op/1"),
                format!(
                    "foundry:acme__widgets__7__1:build:cancel:{}:1",
                    hashed("op/1")
                )
            );
            assert_ne!(cancel("op/1"), cancel("op/2"));
            assert_eq!(
                cancel("op_01M8WM7A34HVNK2R3VWJFTFB53"),
                "foundry:acme__widgets__7__1:build:cancel:op_01M8WM7A34HVNK2R3VWJFTFB53:1"
            );
        }

        #[test]
        fn a_key_too_long_for_vims_names_its_run_by_the_hash_of_the_run_id() {
            let run = RunId::new(&format!("{}/{}", "o".repeat(39), "r".repeat(100)), 7, 1).unwrap();
            assert_eq!(
                key(&run, Role::Build, &Step::Create, 1),
                "foundry:h8cb18f4bd20c3796587ff9ee3276beb5:build:create:1"
            );
        }

        fn run_of(repo: usize) -> RunId {
            RunId::new(&format!("o/{}", "r".repeat(repo)), 7, 1).unwrap()
        }

        fn base(key: &str) -> &str {
            key.rsplit_once(SEPARATOR).unwrap().0
        }

        #[test]
        fn every_attempt_of_one_step_names_its_run_the_same_way() {
            let run = run_of(96);
            assert_eq!(
                format!("foundry:{run}:build:create:9").len(),
                128,
                "a key of 128 at attempt 9 and 129 at attempt 10"
            );
            let at = |attempt| key(&run, Role::Build, &Step::Create, attempt);
            assert_eq!(base(&at(9)), base(&at(10)));
            assert_eq!(base(&at(1)), base(&at(u32::MAX)));
        }

        #[test]
        fn a_run_whose_longest_attempt_fits_is_named_in_full_and_one_longer_by_its_hash() {
            let fits = run_of(87);
            let longest = key(&fits, Role::Build, &Step::Create, u32::MAX);
            assert_eq!(longest.len(), 128);
            assert_eq!(longest, format!("foundry:{fits}:build:create:4294967295"));
            assert_eq!(
                key(&fits, Role::Build, &Step::Create, 1),
                format!("foundry:{fits}:build:create:1")
            );
            let over = run_of(88);
            let first = key(&over, Role::Build, &Step::Create, 1);
            let named = base(&first)
                .strip_prefix("foundry:h")
                .and_then(|rest| rest.strip_suffix(":build:create"))
                .unwrap_or_else(|| panic!("{first}"));
            assert_eq!(named.len(), 32);
            assert!(
                named
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert!(accepted(&first), "{first}");
            let last = key(&over, Role::Build, &Step::Create, u32::MAX);
            assert_eq!(base(&first), base(&last));
            assert!(accepted(&last), "{last}");
        }

        #[test]
        fn a_key_that_fits_keeps_its_run_id() {
            let run = RunId::new("acme/widgets", 7, 1).unwrap();
            assert_eq!(
                key(&run, Role::Gate(2), &Step::Provision(3), 4),
                "foundry:acme__widgets__7__1:g2:provision:3:4"
            );
        }
    }
}
