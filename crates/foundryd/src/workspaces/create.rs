use std::ffi::OsStr;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use foundry_proto::factory::{IssueKey, RunId};
use foundry_proto::ids::{ProjectId, WorkspaceId};
use foundry_proto::record::Workspace;

use crate::capacity::Place;
use crate::review_prompts::Prompts;

use super::{
    Branched, Checkout, FactoryTag, Inner, LocalCommits, Marker, ONE_WORKER_PER_CORE, Plan,
    ReviewSettle, ReviewSetup, SETUP_LIMITED, Setup, WorkspaceError, as_worktree, branch_refused,
    fold, is_commit_id, legacy_able, lock, marker_of, safe_branch, setup, sh,
};

const ONLY_HERE_LISTED: usize = 10;

fn only_here_range(was: &str) -> [&str; 4] {
    [was, "--not", "--remotes", "--"]
}

struct OnlyHere {
    commits: Vec<String>,
    count: usize,
}

pub(super) fn only_here_count(printed: &str) -> Result<usize, WorkspaceError> {
    printed
        .trim()
        .parse::<usize>()
        .map_err(|_| WorkspaceError::Git {
            command: "rev-list",
            stderr: format!(
                "printed {:?} where a count of commits was due",
                printed.trim()
            ),
        })
}

fn turn_of(
    factory: Option<&FactoryTag>,
    provision: &Setup,
    scheduled: bool,
) -> (Place, Option<RunId>) {
    let place = match (factory, provision) {
        (None, _) if !scheduled => Place::Person,
        (Some(_), Setup::Commands { .. }) => Place::Gate,
        _ => Place::Other,
    };
    (place, factory.and_then(|tag| tag.run.parse().ok()))
}

