use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use foundry_proto::ids::ProjectId;

use super::{Inner, WorkspaceError, remove_any, worktrees_in};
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
        auth: Option<&GitAuth>,
    ) -> Result<(), WorkspaceError> {
        let Some(auth) = auth else {
            self.git(clone, "fetch", ["--quiet", "--no-prune", "origin"])
                .await?;
            return Ok(());
        };
        self.in_fetch_repo(&project.to_string(), async |fetches: &Path| {
            self.download(fetches, repo, Some(auth), "--no-prune")
                .await?;
            self.land(clone, fetches).await
        })
        .await
    }

    pub(super) async fn carry_into(
        &self,
        staging: &Path,
        kept: &Path,
        refs: &BTreeMap<String, String>,
    ) -> Result<(), WorkspaceError> {
        if !plain_objects(kept).await {
            remove_any(kept).await?;
            return Ok(());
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
        Ok(())
    }

    pub(super) async fn keep_from(&self, staging: &Path, kept: &Path) -> io::Result<()> {
        remove_any(kept).await?;
        tokio::fs::rename(staging.join("objects"), kept).await
    }

    pub(super) async fn download_ahead(
        &self,
        staging: &Path,
        repo: &str,
        auth: Option<&GitAuth>,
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

    async fn download(
        &self,
        into: &Path,
        repo: &str,
        auth: Option<&GitAuth>,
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
                repo,
                "+refs/heads/*:refs/remotes/origin/*",
                "+refs/tags/*:refs/tags/*",
            ],
        )
        .await
        .map(|_| ())
    }

    async fn remote_head(
        &self,
        dir: &Path,
        repo: &str,
        auth: Option<&GitAuth>,
    ) -> Result<String, WorkspaceError> {
        self.remote_git(
            dir,
            auth,
            repo,
            "ls-remote",
            ["--symref", "--", repo, "HEAD"],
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
        auth: Option<&GitAuth>,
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
        auth: Option<&GitAuth>,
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
        if let Err(e) = remove_any(&fetches).await {
            tracing::warn!(
                path = %fetches.display(),
                error = %e,
                "a fetch repo could not be removed; the next fetch removes it first"
            );
        }
        done
    }

    async fn fetch_repo(&self, stem: &str) -> Result<PathBuf, WorkspaceError> {
        let parent = self.data.join("fetches");
        let bare = parent.join(format!("{stem}.git"));
        remove_any(&bare).await?;
        let partial = self.partial_bare(&parent, stem, false).await?;
        tokio::fs::rename(&partial, &bare).await?;
        Ok(bare)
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
        let list = self.git(clone, "worktree", ["list", "--porcelain"]).await?;
        let tail = |p: &Path| {
            (
                p.file_name().map(OsStr::to_owned),
                p.parent().and_then(Path::file_name).map(OsStr::to_owned),
            )
        };
        Ok(worktrees_in(&list).into_iter().find_map(|listed| {
            let head = listed
                .head
                .filter(|_| tail(&listed.path) == tail(worktree))?;
            Some((listed.path, head))
        }))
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
        self.run_git(dir, index, None, command, args).await
    }

    async fn git_with<I, S>(
        &self,
        dir: &Path,
        auth: &GitAuth,
        repo: &str,
        command: &'static str,
        args: I,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run_git(dir, None, Some((auth, repo)), command, args)
            .await
    }

    async fn run_git<I, S>(
        &self,
        dir: &Path,
        index: Option<&Path>,
        auth: Option<(&GitAuth, &str)>,
        command: &'static str,
        args: I,
    ) -> Result<String, WorkspaceError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let failed = |stderr: String| WorkspaceError::Git { command, stderr };
        let mut run = tokio::process::Command::new(&self.git);
        if let Some((auth, repo)) = auth {
            auth.apply(run.as_std_mut());
            run.env("GIT_DIR", dir).env("GIT_COMMON_DIR", dir);
            if repo.starts_with('/') || repo.starts_with("file://") {
                run.env("GIT_ALLOW_PROTOCOL", "https:file");
            }
        }
        if let Some(index) = index {
            run.env("GIT_INDEX_FILE", index);
        }
        run.arg(command)
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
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
        if !out.status.success() {
            return Err(failed(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub(super) async fn clone_for(
        &self,
        project: ProjectId,
        repo: &str,
    ) -> Result<PathBuf, WorkspaceError> {
        let parent = self.data.join("clones");
        let bare = parent.join(format!("{project}.git"));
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
        let partial = self
            .partial_bare(&parent, &project.to_string(), true)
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
        let mut args = vec![OsStr::new("--quiet"), OsStr::new("--bare")];
        if !template {
            args.push(OsStr::new("--template="));
        }
        args.extend([OsStr::new("--"), partial.as_os_str()]);
        self.git(parent, "init", args).await?;
        Ok(partial)
    }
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
