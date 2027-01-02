use std::collections::BTreeMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::comment::{Detail, Sheet, closing, plain, stale, thread, thread_marker};
use super::finding::State;
use super::run::Reviewed;
use super::state::{Kept, Past, Unread, blocks_without, fixed, joined_to, read};
use crate::factory::github::read::{FindingThread, gh_pages};
use crate::factory::github::write::issue_comments;
use crate::factory::github::{Gh, Hider, IssueComment, Poster, TrackerError, as_posted_body};
use crate::factory::pull_url;
use crate::factory::review::{POSTED_HANDED_OFF, POSTED_MARKER};
use crate::factory::text::{for_comment, is_commit_id, reason_line};
use crate::review_prompts::Prompts;
use crate::secrets::{if_read, is_login, redact};
use crate::workspaces::{ReviewSettle, SETTLED_BY};

const MOST_CHARS: usize = 65_536;
const REASON_CHARS: usize = 4_000;
const SITES_TRIED: usize = 3;
const NOT_THIS_REVIEW: &str =
    "settled: the review started again, and this is not one of its threads";

pub struct PullRequest<'a, G: Gh + ?Sized> {
    pub gh: &'a G,
    pub repo: &'a str,
    pub number: u64,
    pub poster: &'a Poster,
    pub hider: Hider,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Posted {
    pub url: String,
    pub moved: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Seen {
    pub past: Past,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Failure {
    Moved,
    Superseded,
    HandedOff,
    DoesNotFit,
    Corrupt(String),
    Secrets,
    GitHub { again: bool, why: String },
}

impl fmt::Display for Failure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Moved => {
                out.write_str("the pull request moved during the review, so nothing was posted")
            }
            Failure::Superseded => {
                out.write_str("a newer round is already posted, so nothing was posted")
            }
            Failure::HandedOff => out.write_str(
                "the review's state no longer fits in its comment, so a person takes over",
            ),
            Failure::DoesNotFit => out.write_str(
                "the open and settled findings, with the titles of the fixed ones and the names of personas and binary files, do not fit in one comment, so a person takes over",
            ),
            Failure::Corrupt(why) => write!(out, "the review's comment cannot be read: {why}"),
            Failure::Secrets => {
                out.write_str("the secrets to hide could not be read, so nothing was posted")
            }
            Failure::GitHub { why, .. } => write!(out, "GitHub: {why}"),
        }
    }
}

impl std::error::Error for Failure {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Thread {
    pub id: u64,
    pub epoch: String,
    pub finding: String,
    pub body: String,
    pub closed: bool,
    path: String,
    line: Option<u32>,
}

impl Thread {
    fn is_of(&self, one: &Kept, now: &Past, past: &Past) -> bool {
        let id = &one.earlier.id;
        self.epoch == now.epoch
            && self.finding == *id
            && !self.body.ends_with(NOT_THIS_REVIEW)
            && (past.findings.iter().any(|known| known.earlier.id == *id) || self.is_at(one))
    }

    fn is_at(&self, one: &Kept) -> bool {
        let sites = &one.earlier.finding.sites;
        sites
            .iter()
            .any(|site| site.path == self.path && Some(site.first) == self.line)
    }
}

#[derive(Deserialize)]
struct Row {
    id: u64,
    user: Option<Author>,
    body: String,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    line: Option<u32>,
}

#[derive(Deserialize)]
struct Author {
    login: String,
}

impl<G: Gh + ?Sized> PullRequest<'_, G> {
    pub fn read(&self, settles: &[ReviewSettle]) -> Result<Past, Failure> {
        let mut past = self.seen()?.past;
        direct(&mut past, settles);
        Ok(past)
    }

    pub fn seen(&self) -> Result<Seen, Failure> {
        let comments = self.comments()?;
        let (mut past, url) = match self.own(&comments) {
            Some(own) => (
                read(&own.body).map_err(|why| self.unread(why))?,
                Some(self.url(own.id)),
            ),
            None => (Past::default(), None),
        };
        self.settle(&mut past, &comments)?;
        past.last_comment = comments
            .iter()
            .map(|one| one.id)
            .max()
            .unwrap_or(0)
            .max(past.last_comment);
        Ok(Seen { past, url })
    }

    fn url(&self, id: u64) -> String {
        format!("{}#issuecomment-{id}", pull_url(self.repo, self.number))
    }

    pub fn after(
        &self,
        head: &str,
        reviewed: &Reviewed,
        prompts: &Prompts,
        past: &Past,
    ) -> Result<Past, Failure> {
        let mut now = past.after(head, reviewed, prompts);
        now.findings = self.hidden(&now.findings)?;
        Ok(now)
    }

