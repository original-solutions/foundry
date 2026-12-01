//! `POST /share`: what a phone's share sheet hands Foundry, kept for a day on the machine the
//! phone reached, so New task opens with it. Android's share target, the web app manifest's
//! `share_target`, posts it as a form; an iPhone's Shortcut posts the same form. See
//! `docs/guide/getting-started.md` § Start a task from a phone's share sheet.
//!
//! - `POST /share`, `multipart/form-data` with optional text fields `title`, `text` and `url`,
//!   and up to [`MOST_FILES`] file fields `files`, each at most [`files::MAX_FILE`]: keeps the
//!   share in `<data_dir>/shares/<id>/`, its files named as [`files::plain_name`] cuts them
//!   beside a `share.json` of `{title, text, url, files: [{name, type, size}]}`, and answers
//!   `303` to `/?share=<id>`, where the UI opens New task with it. Asked with `Accept:
//!   application/json`, as the Shortcut asks, it answers `201 {id, url}`, `url` the address that
//!   opens it on the machine the request named. A file over the limit, or one file too many, is
//!   `413`; a share with no text and no file is `422`; neither keeps anything.
//! - `GET /api/shares/{id}`: the share's `share.json`, or `404` when it is not kept.
//! - `GET /api/shares/{id}/files/{n}`: file `n`'s bytes with its type, or `404`. A shared page
//!   is served in a sandbox, so it never runs as this machine's UI.
//!
//! A share kept that cannot be read is `500`, not `404`: it is not gone, and a read may be tried
//! again.
//!
//! A share is kept for [`KEPT_FOR`]: an older one is gone to both reads, and is removed when
//! the daemon starts and whenever a share is kept ([`sweep`]). Its age is that of its folder,
//! by the wall clock, the one clock that runs across a restart. Shares are this machine's own:
//! no route here is carried to another machine, and the daemon serves them beside
//! [`super::router`], outside its carry layer, behind [`same_site`], which takes a share sheet's
//! post as well as a page's of this machine.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use axum::Json;
use axum::Router;
use axum::extract::multipart::{Field, MultipartError, MultipartRejection};
use axum::extract::{DefaultBodyLimit, Multipart, Path as UrlPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Api, error, files};
use crate::coordinator::WallClock;

/// How long a share is kept, in milliseconds: a day.
pub const KEPT_FOR: u64 = 24 * 60 * 60 * 1000;

/// The most files one share holds, as New task takes.
pub const MOST_FILES: usize = 10;

/// The most bytes of a shared title, text or link: far over any a share sheet hands over.
const MAX_TEXT: usize = 1024 * 1024;

/// The most bytes of a share's body: its files and texts at their limits, and the form around
/// them. Each part is held to its own limit as it is read.
const BODY_LIMIT: usize = MOST_FILES * files::MAX_FILE + 4 * MAX_TEXT;

/// The name of a share's own record in its folder.
const RECORD: &str = "share.json";

/// Where this machine keeps its shares, and the wall clock that ages them.
#[derive(Clone)]
pub struct Shares {
    dir: PathBuf,
    wall: Arc<dyn WallClock>,
}

impl Shares {
    /// The shares kept under `<data_dir>/shares/`, aged by `wall`.
    pub fn new(data_dir: &Path, wall: Arc<dyn WallClock>) -> Self {
        Self {
            dir: data_dir.join("shares"),
            wall,
        }
    }

    /// Removes every share older than [`KEPT_FOR`]. Blocks on the file system.
    pub fn sweep(&self) {
        sweep(&self.dir, self.wall.now());
    }

    /// The folder of share `id`, when it is kept and not older than [`KEPT_FOR`]. Blocks on the
    /// file system.
    fn kept(&self, id: Uuid) -> Option<PathBuf> {
        let folder = self.dir.join(id.hyphenated().to_string());
        let age = self.wall.now().checked_sub(made(&folder)?);
        (age.unwrap_or(0) <= KEPT_FOR).then_some(folder)
    }
}

/// A share as `share.json` holds it and `GET /api/shares/{id}` answers it. A text not shared is
/// empty.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Share {
    title: String,
    text: String,
    url: String,
    files: Vec<SharedFile>,
}

