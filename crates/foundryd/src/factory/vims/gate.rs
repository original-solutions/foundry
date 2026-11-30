//! A gate's workspace on Vims (P2c, V6 and V14, "How a run maps": `create`, one commit, and
//! "Source key").
//!
//! A gate is a fresh workspace made with `vims new <source key> --egress closed`, from the key
//! the round's record holds for its gates: the gate template's, or the build template's own when
//! the project names none. Pull request code never runs beside a GitHub token, so before any of
//! it runs the gate's steps are, in order:
//!
//! 1. `grant`: a read-only grant, `workspace turn-grant put --turn gate --read-only <connection>
//!    --for 10m`, on the first connection `vims connection list` gives whose provider is GitHub;
//! 2. `fetch`: the head commit fetched through it;
//! 3. `ungrant`: the grant taken away, and seen gone: Vims's answer to the removal, or its
//!    operation seen finished, says so;
//! 4. `checkout`: the commit checked out with no branch.
//!
//! Then each `provision` command (`provision:<i>`) and each `gate` command (`gate:<i>`) of the
//! default branch's `.dw/config.yml`, as the coordinator read it through `gh api`, never the
//! file in the checkout. The first exit code that is not 0 is the gate's result. A create, grant,
//! fetch, removal of the grant or checkout that fails is a gate that could not run, as in P2.
//!
//! What is here is what only a Vims gate needs: the grant's words, the commands of the fetch and
//! the checkout, the gate's steps, and the tail of a command that failed. The worker drives them.

#[cfg(test)]
mod tests {
    use foundry_proto::state::TerminalState;

    use super::*;
    use crate::factory::config::Limits;
    use crate::factory::gate::{self, GateResult, RAN_TOO_LONG};

    fn connection(id: &str, provider: Option<&str>) -> Connection {
        Connection {
            id: id.into(),
            provider: provider.map(str::to_owned),
            name: None,
        }
    }

    fn config(provision: &[&str], gate: &[&str]) -> ProjectConfig {
        let strs = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        ProjectConfig {
            instructors: strs(&["tom"]),
            base: "main".into(),
            provision: strs(provision),
            gate: strs(gate),
            required_checks: Vec::new(),
            gate_in_ci: false,
            limits: Limits {
                minutes: 180,
                gate_retries: 2,
                checks_minutes: 30,
                interruption_resumes: 2,
            },
            owner_set: false,
        }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_grant_names_the_first_github_connection() {
        let list = [
            connection("conn_slack", Some("slack")),
            connection("conn_none", None),
            connection("conn_gh", Some("GitHub")),
            connection("conn_gh2", Some("github")),
        ];
        assert_eq!(github_connection(&list).unwrap().id, "conn_gh");
        assert!(github_connection(&list[..2]).is_none());
        assert!(github_connection(&[]).is_none());
    }

    #[test]
    fn only_a_full_commit_id_is_a_commit() {
        assert!(is_commit(&"a".repeat(40)));
        assert!(is_commit(&"0".repeat(64)));
        for bad in [
            "main",
            "",
            &"a".repeat(39),
            &"A".repeat(40),
            &"g".repeat(40),
            &format!("-{}", "a".repeat(39)),
        ] {
            assert!(!is_commit(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_fetch_and_the_checkout_name_the_commit_after_dashes_with_hooks_off() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            fetch_command(sha),
            format!("git -c core.hooksPath=/dev/null fetch --quiet --no-tags -- origin '{sha}'")
        );
        assert_eq!(
            checkout_command(sha),
            format!("git -c core.hooksPath=/dev/null switch --quiet --detach -- '{sha}'")
        );
    }

    #[test]
    fn the_commands_are_split_only_when_they_are_the_config_s_provision_then_gate() {
        let both = config(&["make deps", "npm ci"], &["make test"]);
        assert_eq!(
            provisions(&strings(&["make deps", "npm ci", "make test"]), &both),
            Some(2)
        );
        assert_eq!(
            provisions(&strings(&["make test"]), &config(&[], &["make test"])),
            Some(0)
        );
        for other in [
            strings(&["make deps", "make test"]),
            strings(&["make deps", "npm ci", "make test", "more"]),
            strings(&["npm ci", "make deps", "make test"]),
            Vec::new(),
        ] {
            assert_eq!(provisions(&other, &both), None, "{other:?}");
        }
    }

    #[test]
    fn the_steps_are_the_grant_s_round_the_fetch_then_the_checkout_and_each_command() {
        assert_eq!(
            steps(3, 1),
            [
                Step::Create,
                Step::Grant,
                Step::Fetch,
                Step::Ungrant,
                Step::Checkout,
                Step::Provision(1),
                Step::Gate(1),
                Step::Gate(2),
            ]
        );
        assert_eq!(steps(0, 0).len(), 5);
        assert_eq!(steps(1, 4).last(), Some(&Step::Provision(1)));
        assert_eq!(command_at(&Step::Fetch, 1), Some(0));
        assert_eq!(command_at(&Step::Checkout, 1), Some(1));
        assert_eq!(command_at(&Step::Provision(1), 1), Some(2));
        assert_eq!(command_at(&Step::Gate(2), 1), Some(4));
        assert_eq!(command_at(&Step::Grant, 1), None);
        for step in [
            Step::Create,
            Step::Grant,
            Step::Fetch,
            Step::Ungrant,
            Step::Checkout,
        ] {
            assert!(before_commands(&step), "{step}");
        }
        assert!(!before_commands(&Step::Provision(1)));
        assert!(!before_commands(&Step::Gate(1)));
    }

    #[test]
    fn a_failed_command_s_tail_is_read_as_the_fleet_s_with_the_command_named() {
        let commands = strings(&["make deps", "make test"]);
        let tail = failed_tail("make test", 3, "FAIL: widgets");
        assert_eq!(
            gate::result(TerminalState::Exited, Some(3), &tail, &commands),
            GateResult::Failed {
                command: Some("make test".into()),
                how: "exit code 3".into(),
                output: "FAIL: widgets\n".into(),
            }
        );
        let tail = failed_tail("make deps", 124, "");
        let GateResult::Failed { command, how, .. } =
            gate::result(TerminalState::Exited, Some(124), &tail, &commands)
        else {
            panic!("failed");
        };
        assert_eq!(command.as_deref(), Some("make deps"));
        assert_eq!(how, RAN_TOO_LONG);
    }
}