    pub fn threads(&self) -> Result<Vec<Thread>, Failure> {
        let args = args([
            "api",
            &format!(
                "repos/{}/pulls/{}/comments?per_page=100",
                self.repo, self.number
            ),
            "--paginate",
        ]);
        let rows: Vec<Row> = gh_pages(self.gh, &args, "the review comments of a pull request")
            .map_err(|error| self.failed(&error))?;
        Ok(rows
            .into_iter()
            .filter(|row| row.in_reply_to_id.is_none())
            .filter(|row| self.is_ours(row.user.as_ref().map(|user| user.login.as_str())))
            .filter_map(|row| {
                let FindingThread {
                    epoch, id, ended, ..
                } = FindingThread::read(&row.body)?;
                Some(Thread {
                    id: row.id,
                    epoch,
                    finding: id,
                    body: as_posted_body(&row.body),
                    closed: ended,
                    path: row.path,
                    line: row.line,
                })
            })
            .collect())
    }

    pub fn post(
        &self,
        head: &str,
        reviewed: &Reviewed,
        prompts: &Prompts,
        past: &Past,
    ) -> Result<Posted, Failure> {
        let now = self.after(head, reviewed, prompts, past)?;
        let sheet = self.hidden(&Sheet::of(&now, reviewed, prompts))?;
        let comments = self.comments()?;
        let own = self.own(&comments);
        if let Some(own) = own.filter(|own| holds(&own.body, &now)) {
            let marked = stale(&as_posted_body(&own.body)).filter(|body| fits(body));
            return self.look_again(own.id, head, marked.as_deref());
        }
        let there = match own.map(|own| read(&own.body)) {
            None => (0, String::new()),
            Some(Ok(there)) => (there.round, there.head),
            Some(Err(why)) => return Err(self.unread(why)),
        };
        if there != (past.round, past.head.clone()) {
            return Err(Failure::Superseded);
        }
        if !self.head()?.eq_ignore_ascii_case(head) {
            return Err(Failure::Moved);
        }
        if own.is_some() && self.body(&sheet, &[], &now, false)?.is_none() {
            return Err(Failure::DoesNotFit);
        }
        let unthreaded = self.write_threads(&now, past, head, reviewed)?;
        let Some(body) = self.body(&sheet, &unthreaded, &now, false)? else {
            if own.is_none() {
                self.write_comment(None, &handed_off())?;
            }
            return Err(Failure::DoesNotFit);
        };
        let marked = self.body(&sheet, &unthreaded, &now, true)?;
        let id = self.write_comment(own.map(|own| own.id), &body)?;
        self.look_again(id, head, marked.as_deref())
    }

    fn comments(&self) -> Result<Vec<IssueComment>, Failure> {
        issue_comments(self.gh, self.repo, self.number).map_err(|error| self.failed(&error))
    }

    fn is_ours(&self, author: Option<&str>) -> bool {
        author.is_some_and(|author| author.eq_ignore_ascii_case(&self.poster.login))
    }

