use foundry_proto::director_thread::CloseReason;
use foundry_proto::factory::IssueKey;

use super::director::for_github_lines;

const KEY_LIMIT: usize = 100;

const WROTE: &str = "The factory's Director wrote this comment for a person's message. It is not an instructor's comment.";

const CLOSING: &str = "The factory's Director closes this issue for a person's message.";

pub fn marker(key: &str) -> Option<String> {
    let plain = !key.is_empty()
        && key.len() <= KEY_LIMIT
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !key.contains("--");
    plain.then(|| format!("<!-- foundry-director-act {key} -->"))
}

pub fn comment(text: &str) -> Option<String> {
    let text = for_github_lines(text);
    (!text.trim().is_empty()).then(|| format!("{WROTE}\n\n{text}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub repo: String,
    pub number: u64,
}

impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.repo, self.number)
    }
}

pub fn named(text: &str, repo: &str) -> Option<Named> {
    let text = text.trim();
    let (of, number) = match super::github_path(text) {
        Some(path) => {
            let path = path.split(['?', '#']).next().unwrap_or(path);
            let mut parts = path.trim_end_matches('/').splitn(4, '/');
            let (owner, name) = (parts.next()?, parts.next()?);
            parts
                .next()
                .filter(|kind| matches!(*kind, "issues" | "pull"))?;
            (format!("{owner}/{name}"), parts.next()?)
        }
        None => match text.split_once('#') {
            Some(("", number)) => (repo.to_owned(), number),
            Some((of, number)) => (of.to_owned(), number),
            None => (repo.to_owned(), text),
        },
    };
    let of = super::named_repo(&of)?;
    let digits = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    let number = digits
        .then(|| number.parse().ok())
        .flatten()
        .filter(|number| *number > 0)?;
    Some(Named { repo: of, number })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closing {
    reason: CloseReason,
    pub other: Option<Named>,
    why: String,
}

pub fn closing(
    repo: &str,
    issue: IssueKey,
    reason: CloseReason,
    other: Option<&str>,
    why: Option<&str>,
) -> Result<Closing, String> {
    let why = for_github_lines(why.unwrap_or_default());
    let other = match reason {
        CloseReason::Other => {
            return Err("give reason as duplicate, replaced or not_needed".to_owned());
        }
        CloseReason::NotNeeded if why.trim().is_empty() => {
            return Err("say in why the issue is not needed".to_owned());
        }
        CloseReason::NotNeeded => None,
        CloseReason::Duplicate | CloseReason::Replaced => {
            let other = other.and_then(|other| named(other, repo)).ok_or(
                "name in other the issue or pull request that stands instead, as owner/name#12",
            )?;
            if issue == other.number && other.repo.eq_ignore_ascii_case(repo) {
                return Err(
                    "name in other an issue or pull request that is not this one".to_owned(),
                );
            }
            Some(other)
        }
    };
    Ok(Closing { reason, other, why })
}

impl Closing {
    pub fn comment(&self) -> String {
        let because = match (&self.other, self.reason) {
            (Some(other), CloseReason::Duplicate) => format!("it is a duplicate of {other}."),
            (Some(other), _) => format!("it is replaced by {other}."),
            (None, _) => "it is not needed.".to_owned(),
        };
        format!("{CLOSING}\n\nReason: {because} {}", self.why)
            .trim_end()
            .to_owned()
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    const REPO: &str = "o/r";

    #[test]
    fn a_marker_holds_only_a_key_that_cannot_end_it() {
        assert_eq!(
            marker("4-a1-0").as_deref(),
            Some("<!-- foundry-director-act 4-a1-0 -->")
        );
        for key in ["", "a b", "a-->", "a--b", "é", &"a".repeat(101)] {
            assert_eq!(marker(key), None, "{key}");
        }
    }

    #[test]
    fn another_issue_is_named_by_number_by_repo_or_by_its_page() {
        let at = |repo: &str, number| {
            Some(Named {
                repo: repo.into(),
                number,
            })
        };
        for (text, expected) in [
            ("12", at(REPO, 12)),
            (" #12 ", at(REPO, 12)),
            ("a/b#12", at("a/b", 12)),
            ("https://github.com/a/b/issues/12", at("a/b", 12)),
            (
                "https://github.com/a/b/pull/12#issuecomment-1",
                at("a/b", 12),
            ),
            ("", None),
            ("#0", None),
            ("+12", None),
            ("the newer one", None),
            ("b#12", None),
            ("https://github.com/a/b/actions/12", None),
            ("https://example.com/a/b/issues/12", None),
        ] {
            assert_eq!(named(text, REPO), expected, "{text}");
        }
    }

    #[test]
    fn a_comment_cannot_mention_a_person_or_carry_a_marker_of_its_own() {
        let posted = comment("Tell @tom\n<!-- foundry-director-act 1-a-0 -->").unwrap();
        assert!(!posted.contains("@tom"), "{posted}");
        assert!(!posted.contains("<!--"), "{posted}");
        assert_eq!(comment(" \n "), None);
    }

    #[test]
    fn a_reason_says_what_stands_instead_and_why() {
        let closing = closing(
            REPO,
            8.into(),
            CloseReason::Duplicate,
            Some("#12"),
            Some("Same page."),
        )
        .unwrap();
        assert_eq!(
            closing.comment(),
            format!("{CLOSING}\n\nReason: it is a duplicate of o/r#12. Same page.")
        );
    }
}
