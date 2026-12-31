use std::path::Path;
use std::time::Duration;

use crate::factory::receipt::{self, SkipTokenOrEmpty};
use crate::factory::worker::{FactoryFile, FileRead};
use crate::plain_file::plain_file;

const RECEIPT_CAP: usize = 256 * 1024;
pub(crate) const COUNCIL_RESULT_CAP: usize = 4 * 1024 * 1024;
const TEXT_CAP: u64 = 16 * 1024 * 1024;
pub(crate) const TEXTS_CAP: u64 = 64 * 1024 * 1024;
const NAMED_CAP: usize = 500;
const GIT_LIMIT: Duration = Duration::from_secs(30);
const READ_LIMIT: Duration = Duration::from_secs(60);

pub(crate) struct Git {
    program: std::ffi::OsString,
    limit: Duration,
    total: Duration,
}

#[derive(Debug)]
pub(crate) enum ReadError {
    BadCommit,
    Failed(&'static str),
}

impl Git {
    pub(crate) fn new() -> Self {
        Self {
            program: "git".into(),
            limit: GIT_LIMIT,
            total: READ_LIMIT,
        }
    }

    async fn run(&self, worktree: &Path, args: &[&str]) -> Result<std::process::Output, ReadError> {
        self.run_with(worktree, args, std::process::Stdio::null())
            .await
    }

    async fn run_with(
        &self,
        worktree: &Path,
        args: &[&str],
        stdin: std::process::Stdio,
    ) -> Result<std::process::Output, ReadError> {
        let mut command = crate::git_auth::isolated(&self.program, worktree);
        command.arg("--literal-pathspecs").args(args).stdin(stdin);
        let mut command = tokio::process::Command::from(command);
        match crate::process::output_within(&mut command, self.limit).await {
            None => Err(ReadError::Failed("a git call did not finish in time")),
            Some(Err(_)) => Err(ReadError::Failed("a git call could not run")),
            Some(Ok(out)) => Ok(out),
        }
    }

