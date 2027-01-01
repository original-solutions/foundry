use foundry_proto::factory::IssueKey;

use super::github::{InstructorComment, InstructorComments, IssueHost, IssueText, TrackerError};
use super::messages::{BODY_LIMIT, Message, head_bytes, one_line};
use super::text::{layout, named_block};

const TITLE_LIMIT: usize = 1000;
const AUTHOR_LIMIT: usize = 200;
const JOIN: &str = "\n\n";
const BODY_CUT: &str =
    "The factory cut this body to fit its message. Read the rest at the address above.";
const COMMENT_CUT: &str =
    "The factory cut this comment to fit its message. Read the rest at the address above.";

pub fn keeps_claimed_text(issue: IssueKey) -> bool {
    issue.plain().is_none()
}

pub struct RunIssue<'a> {
    host: &'a dyn IssueHost,
    repo: &'a str,
    issue: IssueKey,
}

impl<'a> RunIssue<'a> {
    pub fn new(host: &'a dyn IssueHost, repo: &'a str, issue: IssueKey) -> Self {
        Self { host, repo, issue }
    }

    pub fn text(&self) -> Result<IssueText, TrackerError> {
        self.host.issue_text(self.repo, self.issue)
    }

    pub fn claimed(&self) -> Result<Option<IssueText>, TrackerError> {
        if !keeps_claimed_text(self.issue) {
            return Ok(None);
        }
        self.text().map(Some)
    }

    pub fn edited_since_claim(&self) -> Result<bool, TrackerError> {
        let Some(claimed) = self.claimed()? else {
            return Ok(false);
        };
        let live = self.host.issue(self.repo, self.issue)?;
        Ok(live.title != claimed.title || live.body != claimed.body)
    }

    pub fn comments(&self, instructors: &[String]) -> Result<InstructorComments, TrackerError> {
        self.host
            .instructor_comments(self.repo, self.issue, instructors)
    }

    pub fn for_brief(
        &self,
        instructors: &[String],
        hide: impl Fn(&str) -> String,
    ) -> Result<Option<IssueSection>, TrackerError> {
        let Some(text) = self.claimed()? else {
            return Ok(None);
        };
        let comments = self.comments(instructors)?.comments;
        Ok(Some(IssueSection::new(text, comments, hide)))
    }
}

pub struct IssueSection {
    head: String,
    body: String,
    comments: Vec<(String, String)>,
}

impl IssueSection {
    fn new(
        text: IssueText,
        comments: Vec<InstructorComment>,
        hide: impl Fn(&str) -> String,
    ) -> Self {
        let line = |text: &str, max| one_line(&hide(text), max).trim().to_owned();
        let head = format!(
            "## The issue\n\nKey: {key}\nAddress: {address}\nTitle: {title}\n\nThis issue is not on GitHub. The pull request names the key {key} and the address above, and has no `Closes` line. The body and the comments below are the issue's own text, each in a fence.",
            key = text.key,
            address = line(&text.address, TITLE_LIMIT),
            title = line(&text.title, TITLE_LIMIT),
        );
        let comments = comments
            .into_iter()
            .map(|comment| {
                (
                    format!("### Comment by {}", line(&comment.author, AUTHOR_LIMIT)),
                    layout(&hide(&comment.body)),
                )
            })
            .collect();
        Self {
            head,
            body: layout(&hide(&text.body)),
            comments,
        }
    }

    pub fn within(&self, room: usize) -> String {
        let blocks = self
            .comments
            .iter()
            .map(|(heading, text)| block(heading, text));
        let whole: Vec<String> = [self.head.clone(), block("### Body", &self.body)]
            .into_iter()
            .chain(blocks)
            .collect();
        let whole = whole.join(JOIN);
        if whole.len() <= room {
            return whole;
        }
        let rest = room.saturating_sub(self.head.len() + JOIN.len());
        let body = block("### Body", &self.body);
        let for_comments = rest.saturating_sub(body.len()).max(rest / 2);
        let comments = self.newest_comments(for_comments);
        let taken: usize = comments.iter().map(|text| text.len() + JOIN.len()).sum();
        let body = cut_block("### Body", &self.body, BODY_CUT, rest.saturating_sub(taken));
        let mut parts = vec![self.head.clone()];
        parts.extend(body);
        parts.extend(comments);
        parts.join(JOIN)
    }

    fn newest_comments(&self, room: usize) -> Vec<String> {
        let note = left_out(self.comments.len()).len() + JOIN.len();
        let mut left = room.saturating_sub(note);
        let mut kept: Vec<String> = Vec::new();
        for (heading, text) in self.comments.iter().rev() {
            let whole = block(heading, text);
            let fits = whole.len() + JOIN.len() <= left;
            let shown = match (fits, kept.is_empty()) {
                (true, _) => Some(whole),
                (false, true) => {
                    cut_block(heading, text, COMMENT_CUT, left.saturating_sub(JOIN.len()))
                }
                (false, false) => None,
            };
            let Some(shown) = shown else {
                break;
            };
            left = left.saturating_sub(shown.len() + JOIN.len());
            kept.push(shown);
        }
        let dropped = self.comments.len() - kept.len();
        if dropped > 0 && note <= room {
            kept.push(left_out(dropped));
        }
        kept.reverse();
        kept
    }

    pub fn added_to(&self, message: Message) -> Message {
        let body = message.body.unwrap_or_default();
        let room = BODY_LIMIT.saturating_sub(body.len() + JOIN.len());
        Message::new(message.line, format!("{body}{JOIN}{}", self.within(room)))
    }

    pub fn room(&self, limit: usize) -> usize {
        self.within(limit).len() + JOIN.len()
    }
}

fn left_out(comments: usize) -> String {
    let them = match comments {
        1 => "1 older comment".to_owned(),
        more => format!("{more} older comments"),
    };
    format!(
        "[The factory left out {them} that instruct, to fit its message. Read the issue at the address above.]"
    )
}

fn block(heading: &str, text: &str) -> String {
    format!("{heading}\n\n{}", named_block("text", text))
}

fn cut_block(heading: &str, text: &str, note: &str, room: usize) -> Option<String> {
    let whole = block(heading, text);
    if whole.len() <= room {
        return Some(whole);
    }
    let cut = |max: usize| {
        let kept = head_bytes(text, max);
        format!("{}\n\n[{note}]", block(heading, kept))
    };
    if cut(0).len() > room {
        return None;
    }
    let (mut fits, mut over) = (0, text.len() + 1);
    while over - fits > 1 {
        let middle = fits + (over - fits) / 2;
        if cut(middle).len() <= room {
            fits = middle;
        } else {
            over = middle;
        }
    }
    Some(cut(fits))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
