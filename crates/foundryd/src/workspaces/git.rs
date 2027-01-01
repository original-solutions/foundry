use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use foundry_proto::ids::ProjectId;

use super::access::Access;
use super::{CHECKS, Inner, Listed, WorkspaceError, is_commit_id, remove_any, worktrees_in};
use crate::git_auth::{GitAuth, NoToken};
use crate::process;

impl Inner {
    pub(super) async fn rev(
        &self,
        clone: &Path,
        reference: &str,
    ) -> Result<Option<String>, WorkspaceError> {
        match self
            .git(clone, "rev-parse", ["--verify", "--quiet", reference])
            .await
        {
            Ok(out) => Ok(Some(out.trim().to_owned())),
            Err(WorkspaceError::Git { ref stderr, .. }) if stderr.is_empty() => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(super) async fn auth(&self, logins: Vec<String>) -> Result<GitAuth, WorkspaceError> {
        let first = logins.first().cloned().unwrap_or_default();
        let Some(secrets) = self.secrets.clone() else {
            return Err(NoToken::Unset { login: first }.into());
        };
        let data = self.data.clone();
        let auth = tokio::task::spawn_blocking(move || {
            let login = crate::git_auth::first_login_with_token(&*secrets, &logins)
                .ok()
                .flatten()
                .unwrap_or(first);
            GitAuth::for_login(&*secrets, &login, &data)
        })
        .await??;
        Ok(auth)
    }

    pub(super) async fn fetch(
        &self,
        project: ProjectId,
        repo: &str,
        clone: &Path,
        auth: Option<&Access>,
    ) -> Result<BTreeMap<String, String>, WorkspaceError> {
        let Some(auth) = auth else {
            self.git(clone, "fetch", ["--quiet", "--no-prune", "origin"])
                .await?;
            return self.tracked(clone).await;
        };
        let before = self.tracked(clone).await?;
        self.in_fetch_repo(&project.to_string(), async |fetches: &Path| {
            if !before.is_empty() {
                let listed = self
                    .remote_git(
                        fetches,
                        Some(auth),
                        repo,
                        "ls-remote",
                        ["--heads", "--tags", "--", auth.url(repo)],
                    )
                    .await
                    .map_err(|e| match e {
                        WorkspaceError::Git {
                            command: "ls-remote",
                            stderr,
                        } => WorkspaceError::Git {
                            command: "fetch",
                            stderr,
                        },
                        WorkspaceError::GitWithStoredToken {
                            command: "ls-remote",
                            stderr,
                        } => WorkspaceError::GitWithStoredToken {
                            command: "fetch",
                            stderr,
                        },
                        other => other,
                    })?;
                if let Some(remote_refs) = parse_ls_remote_refs(&listed)
                    && !remote_refs.is_empty()
                    && remote_refs
                        .iter()
                        .all(|(reference, at)| before.get(reference) == Some(at))
                {
                    return Ok(before);
                }
            }
            self.download(fetches, repo, Some(auth), "--no-prune")
                .await?;
            self.land(clone, fetches).await?;
            self.tracked(clone).await
        })
        .await
    }

    pub(super) async fn carry_into(
        &self,
        staging: &Path,
        kept: &Path,
        refs: &BTreeMap<String, String>,
    ) -> Result<bool, WorkspaceError> {
        if !plain_objects(kept).await {
            remove_any(kept).await?;
            return Ok(false);
        }
        let objects = staging.join("objects");
        remove_any(&objects).await?;
        tokio::fs::rename(kept, &objects).await?;
        let info = objects.join("info");
        remove_any(&info).await?;
        tokio::fs::create_dir_all(&info).await?;
        let packed: String = refs
            .iter()
            .map(|(reference, at)| format!("{at} {reference}\n"))
            .collect();
        tokio::fs::write(staging.join("packed-refs"), packed).await?;
        Ok(true)
    }

    pub(super) async fn borrow_from(
        &self,
        staging: &Path,
        clone: &Path,
        refs: &BTreeMap<String, String>,
    ) -> Result<(), WorkspaceError> {
        let commits: BTreeSet<&String> = refs.values().collect();
        if commits.is_empty() {
            return Ok(());
        }
        let wanted: String = commits
            .iter()
            .map(|at| format!("+{at}:refs/borrowed/{at}\n"))
            .collect();
        let list = staging.join("borrowed");
        tokio::fs::write(&list, wanted).await?;
        let list = tokio::fs::File::open(&list).await?.into_std().await;
        self.run_git(
            staging,
            None,
            None,
            "fetch",
            [
                OsStr::new("--quiet"),
                OsStr::new("--no-tags"),
                OsStr::new("--no-write-fetch-head"),
                OsStr::new("--no-auto-gc"),
                OsStr::new("--stdin"),
                OsStr::new("--"),
                clone.as_os_str(),
            ],
            list.into(),
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn keep_from(&self, staging: &Path, kept: &Path) -> io::Result<()> {
        remove_any(kept).await?;
        tokio::fs::rename(staging.join("objects"), kept).await
    }

    pub(super) async fn download_ahead(
        &self,
        staging: &Path,
        repo: &str,
        auth: Option<&Access>,
    ) -> Result<(BTreeMap<String, String>, Option<String>), WorkspaceError> {
        self.git(staging, "config", ["gc.autoDetach", "false"])
            .await?;
        self.download(staging, repo, auth, "--prune").await?;
        let listed = self.remote_head(staging, repo, auth).await?;
        Ok((self.tracked(staging).await?, head_branch(&listed)))
    }

    pub(super) async fn land_moved(
        &self,
        clone: &Path,
        staging: &Path,
        before: &BTreeMap<String, String>,
        after: &BTreeMap<String, String>,
    ) -> Result<(), WorkspaceError> {
        let moved: Vec<(&String, &String)> = after
            .iter()
            .filter(|(reference, at)| before.get(*reference) != Some(*at))
            .collect();
        if moved.is_empty() {
            return Ok(());
        }
        let mut args = vec![
            OsStr::new("--quiet"),
            OsStr::new("--no-tags"),
            OsStr::new("--no-write-fetch-head"),
            OsStr::new("--"),
            staging.as_os_str(),
        ];
        args.extend(
            moved
                .iter()
                .map(|(reference, _)| OsStr::new(reference.as_str())),
        );
        self.git(clone, "fetch", args).await?;
        for (reference, at) in moved {
            let was = before.get(reference).map_or("", String::as_str);
            let updated = self
                .git(clone, "update-ref", ["--no-deref", reference, at, was])
                .await;
            if let Err(e) = updated
                && self.rev(clone, reference).await?.as_deref().unwrap_or("") == was
            {
                return Err(e);
            }
        }
        Ok(())
    }

    pub(super) async fn point_origin_head(
        &self,
        clone: &Path,
        branch: &str,
    ) -> Result<(), WorkspaceError> {
        self.git(
            clone,
            "symbolic-ref",
            [
                "refs/remotes/origin/HEAD".to_owned(),
                format!("refs/remotes/origin/{branch}"),
            ],
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn origin_url(&self, clone: &Path) -> Result<String, WorkspaceError> {
        let origin = self
            .git(clone, "config", ["--get", "remote.origin.url"])
            .await?;
        Ok(origin.trim_end_matches('\n').to_owned())
    }

    pub(super) async fn tracked(
        &self,
        repo: &Path,
    ) -> Result<BTreeMap<String, String>, WorkspaceError> {
        let path = repo.to_path_buf();
        if let Some(refs) =
            from_disk(move || read_refs_prefix(&path, &["refs/remotes/origin/", "refs/tags/"]))
                .await
        {
            return Ok(refs);
        }
        let listed = self
            .git(
                repo,
                "for-each-ref",
                [
                    "--format=%(objectname) %(refname)",
                    "refs/remotes/origin/",
                    "refs/tags/",
                ],
            )
            .await?;
        Ok(listed
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(_, reference)| *reference != "refs/remotes/origin/HEAD")
            .map(|(at, reference)| (reference.to_owned(), at.to_owned()))
            .collect())
    }

    pub(super) async fn local_branches(&self, repo: &Path) -> Result<Vec<String>, WorkspaceError> {
        let path = repo.to_path_buf();
        if let Some(refs) = from_disk(move || read_refs_prefix(&path, &["refs/heads/"])).await {
            return Ok(refs
                .into_keys()
                .filter_map(|r| r.strip_prefix("refs/heads/").map(str::to_owned))
                .collect());
        }
        let listed = self
            .git(
                repo,
                "for-each-ref",
                ["--format=%(refname:lstrip=2)", "refs/heads/"],
            )
            .await?;
        Ok(listed.lines().map(str::to_owned).collect())
    }

    pub(super) async fn worktree_head_branch(
        &self,
        folder: &Path,
        fallback: &str,
    ) -> Result<String, WorkspaceError> {
        let path = folder.to_path_buf();
        if let Some(branch) = from_disk(move || read_worktree_head_branch(&path)).await {
            return Ok(branch);
        }
        let head = self.git(folder, "symbolic-ref", ["HEAD"]).await?;
        Ok(head
            .trim()
            .strip_prefix("refs/heads/")
            .unwrap_or(fallback)
            .to_owned())
    }

    async fn download(
        &self,
        into: &Path,
        repo: &str,
        auth: Option<&Access>,
        prune: &'static str,
    ) -> Result<(), WorkspaceError> {
        self.remote_git(
            into,
            auth,
            repo,
            "fetch",
            [
                "--quiet",
                prune,
                "--no-tags",
                "--",
                auth.map_or(repo, |auth| auth.url(repo)),
                "+refs/heads/*:refs/remotes/origin/*",
                "+refs/tags/*:refs/tags/*",
            ],
        )
        .await
        .map(|_| ())
    }

    pub(super) async fn can_read(
        &self,
        repo: &str,
        access: Option<Access>,
        until: tokio::time::Instant,
    ) -> bool {
        let Some(access) = access else {
            let read = self.git(&self.data, "ls-remote", ["--", repo, "HEAD"]);
            return matches!(tokio::time::timeout_at(until, read).await, Ok(Ok(_)));
        };
        let stem = format!("{CHECKS}{}", ProjectId::random());
        self.in_fetch_repo(&stem, async |fetches: &Path| {
            let read = self.remote_head(fetches, repo, Some(&access));
            Ok(matches!(
                tokio::time::timeout_at(until, read).await,
                Ok(Ok(_))
            ))
        })
        .await
        .unwrap_or(false)
    }

    pub(super) async fn remote_head(
        &self,
        dir: &Path,
        repo: &str,
        auth: Option<&Access>,
    ) -> Result<String, WorkspaceError> {
        self.remote_git(
            dir,
            auth,
            repo,
            "ls-remote",
            [
                "--symref",
                "--",
                auth.map_or(repo, |auth| auth.url(repo)),
                "HEAD",
            ],
        )
        .await
    }

    async fn land(&self, clone: &Path, fetched: &Path) -> Result<(), WorkspaceError> {
        self.git(
            clone,
            "fetch",
            [
                OsStr::new("--quiet"),
                OsStr::new("--no-prune"),
                OsStr::new("--"),
                fetched.as_os_str(),
                OsStr::new("+refs/remotes/origin/*:refs/remotes/origin/*"),
                OsStr::new("+refs/tags/*:refs/tags/*"),
            ],
        )
        .await
        .map(|_| ())
    }

    async fn remote_git<I, S>(
        &self,
        dir: &Path,
        auth: Option<&Access>,
        repo: &str,
        command: &'static str,
        args: I,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        match auth {
            Some(auth) => self.git_with(dir, auth, repo, command, args).await,
            None => self.git(dir, command, args).await,
        }
    }

    pub(super) async fn default_branch(
        &self,
        project: ProjectId,
        repo: &str,
        clone: &Path,
        auth: Option<&Access>,
    ) -> Result<String, WorkspaceError> {
        let listed = match auth {
            None => {
                self.git(clone, "ls-remote", ["--symref", "origin", "HEAD"])
                    .await?
            }
            Some(auth) => {
                self.in_fetch_repo(&project.to_string(), async |fetches: &Path| {
                    self.remote_head(fetches, repo, Some(auth)).await
                })
                .await?
            }
        };
        head_branch(&listed).ok_or(WorkspaceError::NoDefaultBase)
    }

    pub(super) async fn in_fetch_repo<T>(
        &self,
        stem: &str,
        body: impl AsyncFnOnce(&Path) -> Result<T, WorkspaceError>,
    ) -> Result<T, WorkspaceError> {
        let fetches = self.fetch_repo(stem).await?;
        let done = body(&fetches).await;
        self.drop_fetch_repo(&fetches).await;
        done
    }

    pub(super) async fn drop_fetch_repo(&self, fetches: &Path) {
        if let Err(e) = remove_any(fetches).await {
            tracing::warn!(
                path = %fetches.display(),
                error = %e,
                "a fetch repo could not be removed; the next fetch removes it first"
            );
        }
    }

    pub(super) fn fetch_path(&self, stem: &str) -> PathBuf {
        self.data.join("fetches").join(format!("{stem}.git"))
    }

    pub(super) async fn fetch_repo(&self, stem: &str) -> Result<PathBuf, WorkspaceError> {
        let bare = self.fetch_path(stem);
        remove_any(&bare).await?;
        let partial = self
            .partial_bare(&self.data.join("fetches"), stem, false)
            .await?;
        tokio::fs::rename(&partial, &bare).await?;
        Ok(bare)
    }

    pub(super) async fn on_branch(
        &self,
        worktree: &Path,
        branch: &str,
    ) -> Result<bool, WorkspaceError> {
        let on = self
            .git(worktree, "rev-parse", ["--symbolic-full-name", "HEAD"])
            .await?;
        Ok(on.trim() == format!("refs/heads/{branch}"))
    }

    pub(super) async fn at_head(
        &self,
        worktree: &Path,
        branch: &str,
        head: &str,
    ) -> Result<bool, WorkspaceError> {
        let at = self.git(worktree, "rev-parse", ["HEAD"]).await?;
        let on = self.on_branch(worktree, branch).await?;
        Ok(at.trim() == head && on)
    }

    pub(super) async fn has_ref(
        &self,
        clone: &Path,
        reference: &str,
    ) -> Result<bool, WorkspaceError> {
        Ok(self.rev(clone, reference).await?.is_some())
    }

    pub(super) async fn registered(
        &self,
        clone: &Path,
        worktree: &Path,
    ) -> Result<Option<(PathBuf, String)>, WorkspaceError> {
        let wt_dir = clone.join("worktrees");
        let has_worktrees = match tokio::fs::read_dir(&wt_dir).await {
            Ok(mut entries) => !matches!(entries.next_entry().await, Ok(None)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(_) => true,
        };
        if !has_worktrees {
            return Ok(None);
        }
        let tail = |p: &Path| {
            (
                p.file_name().map(OsStr::to_owned),
                p.parent().and_then(Path::file_name).map(OsStr::to_owned),
            )
        };
        Ok(self.worktrees(clone).await?.into_iter().find_map(|listed| {
            let head = listed
                .head
                .filter(|_| tail(&listed.path) == tail(worktree))?;
            Some((listed.path, head))
        }))
    }

    pub(super) async fn worktrees(&self, clone: &Path) -> Result<Vec<Listed>, WorkspaceError> {
        let list = self.git(clone, "worktree", ["list", "--porcelain"]).await?;
        Ok(worktrees_in(&list))
    }

    pub(super) async fn git<I, S>(
        &self,
        dir: &Path,
        command: &'static str,
        args: I,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.git_on(dir, None, command, args).await
    }

    pub(super) async fn git_on<I, S>(
        &self,
        dir: &Path,
        index: Option<&Path>,
        command: &'static str,
        args: I,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run_git(dir, index, None, command, args, Stdio::null())
            .await
    }

    async fn git_with<I, S>(
        &self,
        dir: &Path,
        auth: &Access,
        repo: &str,
        command: &'static str,
        args: I,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let given = Some((auth.auth(), repo));
        self.run_git(dir, None, given, command, args, Stdio::null())
            .await
            .map_err(|e| auth.explain(e))
    }

    async fn run_git<I, S>(
        &self,
        dir: &Path,
        index: Option<&Path>,
        auth: Option<(&GitAuth, &str)>,
        command: &'static str,
        args: I,
        stdin: Stdio,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut run = std::process::Command::new(&self.git);
        if let Some((auth, repo)) = auth {
            auth.apply(&mut run);
            crate::git_auth::in_repo(&mut run, dir);
            crate::git_auth::allow_local_remote(&mut run, repo);
        }
        if let Some(index) = index {
            run.env("GIT_INDEX_FILE", index);
        }
        run.arg(command)
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(stdin);
        Ok(self.git_output(command, run, &[0]).await?.1)
    }

    pub(super) async fn git_output(
        &self,
        command: &'static str,
        run: std::process::Command,
        answers: &[i32],
    ) -> Result<(i32, String), WorkspaceError> {
        let failed = |stderr: String| WorkspaceError::Git { command, stderr };
        let mut run = tokio::process::Command::from(run);
        let out = match process::output_within(&mut run, self.git_within).await {
            Some(Ok(out)) => out,
            Some(Err(e)) => return Err(failed(format!("git could not be run: {e}"))),
            None => {
                return Err(failed(format!(
                    "did not finish within {} s and was stopped",
                    self.git_within.as_secs_f32()
                )));
            }
        };
        match out.status.code() {
            Some(code) if answers.contains(&code) => {
                Ok((code, String::from_utf8_lossy(&out.stdout).into_owned()))
            }
            _ => Err(failed(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            )),
        }
    }

    pub(super) async fn clone_for(
        &self,
        project: ProjectId,
        repo: &str,
    ) -> Result<PathBuf, WorkspaceError> {
        let bare = self.clone_path(project);
        if tokio::fs::try_exists(&bare).await? {
            if self.origin_url(&bare).await? != repo {
                let old = self
                    .git(
                        &bare,
                        "for-each-ref",
                        ["--format=%(refname)", "refs/remotes/origin/"],
                    )
                    .await?;
                for reference in old.lines() {
                    self.git(&bare, "update-ref", ["--no-deref", "-d", reference])
                        .await?;
                }
                self.git(&bare, "remote", ["set-url", "--", "origin", repo])
                    .await?;
            }
            return Ok(bare);
        }
        let parent = bare.parent().unwrap_or(&self.data);
        let partial = self
            .partial_bare(parent, &project.to_string(), true)
            .await?;
        self.git(&partial, "remote", ["add", "--", "origin", repo])
            .await?;
        tokio::fs::rename(&partial, &bare).await?;
        Ok(bare)
    }

    async fn partial_bare(
        &self,
        parent: &Path,
        stem: &str,
        template: bool,
    ) -> Result<PathBuf, WorkspaceError> {
        tokio::fs::create_dir_all(parent).await?;
        let partial = parent.join(format!("{stem}.partial"));
        remove_any(&partial).await?;
        if !template {
            let dir = partial.clone();
            tokio::task::spawn_blocking(move || init_bare_empty(&dir))
                .await
                .map_err(io::Error::other)??;
            return Ok(partial);
        }
        let args = [
            OsStr::new("--quiet"),
            OsStr::new("--bare"),
            OsStr::new("--"),
            partial.as_os_str(),
        ];
        self.git(parent, "init", args).await?;
        Ok(partial)
    }
}

fn parse_ls_remote_refs(listed: &str) -> Option<BTreeMap<String, String>> {
    let mut refs = BTreeMap::new();
    for line in listed.lines() {
        if line.is_empty() {
            continue;
        }
        let (oid, name) = line.split_once('\t')?;
        if !is_commit_id(oid) {
            return None;
        }
        if name.ends_with("^{}") {
            continue;
        }
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            refs.insert(format!("refs/remotes/origin/{branch}"), oid.to_owned());
        } else if name.starts_with("refs/tags/") {
            refs.insert(name.to_owned(), oid.to_owned());
        } else {
            return None;
        }
    }
    Some(refs)
}

fn init_bare_empty(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir.join("objects/info"))?;
    std::fs::create_dir_all(dir.join("objects/pack"))?;
    std::fs::create_dir_all(dir.join("refs/heads"))?;
    std::fs::create_dir_all(dir.join("refs/tags"))?;
    std::fs::write(dir.join("HEAD"), b"ref: refs/heads/master\n")?;
    std::fs::write(
        dir.join("config"),
        b"[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = true\n",
    )?;
    Ok(())
}

async fn from_disk<T: Send + 'static>(
    read: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    tokio::task::spawn_blocking(read).await.ok().flatten()
}

fn read_refs_prefix(repo: &Path, prefixes: &[&str]) -> Option<BTreeMap<String, String>> {
    if repo.join("reftable").try_exists().unwrap_or(true) {
        return None;
    }
    let mut refs = BTreeMap::new();
    for prefix in prefixes {
        let dir = repo.join(prefix.trim_end_matches('/'));
        match dir.try_exists() {
            Ok(false) => continue,
            Ok(true) => collect_loose_refs(&dir, prefix, &mut refs)?,
            Err(_) => return None,
        }
    }
    let matches_prefix = |name: &str| prefixes.iter().any(|p| name.starts_with(p));
    match std::fs::read_to_string(repo.join("packed-refs")) {
        Ok(packed) => {
            for line in packed.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                    continue;
                }
                let (oid, name) = line.split_once(' ')?;
                if !is_commit_id(oid) {
                    return None;
                }
                if name != "refs/remotes/origin/HEAD" && matches_prefix(name) {
                    refs.entry(name.to_owned())
                        .or_insert_with(|| oid.to_owned());
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    Some(refs)
}

fn collect_loose_refs(dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) -> Option<()> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        let ft = entry.file_type().ok()?;
        let full = format!("{prefix}{name}");
        if ft.is_dir() {
            collect_loose_refs(&entry.path(), &format!("{full}/"), out)?;
        } else if ft.is_file() {
            if full == "refs/remotes/origin/HEAD" {
                continue;
            }
            let content = std::fs::read_to_string(entry.path()).ok()?;
            let trimmed = content.trim();
            if !is_commit_id(trimmed) {
                return None;
            }
            out.insert(full, trimmed.to_owned());
        } else {
            return None;
        }
    }
    Some(())
}

pub(super) fn read_worktree_gitdir(folder: &Path) -> Option<PathBuf> {
    let dot_git = std::fs::read_to_string(folder.join(".git")).ok()?;
    let gitdir_str = dot_git.trim().strip_prefix("gitdir:")?.trim();
    let p = Path::new(gitdir_str);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else {
        Some(folder.join(p))
    }
}

fn read_worktree_head_branch(folder: &Path) -> Option<String> {
    let gitdir = read_worktree_gitdir(folder)?;
    let common = gitdir.join(
        std::fs::read_to_string(gitdir.join("commondir"))
            .ok()?
            .trim(),
    );
    if [&gitdir, &common]
        .iter()
        .any(|dir| dir.join("reftable").try_exists().unwrap_or(true))
    {
        return None;
    }
    let head = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_owned)
}

fn head_branch(listed: &str) -> Option<String> {
    listed
        .lines()
        .find_map(|line| {
            line.strip_prefix("ref: refs/heads/")?
                .strip_suffix("\tHEAD")
        })
        .map(str::to_owned)
}

async fn plain_objects(kept: &Path) -> bool {
    if !plain_dir(kept).await {
        return false;
    }
    let Ok(mut entries) = tokio::fs::read_dir(kept).await else {
        return false;
    };
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => return true,
            Err(_) => return false,
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        let loose = name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit());
        if !(loose || name == "pack" || name == "info") || !only_files(&entry.path()).await {
            return false;
        }
    }
}