    async fn out(&self, worktree: &Path, args: &[&str]) -> Result<String, ReadError> {
        let out = self.run(worktree, args).await?;
        if !out.status.success() {
            return Err(ReadError::Failed("a git call failed"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

pub(crate) async fn file_read(
    git: &Git,
    worktree: &Path,
    file: FactoryFile,
    commit: &str,
    cap: usize,
) -> Result<FileRead, ReadError> {
    tokio::time::timeout(git.total, read_at(git, worktree, file, commit, cap))
        .await
        .unwrap_or(Err(ReadError::Failed("the read did not finish in time")))
}

async fn read_at(
    git: &Git,
    worktree: &Path,
    file: FactoryFile,
    commit: &str,
    cap: usize,
) -> Result<FileRead, ReadError> {
    let verified = git
        .run(
            worktree,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{commit}^{{commit}}"),
            ],
        )
        .await?;
    match verified.status.code() {
        Some(0) => {}
        Some(1) => return Err(ReadError::BadCommit),
        _ => return Err(ReadError::Failed("a git call failed")),
    }
    let mut text = file_text(worktree, file);
    let mut too_large = Vec::new();
    if text
        .as_ref()
        .is_some_and(|text| text.len() > text_cap(file))
    {
        text = None;
        too_large.push(file.path().to_owned());
    }
    let mut found = FileRead {
        head: git
            .out(worktree, &["rev-parse", "HEAD"])
            .await?
            .trim()
            .to_owned(),
        status: status_paths(
            &git.out(
                worktree,
                &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
            )
            .await?,
        ),
        ..FileRead::default()
    };
    if let (FactoryFile::AcReceipt, Some(text)) = (file, &text) {
        let named = receipt::named_paths(text);
        let plain: Vec<&str> = named
            .paths
            .iter()
            .map(String::as_str)
            .filter(|path| plain_path(path))
            .collect();
        let (wanted, skipped) = plain.split_at(plain.len().min(NAMED_CAP));
        too_large.extend(skipped.iter().map(|path| (*path).to_owned()));
        if !wanted.is_empty() {
            let mut args = vec!["ls-tree", "-z", "--long", commit, "--"];
            args.extend(wanted);
            let listed = git.out(worktree, &args).await?;
            let mut entries = tree_blobs(&listed);
            entries.sort();
            let mut total = 0u64;
            let mut read = Vec::new();
            for (path, object, size) in entries {
                if !named.paths.contains(&path) {
                    continue;
                }
                found.blobs.insert(path.clone());
                if !named.tests.contains(&path) {
                    continue;
                }
                if size > TEXT_CAP || total + size > TEXTS_CAP {
                    too_large.push(path);
                    continue;
                }
                total += size;
                read.push((path, object));
            }
            let skips = blob_skips(git, worktree, &read).await?;
            found
                .texts
                .extend(read.into_iter().map(|(path, _)| path).zip(skips));
        }
    }
    found.text = text;
    found.too_large = too_large;
    fit(&mut found, cap)?;
    Ok(found)
}

async fn blob_skips(
    git: &Git,
    worktree: &Path,
    blobs: &[(String, String)],
) -> Result<Vec<SkipTokenOrEmpty>, ReadError> {
    use std::io::Write;

    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    let (reader, mut writer) =
        std::io::pipe().map_err(|_| ReadError::Failed("a git call could not run"))?;
    let objects: String = blobs
        .iter()
        .map(|(_, object)| format!("{object}\n"))
        .collect();
    std::thread::spawn(move || writer.write_all(objects.as_bytes()));
    let out = git
        .run_with(worktree, &["cat-file", "--batch"], reader.into())
        .await?;
    if !out.status.success() {
        return Err(ReadError::Failed("a git call failed"));
    }
    let objects = blobs.iter().map(|(_, object)| object.clone()).collect();
    scan_batch(out.stdout, objects).await
}

async fn scan_batch(
    batch: Vec<u8>,
    objects: Vec<String>,
) -> Result<Vec<SkipTokenOrEmpty>, ReadError> {
    tokio::task::spawn_blocking(move || {
        let mut rest = batch.as_slice();
        let mut skips = Vec::with_capacity(objects.len());
        for object in &objects {
            let text = batch_blob(&mut rest, object)
                .ok_or(ReadError::Failed("a git call answered what was not asked"))?;
            let text = String::from_utf8_lossy(text);
            skips.push(receipt::skip_token(&text).unwrap_or("").to_owned());
        }
        Ok(skips)
    })
    .await
    .unwrap_or(Err(ReadError::Failed(
        "the test files could not be scanned",
    )))
}

fn batch_blob<'a>(rest: &mut &'a [u8], object: &str) -> Option<&'a [u8]> {
    let end = rest.iter().position(|b| *b == b'\n')?;
    let header = std::str::from_utf8(&rest[..end]).ok()?;
    let size: usize = header
        .strip_prefix(object)?
        .strip_prefix(" blob ")?
        .parse()
        .ok()?;
    let body = rest.get(end + 1..end + 1 + size)?;
    *rest = rest.get(end + 1 + size..)?.strip_prefix(b"\n")?;
    Some(body)
}

fn fit(found: &mut FileRead, cap: usize) -> Result<(), ReadError> {
    let over = |found: &FileRead| {
        serde_json::to_vec(found)
            .map_or(usize::MAX, |bytes| bytes.len() + 1)
            .saturating_sub(cap)
    };
    let mut left = over(found);
    while left > 0 {
        let Some((path, skip)) = found.texts.pop_last() else {
            return Err(ReadError::Failed(
                "the answer is too large to carry even with no test texts",
            ));
        };
        let freed = serde_json::to_vec(&skip).map_or(0, |bytes| bytes.len());
        found.too_large.push(path);
        left = left.saturating_sub(freed);
        if left == 0 {
            left = over(found);
        }
    }
    Ok(())
}

fn tree_blobs(listed: &str) -> Vec<(String, String, u64)> {
    listed
        .split('\0')
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            let mut fields = meta.split_whitespace();
            let (_mode, kind, object, size) = (
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            );
            if kind != "blob" {
                return None;
            }
            Some((path.to_owned(), object.to_owned(), size.parse().ok()?))
        })
        .collect()
}

fn text_cap(file: FactoryFile) -> usize {
    match file {
        FactoryFile::CouncilResult => COUNCIL_RESULT_CAP,
        FactoryFile::AcReceipt
        | FactoryFile::ReviewResult
        | FactoryFile::ArbiterResult
        | FactoryFile::DirectorResult
        | FactoryFile::ReleaseManagerResult => RECEIPT_CAP,
    }
}

fn file_text(worktree: &Path, file: FactoryFile) -> Option<String> {
    let plain = plain_file(worktree, file.path(), text_cap(file) as u64 + 1).ok()?;
    Some(String::from_utf8_lossy(&plain.head).into_owned())
}

fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && std::path::Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

fn status_paths(porcelain: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut entries = porcelain.split('\0');
    while let Some(entry) = entries.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if code.contains(['R', 'C']) {
            entries.next();
        }
        paths.push(path.to_owned());
    }
    paths
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const CAP: usize = 4 * 1024 * 1024;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn repo() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        write(dir.path(), "src/a.rs", "fn a() {}\n");
        write(dir.path(), "tests/a.rs", "#[test]\nfn a() {}\n");
        write(dir.path(), "old.txt", "old\n");
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "first"]);
        dir
    }

    fn head(dir: &Path) -> String {
        let out = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[tokio::test]
    async fn a_missing_file_has_no_text_and_the_head_is_read_with_a_clean_status() {
        let dir = repo();

        let read = file_read(
            &Git::new(),
            dir.path(),
            FactoryFile::ReviewResult,
            &head(dir.path()),
            CAP,
        )
        .await
        .unwrap();

        assert_eq!(read.text, None);
        assert_eq!(read.head, head(dir.path()));
        assert_eq!(read.status, Vec::<String>::new());
        assert!(read.blobs.is_empty() && read.texts.is_empty());
    }

    #[tokio::test]
    async fn a_review_result_is_read_as_text_and_names_no_blobs() {
        let dir = repo();
        write(dir.path(), ".factory/review-result.txt", "pass\n");
        let sha = head(dir.path());

        let read = file_read(
            &Git::new(),
            dir.path(),
            FactoryFile::ReviewResult,
            &sha,
            CAP,
        )
        .await
        .unwrap();

        assert_eq!(read.text.as_deref(), Some("pass\n"));
        assert_eq!(read.status, vec![".factory/".to_owned()]);
        assert!(read.blobs.is_empty() && read.texts.is_empty());
    }

    #[tokio::test]
    async fn the_status_names_each_changed_path_an_untracked_directory_and_a_rename_by_its_new_path()
     {
        let dir = repo();
        write(dir.path(), "src/a.rs", "fn changed() {}\n");
        write(dir.path(), "new/one.txt", "1\n");
        write(dir.path(), "new/two.txt", "2\n");
        git(dir.path(), &["mv", "old.txt", "renamed.txt"]);
        let sha = head(dir.path());

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        let mut status = read.status;
        status.sort();
        assert_eq!(status, vec!["new/", "renamed.txt", "src/a.rs"]);
    }

    #[tokio::test]
    async fn a_gitignored_path_is_not_in_the_status() {
        let dir = repo();
        write(dir.path(), ".gitignore", "target/\n");
        git(dir.path(), &["add", ".gitignore"]);
        git(dir.path(), &["commit", "-q", "-m", "ignore"]);
        write(dir.path(), "target/debug/foundryd", "built\n");
        write(dir.path(), "seen.txt", "1\n");
        let sha = head(dir.path());

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.status, vec!["seen.txt"]);
    }

    #[tokio::test]
    async fn a_receipt_names_the_blobs_of_the_commit_and_the_text_of_its_tests_only() {
        let dir = repo();
        let receipt = "criterion: One.\n\
            test: tests/a.rs\n\
            test: verified old.txt\n\
            implementation: src/a.rs\n\
            implementation: src\n\
            implementation: missing.rs\n\
            implementation: ../outside.rs\n\
            implementation: /etc/passwd\n\
            result: pass\n";
        write(dir.path(), ".factory/ac-receipt.txt", receipt);
        let sha = head(dir.path());

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.text.as_deref(), Some(receipt));
        let blobs: Vec<&str> = read.blobs.iter().map(String::as_str).collect();
        assert_eq!(blobs, vec!["old.txt", "src/a.rs", "tests/a.rs"]);
        assert_eq!(
            read.texts.into_iter().collect::<Vec<_>>(),
            vec![("tests/a.rs".to_owned(), String::new())]
        );
    }

    #[tokio::test]
    async fn a_path_is_blob_of_the_named_commit_not_of_the_worktree() {
        let dir = repo();
        let first = head(dir.path());
        write(dir.path(), "later.rs", "fn later() {}\n");
        git(dir.path(), &["add", "later.rs"]);
        git(dir.path(), &["commit", "-q", "-m", "second"]);
        write(
            dir.path(),
            ".factory/ac-receipt.txt",
            "criterion: One.\ntest: later.rs\nimplementation: src/a.rs\nresult: pass\n",
        );

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &first, CAP)
            .await
            .unwrap();

        let blobs: Vec<&str> = read.blobs.iter().map(String::as_str).collect();
        assert_eq!(blobs, vec!["src/a.rs"]);
        assert_eq!(read.head, head(dir.path()));
    }

    #[tokio::test]
    async fn a_linked_factory_file_that_leaves_the_worktree_is_not_read() {
        let dir = repo();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", "outside\n");
        std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            dir.path().join(".factory/review-result.txt"),
        )
        .unwrap();

        let read = file_read(
            &Git::new(),
            dir.path(),
            FactoryFile::ReviewResult,
            &head(dir.path()),
            CAP,
        )
        .await
        .unwrap();

        assert_eq!(read.text, None);
    }

    async fn read_ac(dir: &Path) -> FileRead {
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            file_read(&Git::new(), dir, FactoryFile::AcReceipt, &head(dir), CAP),
        )
        .await
        .expect("the read must not hang")
        .unwrap()
    }

    #[tokio::test]
    async fn a_factory_directory_that_is_a_link_is_not_read_even_inside_the_worktree() {
        let dir = repo();
        write(dir.path(), "elsewhere/ac-receipt.txt", "criterion: One.\n");
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), dir.path().join(".factory"))
            .unwrap();

        assert_eq!(read_ac(dir.path()).await.text, None);
    }

    #[tokio::test]
    async fn a_factory_file_that_is_a_link_to_a_file_inside_the_worktree_is_not_read() {
        let dir = repo();
        write(dir.path(), "elsewhere/real.txt", "criterion: One.\n");
        std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("elsewhere/real.txt"),
            dir.path().join(".factory/ac-receipt.txt"),
        )
        .unwrap();

        assert_eq!(read_ac(dir.path()).await.text, None);
    }

    #[tokio::test]
    async fn a_fifo_at_the_factory_file_name_is_not_read_and_does_not_hang() {
        let dir = repo();
        std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
        nix::unistd::mkfifo(
            &dir.path().join(".factory/ac-receipt.txt"),
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .unwrap();

        assert_eq!(read_ac(dir.path()).await.text, None);
    }

    #[tokio::test]
    async fn a_fifo_at_the_factory_directory_name_is_not_read_and_does_not_hang() {
        let dir = repo();
        nix::unistd::mkfifo(
            &dir.path().join(".factory"),
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .unwrap();

        assert_eq!(read_ac(dir.path()).await.text, None);
    }

    #[tokio::test]
    async fn a_directory_at_the_factory_file_name_is_not_read() {
        let dir = repo();
        std::fs::create_dir_all(dir.path().join(".factory/ac-receipt.txt")).unwrap();

        assert_eq!(read_ac(dir.path()).await.text, None);
    }

    #[tokio::test]
    async fn a_plain_factory_file_is_still_read() {
        let dir = repo();
        write(dir.path(), ".factory/ac-receipt.txt", "criterion: One.\n");

        assert_eq!(
            read_ac(dir.path()).await.text.as_deref(),
            Some("criterion: One.\n")
        );
    }

    fn script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn receipt_for(dir: &Path) -> String {
        let receipt = "criterion: One.\ntest: tests/a.rs\nimplementation: src/a.rs\nresult: pass\n";
        write(dir, ".factory/ac-receipt.txt", receipt);
        head(dir)
    }

    #[tokio::test]
    async fn a_replace_ref_in_the_worktree_does_not_change_what_is_read_at_the_commit() {
        let dir = repo();
        let sha = receipt_for(dir.path());
        let blob = |text: &str| {
            let path = dir.path().join("swap.txt");
            std::fs::write(&path, text).unwrap();
            let out = std::process::Command::new("git")
                .args(["hash-object", "-w", "swap.txt"])
                .current_dir(dir.path())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let original = blob("#[test]\nfn a() {}\n");
        let other = blob("#[ignore]\nfn swapped() {}\n");
        git(dir.path(), &["replace", &original, &other]);
        let shown = std::process::Command::new("git")
            .args(["show", &format!("{sha}:tests/a.rs")])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&shown.stdout),
            "#[ignore]\nfn swapped() {}\n"
        );

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.texts["tests/a.rs"], "");
    }

    #[tokio::test]
    async fn a_repo_config_that_names_an_fsmonitor_command_is_not_run() {
        let dir = repo();
        let sha = receipt_for(dir.path());
        let ran = dir
            .path()
            .join("..")
            .join(format!("ran-{}", uuid::Uuid::new_v4()));
        let hook = script(dir.path(), "hook.sh", &format!("touch '{}'", ran.display()));
        git(
            dir.path(),
            &["config", "core.fsmonitor", &hook.display().to_string()],
        );

        file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert!(!ran.exists(), "the fsmonitor command ran");
    }

    #[tokio::test]
    async fn every_call_is_hardened_and_blob_text_is_read_with_cat_file_not_show() {
        let dir = repo();
        let sha = receipt_for(dir.path());
        let tools = tempfile::tempdir().unwrap();
        let log = tools.path().join("log");
        let program = script(
            tools.path(),
            "git",
            &format!(
                "printf '%s|%s|%s\\n' \"$*\" \"$GIT_NO_REPLACE_OBJECTS\" \"$GIT_NO_LAZY_FETCH\" >> '{}'\nexec git \"$@\"",
                log.display()
            ),
        );
        let git_run = Git {
            program: program.into(),
            limit: std::time::Duration::from_secs(30),
            ..Git::new()
        };

        file_read(&git_run, dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(calls.lines().count() >= 4, "{calls}");
        for call in calls.lines() {
            for flag in [
                "core.fsmonitor=false",
                "core.hooksPath=/dev/null",
                "core.attributesFile=/dev/null",
            ] {
                assert!(call.contains(&format!("-c {flag}")), "{call}");
            }
            assert!(call.ends_with("|1|1"), "{call}");
        }
        assert!(calls.contains("cat-file --batch"), "{calls}");
        assert!(!calls.contains(" show "), "{calls}");
    }

    #[tokio::test]
    async fn a_read_leaves_the_index_as_it_was_while_its_stat_is_out_of_date() {
        let dir = repo();
        let sha = head(dir.path());
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write(dir.path(), "src/a.rs", "fn a() {}\n");
        let index = dir.path().join(".git/index");
        let before = std::fs::read(&index).unwrap();

        file_read(
            &Git::new(),
            dir.path(),
            FactoryFile::ReviewResult,
            &sha,
            CAP,
        )
        .await
        .unwrap();

        assert_eq!(std::fs::read(&index).unwrap(), before);
        assert!(!dir.path().join(".git/index.lock").exists());
    }

    #[tokio::test]
    async fn a_git_call_carries_none_of_the_daemons_environment_but_its_path() {
        let dir = repo();
        let sha = head(dir.path());
        let tools = tempfile::tempdir().unwrap();
        let log = tools.path().join("env");
        let program = script(
            tools.path(),
            "git",
            &format!("env >> '{}'\nexec git \"$@\"", log.display()),
        );
        let git_run = Git {
            program: program.into(),
            limit: std::time::Duration::from_secs(30),
            ..Git::new()
        };

        file_read(&git_run, dir.path(), FactoryFile::ReviewResult, &sha, CAP)
            .await
            .unwrap();

        assert!(std::env::var_os("HOME").is_some());
        let seen = std::fs::read_to_string(&log).unwrap();
        let names: std::collections::BTreeSet<&str> = seen
            .lines()
            .filter_map(|line| line.split_once('=').map(|(name, _)| name))
            .collect();
        assert!(names.contains("PATH"), "{seen}");
        for name in names {
            assert!(
                name.starts_with("GIT_")
                    || ["PATH", "LC_ALL", "PWD", "OLDPWD", "SHLVL", "_"].contains(&name),
                "{name} reached git: {seen}"
            );
        }
    }

    #[tokio::test]
    async fn a_commit_that_is_not_a_commit_here_is_a_bad_commit() {
        let dir = repo();
        let blob = std::process::Command::new("git")
            .args(["rev-parse", "HEAD:old.txt"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let blob = String::from_utf8(blob.stdout).unwrap().trim().to_owned();
        for commit in [blob.as_str(), &"1".repeat(40)] {
            let read =
                file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, commit, CAP).await;

            assert!(
                matches!(read, Err(ReadError::BadCommit)),
                "{commit}: {read:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_read_whose_calls_each_finish_in_time_still_fails_past_the_limit_in_all() {
        let dir = repo();
        let sha = receipt_for(dir.path());
        let tools = tempfile::tempdir().unwrap();
        let program = script(tools.path(), "git", "sleep 0.4\nexec git \"$@\"");
        let slow = Git {
            program: program.into(),
            limit: std::time::Duration::from_secs(30),
            total: std::time::Duration::from_secs(1),
        };

        let read = file_read(&slow, dir.path(), FactoryFile::AcReceipt, &sha, CAP).await;

        assert!(
            matches!(read, Err(ReadError::Failed(why)) if why == "the read did not finish in time"),
            "{read:?}"
        );
    }

    #[tokio::test]
    async fn many_test_texts_are_read_in_one_git_call_each_with_its_own_text() {
        let dir = repo();
        let names: Vec<String> = (0..300).map(|n| format!("tests/t{n:03}.rs")).collect();
        for (n, name) in names.iter().enumerate() {
            let skip = if n == 7 { "#[ignore]\n" } else { "" };
            write(dir.path(), name, &format!("{skip}fn t{n}() {{}}\n"));
        }
        write(dir.path(), "tests/same.rs", "fn t0() {}\n");
        let sha = commit_all(dir.path());
        let mut tests: Vec<&str> = names.iter().map(String::as_str).collect();
        tests.push("tests/same.rs");
        write(
            dir.path(),
            ".factory/ac-receipt.txt",
            &tests_receipt(&tests),
        );
        let tools = tempfile::tempdir().unwrap();
        let log = tools.path().join("log");
        let program = script(
            tools.path(),
            "git",
            &format!("echo \"$*\" >> '{}'\nexec git \"$@\"", log.display()),
        );
        let counted = Git {
            program: program.into(),
            limit: std::time::Duration::from_secs(30),
            ..Git::new()
        };

        let read = file_read(&counted, dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.texts.len(), 301);
        for (path, text) in &read.texts {
            let expected = if path == "tests/t007.rs" {
                "#[ignore"
            } else {
                ""
            };
            assert_eq!(text, expected, "{path}");
        }
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls.matches("cat-file").count(), 1, "{calls}");
    }

    #[tokio::test]
    async fn a_call_past_its_limit_is_killed_and_fails_without_holding_the_read() {
        let dir = repo();
        let sha = head(dir.path());
        let tools = tempfile::tempdir().unwrap();
        let program = script(tools.path(), "git", "sleep 30");
        let slow = Git {
            program: program.into(),
            limit: std::time::Duration::from_millis(300),
            ..Git::new()
        };
        let began = std::time::Instant::now();

        let read = file_read(&slow, dir.path(), FactoryFile::AcReceipt, &sha, CAP).await;

        assert!(matches!(read, Err(ReadError::Failed(_))), "{read:?}");
        assert!(began.elapsed() < std::time::Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_failed_status_or_head_is_a_failed_read_not_an_empty_answer() {
        let dir = repo();
        let sha = head(dir.path());
        let tools = tempfile::tempdir().unwrap();
        for failing in ["status", "rev-parse HEAD"] {
            let program = script(
                tools.path(),
                "git",
                &format!("case \"$*\" in *'{failing}'*) exit 1;; esac\nexec git \"$@\""),
            );
            let broken = Git {
                program: program.into(),
                limit: std::time::Duration::from_secs(30),
                ..Git::new()
            };

            let read = file_read(&broken, dir.path(), FactoryFile::AcReceipt, &sha, CAP).await;

            assert!(
                matches!(read, Err(ReadError::Failed(_))),
                "{failing}: {read:?}"
            );
        }
    }

    fn tests_receipt(tests: &[&str]) -> String {
        let lines: String = tests.iter().map(|t| format!("test: {t}\n")).collect();
        format!("criterion: One.\n{lines}implementation: src/a.rs\nresult: pass\n")
    }

    fn commit_all(dir: &Path) -> String {
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "more"]);
        head(dir)
    }

    #[tokio::test]
    async fn a_receipt_over_256_kib_is_answered_with_no_text_and_named_too_large() {
        let dir = repo();
        let sha = head(dir.path());
        let big = format!("{}\n", "x".repeat(256 * 1024));
        write(dir.path(), ".factory/ac-receipt.txt", &big);

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.text, None);
        assert!(read.blobs.is_empty() && read.texts.is_empty());
        assert_eq!(
            read.too_large
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec![".factory/ac-receipt.txt"]
        );
    }

    #[tokio::test]
    async fn a_receipt_of_exactly_256_kib_is_read() {
        let dir = repo();
        let sha = head(dir.path());
        let edge = "x".repeat(256 * 1024);
        write(dir.path(), ".factory/ac-receipt.txt", &edge);

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.text.as_deref(), Some(edge.as_str()));
        assert!(read.too_large.is_empty());
    }

    async fn read_tests(dir: &Path, names: &[&str]) -> FileRead {
        let sha = commit_all(dir);
        write(dir, ".factory/ac-receipt.txt", &tests_receipt(names));
        file_read(&Git::new(), dir, FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap()
    }

    fn assert_all_clean(read: &FileRead, names: &[&str]) {
        assert_eq!(
            read.texts
                .iter()
                .map(|(path, text)| (path.as_str(), text.as_str()))
                .collect::<Vec<_>>(),
            names.iter().map(|name| (*name, "")).collect::<Vec<_>>()
        );
        assert_eq!(read.too_large, Vec::<String>::new());
        let answer = serde_json::to_vec(read).unwrap();
        assert!(answer.len() < 4096, "{}", answer.len());
    }

    #[tokio::test]
    async fn a_test_text_over_16_mib_is_left_out_and_named_but_its_blob_is_still_named() {
        let dir = repo();
        write(dir.path(), "tests/big.rs", &"a".repeat(2 * 1024 * 1024));
        write(dir.path(), "tests/edge.rs", &"b".repeat(16 * 1024 * 1024));
        write(
            dir.path(),
            "tests/over.rs",
            &"c".repeat(16 * 1024 * 1024 + 1),
        );

        let read = read_tests(
            dir.path(),
            &["tests/big.rs", "tests/edge.rs", "tests/over.rs"],
        )
        .await;

        assert!(read.blobs.contains("tests/big.rs") && read.blobs.contains("tests/over.rs"));
        assert_eq!(
            read.texts.into_iter().collect::<Vec<_>>(),
            vec![
                ("tests/big.rs".to_owned(), String::new()),
                ("tests/edge.rs".to_owned(), String::new()),
            ]
        );
        assert_eq!(read.too_large, vec!["tests/over.rs"]);
    }

    #[tokio::test]
    async fn test_texts_past_3_mib_in_total_are_all_scanned_and_the_answer_fits() {
        let dir = repo();
        let names = ["tests/t1.rs", "tests/t2.rs", "tests/t3.rs", "tests/t4.rs"];
        for name in names {
            write(dir.path(), name, &"c".repeat(1200 * 1024));
        }

        let read = read_tests(dir.path(), &names).await;

        assert_all_clean(&read, &names);
    }

    #[tokio::test]
    async fn texts_that_would_grow_when_escaped_are_all_scanned_and_the_answer_fits() {
        let dir = repo();
        let names = ["tests/q1.rs", "tests/q2.rs", "tests/q3.rs"];
        for name in names {
            write(dir.path(), name, &"\"".repeat(1024 * 1024));
        }

        let read = read_tests(dir.path(), &names).await;

        assert_all_clean(&read, &names);
    }

    mod local_skip_scan {
        use super::*;
        use crate::factory::receipt::{Attempt, Reason, Verdict, check};

        #[tokio::test]
        async fn test_texts_past_64_mib_in_total_are_left_out_in_path_order() {
            let dir = repo();
            let names = [
                "tests/t1.rs",
                "tests/t2.rs",
                "tests/t3.rs",
                "tests/t4.rs",
                "tests/t5.rs",
            ];
            for name in names {
                write(dir.path(), name, &"c".repeat(16 * 1024 * 1024));
            }

            let read = read_tests(dir.path(), &names).await;

            assert_eq!(
                read.texts.keys().map(String::as_str).collect::<Vec<_>>(),
                names[..4]
            );
            assert_eq!(read.too_large, vec!["tests/t5.rs"]);
        }

        #[test]
        fn the_scan_waits_for_a_blocking_thread_and_does_not_hold_the_async_one() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .max_blocking_threads(1)
                .build()
                .unwrap();
            runtime.block_on(async {
                let (free, held) = std::sync::mpsc::channel::<()>();
                let busy = tokio::task::spawn_blocking(move || held.recv());
                let batch = b"one blob 10\n#[ignore]\n\ntwo blob 3\nfn \n".to_vec();
                let mut scan =
                    std::pin::pin!(scan_batch(batch, vec!["one".to_owned(), "two".to_owned()]));

                tokio::select! {
                    biased;
                    _ = &mut scan => panic!("the scan ran on the async thread"),
                    () = std::future::ready(()) => {}
                }

                free.send(()).unwrap();
                busy.await.unwrap().unwrap();
                assert_eq!(scan.await.unwrap(), ["#[ignore", ""]);
            });
        }

        #[test]
        fn texts_past_the_cap_are_dropped_last_first_and_named_until_the_answer_fits() {
            let text = "a".repeat(1000);
            let mut found = FileRead {
                texts: ["tests/a.rs", "tests/b.rs", "tests/c.rs"]
                    .map(|path| (path.to_owned(), text.clone()))
                    .into(),
                ..FileRead::default()
            };
            let kept = FileRead {
                texts: [("tests/a.rs".to_owned(), text.clone())].into(),
                too_large: vec!["tests/c.rs".to_owned(), "tests/b.rs".to_owned()],
                ..FileRead::default()
            };
            let cap = serde_json::to_vec(&kept).unwrap().len() + 1;

            fit(&mut found, cap).unwrap();

            assert_eq!(found.texts, kept.texts);
            assert_eq!(found.too_large, kept.too_large);
        }

        #[tokio::test]
        async fn a_receipt_citing_a_large_test_file_is_checked_by_its_skips_not_its_size() {
            let ignored = Verdict::Rejected(vec![receipt::Rejection {
                criterion: Some("One.".to_owned()),
                block: Some(
                    "criterion: One.\ntest: tests/big.rs\nimplementation: src/a.rs\nresult: pass"
                        .to_owned(),
                ),
                reason: Reason::Ignored("tests/big.rs".to_owned()),
            }]);
            for (last, token, expected) in [
                ("#[test]\nfn a() {}\n", "", Verdict::Accepted),
                (
                    "#[test]\n    #[ignore = \"slow\"]\nfn a() {}\n",
                    "#[ignore",
                    ignored.clone(),
                ),
                ("it.skip('a', () => {});\n", "it.skip", ignored),
            ] {
                let dir = repo();
                let filler = "let a = 1;\n".repeat(120 * 1024);
                assert!(filler.len() > 1024 * 1024);
                write(dir.path(), "tests/big.rs", &format!("{filler}{last}"));

                let read = read_tests(dir.path(), &["tests/big.rs"]).await;

                assert_eq!(read.too_large, Vec::<String>::new());
                assert_eq!(read.texts["tests/big.rs"], token);
                let verdict = check(&Attempt {
                    issue_body: "## Acceptance criteria\n\n- [ ] One.\n",
                    receipt: read.text.as_deref().unwrap(),
                    blobs: &read.blobs,
                    test_texts: &read.texts,
                    not_executed: &std::collections::BTreeSet::new(),
                });
                assert_eq!(verdict, expected, "{last}");
            }
        }
    }

    #[test]
    fn an_answer_still_too_large_with_no_test_texts_is_a_failed_read() {
        let mut found = FileRead {
            status: vec!["s".repeat(100)],
            texts: [("tests/a.rs".to_owned(), "a".to_owned())].into(),
            ..FileRead::default()
        };

        assert!(matches!(fit(&mut found, 100), Err(ReadError::Failed(_))));
        assert!(found.texts.is_empty());

        let mut small = FileRead {
            status: vec!["s".to_owned()],
            ..FileRead::default()
        };
        fit(&mut small, 100).unwrap();
        assert_eq!(small.status, vec!["s"]);
    }

    #[tokio::test]
    async fn at_most_500_named_paths_are_looked_up_and_the_rest_are_named_too_large() {
        let dir = repo();
        let mut lines = String::from("criterion: One.\ntest: tests/a.rs\n");
        for n in 0..600 {
            write(dir.path(), &format!("many/f{n:03}.txt"), "x\n");
            lines.push_str(&format!("implementation: many/f{n:03}.txt\n"));
        }
        lines.push_str("result: pass\n");
        let sha = commit_all(dir.path());
        write(dir.path(), ".factory/ac-receipt.txt", &lines);

        let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha, CAP)
            .await
            .unwrap();

        assert_eq!(read.blobs.len(), 500);
        assert_eq!(read.too_large.len(), 601 - 500);
        assert!(read.blobs.iter().all(|path| !read.too_large.contains(path)));
    }
}