/// One file of a share: its name in the share's folder, its type and its size in bytes.
#[derive(Debug, Serialize, Deserialize)]
struct SharedFile {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    size: u64,
}

/// The share routes. The daemon serves them beside [`super::router`], behind [`same_site`], and
/// outside the carry layer.
pub fn router(shares: Shares) -> Router {
    Router::new()
        .route(
            "/share",
            post(keep).layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route("/api/shares/{id}", get(read))
        .route("/api/shares/{id}/files/{n}", get(file))
        .with_state(shares)
}

/// [`super::same_site`], which also takes a share sheet's post: `POST /share` that the browser
/// started itself, not a page, as Android's share target does. Such a post says so in
/// `Sec-Fetch-Site: none`, which no page can set, and may carry `Origin: null`, as it has no page
/// to name; it is judged as one with no `Origin`, by its `Host` alone. Any other `Origin: null`,
/// a sandboxed frame's, is refused as before.
pub async fn same_site(State(api): State<Api>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let share_sheet = request.method() == Method::POST
        && request.uri().path() == "/share"
        && headers.get(header::ORIGIN).is_some_and(|o| o == "null")
        && headers.get("sec-fetch-site").is_some_and(|s| s == "none");
    if share_sheet {
        request.headers_mut().remove(header::ORIGIN);
    }
    super::same_site(State(api), request, next).await
}

/// Whether `name` is one a share leaves in the shares folder: its id, or its id after a `.`
/// while it is staged.
fn is_share(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let id = name.strip_prefix('.').unwrap_or(name);
    Uuid::parse_str(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == id)
}

/// Removes each share in `dir` whose last change is more than [`KEPT_FOR`] before `now`,
/// milliseconds since the Unix epoch. A share's folder is changed only while it is kept, so its
/// age is the share's. Only what a share leaves is looked at ([`is_share`]): anything else in
/// `dir` is kept. A `dir` that does not exist holds nothing to remove.
pub fn sweep(dir: &Path, now: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !is_share(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        let Some(made) = made(&path) else { continue };
        if now.saturating_sub(made) <= KEPT_FOR {
            continue;
        }
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = removed {
            tracing::warn!("shares: {} could not be removed: {e}", path.display());
        }
    }
}

/// When `path` last changed, in milliseconds since the Unix epoch, or `None` when it is not
/// there.
fn made(path: &Path) -> Option<u64> {
    let modified = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

/// Why a share is not kept, or not read: the status and the one sentence it is answered with.
struct Refusal(StatusCode, String);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        error(self.0, self.1)
    }
}

fn too_big() -> Refusal {
    Refusal(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("a shared file is at most {} MB", files::MAX_FILE >> 20),
    )
}

fn too_many() -> Refusal {
    Refusal(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("a share holds at most {MOST_FILES} files"),
    )
}

/// The answer to a share kept but not read: the error is this machine's, not the share's.
fn unreadable(e: &io::Error) -> Refusal {
    tracing::warn!("shares: a kept share could not be read: {e}");
    Refusal(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("the share could not be read: {e}"),
    )
}

fn not_found() -> Refusal {
    Refusal(
        StatusCode::NOT_FOUND,
        format!(
            "that share is gone: shares are kept for {} hours",
            KEPT_FOR / (60 * 60 * 1000)
        ),
    )
}

/// The answer to a form that could not be read, over [`BODY_LIMIT`] among them. Each part is
/// held to its own limit before that, so a body over it holds many large files.
fn unread(e: &MultipartError) -> Refusal {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        Refusal(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("a share is at most {} MB", BODY_LIMIT >> 20),
        )
    } else {
        Refusal(e.status(), e.body_text())
    }
}

/// `field`'s bytes, or `None` once they pass `limit`.
async fn limited(field: &mut Field<'_>, limit: usize) -> Result<Option<Vec<u8>>, Refusal> {
    let mut bytes = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(|e| unread(&e))? {
        if bytes.len() + chunk.len() > limit {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(bytes))
}

/// Runs `work` off the async threads; a task that panicked is an error.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(io::Error::other(e)))
}

