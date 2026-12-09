use std::ffi::OsStr;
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
            self.download(fetches, repo, Some(auth)).await?;
            self.land(clone, fetches).await
        })
        .await
    }

    pub(super) async fn fetch_ahead_of(
        &self,
        project: ProjectId,
        repo: &str,
        clone: &Path,
        logins: Option<Vec<String>>,
    ) -> Result<(), WorkspaceError> {
        let auth = match logins {
            Some(logins) => Some(self.auth(logins).await?),
            None => None,
        };
        let generation = self.fetch_generation(project);
        self.in_fetch_repo(&format!("{project}-ahead"), async |staging: &Path| {
            if auth.is_none() {
                let info = staging.join("objects").join("info");
                tokio::fs::create_dir_all(&info).await?;
                let objects = clone.join("objects");
                tokio::fs::write(info.join("alternates"), format!("{}\n", objects.display()))
                    .await?;
            }
            self.download(staging, repo, auth.as_ref()).await?;
            let listed = self
                .remote_git(
                    staging,
                    auth.as_ref(),
                    repo,
                    "ls-remote",
                    ["--symref", "--", repo, "HEAD"],
                )
                .await?;
            let default = head_branch(&listed);
            let lock = self.lock(project);
            let _held = lock.lock().await;
            if self.fetch_generation(project) != generation {
                return Ok(());
            }
            let origin = self
                .git(clone, "config", ["--get", "remote.origin.url"])
                .await?;
            if origin.trim_end_matches('\n') != repo {
                return Ok(());
            }
            self.land(clone, staging).await?;
            if let Some(branch) = &default {
                self.git(
                    clone,
                    "symbolic-ref",
                    [
                        "refs/remotes/origin/HEAD".to_owned(),
                        format!("refs/remotes/origin/{branch}"),
                    ],
                )
                .await?;
            }
            self.record_fetch(project, repo, default);
            Ok(())
        })
        .await
    }

    async fn download(
        &self,
        into: &Path,
        repo: &str,
        auth: Option<&GitAuth>,
    ) -> Result<(), WorkspaceError> {
        self.remote_git(
            into,
            auth,
            repo,
            "fetch",
            [
                "--quiet",
                "--no-prune",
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
                    self.git_with(
                        fetches,
                        auth,
                        repo,
                        "ls-remote",
                        ["--symref", "--", repo, "HEAD"],
                    )
                    .await
                })
                .await?
            }
        };
        head_branch(&listed).ok_or(WorkspaceError::NoDefaultBase)
    }

    async fn in_fetch_repo<T>(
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
            let origin = self
                .git(&bare, "config", ["--get", "remote.origin.url"])
                .await?;
            if origin.trim_end_matches('\n') != repo {
                let old = self
                    .git(
                        &bare,
                        "for-each-ref",
                        ["--format=%(refname)", "refs/remotes/origin/"],
                    )
                    .await?;
                for reference in old.lines() {
                    self.git(&bare, "update-ref", ["-d", reference]).await?;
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
