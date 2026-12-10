use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use foundry_proto::ids::ProjectId;

use super::{Inner, Kept, WorkspaceError, lock, remove_any, worktrees_in};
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
    ) -> Result<BTreeMap<String, String>, WorkspaceError> {
        let Some(auth) = auth else {
            self.git(clone, "fetch", ["--quiet", "--no-prune", "origin"])
                .await?;
            return self.tracked(clone).await;
        };
        let kept = self
            .data
            .join("fetches")
            .join(format!("{project}-create.objects"));
        let before = self.tracked(clone).await?;
        self.in_fetch_repo(&project.to_string(), async |fetches: &Path| {
            if !before.is_empty() {
                let listed = self
                    .remote_git(
                        fetches,
                        Some(auth),
                        repo,
                        "ls-remote",
                        ["--heads", "--tags", "--", repo],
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
            let carried = lock(&self.kept_create)
                .remove(&project)
                .filter(|k| k.repo == repo)
                .map(|k| k.refs);
            match &carried {
                Some(refs) => self.carry_into(fetches, &kept, refs).await?,
                None => remove_any(&kept).await?,
            }
            self.download(fetches, repo, Some(auth), "--no-prune")
                .await?;
            let after = self.tracked(fetches).await?;
            let changed = after
                .iter()
                .any(|(reference, at)| before.get(reference) != Some(at));
            let landed = if changed {
                self.land(clone, fetches).await?;
                self.tracked(clone).await?
            } else {
                before
            };
            self.keep_from(fetches, &kept).await?;
            lock(&self.kept_create).insert(
                project,
                Kept {
                    repo: repo.to_owned(),
                    refs: after,
                },
            );
            Ok(landed)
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
        let path = clone.to_path_buf();
        if let Some(url) = tokio::task::spawn_blocking(move || read_origin_url(&path))
            .await
            .ok()
            .flatten()
        {
            return Ok(url);
        }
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
        if let Some(refs) = tokio::task::spawn_blocking(move || {
            read_refs_prefix(&path, &["refs/remotes/origin/", "refs/tags/"])
        })
        .await
        .ok()
        .flatten()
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
        if let Some(refs) =
            tokio::task::spawn_blocking(move || read_refs_prefix(&path, &["refs/heads/"]))
                .await
                .ok()
                .flatten()
        {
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
        if let Some(branch) = tokio::task::spawn_blocking(move || read_worktree_head_branch(&path))
            .await
            .ok()
            .flatten()
        {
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
        let wt_dir = clone.join("worktrees");
        let has_worktrees = match tokio::fs::read_dir(&wt_dir).await {
            Ok(mut entries) => entries.next_entry().await.ok().flatten().is_some(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(_) => true,
        };
        if !has_worktrees {
            return Ok(None);
        }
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

    pub(super) async fn try_clone_worktree_new(
        &self,
        project: ProjectId,
        clone: &Path,
        folder: &Path,
        branch: &str,
        start: &str,
    ) -> bool {
        if !cfg!(target_os = "macos")
            || self.git != OsStr::new("git")
            || !is_oid(start)
            || !is_safe_loose_branch(branch)
        {
            return false;
        }
        let data = self.data.clone();
        let clone = clone.to_path_buf();
        let folder = folder.to_path_buf();
        let branch = branch.to_owned();
        let start = start.to_owned();
        tokio::task::spawn_blocking(move || {
            clone_worktree_from_cache(&data, project, &clone, &folder, &branch, &start)
        })
        .await
        .unwrap_or(false)
    }

    pub(super) async fn populate_worktree_cache(
        &self,
        project: ProjectId,
        folder: &Path,
        start: &str,
    ) {
        if !cfg!(target_os = "macos") || self.git != OsStr::new("git") || !is_oid(start) {
            return;
        }
        let data = self.data.clone();
        let folder = folder.to_path_buf();
        let start = start.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            store_worktree_cache(&data, project, &folder, &start);
        })
        .await;
    }
}

#[cfg(target_os = "macos")]
// SAFETY: `clonefile` is part of libSystem on macOS and takes two NUL-terminated C paths plus flags.
unsafe extern "C" {
    fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32) -> i32;
}

#[cfg(target_os = "macos")]
fn clone_path(src: &Path, dst: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    let src_c = CString::new(src.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path holds NUL"))?;
    let dst_c = CString::new(dst.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path holds NUL"))?;
    // SAFETY: `src_c` and `dst_c` are valid NUL-terminated C strings alive for the duration of the call.
    let rc = unsafe { clonefile(src_c.as_ptr(), dst_c.as_ptr(), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn clone_path(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

fn is_safe_loose_branch(branch: &str) -> bool {
    if branch.is_empty()
        || branch == "HEAD"
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.contains("//")
        || branch.contains("..")
    {
        return false;
    }
    branch.split('/').all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && !part.starts_with('-')
            && !part.ends_with('.')
            && !part.ends_with(".lock")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    })
}

fn clone_worktree_from_cache(
    data: &Path,
    project: ProjectId,
    clone: &Path,
    folder: &Path,
    branch: &str,
    start: &str,
) -> bool {
    if clone.join("reftable").exists() || clone.join("hooks/post-checkout").exists() {
        return false;
    }
    let entry = data
        .join("worktree-cache")
        .join(project.to_string())
        .join(start);
    let cached_tree = entry.join("tree");
    let cached_index = entry.join("index");
    let tree_ok = std::fs::symlink_metadata(&cached_tree).is_ok_and(|m| m.is_dir());
    let index_ok = std::fs::symlink_metadata(&cached_index).is_ok_and(|m| m.is_file());
    if !tree_ok || !index_ok || folder.exists() {
        return false;
    }
    let Some(admin_name) = folder.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let admin_dir = clone.join("worktrees").join(admin_name);
    if admin_dir.exists() {
        return false;
    }
    let ref_path = clone.join("refs/heads").join(branch);
    if ref_path.exists() {
        return false;
    }
    if let Some(parent) = folder.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let created = (|| -> io::Result<()> {
        clone_path(&cached_tree, folder)?;
        std::fs::create_dir_all(&admin_dir)?;
        std::fs::write(admin_dir.join("commondir"), b"../..\n")?;
        std::fs::write(
            admin_dir.join("HEAD"),
            format!("ref: refs/heads/{branch}\n"),
        )?;
        let canon_folder = std::fs::canonicalize(folder)?;
        let canon_admin = std::fs::canonicalize(&admin_dir)?;
        std::fs::write(
            admin_dir.join("gitdir"),
            format!("{}/.git\n", canon_folder.display()),
        )?;
        clone_path(&cached_index, &admin_dir.join("index"))?;
        std::fs::write(
            folder.join(".git"),
            format!("gitdir: {}\n", canon_admin.display()),
        )?;
        if let Some(parent) = ref_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut ref_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&ref_path)?;
        ref_file.write_all(format!("{start}\n").as_bytes())?;
        Ok(())
    })();
    if created.is_ok() {
        return true;
    }
    let _ = std::fs::remove_dir_all(folder);
    let _ = std::fs::remove_dir_all(&admin_dir);
    false
}

fn store_worktree_cache(data: &Path, project: ProjectId, folder: &Path, start: &str) {
    if folder.join(".gitmodules").exists() {
        return;
    }
    let Some(admin_dir) = read_worktree_gitdir(folder) else {
        return;
    };
    let src_index = admin_dir.join("index");
    if !std::fs::symlink_metadata(&src_index).is_ok_and(|m| m.is_file()) {
        return;
    }
    let project_cache = data.join("worktree-cache").join(project.to_string());
    let target = project_cache.join(start);
    if target.join("tree").is_dir() && target.join("index").is_file() {
        return;
    }
    if std::fs::create_dir_all(&project_cache).is_err() {
        return;
    }
    let tmp = project_cache.join(format!(".tmp-{}", uuid::Uuid::new_v4()));
    let built = (|| -> io::Result<()> {
        std::fs::create_dir(&tmp)?;
        let tmp_tree = tmp.join("tree");
        clone_path(folder, &tmp_tree)?;
        std::fs::remove_file(tmp_tree.join(".git"))?;
        clone_path(&src_index, &tmp.join("index"))?;
        std::fs::rename(&tmp, &target)?;
        Ok(())
    })();
    if built.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
        return;
    }
    if let Ok(entries) = std::fs::read_dir(&project_cache) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name != start && !name.starts_with(".tmp-") {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn parse_ls_remote_refs(listed: &str) -> Option<BTreeMap<String, String>> {
    let mut refs = BTreeMap::new();
    for line in listed.lines() {
        if line.is_empty() {
            continue;
        }
        let (oid, name) = line.split_once('\t')?;
        if !is_oid(oid) {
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

fn read_origin_url(clone: &Path) -> Option<String> {
    let text = std::fs::read_to_string(clone.join("config")).ok()?;
    let mut in_origin = false;
    let mut found: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return None;
            }
            let inner = line[1..line.len() - 1].trim();
            let lower = inner.to_ascii_lowercase();
            if lower == "include" || lower.starts_with("include ") || lower.starts_with("includeif")
            {
                return None;
            }
            in_origin = inner == "remote \"origin\"" || inner == "remote \"origin\" ";
            continue;
        }
        if !in_origin {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let value = value.trim();
            if value.contains('"')
                || value.contains('\\')
                || value.contains('#')
                || value.contains(';')
            {
                return None;
            }
            found = Some(value.to_owned());
        }
    }
    found
}

fn is_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_refs_prefix(repo: &Path, prefixes: &[&str]) -> Option<BTreeMap<String, String>> {
    if repo.join("reftable").exists() {
        return None;
    }
    let mut refs = BTreeMap::new();
    let matches_prefix = |name: &str| prefixes.iter().any(|p| name.starts_with(p));
    if let Ok(packed) = std::fs::read_to_string(repo.join("packed-refs")) {
        for line in packed.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            let (oid, name) = line.split_once(' ')?;
            if !is_oid(oid) {
                return None;
            }
            if name != "refs/remotes/origin/HEAD" && matches_prefix(name) {
                refs.insert(name.to_owned(), oid.to_owned());
            }
        }
    }
    for prefix in prefixes {
        let dir = repo.join(prefix.trim_end_matches('/'));
        if !dir.exists() {
            continue;
        }
        collect_loose_refs(&dir, prefix, &mut refs)?;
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
            if !is_oid(trimmed) {
                return None;
            }
            out.insert(full, trimmed.to_owned());
        } else {
            return None;
        }
    }
    Some(())
}

fn read_worktree_gitdir(folder: &Path) -> Option<PathBuf> {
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