    fn own<'c>(&self, comments: &'c [IssueComment]) -> Option<&'c IssueComment> {
        comments
            .iter()
            .filter(|one| {
                self.is_ours(one.author.as_deref()) && one.body.starts_with(POSTED_MARKER)
            })
            .min_by_key(|one| one.id)
    }

    fn settle(&self, past: &mut Past, comments: &[IssueComment]) -> Result<(), Failure> {
        let open: Vec<String> = past
            .findings
            .iter()
            .filter(|one| one.earlier.state == State::Open)
            .map(|one| one.earlier.id.clone())
            .collect();
        let mut comments: Vec<&IssueComment> = comments
            .iter()
            .filter(|one| one.id > past.last_comment && !self.is_ours(one.author.as_deref()))
            .collect();
        comments.sort_by_key(|one| std::cmp::Reverse(one.id));
        let mut writers = BTreeMap::new();
        for comment in comments {
            let Some(author) = comment.author.as_deref() else {
                continue;
            };
            for line in comment.body.lines().rev() {
                let Some((id, reason)) = settle_line(line) else {
                    continue;
                };
                if !open.contains(&id) {
                    continue;
                }
                let writer = match writers.get(author) {
                    Some(known) => *known,
                    None => {
                        let writes = self.writes(author)?;
                        writers.insert(author.to_owned(), writes);
                        writes
                    }
                };
                if writer {
                    settle(past, &id, &format!("@{author}: {reason}"));
                }
            }
        }
        Ok(())
    }

    fn writes(&self, login: &str) -> Result<bool, Failure> {
        let name = login.strip_suffix("[bot]");
        if !is_login(name.unwrap_or(login)) {
            return Ok(false);
        }
        let login = name.map_or_else(|| login.to_owned(), |name| format!("{name}%5Bbot%5D"));
        let said = self.gh.gh(&args([
            "api",
            &format!("repos/{}/collaborators/{login}/permission", self.repo),
            "--jq",
            ".permission",
        ]));
        match said {
            Ok(said) => Ok(matches!(said.trim(), "admin" | "write")),
            Err(TrackerError::NotFound { .. }) => Ok(false),
            Err(error) => Err(self.failed(&error)),
        }
    }

    fn head(&self) -> Result<String, Failure> {
        let said = self.ask(&[
            "api",
            &format!("repos/{}/pulls/{}", self.repo, self.number),
            "--jq",
            ".head.sha",
        ])?;
        let head = said.trim();
        if is_commit_id(head) {
            Ok(head.to_owned())
        } else {
            Err(Failure::GitHub {
                again: true,
                why: "the pull request's head could not be read".to_owned(),
            })
        }
    }

    fn write_threads(
        &self,
        now: &Past,
        past: &Past,
        head: &str,
        reviewed: &Reviewed,
    ) -> Result<Vec<String>, Failure> {
        let mut left = self.threads()?;
        let mut without = Vec::new();
        for one in &now.findings {
            let id = &one.earlier.id;
            let there = left
                .iter()
                .position(|thread| thread.is_of(one, now, past))
                .map(|at| left.remove(at));
            if let Some(end) = closing(one, head, joined_to(reviewed, id)) {
                if let Some(there) = there {
                    self.close_thread(&there, &end)?;
                }
                continue;
            }
            if one.earlier.state != State::Open {
                continue;
            }
            let body = format!(
                "{}\n\n{}",
                thread_marker(&now.epoch, id),
                self.clean(&thread(one))?
            );
            match there {
                Some(there) if there.body == as_posted_body(&body) => {}
                Some(there) => self.edit_thread(there.id, &body)?,
                None => {
                    if !self.start_thread(one, head, &body)? {
                        without.push(id.clone());
                    }
                }
            }
        }
        for other in &left {
            self.close_thread(other, NOT_THIS_REVIEW)?;
        }
        Ok(without)
    }

    fn close_thread(&self, there: &Thread, end: &str) -> Result<(), Failure> {
        if there.closed {
            return Ok(());
        }
        let end = self.clean(end)?;
        self.edit_thread(there.id, &format!("{}\n\n{end}", there.body))
    }

    fn start_thread(&self, one: &Kept, head: &str, body: &str) -> Result<bool, Failure> {
        for site in one.earlier.finding.sites.iter().take(SITES_TRIED) {
            let said = self.gh.gh(&args([
                "api",
                &format!("repos/{}/pulls/{}/comments", self.repo, self.number),
                "--method",
                "POST",
                "--raw-field",
                &format!("body={body}"),
                "--raw-field",
                &format!("commit_id={head}"),
                "--raw-field",
                &format!("path={}", site.path),
                "--field",
                &format!("line={}", site.first),
                "--raw-field",
                "side=RIGHT",
                "--jq",
                ".id",
            ]));
            match said {
                Ok(_) => return Ok(true),
                Err(error) if error.refused() => {}
                Err(error) => return Err(self.failed(&error)),
            }
        }
        Ok(false)
    }

    fn edit_thread(&self, id: u64, body: &str) -> Result<(), Failure> {
        self.edit(&format!("repos/{}/pulls/comments/{id}", self.repo), body)
    }

    fn edit_comment(&self, id: u64, body: &str) -> Result<(), Failure> {
        self.edit(&format!("repos/{}/issues/comments/{id}", self.repo), body)
    }

    fn edit(&self, path: &str, body: &str) -> Result<(), Failure> {
        self.ask(&[
            "api",
            path,
            "--method",
            "PATCH",
            "--raw-field",
            &format!("body={body}"),
            "--jq",
            ".id",
        ])
        .map(drop)
    }

    fn write_comment(&self, own: Option<u64>, body: &str) -> Result<u64, Failure> {
        if let Some(id) = own {
            self.edit_comment(id, body)?;
            return Ok(id);
        }
        let said = self.ask(&[
            "api",
            &format!("repos/{}/issues/{}/comments", self.repo, self.number),
            "--method",
            "POST",
            "--raw-field",
            &format!("body={body}"),
            "--jq",
            ".id",
        ])?;
        said.trim().parse().map_err(|_| Failure::GitHub {
            again: true,
            why: "the new comment's id could not be read".to_owned(),
        })
    }

    fn look_again(&self, id: u64, head: &str, marked: Option<&str>) -> Result<Posted, Failure> {
        let moved = !self.head()?.eq_ignore_ascii_case(head);
        if let Some(marked) = marked.filter(|_| moved) {
            self.edit_comment(id, marked)?;
        }
        Ok(Posted {
            url: self.url(id),
            moved,
        })
    }

    fn body(
        &self,
        sheet: &Sheet,
        unthreaded: &[String],
        now: &Past,
        moved: bool,
    ) -> Result<Option<String>, Failure> {
        let fixed = fixed(now);
        for detail in Detail::ALL {
            let shown = self.clean(&sheet.text(detail, unthreaded))?;
            let cuts = match detail {
                Detail::Full => 0..=0,
                Detail::Titles => 0..=fixed,
                Detail::Count => fixed..=fixed,
            };
            for cut in cuts {
                let body = format!("{POSTED_MARKER}\n{shown}\n{}", blocks_without(now, cut));
                let body = if moved {
                    stale(&body).unwrap_or(body)
                } else {
                    body
                };
                if fits(&body) {
                    return Ok(Some(body));
                }
            }
        }
        Ok(None)
    }

    fn ask(&self, parts: &[&str]) -> Result<String, Failure> {
        let args: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
        self.gh.gh(&args).map_err(|error| self.failed(&error))
    }

    fn clean(&self, text: &str) -> Result<String, Failure> {
        let text = redact(&self.poster.without_token(text));
        if_read(&text, (self.hider)(&text)).ok_or(Failure::Secrets)
    }

    fn hidden<T: Serialize + DeserializeOwned>(&self, value: &T) -> Result<T, Failure> {
        let mut value = serde_json::to_value(value).map_err(|_| Failure::Secrets)?;
        self.hide(&mut value)?;
        serde_json::from_value(value).map_err(|_| Failure::Secrets)
    }

    fn hide(&self, value: &mut Value) -> Result<(), Failure> {
        match value {
            Value::String(text) => *text = self.clean(text)?,
            Value::Array(all) => {
                for one in all {
                    self.hide(one)?;
                }
            }
            Value::Object(all) => {
                for one in all.values_mut() {
                    self.hide(one)?;
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
        Ok(())
    }

    fn failed(&self, error: &TrackerError) -> Failure {
        let why = for_comment(&self.poster.without_token(&error.to_string()));
        Failure::GitHub {
            again: !error.refused(),
            why: self
                .clean(&why)
                .unwrap_or_else(|_| "it failed, and why could not be told".to_owned()),
        }
    }

    fn unread(&self, why: Unread) -> Failure {
        match why {
            Unread::HandedOff => Failure::HandedOff,
            Unread::Corrupt(why) => Failure::Corrupt(self.clean(&plain(&why)).unwrap_or_default()),
        }
    }
}

fn fits(body: &str) -> bool {
    body.chars().count() <= MOST_CHARS
}

fn holds(body: &str, now: &Past) -> bool {
    (0..=fixed(now)).any(|cut| body.contains(blocks_without(now, cut).trim_end()))
}

fn handed_off() -> String {
    format!(
        "{POSTED_MARKER}\n{POSTED_HANDED_OFF}\n\nThis review no longer fits in one comment. A person takes over from here.\n"
    )
}

fn args<const N: usize>(parts: [&str; N]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

pub fn direct(past: &mut Past, settles: &[ReviewSettle]) {
    for one in settles {
        let reason = reason_line(&one.reason, REASON_CHARS);
        settle(past, &one.id, &format!("{SETTLED_BY}: {reason}"));
    }
}

fn settle(past: &mut Past, id: &str, reason: &str) {
    if let Some(one) = past
        .findings
        .iter_mut()
        .find(|one| one.earlier.state == State::Open && one.earlier.id.eq_ignore_ascii_case(id))
    {
        one.earlier.state = State::Settled;
        one.earlier.changed.clear();
        reason.clone_into(&mut one.reason);
    }
}

fn settle_line(line: &str) -> Option<(String, String)> {
    let (head, reason) = line.trim().split_once(':')?;
    let (word, id) = head.split_once([' ', '\t'])?;
    if !word.eq_ignore_ascii_case("settle") {
        return None;
    }
    let reason = reason_line(reason, REASON_CHARS);
    (!reason.is_empty() && !(reason.starts_with('<') && reason.ends_with('>')))
        .then(|| (id.trim().to_ascii_lowercase(), reason))
}
