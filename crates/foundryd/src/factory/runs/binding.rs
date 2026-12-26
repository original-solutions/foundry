use super::Stop;
use super::progress::Seen;
use crate::factory::github::PullRequest;
use crate::factory::messages::prepare_session_text;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unbound {
    pub(super) public: String,
    pub(super) detail: Option<String>,
}

impl Unbound {
    pub(super) fn stop(self) -> Stop {
        Stop {
            reason: self.public,
            detail: self.detail,
            ..Stop::default()
        }
    }
}

fn reported_but(pr: u64, what: &str) -> String {
    format!("the session reported PR #{pr} but {what}")
}

fn plain(pr: u64, what: &str) -> Unbound {
    Unbound {
        public: reported_but(pr, what),
        detail: None,
    }
}

pub(super) fn does_not_exist(pr: u64) -> Unbound {
    plain(pr, "it does not exist")
}

pub(super) fn not_a_draft(pr: u64) -> Unbound {
    plain(pr, "it is not a draft")
}

pub(super) fn check(
    pull: Option<&PullRequest>,
    pr: u64,
    base: &str,
    seen: &Seen,
) -> Option<Unbound> {
    let Some(pull) = pull else {
        return Some(does_not_exist(pr));
    };
    if pull.cross_repository {
        return Some(plain(pr, "it comes from a fork"));
    }
    if pull.base_ref != base {
        let run_base = prepare_session_text(base);
        return Some(Unbound {
            public: reported_but(pr, &format!("its base is not the base branch {run_base}")),
            detail: Some(reported_but(
                pr,
                &format!(
                    "its base {} is not the base branch {run_base}",
                    prepare_session_text(&pull.base_ref)
                ),
            )),
        });
    }
    let branches: Vec<&str> = seen
        .last_branch
        .iter()
        .chain(&seen.resumed_from)
        .chain(&seen.launch_resumed_from)
        .chain(&seen.bound_branches)
        .map(String::as_str)
        .collect();
    if branches.is_empty() {
        return Some(plain(pr, "the session has no branch"));
    }
    if !branches.contains(&pull.head_ref.as_str()) {
        return Some(Unbound {
            public: reported_but(pr, "its branch is not this session's branch"),
            detail: Some(reported_but(
                pr,
                &format!(
                    "its branch {} is not this session's branch",
                    prepare_session_text(&pull.head_ref)
                ),
            )),
        });
    }
    None
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::{Unbound, check, does_not_exist, not_a_draft};
    use crate::factory::github::{MergeState, Mergeable, PullRequest};
    use crate::factory::runs::progress::Seen;
    use crate::factory::runs::{Stop, StuckCode};

    fn pull(head: &str, base: &str, cross: bool) -> PullRequest {
        PullRequest {
            number: 12,
            is_draft: true,
            open: true,
            merged: false,
            head_ref: head.into(),
            cross_repository: cross,
            base_ref: base.into(),
            head_sha: "abc123".into(),
            mergeable: Mergeable::Mergeable,
            merge_state: MergeState::Clean,
            created_at: "2026-12-01T00:00:00Z".into(),
        }
    }

    fn on(branch: &str) -> Seen {
        Seen {
            last_branch: Some(branch.into()),
            ..Seen::default()
        }
    }

    fn plain(public: &str) -> Option<Unbound> {
        Some(Unbound {
            public: public.into(),
            detail: None,
        })
    }

    #[test]
    fn the_stuck_code_is_pr_not_bound() {
        assert_eq!(StuckCode::PrNotBound.as_str(), "pr-not-bound");
    }

    #[test]
    fn no_pull_request_does_not_exist() {
        assert_eq!(
            check(None, 12, "main", &on("issue-12")),
            plain("the session reported PR #12 but it does not exist")
        );
        assert_eq!(
            Some(does_not_exist(12)),
            plain("the session reported PR #12 but it does not exist")
        );
    }

    #[test]
    fn a_pull_request_that_is_not_a_draft_is_said_so() {
        assert_eq!(
            Some(not_a_draft(12)),
            plain("the session reported PR #12 but it is not a draft")
        );
    }

    #[test]
    fn a_fork_is_not_bound() {
        assert_eq!(
            check(
                Some(&pull("issue-12", "main", true)),
                12,
                "main",
                &on("issue-12")
            ),
            plain("the session reported PR #12 but it comes from a fork")
        );
    }

    #[test]
    fn another_base_is_named_in_the_detail_only() {
        let unbound = check(
            Some(&pull("issue-12", "develop", false)),
            12,
            "main",
            &on("issue-12"),
        )
        .unwrap();
        assert_eq!(
            unbound.public,
            "the session reported PR #12 but its base is not the base branch main"
        );
        assert!(!unbound.public.contains("develop"));
        assert_eq!(
            unbound.detail.as_deref(),
            Some("the session reported PR #12 but its base develop is not the base branch main")
        );
    }

    #[test]
    fn a_run_with_no_branch_is_not_bound() {
        assert_eq!(
            check(
                Some(&pull("issue-12", "main", false)),
                12,
                "main",
                &Seen::default()
            ),
            plain("the session reported PR #12 but the session has no branch")
        );
    }

    #[test]
    fn a_head_on_none_of_the_run_branches_is_named_in_the_detail_only() {
        let unbound = check(
            Some(&pull("someone/else", "main", false)),
            12,
            "main",
            &on("issue-12"),
        )
        .unwrap();
        assert_eq!(
            unbound.public,
            "the session reported PR #12 but its branch is not this session's branch"
        );
        assert!(!unbound.public.contains("someone/else"));
        assert_eq!(
            unbound.detail.as_deref(),
            Some(
                "the session reported PR #12 but its branch someone/else is not this session's branch"
            )
        );
    }

    #[test]
    fn a_stop_keeps_the_detail_beside_the_public_reason() {
        let unbound = check(
            Some(&pull("someone/else", "main", false)),
            12,
            "main",
            &on("issue-12"),
        )
        .unwrap();
        assert_eq!(
            unbound.stop(),
            Stop {
                reason: "the session reported PR #12 but its branch is not this session's branch"
                    .into(),
                detail: Some(
                    "the session reported PR #12 but its branch someone/else is not this session's branch"
                        .into()
                ),
                ..Stop::default()
            }
        );
    }

    #[test]
    fn a_head_on_the_last_branch_binds() {
        let pull = pull("issue-12", "main", false);
        assert_eq!(check(Some(&pull), 12, "main", &on("issue-12")), None);
    }

    #[test]
    fn a_head_on_the_branch_the_run_resumed_from_binds() {
        let pull = pull("old-12", "main", false);
        let seen = Seen {
            resumed_from: Some("old-12".into()),
            ..on("issue-12")
        };
        assert_eq!(check(Some(&pull), 12, "main", &seen), None);
    }

    #[test]
    fn a_head_on_the_branch_a_launch_resumed_from_binds() {
        let pull = pull("launched-12", "main", false);
        let seen = Seen {
            launch_resumed_from: Some("launched-12".into()),
            ..Seen::default()
        };
        assert_eq!(check(Some(&pull), 12, "main", &seen), None);
    }

    #[test]
    fn a_head_on_a_branch_the_run_bound_binds() {
        let pull = pull("bound-12", "main", false);
        let seen = Seen {
            bound_branches: vec!["first-12".into(), "bound-12".into()],
            ..Seen::default()
        };
        assert_eq!(check(Some(&pull), 12, "main", &seen), None);
    }
}