fn not_kept(e: &io::Error) -> Refusal {
    tracing::warn!("shares: a share could not be kept: {e}");
    Refusal(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("the share could not be kept: {e}"),
    )
}

/// Reads the form into `stage`, its files written there as they come, and gives back the share.
async fn take(multipart: &mut Multipart, stage: &Path) -> Result<Share, Refusal> {
    let mut share = Share::default();
    while let Some(mut field) = multipart.next_field().await.map_err(|e| unread(&e))? {
        let name = field.name().unwrap_or_default().to_owned();
        match name.as_str() {
            "files" => {
                let given = field.file_name().unwrap_or_default().to_owned();
                let kind = field
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                let bytes = limited(&mut field, files::MAX_FILE)
                    .await?
                    .ok_or_else(too_big)?;
                // A form whose file input was left empty sends an empty part with no name.
                if given.is_empty() && bytes.is_empty() {
                    continue;
                }
                if share.files.len() == MOST_FILES {
                    return Err(too_many());
                }
                let folder = stage.to_path_buf();
                let size = bytes.len() as u64;
                let path =
                    blocking(move || files::write_new(&folder, &files::plain_name(&given), &bytes))
                        .await
                        .map_err(|e| not_kept(&e))?;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                share.files.push(SharedFile { name, kind, size });
            }
            "title" | "text" | "url" => {
                let bytes = limited(&mut field, MAX_TEXT).await?.ok_or_else(|| {
                    Refusal(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!("a shared {name} is at most {} MB", MAX_TEXT >> 20),
                    )
                })?;
                let value = String::from_utf8_lossy(&bytes).trim().to_owned();
                match name.as_str() {
                    "title" => share.title = value,
                    "text" => share.text = value,
                    _ => share.url = value,
                }
            }
            // Any other field is not a share's, and is passed over.
            _ => {}
        }
    }
    if share.title.is_empty()
        && share.text.is_empty()
        && share.url.is_empty()
        && share.files.is_empty()
    {
        return Err(Refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a share needs some text, a link or a file".to_owned(),
        ));
    }
    Ok(share)
}

/// `POST /share`. The share is put together in a hidden folder beside the others and renamed
/// into place once whole, so a read never sees part of one and a refusal leaves nothing.
async fn keep(
    State(shares): State<Shares>,
    headers: HeaderMap,
    multipart: Result<Multipart, MultipartRejection>,
) -> Response {
    let mut multipart = match multipart {
        Ok(multipart) => multipart,
        Err(e) => return error(e.status(), e.body_text()),
    };
    {
        let shares = shares.clone();
        // Old shares go first, so the one being kept is never judged by a clock it was not
        // written by.
        let _ = blocking(move || {
            shares.sweep();
            Ok(())
        })
        .await;
    }
    let id = Uuid::new_v4().hyphenated().to_string();
    let stage = shares.dir.join(format!(".{id}"));
    let made = {
        let stage = stage.clone();
        // Writing the record's name first makes the folder, readable by this user only, and
        // keeps the name: a shared file of that name is then kept beside it, as `share-2.json`.
        blocking(move || {
            files::write_new(&stage, RECORD, b"")?;
            Ok(())
        })
        .await
    };
    if let Err(e) = made {
        return not_kept(&e).into_response();
    }
    let kept = match take(&mut multipart, &stage).await {
        Ok(share) => {
            let (stage, folder) = (stage.clone(), shares.dir.join(&id));
            blocking(move || {
                let record = serde_json::to_vec(&share).map_err(io::Error::other)?;
                std::fs::write(stage.join(RECORD), record)?;
                std::fs::rename(&stage, &folder)
            })
            .await
            .map_err(|e| not_kept(&e))
        }
        Err(refused) => Err(refused),
    };
    if let Err(refused) = kept {
        let _ = blocking(move || std::fs::remove_dir_all(&stage)).await;
        return refused.into_response();
    }
    let to = format!("/?share={id}");
    if !wants_json(&headers) {
        return Redirect::to(&to).into_response();
    }
    let header = |name| {
        headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    let scheme = if header("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https")) {
        "https"
    } else {
        "http"
    };
    let host = header(header::HOST.as_str()).unwrap_or_default();
    (
        StatusCode::CREATED,
        Json(serde_json::json!({ "id": id, "url": format!("{scheme}://{host}{to}") })),
    )
        .into_response()
}

