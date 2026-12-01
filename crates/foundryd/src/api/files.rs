//! `POST /api/terminals/{id}/files?name=<name>` and `POST /api/workspaces/{id}/files?name=<name>`:
//! keep the body, a file dropped or pasted onto a live terminal or workspace of this machine, in
//! the terminal's files folder or in `<data_dir>/files/<workspace id>/`, never inside a
//! worktree, and answer `201 {path}`. The UI then types the path into the terminal, as dragging
//! a file into a desktop terminal does, so Claude Code can read it, a screenshot as an image.
//! Nothing is typed by the daemon.
//!
//! The name is cut to letters, digits, `.`, `_` and `-`, so the path needs no quoting, and a
//! name already kept gets `-2`, `-3`… so a path already typed is never overwritten. A body over
//! [`MAX_FILE`] is `413`; a terminal or workspace that is not live here is `404`. The folder
//! goes with the terminal when it is closed, and with the workspace when it is archived. The
//! workspace route is carried to the machine that owns the workspace ([`super::carry`]).

use std::io::{self, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use foundry_proto::ids::{TerminalId, WorkspaceId};
use serde::Deserialize;

use super::{Api, ApiError, error, parse_id, shares};
use crate::coordinator::WallClock;

/// The largest file a terminal is sent: a full-screen screenshot is a few MB.
pub const MAX_FILE: usize = 25 * 1024 * 1024;

pub const BUDGET: u64 = 1024 * 1024 * 1024;

const BLOCK: u64 = 4096;

const RECOUNT_AFTER: u64 = 10_000;

const WORKSPACE_FILES: &str = "files";

const TERMINALS: &str = "terminals";

const TERMINAL_FILES: &str = ".files";

pub(super) const SHARES: &str = "shares";

#[derive(Clone)]
pub struct Uploads {
    pub(super) data: PathBuf,
    pub(super) wall: Arc<dyn WallClock>,
    kept: Arc<tokio::sync::Mutex<Option<Counted>>>,
}

#[derive(Clone, Copy)]
struct Counted {
    total: u64,
    at: u64,
}

#[derive(Debug)]
struct OverBudget;

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&over_budget_sentence())
    }
}

impl std::error::Error for OverBudget {}

impl Uploads {
    pub(super) fn new(data_dir: &Path, wall: Arc<dyn WallClock>) -> Self {
        Self {
            data: data_dir.to_path_buf(),
            wall,
            kept: Arc::default(),
        }
    }

    pub fn total(&self) -> io::Result<u64> {
        let mut total = size_of(&self.data.join(WORKSPACE_FILES))?;
        for entry in entries(&self.data.join(TERMINALS))? {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(TERMINAL_FILES))
            {
                total = total.saturating_add(size_of(&entry.path())?);
            }
        }
        let shares = shares::kept_size(&self.data.join(SHARES), self.wall.now())?;
        Ok(total.saturating_add(shares))
    }

    pub(super) async fn keep<T: Send + 'static>(
        &self,
        size: u64,
        write: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let mut kept = self.kept.clone().lock_owned().await;
        let uploads = self.clone();
        tokio::task::spawn_blocking(move || uploads.within(&mut kept, size, write))
            .await
            .unwrap_or_else(|e| Err(io::Error::other(e)))
    }

    fn within<T>(
        &self,
        kept: &mut Option<Counted>,
        size: u64,
        write: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        let charge = charge(size);
        let fits = |total: u64| total.saturating_add(charge) <= BUDGET;
        let now = self.wall.now();
        let counted = match *kept {
            Some(counted) if fits(counted.total) => counted,
            Some(counted)
                if now
                    .checked_sub(counted.at)
                    .is_some_and(|age| age < RECOUNT_AFTER) =>
            {
                return Err(io::Error::other(OverBudget));
            }
            _ => {
                shares::sweep(&self.data.join(SHARES), now);
                let counted = Counted {
                    total: self.total()?,
                    at: now,
                };
                *kept = Some(counted);
                counted
            }
        };
        if !fits(counted.total) {
            return Err(io::Error::other(OverBudget));
        }
        *kept = Some(Counted {
            total: counted.total.saturating_add(charge),
            ..counted
        });
        write()
    }
}

