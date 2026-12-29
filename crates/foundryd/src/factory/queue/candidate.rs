use foundry_proto::factory::RunId;

use super::board;
use super::members::Member;
use super::rules::{Failure, Hold, Landed, Landing};
use crate::factory::github::{QueueMerge, QueueRef, QueueRefGone, TreeCommit};
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::ledger::steps::{QueueFailure, QueueUnbuilt, Step};
use crate::factory::runs::{RunContext, RunError};

const SAID_AT_MOST: usize = 300;
const NO_WORDS: &str = "it gave no words";

pub(super) fn branch(pull: u64, k: u32) -> String {
    format!("foundry-queue/{pull}-{k}")
}

pub(super) fn build_branch(pull: u64, k: u32) -> String {
    format!("foundry-queue-build/{pull}-{k}")
}

pub(super) fn landing_branch(pull: u64, k: u32) -> String {
    format!("foundry-queue-build/{pull}-{k}-tip")
}

pub(super) fn cause() -> Cause {
    Cause::new(CauseStep::Pass, "queue")
}

pub(super) fn said(ctx: &RunContext<'_>, words: &str) -> String {
    short(&ctx.hide(words))
}

pub(super) fn short(words: &str) -> String {
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.chars().take(SAID_AT_MOST).collect::<String>() {
        line if line.is_empty() => NO_WORDS.to_owned(),
        line => line,
    }
}

pub(super) fn write(ctx: &RunContext<'_>, run: &RunId, step: &Step) -> Result<(), RunError> {
    ctx.held()?;
    ctx.write_step(run, step, &cause())
}

pub(super) struct Asked<'a> {
    pub(super) entered: u64,
    pub(super) head: &'a str,
    pub(super) k: u32,
    pub(super) on: &'a str,
    pub(super) tip: &'a str,
    pub(super) failed: Option<Failure>,
    pub(super) misses: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Built { commit: String, tree: String },
    Not(QueueUnbuilt),
}

pub(super) fn build(
    ctx: &RunContext<'_>,
    member: &Member,
    asked: Asked<'_>,
) -> Result<(), RunError> {
    let head = asked.head.to_owned();
    let k = asked.k;
    write(
        ctx,
        &member.run,
        &Step::QueueWindow {
            head: head.clone(),
            k,
            entered: asked.entered,
            on: asked.on.to_owned(),
            misses: asked.misses,
            failed: asked.failed.as_ref().map(|failed| QueueFailure {
                tree: failed.tree.clone(),
                checks: failed.checks.clone(),
            }),
        },
    )?;
    write(
        ctx,
        &member.run,
        &Step::QueueBuilding {
            head: head.clone(),
            k,
        },
    )?;
    let step = match make(ctx, member.pull, &asked)? {
        Outcome::Built { commit, tree }
            if commit == asked.head
                && tree == ctx.tracker()?.commit_shape(ctx.repo(), asked.on)?.tree =>
        {
            Step::QueueUnbuilt {
                head,
                k,
                why: QueueUnbuilt::Nothing,
            }
        }
        Outcome::Built { commit, tree } => Step::QueueBuilt {
            head,
            k,
            commit,
            tree,
            on: asked.on.to_owned(),
        },
        Outcome::Not(why) => Step::QueueUnbuilt { head, k, why },
    };
    write(ctx, &member.run, &step)
}

