use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::finding::{Earlier, Site};
use super::quote::Texts;
use crate::git_auth::PLAIN_DIFF;
use crate::git_copy::{fetch_command, fill, git, run};

const RULES_FILE: &str = ".review.md";
const GIT_CALLS_IT_BINARY: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Heads<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub since: Option<&'a str>,
}

pub struct Change {
    pub changed: String,
    pub binary: Vec<String>,
    pub patch: String,
    pub since: Option<String>,
    pub whole: Option<String>,
    pub rules: Option<String>,
    copy: Copy,
    head: String,
    before: Before,
}

enum Before {
    NotGiven,
    Lost,
    At {
        commit: String,
        renamed: BTreeMap<Vec<u8>, Vec<u8>>,
    },
}

struct Copy(PathBuf);

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Change {
    pub async fn read(copies: &Path, from: &Path, heads: Heads<'_>) -> Result<Change, String> {
        let Heads { base, head, since } = heads;
        let copy = Copy(copies.join(uuid::Uuid::new_v4().to_string()));
        tokio::fs::create_dir_all(&copy.0)
            .await
            .map_err(|error| format!("the review's copy cannot be made: {error}"))?;
        fill(&copy.0, from, base, head)
            .await
            .map_err(|why| format!("the change is missing: {why}"))?;
        let own = format!("{base}...{head}");
        let patch = copy.patch(&own).await?;
        if patch.trim().is_empty() {
            return Err("the pull request changes nothing".to_owned());
        }
        let binary = copy.binary(&own, base, head).await?;
        let changed = copy.changed(&own, &binary).await?;
        let rules = copy.rules(base).await?;
        let (before, new) = match since {
            None => (Before::NotGiven, Ok(None)),
            Some(since) => match copy.before(from, since, head).await {
                Err(why) => (Before::Lost, Err(why)),
                Ok(before) => (before, copy.new_since(base, since, head).await.map(Some)),
            },
        };
        let (since, whole) = match new {
            Ok(since) => (since, None),
            Err(why) => (None, Some(why)),
        };
        Ok(Change {
            changed,
            binary: binary.iter().map(|path| shown(path)).collect(),
            patch,
            since,
            whole,
            rules,
            copy,
            head: head.to_owned(),
            before,
        })
    }

    pub async fn texts(
        &self,
        wanted: &BTreeSet<String>,
        issue: Vec<String>,
    ) -> Result<Texts, String> {
        let mut texts = Texts {
            issue,
            ..Texts::default()
        };
        for path in wanted {
            if let Some(text) = self.copy.plain(&self.head, path.as_bytes()).await? {
                texts.head.insert(path.clone(), shown(&text));
            }
            let Before::At { commit, renamed } = &self.before else {
                continue;
            };
            if let Some(text) = self.copy.plain(commit, path.as_bytes()).await? {
                texts.since.insert(path.clone(), shown(&text));
            }
            if let Some(now) = renamed.get(path.as_bytes()) {
                if let Some(text) = self.copy.plain(&self.head, now).await? {
                    texts.moved.insert(path.clone(), shown(&text));
                }
            }
        }
        Ok(texts)
    }

    pub async fn moved(&self, mut earlier: Vec<Earlier>) -> Vec<Earlier> {
        for one in &mut earlier {
            for at in 0..one.finding.sites.len() {
                let site = one.finding.sites[at].clone();
                if one.changed.contains(&site) {
                    continue;
                }
                match self.now(&site).await {
                    Some(now) => one.finding.sites[at] = now,
                    None => one.changed.push(site),
                }
            }
        }
        earlier
    }

    async fn now(&self, site: &Site) -> Option<Site> {
        let (commit, renamed) = match &self.before {
            Before::NotGiven => return Some(site.clone()),
            Before::Lost => return None,
            Before::At { commit, renamed } => (commit, renamed),
        };
        let old = site.path.as_bytes();
        let new = renamed.get(old).map_or(old, Vec::as_slice);
        let path = String::from_utf8(new.to_vec()).ok()?;
        for (commit, path) in [(commit, old), (&self.head, new)] {
            self.copy.plain_blob(commit, path).await.ok()??;
        }
        let mut diff = self.copy.diff();
        diff.args(["--text", "--unified=0"])
            .arg(at_path(commit, old))
            .arg(at_path(&self.head, new));
        let out = run(diff, "the diff of a finding's file").await.ok()?;
        let moved_by = shift(&String::from_utf8_lossy(&out), site)?;
        let line = |line: u32| u32::try_from(i64::from(line) + moved_by).ok();
        Some(Site {
            path,
            first: line(site.first)?,
            last: line(site.last)?,
        })
    }
}