fn charge(len: u64) -> u64 {
    len.div_ceil(BLOCK).max(1).saturating_mul(BLOCK)
}

pub(super) fn entries(dir: &Path) -> io::Result<Vec<std::fs::DirEntry>> {
    let listed = match std::fs::read_dir(dir) {
        Ok(listed) => listed,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    listed
        .filter(|entry| !matches!(entry, Err(e) if e.kind() == io::ErrorKind::NotFound))
        .collect()
}

pub(super) fn size_of(path: &Path) -> io::Result<u64> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    if meta.is_file() {
        return Ok(charge(meta.len()));
    }
    if !meta.is_dir() {
        return Ok(0);
    }
    entries(path)?.iter().try_fold(0u64, |total, entry| {
        Ok(total.saturating_add(size_of(&entry.path())?))
    })
}

pub(super) fn over_budget(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<OverBudget>())
}

pub(super) fn over_budget_sentence() -> String {
    format!(
        "the files sent to this machine's terminals, workspaces and shares are at most {} GB in all: end or clear a terminal, archive a workspace or wait for a share to expire after a day to free room",
        BUDGET >> 30
    )
}

#[derive(Deserialize)]
pub(super) struct Named {
    #[serde(default)]
    name: String,
}

/// The sentence that answers a file over [`MAX_FILE`] sent to `what`, "a terminal" or "a
/// workspace".
fn too_large_sentence(what: &str) -> String {
    format!("a file sent to {what} is at most {} MB", MAX_FILE >> 20)
}

/// The answer to a file over [`MAX_FILE`] sent to `what`, for the carry layer, which reads a
/// workspace's body first.
pub(super) fn too_large(what: &str) -> Response {
    error(StatusCode::PAYLOAD_TOO_LARGE, too_large_sentence(what))
}

/// The body of a file call, or why it is refused: over [`MAX_FILE`], sent to `what`, or not
/// read.
fn read(body: Result<Bytes, BytesRejection>, what: &str) -> Result<Bytes, ApiError> {
    body.map_err(|e| {
        let message = if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            too_large_sentence(what)
        } else {
            e.body_text()
        };
        ApiError::Rejected(e.status(), message)
    })
}

fn answered(kept: io::Result<PathBuf>, what: &str, id: impl std::fmt::Display) -> Response {
    match kept {
        Err(e) if over_budget(&e) => {
            error(StatusCode::INSUFFICIENT_STORAGE, over_budget_sentence())
        }
        Ok(path) => (
            StatusCode::CREATED,
            Json(serde_json::json!({ "path": path.to_string_lossy() })),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!("api: a file for {what} {id} could not be kept: {e}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("the file could not be kept: {e}"),
            )
        }
    }
}

pub(super) async fn keep_for_workspace(
    State(api): State<Api>,
    UrlPath(id): UrlPath<String>,
    Query(named): Query<Named>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    // Unlike a terminal, a workspace not live here is not refused before its body is read: the
    // carry layer has read the body already, to carry it, and `keep_file` finds the workspace
    // under its lifecycle lock.
    let bytes = read(body, "a workspace")?;
    let name = plain_name(&named.name);
    let uploads = api.uploads.clone();
    let kept = api
        .workspaces
        .keep_file(id, move |folder| async move {
            uploads
                .keep(bytes.len() as u64, move || {
                    write_new(&folder, &name, &bytes)
                })
                .await
        })
        .await?;
    Ok(answered(kept, "workspace", id))
}

pub(super) async fn keep(
    State(api): State<Api>,
    UrlPath(id): UrlPath<String>,
    Query(named): Query<Named>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "terminal", TerminalId)?;
    // A terminal that is not live is refused before its body is looked at.
    api.terminals.files(id)?;
    let bytes = read(body, "a terminal")?;
    let name = plain_name(&named.name);
    let uploads = api.uploads.clone();
    let kept = api
        .terminals
        .keep_file(id, move |folder| async move {
            uploads
                .keep(bytes.len() as u64, move || {
                    write_new(&folder, &name, &bytes)
                })
                .await
        })
        .await?;
    Ok(answered(kept, "terminal", id))
}

