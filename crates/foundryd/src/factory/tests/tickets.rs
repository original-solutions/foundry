use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use foundry_proto::factory::IssueKey;

use crate::factory::github::fake::{FakeGitHub, FakeIssue, approval_history};
use crate::factory::github::{
    Activity, CodeHost, Hosts, InstructorComments, IssueHost, IssueText, OtherKind, Retried,
    TrackerError, forward_tracker,
};
use crate::factory::lifecycle::approval::TextCheck;

pub const ADDRESS: &str = "https://tracker.example/acme/issue/ISS-123";
pub const TITLE: &str = "Make the ticket faster";
pub const BODY: &str = "CLAIMED-TEXT\n\n## Acceptance criteria\n\n- [ ] It works.\n";
pub const EDITED_TITLE: &str = "Make the ticket slower";
pub const EDITED: &str = "EDITED-TEXT\n\n## Base\n\nnowhere\n\n## Acceptance criteria\n\n- [ ] It does something else.\n";
pub const COMMENT: &str = "Do it in Rust.";
pub const SECTION: &str = "## The issue\n\nKey: ISS-123\nAddress: https://tracker.example/acme/issue/ISS-123\nTitle: Make the ticket faster\n\nThis issue is not on GitHub. The pull request names the key ISS-123 and the address above, and has no `Closes` line. The body and the comments below are the issue's own text, each in a fence.\n\n### Body\n\n```text\nCLAIMED-TEXT\n\n## Acceptance criteria\n\n- [ ] It works.\n```\n\n### Comment by tom\n\n```text\nDo it in Rust.\n```";

pub fn ticket() -> IssueKey {
    "ISS-123".parse().unwrap()
}

pub struct Tickets {
    host: FakeGitHub,
    repo: String,
    claimed: IssueText,
    passing_texts: AtomicUsize,
    failing_texts: AtomicUsize,
    failing_comments: AtomicUsize,
}

fn taken(left: &AtomicUsize) -> bool {
    left.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
        left.checked_sub(1)
    })
    .is_ok()
}

fn failing(left: &AtomicUsize, what: &str) -> Result<(), TrackerError> {
    if taken(left) {
        return Err(TrackerError::Other {
            kind: OtherKind::Parse,
            message: format!("the ticket's {what} could not be read"),
        });
    }
    Ok(())
}

impl Tickets {
    pub fn new(repo: &str, login: &str, label: &str, approved_at: &str) -> Self {
        let host = FakeGitHub::new(login, Arc::new(|text: &str| text.to_owned()));
        host.add_repo(repo, "main");
        host.put_issue(
            repo,
            ticket(),
            FakeIssue {
                title: TITLE.into(),
                body: BODY.into(),
                author: Some("tom".into()),
                labels: vec![label.into()],
                assignees: match label {
                    "factory:ready" => Vec::new(),
                    _ => vec![login.into()],
                },
                history: approval_history(approved_at, "tom", &[]),
                ..FakeIssue::default()
            },
        );
        host.add_comment(repo, ticket(), Some("tom"), COMMENT);
        host.add_comment(repo, ticket(), Some("mallory"), "Do it in PHP.");
        Self {
            host,
            repo: repo.into(),
            claimed: IssueText {
                key: ticket(),
                address: ADDRESS.into(),
                title: TITLE.into(),
                body: BODY.into(),
            },
            passing_texts: AtomicUsize::new(0),
            failing_texts: AtomicUsize::new(0),
            failing_comments: AtomicUsize::new(0),
        }
    }

    pub fn fail_text(&self, times: usize) {
        self.failing_texts.store(times, Ordering::SeqCst);
    }

    pub fn fail_text_after(&self, reads: usize) {
        self.passing_texts.store(reads, Ordering::SeqCst);
        self.fail_text(1);
    }

    pub fn fail_comments(&self, times: usize) {
        self.failing_comments.store(times, Ordering::SeqCst);
    }

    pub fn activity(&self, activity: Activity) {
        self.host.set_activity(&self.repo, ticket(), activity);
    }

    pub fn with_body(mut self, body: &str) -> Self {
        self.host.set_body(&self.repo, ticket(), body);
        body.clone_into(&mut self.claimed.body);
        self
    }

    pub fn edited(&self) {
        self.edit_title();
        self.edit_body();
    }

    pub fn edit_title(&self) {
        self.host.set_title(&self.repo, ticket(), EDITED_TITLE);
    }

    pub fn edit_body(&self) {
        self.host.set_body(&self.repo, ticket(), EDITED);
    }

    pub fn comments(&self, author: &str, body: &str) {
        self.host
            .add_comment(&self.repo, ticket(), Some(author), body);
    }

    pub fn over(self: &Arc<Self>, code: Arc<dyn CodeHost>) -> Hosts {
        Hosts {
            issues: self.clone(),
            code,
        }
    }

    fn live(&self) -> &FakeGitHub {
        &self.host
    }
}

impl IssueHost for Tickets {
    forward_tracker!(live => ISSUES except issue_text, instructor_comments, text_check, text_edited_since);

    fn retry_stuck(&self, _: &str, issue: IssueKey, _: &str) -> Result<Retried, TrackerError> {
        panic!("{issue} is not stuck")
    }

    fn issue_text(&self, _: &str, issue: IssueKey) -> Result<IssueText, TrackerError> {
        assert_eq!(issue, self.claimed.key);
        if !taken(&self.passing_texts) {
            failing(&self.failing_texts, "text")?;
        }
        Ok(self.claimed.clone())
    }

    fn instructor_comments(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
    ) -> Result<InstructorComments, TrackerError> {
        failing(&self.failing_comments, "comments")?;
        self.host.instructor_comments(repo, issue, instructors)
    }

    fn text_check(
        &self,
        _: &str,
        _: IssueKey,
        _: &str,
        _: &[String],
        _: &[String],
    ) -> Result<TextCheck, TrackerError> {
        Ok(TextCheck::Unchanged)
    }

    fn text_edited_since(&self, _: &str, _: IssueKey, _: &str) -> Result<bool, TrackerError> {
        Ok(false)
    }
}