impl Inner {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn create(
        &self,
        project: ProjectId,
        name: &str,
        checkout: Checkout,
        provision: Setup,
        factory: Option<&FactoryTag>,
        login: Option<String>,
        local: LocalCommits,
        scheduled: bool,
    ) -> Result<WorkspaceId, WorkspaceError> {
        match &checkout {
            Checkout::NewBranch {
                branch: Some(branch),
                ..
            }
            | Checkout::Branch { name: branch }
                if branch_refused(branch) =>
            {
                return Err(WorkspaceError::BranchRefused(branch.clone()));
            }
            Checkout::Commit { sha } if !is_commit_id(sha) => {
                return Err(WorkspaceError::NotACommitId(sha.clone()));
            }
            _ => {}
        }
        let env = if factory.is_some() {
            crate::git_auth::helpers_off_env()
        } else {
            Vec::new()
        };
        let turn = turn_of(factory, &provision, scheduled);
        let (repo, credential) = self.source_of(project, login).await?;
        let id = WorkspaceId::random();
        let folder = self.id_folder(project, id);
        let lock = self.lock(project);
        let _held = lock.lock().await;
        if let Some(tag) = factory
            && let Some((made, due)) = self.answered(project, tag, name).await?
        {
            return self.retry_setup(made, due, turn, env).await;
        }
        let held = local == LocalCommits::Held;
        let auth = if held {
            None
        } else {
            self.access(credential).await?
        };
        let clone = self.clone_for(project, &repo).await?;
        let recent = factory
            .is_none()
            .then(|| self.fetched_recently(project, &repo))
            .flatten();
        let mut checkout = checkout;
        if let (Some(recent), Checkout::NewBranch { base, .. }) = (&recent, &mut checkout)
            && base.trim().is_empty()
        {
            *base = match self.fresh_default(recent) {
                Some(default) => default,
                None => {
                    self.asked_default(project, &repo, &clone, auth.as_ref())
                        .await?
                }
            };
        }
        let fetched = match (&recent, needed_ref(&checkout)) {
            (Some(recent), Some(reference)) => match recent.landed.get(&reference) {
                Some(landed) => {
                    self.rev(&clone, &reference).await?.as_deref() == Some(landed.as_str())
                }
                None => false,
            },
            _ => false,
        };
        let landed_refs = if !fetched && !held {
            let started = self.clock.now();
            let landed = self.fetch(project, &repo, &clone, auth.as_ref()).await?;
            self.record_fetch(project, &repo, started, None, landed.clone());
            Some(landed)
        } else {
            recent.as_ref().map(|r| r.landed.clone())
        };
        let checkout = match checkout {
            Checkout::NewBranch { base, branch } if base.trim().is_empty() => {
                let base = self
                    .asked_default(project, &repo, &clone, auth.as_ref())
                    .await?;
                Checkout::NewBranch { base, branch }
            }
            checkout => checkout,
        };
        let plan = self
            .plan(
                project,
                &clone,
                &folder,
                name,
                &checkout,
                landed_refs.as_ref(),
                local,
            )
            .await?;
        let mut branched = None;
        let made = async {
            let (branch, base) = match &plan {
                Plan::New {
                    branch,
                    start,
                    base,
                } => {
                    let branch_made = self
                        .git(
                            &clone,
                            "branch",
                            ["--quiet", "--no-track", "--", branch, start],
                        )
                        .await;
                    if let Err(error) = branch_made {
                        return Err(
                            if self
                                .has_ref(&clone, &format!("refs/heads/{branch}"))
                                .await?
                            {
                                WorkspaceError::BranchExists(branch.clone())
                            } else {
                                error
                            },
                        );
                    }
                    branched = Some(Branched {
                        reference: format!("refs/heads/{branch}"),
                        made_at: start.clone(),
                        was: None,
                    });
                    self.git(
                        &clone,
                        "-c",
                        [
                            OsStr::new(ONE_WORKER_PER_CORE),
                            OsStr::new("worktree"),
                            OsStr::new("add"),
                            OsStr::new("--quiet"),
                            OsStr::new("--"),
                            folder.as_os_str(),
                            OsStr::new(branch),
                        ],
                    )
                    .await
                    .map_err(as_worktree)?;
                    (Some(branch.as_str()), base.as_str())
                }
                Plan::Existing {
                    branch,
                    target,
                    was,
                } => {
                    branched = Some(Branched {
                        reference: format!("refs/heads/{branch}"),
                        made_at: target.clone(),
                        was: was.clone(),
                    });
                    self.git(
                        &clone,
                        "-c",
                        [
                            OsStr::new(ONE_WORKER_PER_CORE),
                            OsStr::new("worktree"),
                            OsStr::new("add"),
                            OsStr::new("--quiet"),
                            OsStr::new("--no-track"),
                            OsStr::new("-B"),
                            OsStr::new(branch),
                            OsStr::new("--"),
                            folder.as_os_str(),
                            OsStr::new(&format!("refs/remotes/origin/{branch}")),
                        ],
                    )
                    .await
                    .map_err(as_worktree)?;
                    (Some(branch.as_str()), branch.as_str())
                }
                Plan::Detached { sha } => {
                    self.git(
                        &clone,
                        "-c",
                        [
                            OsStr::new(ONE_WORKER_PER_CORE),
                            OsStr::new("worktree"),
                            OsStr::new("add"),
                            OsStr::new("--quiet"),
                            OsStr::new("--detach"),
                            OsStr::new("--"),
                            folder.as_os_str(),
                            OsStr::new(sha),
                        ],
                    )
                    .await
                    .map_err(as_worktree)?;
                    (None, sha.as_str())
                }
            };
            let stored = match branch {
                Some(branch) => self.worktree_head_branch(&folder, branch).await?,
                None => String::new(),
            };
            let body = Workspace {
                id,
                project,
                name: name.to_owned(),
                branch: stored,
                base: base.to_owned(),
                setup: None,
            };
            let argv = self.resolve_setup(&folder, provision).await?;
            if let Some(tag) = factory {
                self.mark(project, id, tag, name, argv.clone()).await?;
            }
            self.write_new(body.clone()).await?;
            Ok((body, argv))
        }
        .await;
        let (body, argv) = match made {
            Ok(made) => made,
            Err(e) => {
                self.undo(&clone, &folder, project, id, branched.as_ref())
                    .await;
                return Err(e);
            }
        };
        self.start_setup(body, &folder, argv, turn, env).await
    }

    async fn retry_setup(
        &self,
        made: Workspace,
        due: Option<Vec<String>>,
        turn: (Place, Option<RunId>),
        env: Vec<(String, String)>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let id = made.id;
        let Some(due) = due else {
            return Ok(id);
        };
        if made.setup.is_some() {
            return Ok(id);
        }
        let folder = self.folder(&made).await;
        self.start_setup(made, &folder, Some(due), turn, env).await
    }

    async fn resolve_setup(
        &self,
        folder: &Path,
        provision: Setup,
    ) -> Result<Option<Vec<String>>, WorkspaceError> {
        Ok(match provision {
            Setup::Own => setup(folder).await,
            Setup::Commands { commands, .. } if commands.is_empty() => None,
            Setup::Commands {
                commands,
                limit_secs,
            } => Some(sh(
                SETUP_LIMITED,
                std::iter::once(limit_secs.to_string()).chain(commands),
            )),
            Setup::None => None,
        })
    }