pub(super) fn make(
    ctx: &RunContext<'_>,
    pull: u64,
    asked: &Asked<'_>,
) -> Result<Outcome, RunError> {
    let repo = ctx.repo();
    let scratch = build_branch(pull, asked.k);
    let name = branch(pull, asked.k);
    let refused = |message: String| {
        Ok(Outcome::Not(QueueUnbuilt::Refused {
            words: said(ctx, &message),
        }))
    };
    if asked.on == asked.tip
        && ctx
            .tracker()?
            .compare_commits(repo, asked.on, asked.head)?
            .holds_base
    {
        let tree = ctx.tracker()?.commit_shape(repo, asked.head)?.tree;
        return Ok(Outcome::Built {
            commit: asked.head.to_owned(),
            tree,
        });
    }
    match ctx.tracker()?.create_queue_ref(repo, &scratch, asked.on)? {
        QueueRef::Made => {}
        QueueRef::Exists => return Err(taken(&scratch)),
        QueueRef::Refused { message } => return refused(message),
    }
    let tree = match ctx
        .tracker()?
        .merge_into_queue_ref(repo, &scratch, asked.on, asked.head)?
    {
        QueueMerge::Made { tree, .. } => tree,
        QueueMerge::Conflict => return Ok(Outcome::Not(QueueUnbuilt::Conflict)),
        QueueMerge::Nothing => return Ok(Outcome::Not(QueueUnbuilt::Nothing)),
        QueueMerge::Refused { message } => return refused(message),
    };
    let commit = match ctx.tracker()?.commit_tree(repo, &tree, asked.on, &name)? {
        TreeCommit::Made { sha } => sha,
        TreeCommit::Refused { message } => return refused(message),
    };
    match ctx.tracker()?.create_queue_ref(repo, &name, &commit)? {
        QueueRef::Made => {}
        QueueRef::Exists => return Err(taken(&name)),
        QueueRef::Refused { message } => return refused(message),
    }
    ctx.tracker()?.delete_queue_ref(repo, &scratch)?;
    Ok(Outcome::Built { commit, tree })
}

fn taken(branch: &str) -> RunError {
    RunError::Invalid(format!("the branch {branch} is there already"))
}

pub(super) struct Landings<'a> {
    pub(super) head: &'a str,
    pub(super) k: u32,
    pub(super) tip: &'a str,
    pub(super) waited_ms: u64,
    pub(super) branch: &'a str,
}

pub(super) fn ask_landing(
    ctx: &RunContext<'_>,
    member: &Member,
    asked: &Landings<'_>,
) -> Result<(), RunError> {
    let key = (member.pull, asked.k);
    let mut landing = Landing {
        tip: asked.tip.to_owned(),
        asked_ms: ctx.ledger.now_ms(),
        waited_ms: asked.waited_ms,
        answer: None,
    };
    ctx.reads().queue.landings.insert(key, landing.clone());
    match land(ctx, member.pull, asked)? {
        Ok(answer) => {
            landing.answer = Some(answer);
            ctx.reads().queue.landings.insert(key, landing);
            Ok(())
        }
        Err(words) => {
            let (kind, words) = board::held(&Hold::BuildRefused(words), asked.branch);
            write(
                ctx,
                &member.run,
                &Step::QueueHeld {
                    head: asked.head.to_owned(),
                    k: asked.k,
                    kind,
                    words,
                },
            )
        }
    }
}

fn land(
    ctx: &RunContext<'_>,
    pull: u64,
    asked: &Landings<'_>,
) -> Result<Result<Landed, String>, RunError> {
    let repo = ctx.repo();
    let scratch = landing_branch(pull, asked.k);
    ctx.tracker()?.delete_queue_ref(repo, &scratch)?;
    match ctx.tracker()?.create_queue_ref(repo, &scratch, asked.tip)? {
        QueueRef::Made => {}
        QueueRef::Exists => return Err(taken(&scratch)),
        QueueRef::Refused { message } => return Ok(Err(said(ctx, &message))),
    }
    let answer = match ctx
        .tracker()?
        .merge_into_queue_ref(repo, &scratch, asked.tip, asked.head)?
    {
        QueueMerge::Made { tree, .. } => Ok(Landed::Tree(tree)),
        QueueMerge::Conflict => Ok(Landed::Conflict),
        QueueMerge::Nothing => Ok(Landed::Nothing),
        QueueMerge::Refused { message } => Err(said(ctx, &message)),
    };
    ctx.tracker()?.delete_queue_ref(repo, &scratch)?;
    Ok(answer)
}

pub(super) fn delete(ctx: &RunContext<'_>, branch: &str) -> Result<(), RunError> {
    if branch.starts_with("foundry-queue/")
        && let Err(error) = ctx.tracker()?.cancel_queue_runs(ctx.repo(), branch)
    {
        tracing::warn!(
            project = %ctx.project.id,
            queue = branch,
            "factory: the push runs of a queue branch were not all cancelled: {}",
            said(ctx, &error.to_string())
        );
    }
    match ctx.tracker()?.delete_queue_ref(ctx.repo(), branch)? {
        QueueRefGone::Deleted | QueueRefGone::Missing => Ok(()),
        QueueRefGone::Refused { message } => Err(RunError::Invalid(format!(
            "GitHub refused to delete {branch}: {}",
            said(ctx, &message)
        ))),
    }
}