async fn plain_dir(path: &Path) -> bool {
    matches!(tokio::fs::symlink_metadata(path).await, Ok(meta) if meta.is_dir())
}

async fn only_files(dir: &Path) -> bool {
    if !plain_dir(dir).await {
        return false;
    }
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return false;
    };
    loop {
        match entries.next_entry().await {
            Ok(Some(entry)) => {
                if !matches!(entry.file_type().await, Ok(kind) if kind.is_file()) {
                    return false;
                }
            }
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(root: &Path, head: &str) -> (PathBuf, PathBuf, PathBuf) {
        let common = root.join("clone.git");
        let gitdir = common.join("worktrees").join("run-1");
        let folder = root.join("run-1");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        std::fs::write(gitdir.join("HEAD"), head).unwrap();
        std::fs::write(
            folder.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        (folder, gitdir, common)
    }

    #[test]
    fn a_worktree_head_is_read_from_disk_unless_the_clone_uses_reftable() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, _, common) = worktree(dir.path(), "ref: refs/heads/run-1\n");
        assert_eq!(read_worktree_head_branch(&folder).as_deref(), Some("run-1"));

        std::fs::write(
            common.join("worktrees/run-1/HEAD"),
            "ref: refs/heads/.invalid\n",
        )
        .unwrap();
        std::fs::create_dir(common.join("reftable")).unwrap();
        assert_eq!(read_worktree_head_branch(&folder), None);
    }

    #[test]
    fn a_worktree_with_its_own_reftable_or_no_commondir_is_left_to_git() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, gitdir, _) = worktree(dir.path(), "ref: refs/heads/.invalid\n");
        std::fs::create_dir(gitdir.join("reftable")).unwrap();
        assert_eq!(read_worktree_head_branch(&folder), None);

        std::fs::remove_dir(gitdir.join("reftable")).unwrap();
        std::fs::remove_file(gitdir.join("commondir")).unwrap();
        assert_eq!(read_worktree_head_branch(&folder), None);
    }
}