/// `name`'s last path part with every run of other characters than letters, digits, `.`, `_`
/// and `-` made one `-`, its extension kept, at most 80 characters before it. Empty is `file`.
pub(super) fn plain_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let (stem, ext) = match base.rfind('.') {
        Some(dot) if dot > 0 => (&base[..dot], Some(&base[dot + 1..])),
        _ => (base, None),
    };
    let mut plain = String::new();
    for c in stem.chars() {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') {
            c
        } else {
            '-'
        };
        if c != '-' || !plain.ends_with('-') {
            plain.push(c);
        }
    }
    let plain: String = plain
        .trim_matches(['-', '.'])
        .chars()
        .take(80)
        .collect::<String>();
    let plain = if plain.is_empty() {
        "file".to_owned()
    } else {
        plain
    };
    let ext: String = ext
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(10)
        .collect();
    if ext.is_empty() {
        plain
    } else {
        format!("{plain}.{ext}")
    }
}

/// Writes `bytes` to `folder/name`, or to `name` with `-2`, `-3`… before its extension when that
/// is taken, and returns the path written. Never overwrites a file. The folder is made readable
/// by this user only: a screenshot can show anything.
pub(super) fn write_new(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let (stem, ext) = match name.rfind('.') {
        Some(dot) => (&name[..dot], &name[dot..]),
        None => (name, ""),
    };
    for n in 1.. {
        let path = if n == 1 {
            folder.join(name)
        } else {
            folder.join(format!("{stem}-{n}{ext}"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!("some name is free")
}

#[cfg(test)]
pub(crate) fn blocking<F>(
    write: F,
) -> impl FnOnce(PathBuf) -> futures::future::BoxFuture<'static, io::Result<PathBuf>>
where
    F: FnOnce(&Path) -> io::Result<PathBuf> + Send + 'static,
{
    move |folder| {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || write(&folder))
                .await
                .unwrap_or_else(|e| Err(io::Error::other(e)))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use super::*;
    use crate::coordinator::WallClock;

    struct Wall(AtomicU64);

    impl WallClock for Wall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn wall() -> Arc<Wall> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        Arc::new(Wall(AtomicU64::new(
            u64::try_from(now.as_millis()).unwrap(),
        )))
    }

    fn put(path: &Path, len: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path).unwrap().set_len(len).unwrap();
    }

    fn made_at(folder: &Path, wall: &Wall) {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(wall.now());
        std::fs::File::open(folder)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn the_total_is_what_the_three_routes_keep_and_nothing_else_each_file_at_least_a_block() {
        let data = tempfile::tempdir().unwrap();
        let wall = wall();
        let uploads = Uploads::new(data.path(), wall.clone());
        assert_eq!(uploads.total().unwrap(), 0);

        let share = uuid::Uuid::new_v4().hyphenated().to_string();
        let staged = format!(".{}", uuid::Uuid::new_v4().hyphenated());
        put(&data.path().join("files/w1/a.png"), 0);
        put(&data.path().join("files/w2/b.png"), 10);
        put(&data.path().join("terminals/t1.files/c.png"), 4096);
        put(&data.path().join("shares").join(&share).join("d.png"), 4097);
        put(
            &data.path().join("shares").join(&staged).join("e.png"),
            10_000,
        );
        put(&data.path().join("terminals/t1.sock"), 1 << 20);
        put(&data.path().join("terminals/t1.files.env"), 1 << 20);
        put(&data.path().join("shares/notes/f"), 1 << 20);
        put(&data.path().join("worktrees/p/w1/big"), 1 << 20);
        put(&data.path().join("foundry.db"), 1 << 20);
        made_at(&data.path().join("shares").join(&share), &wall);
        made_at(&data.path().join("shares").join(&staged), &wall);
        assert_eq!(uploads.total().unwrap(), 3 * 4096 + 2 * 4096 + 3 * 4096);

        wall.0
            .fetch_add(super::super::shares::KEPT_FOR, Ordering::SeqCst);
        assert_eq!(
            uploads.total().unwrap(),
            3 * 4096 + 2 * 4096 + 3 * 4096,
            "a share on the last millisecond of its day still counts"
        );
        wall.0.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            uploads.total().unwrap(),
            3 * 4096,
            "a share past its day does not count"
        );
    }

    fn ran() -> (
        Arc<AtomicBool>,
        impl FnOnce() -> io::Result<()> + Send + 'static,
    ) {
        let ran = Arc::new(AtomicBool::new(false));
        let write = {
            let ran = ran.clone();
            move || {
                ran.store(true, Ordering::SeqCst);
                Ok(())
            }
        };
        (ran, write)
    }

    #[tokio::test]
    async fn a_write_that_would_go_over_the_budget_is_never_run() {
        let data = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(data.path(), wall());
        put(&data.path().join("files/w1/filler"), BUDGET - 4096);

        let (ran, write) = ran();
        let refused = uploads.keep(4097, write).await;
        assert!(!ran.load(Ordering::SeqCst));
        let refused = refused.unwrap_err();
        assert!(over_budget(&refused), "{refused}");

        assert_eq!(uploads.keep(4096, || Ok(7)).await.unwrap(), 7);

        let full = io::Error::from(io::ErrorKind::StorageFull);
        assert!(!over_budget(&full), "a full disk is not the budget");
    }

    #[tokio::test]
    async fn empty_files_are_not_free() {
        let data = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(data.path(), wall());
        let folder = data.path().join("files/w1");
        put(&folder.join("filler"), BUDGET - 2 * 4096);
        let empty = |folder: PathBuf| move || write_new(&folder, "empty", b"");
        for _ in 0..2 {
            uploads.keep(0, empty(folder.clone())).await.unwrap();
        }
        let refused = uploads.keep(0, empty(folder.clone())).await.unwrap_err();
        assert!(over_budget(&refused), "{refused}");
    }

    fn hide(folder: &Path, mode: u32) -> bool {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
        mode != 0 || std::fs::read_dir(folder).is_err()
    }

    #[tokio::test]
    async fn a_folder_that_cannot_be_measured_refuses_the_write_rather_than_count_nothing() {
        let share = uuid::Uuid::new_v4().hyphenated().to_string();
        for counted in ["files/w1", "terminals/t1.files", &format!("shares/{share}")] {
            let data = tempfile::tempdir().unwrap();
            let uploads = Uploads::new(data.path(), wall());
            let hidden = data.path().join(counted);
            put(&hidden.join("filler"), BUDGET);
            if !hide(&hidden, 0o000) {
                hide(&hidden, 0o700);
                return;
            }

            let (ran, write) = ran();
            let refused = uploads.keep(1, write).await;
            hide(&hidden, 0o700);
            assert!(!ran.load(Ordering::SeqCst), "{counted}");
            let refused = refused.unwrap_err();
            assert!(!over_budget(&refused), "{counted}: {refused}");
        }
    }

    #[tokio::test]
    async fn a_total_already_taken_is_not_walked_again_while_each_upload_fits() {
        let data = tempfile::tempdir().unwrap();
        let wall = wall();
        let uploads = Uploads::new(data.path(), wall.clone());
        let folder = data.path().join("files/w1");
        put(&folder.join("filler"), BUDGET - 3 * 4096);
        uploads.keep(4096, || Ok(())).await.unwrap();
        if !hide(&folder, 0o000) {
            hide(&folder, 0o700);
            return;
        }

        let fits = uploads.keep(4096, || Ok(())).await;
        wall.0.fetch_add(RECOUNT_AFTER, Ordering::SeqCst);
        let walked = uploads.keep(8192, || Ok(())).await;
        hide(&folder, 0o700);
        fits.unwrap();
        let refused = walked.unwrap_err();
        assert!(!over_budget(&refused), "{refused}");
    }

    #[tokio::test]
    async fn a_share_past_its_day_is_removed_before_the_total_is_taken() {
        let data = tempfile::tempdir().unwrap();
        let wall = wall();
        let uploads = Uploads::new(data.path(), wall.clone());
        let old = data
            .path()
            .join("shares")
            .join(uuid::Uuid::new_v4().hyphenated().to_string());
        put(&old.join("filler"), BUDGET);
        made_at(&old, &wall);
        let refused = uploads.keep(1, || Ok(())).await.unwrap_err();
        assert!(over_budget(&refused), "{refused}");

        wall.0
            .fetch_add(super::super::shares::KEPT_FOR + 1, Ordering::SeqCst);
        uploads.keep(1, || Ok(())).await.unwrap();
        assert!(
            !old.exists(),
            "a share past its day is not left on the disk"
        );
    }

    #[tokio::test]
    async fn a_refusal_is_answered_from_the_last_count_until_ten_seconds_pass_or_the_clock_goes_back()
     {
        let data = tempfile::tempdir().unwrap();
        let wall = wall();
        let uploads = Uploads::new(data.path(), wall.clone());
        let filler = data.path().join("files/w1/filler");
        let over = |kept: io::Result<()>| over_budget(&kept.unwrap_err());
        put(&filler, BUDGET);
        assert!(over(uploads.keep(1, || Ok(())).await));

        std::fs::remove_file(&filler).unwrap();
        wall.0.fetch_add(RECOUNT_AFTER - 1, Ordering::SeqCst);
        assert!(
            over(uploads.keep(1, || Ok(())).await),
            "a refusal within ten seconds of the last count is answered from it"
        );
        wall.0.fetch_add(1, Ordering::SeqCst);
        uploads.keep(1, || Ok(())).await.unwrap();

        put(&filler, BUDGET);
        wall.0.fetch_add(RECOUNT_AFTER, Ordering::SeqCst);
        assert!(over(uploads.keep(BUDGET, || Ok(())).await));
        std::fs::remove_file(&filler).unwrap();
        wall.0.fetch_sub(1, Ordering::SeqCst);
        uploads.keep(1, || Ok(())).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_uploads_at_once_never_both_take_the_last_room() {
        let data = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(data.path(), wall());
        let folder = data.path().join("files/w1");
        put(&folder.join("filler"), BUDGET - 2 * 4096);
        let (entered, has_entered) = tokio::sync::oneshot::channel();
        let first = tokio::spawn({
            let uploads = uploads.clone();
            let folder = folder.clone();
            async move {
                uploads
                    .keep(4096, move || {
                        entered.send(()).unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        write_new(&folder, "first", &[0; 4096])
                    })
                    .await
            }
        });
        has_entered.await.unwrap();
        let second = {
            let folder = folder.clone();
            uploads
                .keep(8192, move || write_new(&folder, "second", &[0; 8192]))
                .await
        };
        assert!(first.await.unwrap().is_ok());
        let refused = second.unwrap_err();
        assert!(over_budget(&refused), "{refused}");
        assert!(!folder.join("second").exists());
        assert!(uploads.total().unwrap() <= BUDGET);
    }

    #[test]
    fn an_upload_waiting_for_another_holds_no_blocking_thread() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let data = tempfile::tempdir().unwrap();
            let uploads = Uploads::new(data.path(), wall());
            let held = uploads.kept.clone().lock_owned().await;
            let waiting = tokio::spawn({
                let uploads = uploads.clone();
                async move { uploads.keep(1, || Ok(())).await }
            });
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;

            let other = tokio::task::spawn_blocking(|| 7);
            let other = tokio::time::timeout(std::time::Duration::from_secs(5), other).await;
            assert_eq!(
                other.expect("the blocking thread is free").unwrap(),
                7,
                "the waiting upload holds no blocking thread"
            );
            assert!(!waiting.is_finished());

            drop(held);
            waiting.await.unwrap().unwrap();
        });
    }

    #[test]
    fn a_name_is_cut_to_a_plain_one_that_needs_no_quoting() {
        for (given, plain) in [
            (
                "Screenshot 2026-11-21 at 10.02.11.png",
                "Screenshot-2026-11-21-at-10.02.11.png",
            ),
            ("image.png", "image.png"),
            ("../../etc/passwd", "passwd"),
            ("C:\\Users\\me\\notes.txt", "notes.txt"),
            ("rm -rf $(x);`y`.sh", "rm-rf-x-y.sh"),
            (".env", "env"),
            ("", "file"),
            ("***", "file"),
            ("report.tar.gz", "report.tar.gz"),
            ("photo.JP G", "photo.JPG"),
        ] {
            assert_eq!(plain_name(given), plain, "{given:?}");
        }
        assert_eq!(plain_name(&format!("{}.png", "a".repeat(200))).len(), 84);
    }
}