    pub(super) async fn review_env(
        &self,
        token: &str,
    ) -> Result<Vec<(String, String)>, WorkspaceError> {
        if token.is_empty() {
            return Err(WorkspaceError::ReviewNotReady(
                "the review came with no GitHub token".into(),
            ));
        }
        let mut env: Vec<(String, String)> = crate::git_auth::helpers_off_env()
            .into_iter()
            .filter(|(key, _)| key != super::REVIEW_TOKEN_VAR)
            .collect();
        env.push((super::REVIEW_TOKEN_VAR.into(), token.to_owned()));
        let (install, secrets) = (self.gateway_url.clone(), self.secrets.clone());
        if self.keys_mode != foundry_proto::factory::KeysMode::Static {
            let url = tokio::task::spawn_blocking(move || {
                crate::gateway::url_now(install, secrets.as_deref())
            })
            .await?;
            return match url {
                Ok(Some((base_url, _))) => {
                    env.extend(crate::gateway::issued_env(&base_url, ""));
                    Ok(env)
                }
                Ok(None) => Ok(env),
                Err(error) => {
                    tracing::warn!(%error, "a review round cannot start: the gateway URL cannot be read");
                    Err(WorkspaceError::ReviewNotReady(format!(
                        "the secret {} could not be read; see the daemon log",
                        crate::secrets::GATEWAY_URL
                    )))
                }
            };
        }
        match tokio::task::spawn_blocking(move || {
            crate::gateway::stored_gateway(install, secrets.as_deref())
        })
        .await?
        {
            Ok(Some(gateway)) => {
                env.extend(gateway.env());
                Ok(env)
            }
            Ok(None) => Ok(env),
            Err(missing) => {
                tracing::warn!(reason = %missing.log, "a review round cannot start");
                Err(WorkspaceError::ReviewNotReady(missing.said))
            }
        }
    }

