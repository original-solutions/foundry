#[cfg(test)]
mod tests {
    use super::{NOT_BOUND_CODE, Unbound, check, does_not_exist, not_a_draft};
    use crate::factory::github::{Mergeable, PullRequest};
    use crate::factory::runs::progress::Seen;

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
        assert_eq!(NOT_BOUND_CODE, "pr-not-bound");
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