fn shift(diff: &str, site: &Site) -> Option<i64> {
    let (first, last) = (i64::from(site.first), i64::from(site.last));
    let mut moved_by = 0;
    for hunk in diff.lines().filter_map(|line| line.strip_prefix("@@ -")) {
        let (old, rest) = hunk.split_once(" +")?;
        let (at, gone) = span(old)?;
        let (_, put) = span(rest.split_once(" @@")?.0)?;
        let (starts, ends) = if gone == 0 {
            (at + 1, at)
        } else {
            (at, at + gone - 1)
        };
        if ends < first {
            moved_by += put - gone;
        } else if starts <= last {
            return None;
        }
    }
    Some(moved_by)
}

fn span(text: &str) -> Option<(i64, i64)> {
    match text.split_once(',') {
        Some((at, count)) => Some((at.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

impl Copy {
    fn diff(&self) -> std::process::Command {
        let mut command = git(&self.0);
        command
            .args(["-c", "core.quotePath=false", "diff"])
            .args(PLAIN_DIFF)
            .arg("--no-color");
        command
    }

    async fn patch(&self, range: &str) -> Result<String, String> {
        let mut command = self.diff();
        command.args([
            "--full-index",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-M",
            range,
        ]);
        run(command, "the change's git diff")
            .await
            .map(|out| shown(&out))
    }

    async fn binary(&self, range: &str, base: &str, head: &str) -> Result<Vec<Vec<u8>>, String> {
        let mut command = self.diff();
        command.args(["--numstat", "-z", "-M", range]);
        let out = run(command, "the change's binary files").await?;
        let merge_base = self.merge_base(base, head).await?;
        let mut binary = Vec::new();
        let mut parts = out.split(|byte| *byte == 0);
        while let Some(entry) = parts.next() {
            let mut fields = entry.splitn(3, |byte| *byte == b'\t');
            let (Some(added), Some(_), Some(path)) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (old, new) = if path.is_empty() {
                match (parts.next(), parts.next()) {
                    (Some(old), Some(new)) => (old, new),
                    _ => return Err("the change's binary files cannot be read".to_owned()),
                }
            } else {
                (path, path)
            };
            if added != b"-" {
                continue;
            }
            for (commit, path) in [(merge_base.as_str(), old), (head, new)] {
                if let Some(blob) = self.blob(commit, path).await? {
                    too_big(&shown(path), self.size(&blob).await?)?;
                }
            }
            binary.push(new.to_vec());
        }
        Ok(binary)
    }

    async fn changed(&self, range: &str, binary: &[Vec<u8>]) -> Result<String, String> {
        let mut lines = String::new();
        for (state, old, new) in self.names(range).await? {
            let word = match state {
                b'A' => "added",
                b'D' => "deleted",
                b'R' => "renamed",
                b'T' => "changed in kind",
                _ => "changed",
            };
            lines.push_str(word);
            lines.push_str(": ");
            if old != new {
                lines.push_str(&listed(&old));
                lines.push_str(" -> ");
            }
            lines.push_str(&listed(&new));
            if binary.contains(&new) {
                lines.push_str(" (binary, not reviewed)");
            }
            lines.push('\n');
        }
        Ok(lines)
    }

    async fn names(&self, range: &str) -> Result<Vec<(u8, Vec<u8>, Vec<u8>)>, String> {
        let mut command = self.diff();
        command
            .args(["--name-status", "-z", "-M"])
            .args(range.split(' '));
        let out = run(command, "the change's list of files").await?;
        let mut names = Vec::new();
        let mut parts = out.split(|byte| *byte == 0);
        while let Some(state) = parts.next().and_then(|state| state.first().copied()) {
            let old = parts.next().unwrap_or_default().to_vec();
            let new = if state == b'R' {
                parts.next().unwrap_or_default().to_vec()
            } else {
                old.clone()
            };
            names.push((state, old, new));
        }
        Ok(names)
    }

    async fn merge_base(&self, one: &str, other: &str) -> Result<String, String> {
        let mut command = git(&self.0);
        command.args(["merge-base", one, other]);
        line_of(run(command, "the merge base").await?)
    }

    async fn rules(&self, base: &str) -> Result<Option<String>, String> {
        let Some((mode, blob)) = self.entry(base, RULES_FILE.as_bytes()).await? else {
            return Ok(None);
        };
        if !mode.starts_with("100") {
            return Err(format!("the base's {RULES_FILE} is not a plain file"));
        }
        self.text(&blob).await.map(|text| Some(shown(&text)))
    }

    async fn before(&self, from: &Path, since: &str, head: &str) -> Result<Before, String> {
        run(
            fetch_command(&self.0, from, since, head),
            "the last reviewed head's git fetch",
        )
        .await?;
        let renamed = self
            .names(&format!("{since} {head}"))
            .await?
            .into_iter()
            .filter(|(state, ..)| *state == b'R')
            .map(|(_, old, new)| (old, new))
            .collect();
        Ok(Before::At {
            commit: since.to_owned(),
            renamed,
        })
    }

    async fn new_since(&self, base: &str, since: &str, head: &str) -> Result<String, String> {
        let old = self.merge_base(base, since).await?;
        let new = self.merge_base(base, head).await?;
        let mut merge = git(&self.0);
        merge
            .args(["merge-tree", "--write-tree"])
            .arg(format!("--merge-base={old}"))
            .args([&new, since]);
        let tree = run(merge, "putting the last reviewed head on the base")
            .await
            .and_then(line_of)?;
        let patch = self.patch_between(&tree, head).await?;
        if patch.trim().is_empty() {
            return Err("nothing in it has changed since the last reviewed head".to_owned());
        }
        Ok(patch)
    }

    async fn patch_between(&self, old: &str, new: &str) -> Result<String, String> {
        self.patch(&format!("{old}..{new}")).await
    }

    async fn plain(&self, commit: &str, path: &[u8]) -> Result<Option<Vec<u8>>, String> {
        match self.plain_blob(commit, path).await? {
            Some(blob) => self.text(&blob).await.map(Some),
            None => Ok(None),
        }
    }

    async fn plain_blob(&self, commit: &str, path: &[u8]) -> Result<Option<String>, String> {
        Ok(self
            .entry(commit, path)
            .await?
            .filter(|(mode, _)| mode.starts_with("100"))
            .map(|(_, blob)| blob))
    }

    async fn blob(&self, commit: &str, path: &[u8]) -> Result<Option<String>, String> {
        Ok(self.entry(commit, path).await?.map(|(_, blob)| blob))
    }

    async fn entry(&self, commit: &str, path: &[u8]) -> Result<Option<(String, String)>, String> {
        let mut command = git(&self.0);
        command
            .args(["--literal-pathspecs", "ls-tree", "-z", "--full-tree"])
            .arg(commit)
            .arg("--")
            .arg(OsStr::from_bytes(path));
        let out = run(command, "looking a file up").await?;
        Ok(out.split(|byte| *byte == 0).find_map(|entry| {
            let at = entry.iter().position(|byte| *byte == b'\t')?;
            if &entry[at + 1..] != path {
                return None;
            }
            let told = std::str::from_utf8(&entry[..at]).ok()?;
            let mut told = told.split(' ');
            match (told.next(), told.next(), told.next()) {
                (Some(mode), Some("blob"), Some(blob)) => Some((mode.to_owned(), blob.to_owned())),
                _ => None,
            }
        }))
    }

    async fn size(&self, blob: &str) -> Result<u64, String> {
        let mut command = git(&self.0);
        command.args(["cat-file", "-s", blob]);
        line_of(run(command, "a file's size").await?)?
            .parse()
            .map_err(|_| "a file's size cannot be read".to_owned())
    }

    async fn text(&self, blob: &str) -> Result<Vec<u8>, String> {
        let mut command = git(&self.0);
        command.args(["cat-file", "blob", blob]);
        run(command, "reading a file").await
    }
}

pub(crate) fn too_big(path: &str, size: u64) -> Result<(), String> {
    if size < GIT_CALLS_IT_BINARY {
        Ok(())
    } else {
        Err(format!(
            "the change to {path} is missing: the file is {} MiB, and git shows no change to one of {} or more",
            size / 1024 / 1024,
            GIT_CALLS_IT_BINARY / 1024 / 1024
        ))
    }
}

fn line_of(out: Vec<u8>) -> Result<String, String> {
    String::from_utf8(out)
        .ok()
        .and_then(|text| text.lines().next().map(|line| line.trim().to_owned()))
        .filter(|line| !line.is_empty())
        .ok_or_else(|| "git gave no answer".to_owned())
}

fn at_path(commit: &str, path: &[u8]) -> OsString {
    let mut at = OsString::from(format!("{commit}:"));
    at.push(OsStr::from_bytes(path));
    at
}

fn listed(path: &[u8]) -> String {
    let path = shown(path);
    if path.chars().any(char::is_control) {
        format!("{path:?}")
    } else {
        path
    }
}

fn shown(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        for byte in chunk.invalid() {
            text.push_str(&format!("\\x{byte:02X}"));
        }
    }
    text
}