    pub(super) async fn write_review_request(
        &self,
        folder: &Path,
        review: ReviewSetup,
    ) -> Result<(), WorkspaceError> {
        let link = self.review_link.clone();
        let folder = folder.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let checkout = match &review.built_in {
                Some(_) => None,
                None => Some(
                    link.as_deref()
                        .and_then(super::review_checkout)
                        .ok_or_else(|| {
                            WorkspaceError::ReviewNotReady("it has no review-gate checkout".into())
                        })?,
                ),
            };
            write_request(&folder, &review, checkout)
        })
        .await?
    }

    async fn start_setup(
        &self,
        body: Workspace,
        folder: &Path,
        argv: Option<Vec<String>>,
        turn: (Place, Option<RunId>),
        env: Vec<(String, String)>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let id = body.id;
        if let Some(argv) = argv {
            let env = self.in_the_queue(id, folder, turn, env).await;
            let terminal = self
                .terminals
                .start(id, folder, &argv, &env)
                .await
                .map_err(|source| WorkspaceError::SetupNotStarted {
                    workspace: id,
                    source,
                })?;
            let body = Workspace {
                setup: Some(terminal),
                ..body
            };
            if let Err(e) = self.write(body, false).await {
                if let Err(close) = self.terminals.close(terminal).await {
                    tracing::warn!(
                        "workspace {id}: its unrecorded setup terminal {terminal} could not be \
                         closed: {close}"
                    );
                }
                return Err(WorkspaceError::SetupNotRecorded {
                    workspace: id,
                    source: Box::new(e),
                });
            }
        }
        Ok(id)
    }

    async fn only_here(&self, clone: &Path, was: &str) -> Result<OnlyHere, WorkspaceError> {
        let mut counting = vec!["--count"];
        counting.extend(only_here_range(was));
        let count = only_here_count(&self.git(clone, "rev-list", counting).await?)?;
        if count == 0 {
            return Ok(OnlyHere {
                commits: Vec::new(),
                count,
            });
        }
        let at_most = ONLY_HERE_LISTED.to_string();
        let mut listing = vec!["-n", at_most.as_str(), "--format=%h %s"];
        listing.extend(only_here_range(was));
        let listed = self.git(clone, "log", listing).await?;
        let commits = listed
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect();
        Ok(OnlyHere { commits, count })
    }

    #[allow(clippy::too_many_arguments)]
    async fn plan(
        &self,
        project: ProjectId,
        clone: &Path,
        folder: &Path,
        name: &str,
        checkout: &Checkout,
        landed: Option<&std::collections::BTreeMap<String, String>>,
        local: LocalCommits,
    ) -> Result<Plan, WorkspaceError> {
        match checkout {
            Checkout::NewBranch { base, branch } => {
                let branch = branch.clone().unwrap_or_else(|| safe_branch(name));
                let branches = self.local_branches(clone).await?;
                let mut taken = branches.iter().any(|b| fold(b) == fold(&branch))
                    || self
                        .live_branches(project)
                        .await?
                        .iter()
                        .any(|b| fold(b) == fold(&branch))
                    || tokio::fs::try_exists(folder).await?;
                if !taken && legacy_able(&branch) {
                    let legacy = self.legacy_folder(project, &branch);
                    taken = tokio::fs::try_exists(&legacy).await?
                        || self.registered(clone, &legacy).await?.is_some();
                }
                if taken {
                    return Err(WorkspaceError::BranchExists(branch));
                }
                let origin_ref = format!("refs/remotes/origin/{base}");
                let start = match landed.and_then(|refs| refs.get(&origin_ref)) {
                    Some(sha) => sha.clone(),
                    None => self
                        .rev(clone, &format!("{origin_ref}^{{commit}}"))
                        .await?
                        .ok_or_else(|| WorkspaceError::UnknownBase(base.clone()))?,
                };
                Ok(Plan::New {
                    branch,
                    start,
                    base: base.clone(),
                })
            }
            Checkout::Branch { name } => {
                let target = self
                    .rev(clone, &format!("refs/remotes/origin/{name}^{{commit}}"))
                    .await?
                    .ok_or_else(|| WorkspaceError::UnknownBase(name.clone()))?;
                let checked_out = self
                    .worktrees(clone)
                    .await?
                    .iter()
                    .filter_map(|listed| listed.branch.as_deref())
                    .any(|b| fold(b) == fold(name))
                    || self
                        .live_branches(project)
                        .await?
                        .iter()
                        .any(|b| fold(b) == fold(name));
                if checked_out {
                    return Err(WorkspaceError::BranchCheckedOut(name.clone()));
                }
                let was = self.rev(clone, &format!("refs/heads/{name}")).await?;
                match (&was, local) {
                    (Some(was), LocalCommits::Refused) => {
                        let only_here = self.only_here(clone, was).await?;
                        if only_here.count > 0 {
                            let more = only_here.count.saturating_sub(only_here.commits.len());
                            return Err(WorkspaceError::CommitsOnlyHere {
                                branch: name.clone(),
                                commits: only_here.commits,
                                more,
                            });
                        }
                    }
                    (Some(was), LocalCommits::Held | LocalCommits::Logged) => {
                        match self.only_here(clone, was).await {
                            Ok(only_here) if only_here.count > 0 => {
                                tracing::warn!(
                                    branch = %name,
                                    count = only_here.count,
                                    commits = ?only_here.commits,
                                    "a local branch is moved to origin's and holds commits no remote \
                                     branch has; they stay in git until it collects them"
                                );
                            }
                            Ok(_) => {}
                            Err(error) => {
                                tracing::warn!(
                                    branch = %name,
                                    tip = %was,
                                    %error,
                                    "a local branch is moved to origin's and the commits it holds \
                                     that no remote branch has could not be listed"
                                );
                            }
                        }
                    }
                    (None, _) => {}
                }
                Ok(Plan::Existing {
                    branch: name.clone(),
                    target,
                    was,
                })
            }
            Checkout::Commit { sha } => {
                self.rev(clone, &format!("{sha}^{{commit}}"))
                    .await?
                    .ok_or_else(|| WorkspaceError::UnknownCommitId(sha.clone()))?;
                Ok(Plan::Detached { sha: sha.clone() })
            }
        }
    }

    async fn mark(
        &self,
        project: ProjectId,
        id: WorkspaceId,
        tag: &FactoryTag,
        name: &str,
        setup: Option<Vec<String>>,
    ) -> Result<(), WorkspaceError> {
        let marker = Marker {
            project: tag.project,
            run: tag.run.clone(),
            name: name.to_owned(),
            setup,
        };
        let json = serde_json::to_vec(&marker).map_err(io::Error::other)?;
        tokio::fs::write(self.marker_path(project, id), json).await?;
        lock(&self.factory).insert(id, tag.project);
        Ok(())
    }

    async fn answered(
        &self,
        project: ProjectId,
        tag: &FactoryTag,
        name: &str,
    ) -> Result<Option<(Workspace, Option<Vec<String>>)>, WorkspaceError> {
        let dir = self.project_folder(project);
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        while let Some(entry) = entries.next_entry().await? {
            let Some(id) = marker_of(&entry.file_name()) else {
                continue;
            };
            let text = match tokio::fs::read(entry.path()).await {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let marker = match serde_json::from_slice::<Marker>(&text) {
                Ok(marker) => marker,
                Err(error) => {
                    tracing::warn!(
                        marker = %entry.path().display(),
                        %error,
                        "a factory marker that cannot be parsed is skipped"
                    );
                    continue;
                }
            };
            if marker.project == tag.project && marker.run == tag.run && marker.name == name {
                match self.live(id).await {
                    Ok(body) if body.project == project => return Ok(Some((body, marker.setup))),
                    Ok(_) | Err(WorkspaceError::Unknown(_)) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(None)
    }

    async fn undo(
        &self,
        clone: &Path,
        worktree: &Path,
        project: ProjectId,
        id: WorkspaceId,
        branched: Option<&Branched>,
    ) {
        if matches!(tokio::fs::try_exists(worktree).await, Ok(true))
            && let Err(error) = self.remove_worktree(clone, worktree, true).await
        {
            tracing::warn!(
                worktree = %worktree.display(),
                %error,
                "a failed create left its worktree behind"
            );
        }
        self.drop_marker(
            project,
            id,
            "a failed create left its factory marker behind",
        )
        .await;
        let Some(Branched {
            reference,
            made_at,
            was,
        }) = branched
        else {
            return;
        };
        let undone = match was {
            None => {
                self.git(clone, "update-ref", ["-d", reference, made_at])
                    .await
            }
            Some(was) => {
                self.git(clone, "update-ref", [reference, was, made_at])
                    .await
            }
        };
        if let Err(error) = undone {
            let left = match self.rev(clone, reference).await {
                Ok(now) => now.as_ref() != was.as_ref(),
                Err(_) => true,
            };
            if left {
                tracing::warn!(%reference, %error, "a failed create left its branch behind");
            }
        }
    }
}

#[derive(serde::Serialize)]
struct ReviewRequest<'a> {
    repo: &'a str,
    pr: u64,
    issue: IssueKey,
    attempt: u32,
    k: u32,
    base: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    base_sha: &'a str,
    head: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<&'a str>,
    login: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkout: Option<PathBuf>,
    out: &'a str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    settles: &'a [ReviewSettle],
    #[serde(skip_serializing_if = "Option::is_none")]
    built_in: Option<&'a Prompts>,
}

fn write_request(
    folder: &Path,
    review: &ReviewSetup,
    checkout: Option<PathBuf>,
) -> Result<(), WorkspaceError> {
    let scratch = folder.join(super::REVIEW_SCRATCH);
    match std::fs::symlink_metadata(&scratch) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(WorkspaceError::ReviewNotReady(format!(
                "{} in the reviewed commit is not a plain folder",
                super::REVIEW_SCRATCH
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::create_dir(&scratch)?,
        Err(error) => return Err(error.into()),
    }
    let path = folder.join(super::REVIEW_REQUEST);
    crate::removal::gone(std::fs::remove_file(&path))?;
    let by_the_program = review.built_in.is_none();
    let request = ReviewRequest {
        repo: &review.repo,
        pr: review.pr,
        issue: review.issue,
        attempt: review.attempt,
        k: review.k,
        base: &review.base,
        base_sha: &review.base_sha,
        head: &review.head,
        title: by_the_program.then_some(review.title.as_str()),
        body: by_the_program.then_some(review.body.as_str()),
        login: &review.poster,
        checkout,
        out: super::REVIEW_OUT,
        settles: &review.settles,
        built_in: review.built_in.as_ref().map(|built_in| &built_in.prompts),
    };
    let json = serde_json::to_vec(&request).map_err(io::Error::other)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?
        .write_all(&json)?;
    Ok(())
}

fn needed_ref(checkout: &Checkout) -> Option<String> {
    match checkout {
        Checkout::NewBranch { base, .. } if base.trim().is_empty() => None,
        Checkout::NewBranch { base, .. } => Some(format!("refs/remotes/origin/{base}")),
        Checkout::Branch { .. } | Checkout::Commit { .. } => None,
    }
}

#[cfg(test)]
mod turns {
    use super::*;

    #[test]
    fn a_setup_takes_its_turn_as_who_the_workspace_is_made_for() {
        let run = "owner__repo__7__1";
        let tag = FactoryTag {
            project: ProjectId::random(),
            run: run.into(),
        };
        assert_eq!(turn_of(None, &Setup::Own, false), (Place::Person, None));
        assert_eq!(turn_of(None, &Setup::Own, true), (Place::Other, None));
        assert_eq!(
            turn_of(Some(&tag), &Setup::Own, false),
            (Place::Other, Some(run.parse().unwrap()))
        );
    }
}