/// Whether the caller asked for JSON in place of the redirect.
fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| {
            t.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        })
}

/// Share `id`'s folder and record: `Err` with `404` when it is not kept or is too old, and with
/// `500` when it is kept but cannot be read.
async fn record(shares: &Shares, id: &str) -> Result<(PathBuf, Share), Refusal> {
    let Ok(id) = Uuid::parse_str(id) else {
        return Err(not_found());
    };
    let shares = shares.clone();
    let found = blocking(move || {
        let Some(folder) = shares.kept(id) else {
            return Ok(None);
        };
        let bytes = match std::fs::read(folder.join(RECORD)) {
            Ok(bytes) => bytes,
            // Swept between the two looks.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let share = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        Ok(Some((folder, share)))
    })
    .await;
    match found {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err(not_found()),
        Err(e) => Err(unreadable(&e)),
    }
}

/// `GET /api/shares/{id}`.
async fn read(State(shares): State<Shares>, UrlPath(id): UrlPath<String>) -> Response {
    match record(&shares, &id).await {
        Ok((_, share)) => Json(share).into_response(),
        Err(refused) => refused.into_response(),
    }
}

/// `GET /api/shares/{id}/files/{n}`. The bytes go with `nosniff` and a sandbox, so a shared page
/// opened at this address runs as no site, and never as this machine's UI.
async fn file(
    State(shares): State<Shares>,
    UrlPath((id, n)): UrlPath<(String, String)>,
) -> Response {
    let (folder, share) = match record(&shares, &id).await {
        Ok(found) => found,
        Err(refused) => return refused.into_response(),
    };
    let Some(file) = n.parse::<usize>().ok().and_then(|n| share.files.get(n)) else {
        return not_found().into_response();
    };
    // The name was written by this daemon, but is read as one name in the folder and no more.
    if Path::new(&file.name).file_name() != Some(file.name.as_ref()) || file.name == RECORD {
        return not_found().into_response();
    }
    let path = folder.join(&file.name);
    let bytes = match blocking(move || std::fs::read(path)).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return not_found().into_response(),
        Err(e) => return unreadable(&e).into_response(),
    };
    let kind = HeaderValue::from_str(&file.kind)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, kind);
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    response
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::coordinator::WallClock;

    const HOUR: u64 = 60 * 60 * 1000;

    /// A wall clock the test sets, starting at this machine's own time, so the age of a folder
    /// just written is near zero.
    struct FixedWall(AtomicU64);

    impl FixedWall {
        fn new() -> Arc<Self> {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            Arc::new(Self(AtomicU64::new(
                u64::try_from(now.as_millis()).unwrap(),
            )))
        }

        fn advance(&self, ms: u64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl WallClock for FixedWall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// One part of a multipart body: a text field, or a file with its name and type.
    enum Part<'a> {
        Text(&'a str, &'a str),
        File(&'a str, &'a str, &'a [u8]),
    }

    const BOUNDARY: &str = "----foundry-share-test";

    fn multipart(parts: &[Part<'_>]) -> Vec<u8> {
        let mut body = Vec::new();
        for part in parts {
            body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
            match part {
                Part::Text(name, value) => {
                    body.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}")
                            .as_bytes(),
                    );
                }
                Part::File(name, kind, bytes) => {
                    body.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\
                             Content-Type: {kind}\r\n\r\n"
                        )
                        .as_bytes(),
                    );
                    body.extend_from_slice(bytes);
                }
            }
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        body
    }

    /// The share routes on a loopback port, over a data folder of their own.
    struct Served {
        data: tempfile::TempDir,
        wall: Arc<FixedWall>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    /// An answer: its status, its headers as lower-case `name: value` lines, and its body.
    struct Reply {
        status: u16,
        head: String,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> Option<&str> {
            self.head.lines().find_map(|line| {
                let (n, v) = line.split_once(':')?;
                n.eq_ignore_ascii_case(name).then(|| v.trim())
            })
        }

        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap()
        }
    }

    impl Served {
        async fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let wall = FixedWall::new();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = router(Shares::new(data.path(), wall.clone()));
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                data,
                wall,
                addr,
                _server: server,
            }
        }

        fn shares(&self) -> std::path::PathBuf {
            self.data.path().join("shares")
        }

        /// The share folders kept, by name.
        fn kept(&self) -> Vec<String> {
            let Ok(entries) = std::fs::read_dir(self.shares()) else {
                return Vec::new();
            };
            let mut names: Vec<String> = entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        async fn send(&self, head: &str, body: &[u8]) -> Reply {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "{head}\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            // A refused body may be answered before it is all sent, and the socket closed.
            let _ = stream.write_all(body).await;
            // An answer sent before the whole body was read may end in a reset once it is in.
            let mut response = Vec::new();
            let _ = tokio::time::timeout(Duration::from_secs(20), async {
                let mut chunk = [0u8; 8192];
                while let Ok(n @ 1..) = stream.read(&mut chunk).await {
                    response.extend_from_slice(&chunk[..n]);
                }
            })
            .await;
            let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8(response[..at].to_vec()).unwrap();
            let status = head.split(' ').nth(1).unwrap().parse().unwrap();
            Reply {
                status,
                head,
                body: response[at + 4..].to_vec(),
            }
        }

        async fn share(&self, parts: &[Part<'_>], accept: Option<&str>) -> Reply {
            let accept = accept.map_or(String::new(), |a| format!("\r\nAccept: {a}"));
            self.share_with(parts, &accept).await
        }

        /// A share sent with `headers`, each line after a `\r\n`.
        async fn share_with(&self, parts: &[Part<'_>], headers: &str) -> Reply {
            self.send(
                &format!(
                    "POST /share HTTP/1.1\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}{headers}"
                ),
                &multipart(parts),
            )
            .await
        }

        async fn get(&self, path: &str) -> Reply {
            self.send(&format!("GET {path} HTTP/1.1"), b"").await
        }
    }

    /// The id a `303`'s `Location` names.
    fn id_of(reply: &Reply) -> String {
        let location = reply.header("location").expect("a location");
        location
            .strip_prefix("/?share=")
            .expect("the location opens the share")
            .to_owned()
    }

    #[tokio::test]
    async fn a_share_is_kept_in_its_own_folder_and_answered_with_a_redirect_to_new_task() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::Text("title", "Bug"),
                    Part::Text("text", "the button is grey"),
                    Part::Text("url", "https://example.com/a"),
                    Part::File("Screen Shot 1.png", "image/png", b"png one"),
                    Part::File("notes.txt", "text/plain", b"a note"),
                ],
                None,
            )
            .await;
        assert_eq!(reply.status, 303);
        let id = id_of(&reply);
        let parsed = uuid::Uuid::parse_str(&id).unwrap();
        assert_eq!(parsed.get_version_num(), 4);

        let folder = served.shares().join(&id);
        assert_eq!(
            std::fs::read(folder.join("Screen-Shot-1.png")).unwrap(),
            b"png one"
        );
        assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"a note");
        let kept: Value =
            serde_json::from_slice(&std::fs::read(folder.join("share.json")).unwrap()).unwrap();
        assert_eq!(
            kept,
            json!({
                "title": "Bug",
                "text": "the button is grey",
                "url": "https://example.com/a",
                "files": [
                    {"name": "Screen-Shot-1.png", "type": "image/png", "size": 7},
                    {"name": "notes.txt", "type": "text/plain", "size": 6},
                ],
            })
        );
    }

    #[tokio::test]
    async fn asked_for_json_a_share_is_answered_with_its_id_and_the_address_that_opens_it() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[Part::Text("text", "look at this")],
                Some("application/json"),
            )
            .await;
        assert_eq!(reply.status, 201);
        let answer = reply.json();
        let id = answer["id"].as_str().unwrap();
        assert_eq!(served.kept(), vec![id.to_owned()]);
        assert_eq!(
            answer["url"],
            json!(format!("http://{}/?share={id}", served.addr))
        );
    }

    #[tokio::test]
    async fn a_share_with_only_files_or_only_a_link_is_kept_and_a_name_already_taken_is_kept_beside_it()
     {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::File("a.png", "image/png", b"1"),
                    Part::File("a.png", "image/png", b"2"),
                ],
                None,
            )
            .await;
        assert_eq!(reply.status, 303);
        let read = served.get(&format!("/api/shares/{}", id_of(&reply))).await;
        assert_eq!(read.status, 200);
        assert_eq!(
            read.json(),
            json!({
                "title": "",
                "text": "",
                "url": "",
                "files": [
                    {"name": "a.png", "type": "image/png", "size": 1},
                    {"name": "a-2.png", "type": "image/png", "size": 1},
                ],
            })
        );

        let link = served
            .share(&[Part::Text("url", "https://example.com")], None)
            .await;
        assert_eq!(link.status, 303);
    }

    #[tokio::test]
    async fn a_file_over_the_limit_is_refused_with_one_sentence_and_nothing_is_kept() {
        let served = Served::new().await;
        let big = vec![b'x'; files::MAX_FILE + 1];
        let reply = served
            .share(
                &[
                    Part::Text("text", "too big"),
                    Part::File("small.png", "image/png", b"ok"),
                    Part::File("big.bin", "application/octet-stream", &big),
                ],
                None,
            )
            .await;
        assert_eq!(reply.status, 413);
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("25 MB"), "{error}");
        assert_eq!(error.matches(". ").count(), 0, "one sentence: {error}");
        assert_eq!(served.kept(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn more_than_ten_files_are_refused_and_nothing_is_kept() {
        let served = Served::new().await;
        let names: Vec<String> = (0..11).map(|n| format!("{n}.png")).collect();
        let parts: Vec<Part<'_>> = names
            .iter()
            .map(|n| Part::File(n, "image/png", b"x"))
            .collect();
        let reply = served.share(&parts, None).await;
        assert_eq!(reply.status, 413);
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("10 files"), "{error}");
        assert_eq!(served.kept(), Vec::<String>::new());

        let ten: Vec<Part<'_>> = parts.into_iter().take(10).collect();
        assert_eq!(served.share(&ten, None).await.status, 303);
    }

    #[tokio::test]
    async fn a_share_with_no_text_and_no_files_is_refused() {
        let served = Served::new().await;
        for parts in [
            vec![],
            vec![Part::Text("title", "  "), Part::Text("text", "\n")],
            // A form with an empty file input sends an empty part with no name.
            vec![Part::File("", "application/octet-stream", b"")],
        ] {
            let reply = served.share(&parts, None).await;
            assert_eq!(reply.status, 422);
            assert!(reply.json()["error"].is_string());
        }
        assert_eq!(served.kept(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_body_that_is_not_multipart_is_refused_as_json() {
        let served = Served::new().await;
        let reply = served
            .send(
                "POST /share HTTP/1.1\r\nContent-Type: application/json",
                b"{}",
            )
            .await;
        assert!((400..500).contains(&reply.status), "{}", reply.status);
        assert!(reply.json()["error"].is_string());
    }

    #[tokio::test]
    async fn a_shared_file_is_read_back_by_its_place_with_its_type() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::File("a.png", "image/png", b"\x89PNG"),
                    Part::File("page.html", "text/html", b"<script>1</script>"),
                ],
                None,
            )
            .await;
        let id = id_of(&reply);

        let first = served.get(&format!("/api/shares/{id}/files/0")).await;
        assert_eq!(first.status, 200);
        assert_eq!(first.header("content-type"), Some("image/png"));
        assert_eq!(first.body, b"\x89PNG");

        // A shared page is never run as this machine's own: it is bytes in a sandbox.
        let page = served.get(&format!("/api/shares/{id}/files/1")).await;
        assert_eq!(page.status, 200);
        assert_eq!(page.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(page.header("content-security-policy"), Some("sandbox"));

        for path in [
            format!("/api/shares/{id}/files/2"),
            format!("/api/shares/{id}/files/x"),
            format!("/api/shares/{}/files/0", uuid::Uuid::new_v4()),
            "/api/shares/..%2F..%2Fetc/files/0".to_owned(),
        ] {
            let missing = served.get(&path).await;
            assert_eq!(missing.status, 404, "{path}");
            assert!(missing.json()["error"].is_string(), "{path}");
        }
    }

    #[tokio::test]
    async fn an_unknown_share_is_not_found() {
        let served = Served::new().await;
        for path in [
            format!("/api/shares/{}", uuid::Uuid::new_v4()),
            "/api/shares/not-an-id".to_owned(),
            "/api/shares/..".to_owned(),
        ] {
            let reply = served.get(&path).await;
            assert_eq!(reply.status, 404, "{path}");
            assert!(reply.json()["error"].is_string(), "{path}");
        }
    }

    #[tokio::test]
    async fn a_share_a_day_old_is_gone_and_is_removed_when_the_next_one_is_kept() {
        let served = Served::new().await;
        let old = id_of(&served.share(&[Part::Text("text", "old")], None).await);

        served.wall.advance(23 * HOUR);
        assert_eq!(served.get(&format!("/api/shares/{old}")).await.status, 200);

        served.wall.advance(2 * HOUR);
        assert_eq!(served.get(&format!("/api/shares/{old}")).await.status, 404);
        assert_eq!(
            served
                .get(&format!("/api/shares/{old}/files/0"))
                .await
                .status,
            404
        );
        assert_eq!(served.kept(), vec![old.clone()]);

        let new = id_of(&served.share(&[Part::Text("text", "new")], None).await);
        assert_eq!(served.kept(), vec![new]);
    }

    #[tokio::test]
    async fn behind_https_the_json_answer_opens_the_share_over_https() {
        let served = Served::new().await;
        let reply = served
            .share_with(
                &[Part::Text("text", "look")],
                "\r\nAccept: application/json\r\nX-Forwarded-Proto: https",
            )
            .await;
        assert_eq!(reply.status, 201);
        let answer = reply.json();
        let id = answer["id"].as_str().unwrap();
        assert_eq!(
            answer["url"],
            json!(format!("https://{}/?share={id}", served.addr))
        );
    }

    #[tokio::test]
    async fn a_file_of_the_largest_size_is_kept_whole() {
        let served = Served::new().await;
        let big = vec![b'x'; files::MAX_FILE];
        let reply = served
            .share(
                &[Part::File("big.bin", "application/octet-stream", &big)],
                None,
            )
            .await;
        assert_eq!(reply.status, 303);
        let read = served.get(&format!("/api/shares/{}", id_of(&reply))).await;
        assert_eq!(read.json()["files"][0]["size"], json!(files::MAX_FILE));
    }

    #[tokio::test]
    async fn a_text_over_its_limit_is_refused_and_nothing_is_kept() {
        let served = Served::new().await;
        let long = "x".repeat(MAX_TEXT + 1);
        let reply = served.share(&[Part::Text("text", &long)], None).await;
        assert_eq!(reply.status, 413);
        assert!(reply.json()["error"].is_string());
        assert_eq!(served.kept(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_shared_file_named_as_the_record_is_kept_beside_it() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::Text("text", "the real one"),
                    Part::File("share.json", "application/json", b"{\"text\": \"forged\"}"),
                ],
                None,
            )
            .await;
        let id = id_of(&reply);
        let read = served.get(&format!("/api/shares/{id}")).await;
        assert_eq!(read.json()["text"], json!("the real one"));
        assert_eq!(read.json()["files"][0]["name"], json!("share-2.json"));
        let file = served.get(&format!("/api/shares/{id}/files/0")).await;
        assert_eq!(file.body, b"{\"text\": \"forged\"}");
    }

    #[tokio::test]
    async fn no_read_reaches_outside_the_shares_folder() {
        let served = Served::new().await;
        // A record and a file where `..` from the shares folder would land.
        let record = json!({"title": "", "text": "outside", "url": "",
            "files": [{"name": "secret", "type": "text/plain", "size": 1}]});
        std::fs::write(served.data.path().join("share.json"), record.to_string()).unwrap();
        std::fs::write(served.data.path().join("secret"), "s").unwrap();
        std::fs::create_dir_all(served.shares()).unwrap();
        for path in [
            "/api/shares/..",
            "/api/shares/../files/0",
            "/api/shares/%2E%2E/files/0",
        ] {
            assert_eq!(served.get(path).await.status, 404, "{path}");
        }

        // A record whose names leave the share's folder, or name the record, is read no further.
        let id = id_of(&served.share(&[Part::Text("text", "x")], None).await);
        let folder = served.shares().join(&id);
        std::fs::write(folder.join("x"), "x").unwrap();
        let forged = json!({"title": "", "text": "x", "url": "", "files": [
            {"name": "../../secret", "type": "text/plain", "size": 1},
            {"name": "share.json", "type": "text/plain", "size": 1},
            {"name": "x", "type": "text/plain", "size": 1},
        ]});
        std::fs::write(folder.join("share.json"), forged.to_string()).unwrap();
        for (n, status) in [(0, 404), (1, 404), (2, 200)] {
            let path = format!("/api/shares/{id}/files/{n}");
            assert_eq!(served.get(&path).await.status, status, "{path}");
        }
    }

    #[tokio::test]
    async fn a_kept_share_that_cannot_be_read_is_an_error_not_gone() {
        let served = Served::new().await;
        let parts = [
            Part::Text("text", "x"),
            Part::File("a.png", "image/png", b"1"),
        ];
        let id = id_of(&served.share(&parts, None).await);
        let folder = served.shares().join(&id);
        std::fs::remove_file(folder.join("a.png")).unwrap();
        std::fs::create_dir(folder.join("a.png")).unwrap();
        let file = served.get(&format!("/api/shares/{id}/files/0")).await;
        assert_eq!(file.status, 500);
        assert!(file.json()["error"].is_string());

        std::fs::write(folder.join("share.json"), "not json").unwrap();
        let read = served.get(&format!("/api/shares/{id}")).await;
        assert_eq!(read.status, 500);
        assert!(read.json()["error"].is_string());
    }

    #[test]
    fn a_sweep_removes_each_share_older_than_a_day_and_keeps_the_rest() {
        let data = tempfile::tempdir().unwrap();
        let shares = data.path().join("shares");
        // Only what a share leaves is swept: its folder, and the hidden one it is staged in.
        let kept = uuid::Uuid::new_v4().hyphenated().to_string();
        let staged = format!(".{}", uuid::Uuid::new_v4().hyphenated());
        let foreign = ["notes", ".notes", "AB0C1A1E-0000-4000-8000-000000000000"];
        let names: Vec<&str> = [kept.as_str(), staged.as_str()]
            .into_iter()
            .chain(foreign)
            .collect();
        for name in &names {
            std::fs::create_dir_all(shares.join(name)).unwrap();
            std::fs::write(shares.join(name).join("share.json"), "{}").unwrap();
        }
        let made: Vec<u64> = names
            .iter()
            .map(|name| {
                let at = std::fs::metadata(shares.join(name))
                    .unwrap()
                    .modified()
                    .unwrap();
                u64::try_from(at.duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
            })
            .collect();
        let (first, last) = (*made.iter().min().unwrap(), *made.iter().max().unwrap());

        sweep(&shares, first + 24 * HOUR);
        for name in &names {
            assert!(
                shares.join(name).exists(),
                "{name} is not a day old, and is kept"
            );
        }
        sweep(&shares, last + 24 * HOUR + 1);
        assert!(
            !shares.join(&kept).exists(),
            "a share over a day old is removed"
        );
        assert!(
            !shares.join(&staged).exists(),
            "a staged share over a day old is removed"
        );
        for name in foreign {
            assert!(
                shares.join(name).exists(),
                "{name} is not a share's, and is kept"
            );
        }
        // No folder yet is nothing to sweep.
        sweep(&data.path().join("none"), last);
    }

    #[test]
    fn shares_are_never_carried_to_another_machine() {
        let id = uuid::Uuid::new_v4();
        for path in [
            "/share".to_owned(),
            format!("/api/shares/{id}"),
            format!("/api/shares/{id}/files/0"),
        ] {
            assert!(!super::super::carries(&path), "{path}");
        }
    }
}
