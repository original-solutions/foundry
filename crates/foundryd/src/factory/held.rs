//! The GitHub logins, the skill, the gateway keys and the Vims token this machine holds.
//!
//! Every [`CHECK_EVERY`] this machine reads the logins it holds a token for, its default login,
//! which gateway keys are set, and whether the `factory-build` skill is installed for the
//! service user, and writes a [`MachineHeld`] record when any differs from what it last wrote,
//! the first check at once, and again every [`REWRITE_EVERY`] when nothing differs. The age
//! between checks and between writes is read on the sleep-counting clock of [`crate::clock`].
//! Only the names of the secrets are listed, and the default login (which is no secret) is read:
//! no token or key is read, and none is ever logged.
//!
//! A list of names that cannot be read at all, or a default login that cannot be read, fails
//! the check: nothing is written and the old record stays. `gateway` and `vims` (whether the
//! Vims token's name is listed, never its value) are `None` only when the list read for them
//! alone cannot be read.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, GatewayKeys, GatewayUrlSource, HostKind, KeysMode, MachineHeld, SessionKeys,
};
use foundry_proto::ids::MachineId;

use crate::clock::Clock;
use crate::process::{self, Ran};
use crate::secrets::SecretsError;
use crate::secrets::{self, Secrets};
use crate::store::{Applied, Store, StoreError};

/// Why a check wrote nothing.
#[derive(Debug, thiserror::Error)]
enum HeldError {
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the store did not take the record: {0:?}")]
    NotStored(Applied),
}

/// How often the logins and the skill are checked.
pub const CHECK_EVERY: Duration = Duration::from_secs(5);

/// How long a record that has not changed stands before it is written again, at a new version.
/// A copy of it that an older build stored on a peer, re-serialised without the fields this build
/// adds, is replaced by the next write, which nothing else would make while nothing changes.
/// That older build is one from before `default` and `gateway`: once no fleet can hold one, the
/// rewrite can go. A peer at protocol 7 or above, which #376 brings, has both fields.
pub const REWRITE_EVERY: Duration = Duration::from_secs(10 * 60);

/// How often the clock is read while waiting. It only paces the reads: the wait is measured on
/// the clock.
const POLL: Duration = Duration::from_millis(100);

#[derive(Default)]
struct HubWatch {
    path: Option<PathBuf>,
    hub: crate::skills::hub::Hub,
    seen: SkillSeen,
}

#[derive(Default)]
struct SkillSeen {
    had: bool,
    missed: bool,
}

impl SkillSeen {
    fn note(&mut self, has: bool) -> bool {
        if has {
            self.had = true;
            self.missed = false;
            return true;
        }
        let held = self.had && !self.missed;
        self.missed = true;
        if !held {
            self.had = false;
        }
        held
    }
}

const REVIEW_LINK: &str = ".claude/skills/review-gate";

const PYTHON: &str = "python3";

pub const REVIEW_PROBE_EVERY: Duration = Duration::from_secs(60 * 60);

const PROBE_LIMIT: Duration = Duration::from_secs(30);

const PROBE_OUTPUT: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct ReviewCheck {
    pub(crate) link: PathBuf,
    pub(crate) python: PathBuf,
}

/// Keeps this machine's [`MachineHeld`] record current, for ever.
pub async fn run(
    store: Arc<Mutex<Store>>,
    me: MachineId,
    secrets: Arc<dyn Secrets>,
    install: Option<String>,
    keys: KeysMode,
) {
    let home = std::env::var_os("HOME");
    let skill = crate::skills::hub::path(home.clone());
    let review = review_link(home).map(|link| ReviewCheck {
        link,
        python: PathBuf::from(PYTHON),
    });
    run_with(
        store,
        me,
        secrets,
        install,
        keys,
        skill,
        review,
        crate::clock::system(),
    )
    .await;
}

pub fn review_link(home: Option<OsString>) -> Option<PathBuf> {
    Some(crate::skills::hub::service_home(home)?.join(REVIEW_LINK))
}

/// [`run`] with the skill file and the clock given.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_with(
    store: Arc<Mutex<Store>>,
    me: MachineId,
    secrets: Arc<dyn Secrets>,
    install: Option<String>,
    keys: KeysMode,
    hub: Option<PathBuf>,
    review: Option<ReviewCheck>,
    clock: Arc<dyn Clock>,
) {
    let mut written: Option<MachineHeld> = None;
    let watch = Arc::new(Mutex::new(HubWatch {
        path: hub,
        ..HubWatch::default()
    }));
    let mut probed: Option<Result<PathBuf, String>> = None;
    let mut probed_at: Option<Duration> = None;
    let mut probing: Option<tokio::task::JoinHandle<Result<PathBuf, String>>> = None;
    let mut unable: Option<String> = None;
    // When the record was last written, on the clock.
    let mut written_at = Duration::ZERO;
    // What the last failed check said, while checks keep failing.
    let mut failing: Option<String> = None;
    loop {
        let checked = clock.now();
        let rewrite = checked.saturating_sub(written_at) >= REWRITE_EVERY;
        if let Some(done) = probing.take_if(|probe| probe.is_finished()) {
            probed = Some(done.await.unwrap_or_else(|error| {
                Err(if error.is_panic() {
                    "the review probe panicked"
                } else {
                    "the review probe was cancelled"
                }
                .to_owned())
            }));
        }
        if let Some(review) = &review
            && probing.is_none()
            && probed_at.is_none_or(|at| checked.saturating_sub(at) >= REVIEW_PROBE_EVERY)
        {
            let (review, clock) = (review.clone(), clock.clone());
            probing = Some(tokio::task::spawn_blocking(move || probe(&review, &*clock)));
            probed_at = Some(checked);
        }
        // No `last` makes the check write whatever it finds.
        let (store, secrets, install, watch, link, probed, last) = (
            store.clone(),
            secrets.clone(),
            install.clone(),
            watch.clone(),
            review.as_ref().map(|review| review.link.clone()),
            probed.clone(),
            written.clone().filter(|_| !rewrite),
        );
        match tokio::task::spawn_blocking(move || {
            let review = link.zip(probed).map(|(link, probed)| {
                probed.and_then(|probed| {
                    (crate::workspaces::review_checkout(&link) == Some(probed))
                        .then_some(())
                        .ok_or_else(|| {
                            format!(
                                "{} no longer leads to the checkout the last probe checked",
                                link.display()
                            )
                        })
                })
            });
            let held = check(
                &store,
                me,
                &*secrets,
                &watch,
                review_ok(&review),
                install.as_deref(),
                keys,
                last,
            );
            (review, held)
        })
        .await
        .map(|(review, held)| {
            note_review(&mut unable, review);
            held
        }) {
            Ok(Ok(held)) => {
                if failing.take().is_some() {
                    tracing::info!("what this machine holds can be read and written again");
                }
                if rewrite || written.as_ref() != Some(&held) {
                    written_at = checked;
                }
                written = Some(held);
            }
            Ok(Err(error)) => note_failure(&mut failing, error.to_string()),
            Err(error) => {
                // JoinError's text carries a task id that differs each time: key on a fixed one.
                let key = if error.is_panic() {
                    "the check panicked"
                } else {
                    "the check was cancelled"
                };
                if failing.as_deref() != Some(key) {
                    tracing::warn!(%error, "what this machine holds not written");
                }
                failing = Some(key.to_owned());
            }
        }
        while clock.now().saturating_sub(checked) < CHECK_EVERY
            && !probing
                .as_ref()
                .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            tokio::time::sleep(POLL).await;
        }
    }
}

fn review_ok(review: &Option<Result<(), String>>) -> bool {
    review.as_ref().is_some_and(Result::is_ok)
}

fn note_review(unable: &mut Option<String>, review: Option<Result<(), String>>) {
    match review {
        Some(Err(why)) if unable.as_ref() != Some(&why) => {
            tracing::warn!(%why, "this machine cannot run review rounds");
            *unable = Some(why);
        }
        Some(Ok(())) if unable.take().is_some() => {
            tracing::info!("this machine can run review rounds again");
        }
        _ => {}
    }
}

/// Warns when checks start failing or the reason changes, not on every failed check.
fn note_failure(failing: &mut Option<String>, error: String) {
    if failing.as_ref() != Some(&error) {
        tracing::warn!(%error, "what this machine holds not written");
        *failing = Some(error);
    }
}

/// One check: what is held now, written when it is not what `last` says was written. Gives
/// what the record holds.
#[allow(clippy::too_many_arguments)]
fn check(
    store: &Mutex<Store>,
    me: MachineId,
    secrets: &dyn Secrets,
    watch: &Mutex<HubWatch>,
    review: bool,
    install: Option<&str>,
    keys: KeysMode,
    last: Option<MachineHeld>,
) -> Result<MachineHeld, HeldError> {
    let logins = secrets::github_logins(secrets)?;
    let url = crate::gateway::url_from(install.map(str::to_owned), Some(secrets))?
        .map_or(GatewayUrlSource::None, |(_, source)| source);
    let session_keys = (url != GatewayUrlSource::None).then_some(SessionKeys {
        mode: keys,
        epoch: None,
        refused: None,
    });
    // The list read again for the keys: when only this read fails, they are unknown.
    let names = secrets.names().ok();
    let (listing, skill) = {
        let mut watch = watch.lock().unwrap_or_else(PoisonError::into_inner);
        let HubWatch { path, hub, seen } = &mut *watch;
        let listing = path.as_deref().and_then(|path| hub.check(path));
        let has = listing
            .as_ref()
            .is_some_and(|listing| listing.has(crate::skills::hub::FACTORY_BUILD));
        (listing, seen.note(has))
    };
    let held = MachineHeld {
        logins,
        skill,
        hub: listing.as_ref().map(|listing| {
            listing
                .skills
                .iter()
                .map(|found| found.skill.clone())
                .collect()
        }),
        skipped: listing.map(|listing| listing.skipped).unwrap_or_default(),
        // Read so that a failed read fails the check rather than being written as no default.
        default: secrets::try_github_default(secrets)?,
        gateway: names.as_ref().and_then(|names| {
            let set = |key: &str| {
                if !names.iter().any(|name| name == key) {
                    return Some(false);
                }
                secrets
                    .get(key)
                    .ok()
                    .map(|value| value.is_some_and(|value| !value.is_empty()))
            };
            Some(GatewayKeys {
                key: set(secrets::GATEWAY)?,
                management: set(secrets::GATEWAY_MANAGEMENT)?,
                url,
            })
        }),
        vims: names.as_ref().map(|names| {
            names
                .iter()
                .any(|name| secrets::host_token(name) == Some(HostKind::Vims))
        }),
        review,
        session_keys,
    };
    if last.as_ref() == Some(&held) {
        return Ok(held);
    }
    let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
    match store
        .write_own_factory(me, FactoryBody::Held(held.clone()))?
        .1
    {
        Applied::Stored => Ok(held),
        other => Err(HeldError::NotStored(other)),
    }
}

fn probe(review: &ReviewCheck, clock: &dyn Clock) -> Result<PathBuf, String> {
    let checkout = crate::workspaces::review_checkout(&review.link).ok_or_else(|| {
        format!(
            "{} does not lead to a folder two levels below a checkout holding review_gate/__main__.py",
            review.link.display()
        )
    })?;
    let version = ran(
        "python3 --version",
        Command::new(&review.python).arg("--version"),
        clock,
    )?;
    if !python_can_review(&version) {
        return Err(format!("{} is older than 3.11", version.trim()));
    }
    let help = ran(
        "python3 -P -m review_gate pr-state --help",
        Command::new(&review.python)
            .args(["-P", "-m", "review_gate", "pr-state", "--help"])
            .current_dir(&checkout)
            .env("PYTHONPATH", &checkout),
        clock,
    )?;
    if help.contains("--poster") {
        Ok(checkout)
    } else {
        Err("review_gate pr-state --help does not name --poster".to_owned())
    }
}

fn ran(what: &str, command: &mut Command, clock: &dyn Clock) -> Result<String, String> {
    match process::run_bounded(command, PROBE_LIMIT, PROBE_OUTPUT, clock, None) {
        Ran::Exit {
            code: Some(0),
            stdout,
            stderr,
            ..
        } => Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        )),
        Ran::Exit { code, stderr, .. } => {
            let stderr = String::from_utf8_lossy(&stderr);
            let last = stderr.lines().rfind(|line| !line.trim().is_empty());
            let code = code.map_or_else(
                || "was killed by a signal".to_owned(),
                |code| format!("exited with code {code}"),
            );
            Err(match last {
                Some(line) => format!("{what} {code}: {}", line.trim()),
                None => format!("{what} {code}"),
            })
        }
        Ran::TimedOut => Err(format!(
            "{what} did not finish in {} s",
            PROBE_LIMIT.as_secs()
        )),
        Ran::NotStarted(error) => Err(format!("{what} did not start: {error}")),
    }
}

fn python_can_review(version: &str) -> bool {
    let mut words = version.split_whitespace();
    if words.next() != Some("Python") {
        return false;
    }
    let mut parts = words.next().unwrap_or_default().split('.');
    let major = parts.next().and_then(|major| major.parse::<u32>().ok());
    let minor = parts.next().and_then(|minor| {
        minor
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse::<u32>().ok())
    });
    major.zip(minor).is_some_and(|version| version >= (3, 11))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use foundry_proto::factory::{FactoryRecord, GatewayKeys, GatewayUrlSource, MachineHeld};
    use foundry_proto::ids::MachineId;

    use super::*;
    use crate::clock::FakeClock;
    use crate::secrets::{FileSecrets, Secrets, set_from};
    use crate::store::Store;

    struct Rig {
        dir: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        secrets: Arc<FileSecrets>,
        clock: Arc<FakeClock>,
        me: MachineId,
        skill: PathBuf,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// Counts how many times a check has listed the names, and gives what the file gives.
    struct Counting {
        inner: Arc<FileSecrets>,
        lists: Arc<AtomicUsize>,
    }

    impl Secrets for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.lists.fetch_add(1, Ordering::SeqCst);
            self.inner.names()
        }
    }

    fn rig() -> Rig {
        rig_counting().0
    }

    /// A rig, and the number of checks that have started listing names.
    fn rig_counting() -> (Rig, Arc<AtomicUsize>) {
        rig_in(tempfile::tempdir().unwrap(), None)
    }

    fn rig_in(dir: tempfile::TempDir, review: Option<ReviewCheck>) -> (Rig, Arc<AtomicUsize>) {
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let secrets = Arc::new(FileSecrets::new(dir.path().join("secrets.json")));
        let lists = Arc::new(AtomicUsize::new(0));
        let counting = Arc::new(Counting {
            inner: secrets.clone(),
            lists: lists.clone(),
        });
        let clock = Arc::new(FakeClock::new());
        let me = MachineId::random();
        let skill = dir.path().join("hub");
        let task = tokio::spawn(run_with(
            store.clone(),
            me,
            counting,
            None,
            KeysMode::Static,
            Some(skill.clone()),
            review,
            clock.clone(),
        ));
        let rig = Rig {
            dir,
            store,
            secrets,
            clock,
            me,
            skill,
            task,
        };
        (rig, lists)
    }

    fn held(rig: &Rig) -> Option<MachineHeld> {
        let store = rig.store.lock().unwrap_or_else(PoisonError::into_inner);
        store.held(rig.me).unwrap()
    }

    fn version(rig: &Rig) -> Option<u64> {
        let store = rig.store.lock().unwrap_or_else(PoisonError::into_inner);
        store.factory_versions().unwrap().get(&rig.me).copied()
    }

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    /// Each check runs on the blocking pool: wait in real time, up to 5 s, for the version.
    async fn version_after(rig: &Rig, before: Option<u64>) -> Option<u64> {
        wait_for(|| version(rig) != before).await;
        version(rig)
    }

    /// Moves the fake clock by `by` and lets the loop's pacing sleep fire once.
    async fn pass(rig: &Rig, by: Duration) {
        rig.clock.advance(by);
        tokio::time::advance(POLL * 2).await;
        settle().await;
    }

    /// Time to let a check that writes nothing run.
    fn let_a_check_run() {
        std::thread::sleep(Duration::from_millis(300));
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_a_record_at_start() {
        let rig = rig();
        version_after(&rig, None).await.expect("a record at once");
        assert_eq!(
            held(&rig),
            Some(MachineHeld {
                vims: Some(false),
                logins: vec![],
                skill: false,
                default: None,
                gateway: Some(GatewayKeys {
                    key: false,
                    management: false,
                    url: GatewayUrlSource::None,
                }),
                review: false,
                session_keys: None,
                hub: None,
                skipped: Vec::new(),
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn run_reports_the_vims_token_as_set_once_it_is_and_never_its_value() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert_eq!(held(&rig).unwrap().vims, Some(false));
        set_from(&*rig.secrets, secrets::VIMS, "vims_held_tok\n".as_bytes()).unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        let record = held(&rig).unwrap();
        assert_eq!(record.vims, Some(true));
        assert!(!format!("{record:?}").contains("vims_held_tok"));
    }

    #[tokio::test(start_paused = true)]
    async fn run_lists_a_login_within_5_seconds_of_a_secret_set() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        set_from(&*rig.secrets, "github:octocat", "ghp_held_one\n".as_bytes()).unwrap();

        pass(&rig, Duration::from_millis(4_900)).await;
        let_a_check_run();
        assert_eq!(version(&rig), first, "nothing yet at 4.9 s");

        pass(&rig, Duration::from_millis(100)).await;
        let second = version_after(&rig, first).await;
        assert!(second > first, "{second:?} after {first:?}");
        assert_eq!(held(&rig).unwrap().logins, ["octocat"]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_flips_skill_when_the_skill_file_appears() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert!(!held(&rig).unwrap().skill);
        std::fs::create_dir_all(rig.skill.join("factory-build")).unwrap();
        std::fs::write(rig.skill.join("factory-build/SKILL.md"), "skill").unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert!(held(&rig).unwrap().skill);
    }

    mod skills_hub {
        use super::*;

        fn add(rig: &Rig, name: &str, text: &str) {
            std::fs::create_dir_all(rig.skill.join(name)).unwrap();
            std::fs::write(rig.skill.join(name).join("SKILL.md"), text).unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_with_no_hub_reports_no_hub_and_no_skill() {
            let rig = rig();
            version_after(&rig, None).await;
            let held = held(&rig).unwrap();
            assert_eq!(held.hub, None);
            assert!(held.skipped.is_empty());
            assert!(!held.skill);
        }

        #[tokio::test(start_paused = true)]
        async fn the_hub_and_the_skipped_names_are_reported() {
            let rig = rig();
            add(
                &rig,
                "factory-build",
                "---\nname: factory-build\ndescription: builds\n---\n",
            );
            add(&rig, "Bad_Name", "x");
            let first = version_after(&rig, None).await;
            assert!(first.is_some());
            let held = held(&rig).unwrap();
            assert!(held.skill);
            assert_eq!(held.skipped, ["Bad_Name"]);
            let hub = held.hub.unwrap();
            assert_eq!(hub.len(), 1);
            assert_eq!(hub[0].name, "factory-build");
            assert_eq!(hub[0].description, "builds");
        }

        #[tokio::test(start_paused = true)]
        async fn skill_stays_true_through_one_missing_check_and_goes_false_on_the_second() {
            let rig = rig();
            add(&rig, "factory-build", "x");
            let first = version_after(&rig, None).await;
            assert!(held(&rig).unwrap().skill);
            std::fs::remove_dir_all(rig.skill.join("factory-build")).unwrap();

            pass(&rig, CHECK_EVERY).await;
            let second = version_after(&rig, first).await;
            assert!(second > first);
            let held_now = held(&rig).unwrap();
            assert!(held_now.skill);
            assert_eq!(held_now.hub, Some(Vec::new()));

            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, second).await > second);
            assert!(!held(&rig).unwrap().skill);
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_whose_first_check_misses_reports_false() {
            let rig = rig();
            std::fs::create_dir_all(&rig.skill).unwrap();
            version_after(&rig, None).await;
            assert!(!held(&rig).unwrap().skill);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_no_new_version_when_nothing_changed() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        pass(&rig, CHECK_EVERY).await;
        let_a_check_run();
        pass(&rig, CHECK_EVERY).await;
        let_a_check_run();
        assert_eq!(version(&rig), first);
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_the_same_record_again_after_ten_minutes_and_not_before() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        let body = held(&rig);

        pass(&rig, Duration::from_secs(599)).await;
        let_a_check_run();
        assert_eq!(version(&rig), first, "nothing changed, so nothing yet");

        pass(&rig, CHECK_EVERY).await;
        let second = version_after(&rig, first).await;
        assert!(second > first, "{second:?} after {first:?}");
        assert_eq!(held(&rig), body, "the same body, at a new version");

        for _ in 0..2 {
            pass(&rig, CHECK_EVERY).await;
            let_a_check_run();
        }
        assert_eq!(
            version(&rig),
            second,
            "a rewrite starts the ten minutes again"
        );
        pass(&rig, Duration::from_secs(580)).await;
        let_a_check_run();
        assert_eq!(version(&rig), second, "not before the next ten minutes");
    }

    #[tokio::test(start_paused = true)]
    async fn run_does_not_list_a_name_that_is_no_login() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        rig.secrets.set("github:bad/name", "ghp_held_two").unwrap();
        rig.secrets.set("github:alice", "ghp_held_three").unwrap();
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert_eq!(held(&rig).unwrap().logins, ["alice"]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_retries_after_a_read_fails_and_logs_no_token() {
        let logged = crate::test_log::Logged::everywhere();
        let rig = rig();
        let first = version_after(&rig, None).await;
        rig.secrets.set("github:octocat", "ghp_held_four").unwrap();
        let path = rig.dir.path().join("secrets.json");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        pass(&rig, CHECK_EVERY).await;
        let_a_check_run();
        assert_eq!(version(&rig), first, "a failed read writes nothing");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert_eq!(held(&rig).unwrap().logins, ["octocat"]);
        let text = logged.text();
        for token in [
            "ghp_held_one",
            "ghp_held_two",
            "ghp_held_three",
            "ghp_held_four",
        ] {
            assert!(!text.contains(token), "{text}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn run_writes_the_default_login_once_github_default_names_one() {
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert_eq!(held(&rig).unwrap().default, None);
        set_from(
            &*rig.secrets,
            "github:octocat",
            "ghp_held_eight\n".as_bytes(),
        )
        .unwrap();
        rig.secrets.set(secrets::GITHUB_DEFAULT, "octocat").unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        let held = held(&rig).unwrap();
        assert_eq!(held.default.as_deref(), Some("octocat"));
        assert_eq!(held.logins, ["octocat"]);
    }

    #[tokio::test(start_paused = true)]
    async fn run_says_which_gateway_keys_are_set_and_logs_no_key() {
        let logged = crate::test_log::Logged::everywhere();
        let rig = rig();
        let first = version_after(&rig, None).await;
        assert_eq!(
            held(&rig).unwrap().gateway,
            Some(GatewayKeys {
                key: false,
                management: false,
                url: GatewayUrlSource::None,
            })
        );
        set_from(
            &*rig.secrets,
            "gateway-management",
            "sk-mgmt-unique\n".as_bytes(),
        )
        .unwrap();

        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        assert_eq!(
            held(&rig).unwrap().gateway,
            Some(GatewayKeys {
                key: false,
                management: true,
                url: GatewayUrlSource::None,
            })
        );
        set_from(&*rig.secrets, "gateway", "sk-key-unique\n".as_bytes()).unwrap();
        let second = version(&rig);
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, second).await > second);
        assert_eq!(
            held(&rig).unwrap().gateway,
            Some(GatewayKeys {
                key: true,
                management: true,
                url: GatewayUrlSource::None,
            })
        );
        let text = logged.text();
        for value in ["sk-mgmt-unique", "sk-key-unique"] {
            assert!(!text.contains(value), "{text}");
        }
    }

    fn rig_without_a_task() -> (tempfile::TempDir, Mutex<Store>, FileSecrets, MachineId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        let secrets = FileSecrets::new(dir.path().join("secrets.json"));
        (dir, store, secrets, MachineId::random())
    }

    fn version_of(store: &Mutex<Store>, me: MachineId) -> Option<u64> {
        store
            .lock()
            .unwrap()
            .factory_versions()
            .unwrap()
            .get(&me)
            .copied()
    }

    #[test]
    fn check_writes_nothing_when_what_is_held_is_what_was_written() {
        let (_dir, store, secrets, me) = rig_without_a_task();
        let first = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            None,
        )
        .unwrap();
        let version = version_of(&store, me);
        assert!(version.is_some());
        let again = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            Some(first.clone()),
        )
        .unwrap();
        assert_eq!(again, first);
        assert_eq!(version_of(&store, me), version);
    }

    /// Lists the names on every first call and fails on every second, as a store that fails
    /// between two reads does.
    struct EverySecondListFails {
        inner: FileSecrets,
        lists: AtomicUsize,
    }

    impl Secrets for EverySecondListFails {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            if self.lists.fetch_add(1, Ordering::SeqCst) % 2 == 1 {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("secrets.json"),
                });
            }
            self.inner.names()
        }
    }

    #[test]
    fn check_leaves_gateway_none_when_only_the_gateway_names_read_fails() {
        let (dir, store, _, me) = rig_without_a_task();
        let secrets = EverySecondListFails {
            inner: FileSecrets::new(dir.path().join("secrets.json")),
            lists: AtomicUsize::new(0),
        };
        secrets.set("github:octocat", "ghp_held_nine").unwrap();

        let held = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            None,
        )
        .unwrap();

        assert_eq!(held.logins, ["octocat"]);
        assert_eq!(held.gateway, None);
        assert_eq!(held.vims, None);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(held));
    }

    /// Reads every secret but the default login, which it cannot read.
    struct DefaultUnreadable {
        inner: FileSecrets,
    }

    impl Secrets for DefaultUnreadable {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == secrets::GITHUB_DEFAULT {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("secrets.json"),
                });
            }
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.inner.names()
        }
    }

    #[test]
    fn check_writes_no_default_when_github_default_holds_no_login() {
        let (_dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_ten").unwrap();
        secrets.set(secrets::GITHUB_DEFAULT, "not a/login").unwrap();

        let held = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            None,
        )
        .unwrap();

        assert_eq!(held.default, None);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(held));
    }

    #[test]
    fn check_with_a_default_login_it_cannot_read_writes_nothing_and_keeps_the_default() {
        let (dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_six").unwrap();
        secrets.set(secrets::GITHUB_DEFAULT, "octocat").unwrap();
        let first = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            None,
        )
        .unwrap();
        assert_eq!(first.default.as_deref(), Some("octocat"));
        let version = version_of(&store, me);

        let unreadable = DefaultUnreadable {
            inner: FileSecrets::new(dir.path().join("secrets.json")),
        };
        assert!(
            check(
                &store,
                me,
                &unreadable,
                &Mutex::default(),
                false,
                None,
                KeysMode::Static,
                Some(first.clone())
            )
            .is_err()
        );

        assert_eq!(version_of(&store, me), version);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(first));
    }

    #[test]
    fn check_with_a_failed_read_writes_nothing_and_errors() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_five").unwrap();
        let path = dir.path().join("secrets.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            check(
                &store,
                me,
                &secrets,
                &Mutex::default(),
                false,
                None,
                KeysMode::Static,
                None
            )
            .is_err()
        );
        assert_eq!(version_of(&store, me), None);
    }

    #[test]
    fn check_writes_a_new_version_with_no_logins_when_the_last_login_is_gone() {
        let (dir, store, secrets, me) = rig_without_a_task();
        secrets.set("github:octocat", "ghp_held_six").unwrap();
        let first = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            None,
        )
        .unwrap();
        assert_eq!(first.logins, ["octocat"]);
        let version = version_of(&store, me);

        let path = dir.path().join("secrets.json");
        std::fs::write(&path, "{}").unwrap();
        let second = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            Some(first),
        )
        .unwrap();
        assert!(second.logins.is_empty());
        assert!(version_of(&store, me) > version);
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(second));
    }

    #[tokio::test(start_paused = true)]
    async fn run_warns_once_while_the_store_stays_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let logged = crate::test_log::Logged::everywhere();
        let (rig, lists) = rig_counting();
        let first = version_after(&rig, None).await;
        rig.secrets.set("github:octocat", "ghp_held_seven").unwrap();
        let path = rig.dir.path().join("secrets.json");
        let mark = path.display().to_string();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let warnings = |logged: &crate::test_log::Logged| {
            logged
                .text()
                .lines()
                .filter(|line| line.contains(&mark) && line.contains("WARN"))
                .count()
        };
        let before = lists.load(Ordering::SeqCst);
        // Three checks fail; a fourth starting means the third has been handled. Each pass waits
        // for its check to start, so two passes never fold into one check.
        for checks in 1..=4 {
            pass(&rig, CHECK_EVERY).await;
            wait_for(|| lists.load(Ordering::SeqCst) >= before + checks).await;
        }
        assert!(lists.load(Ordering::SeqCst) >= before + 4, "checks ran");
        assert_eq!(warnings(&logged), 1, "{}", logged.text());

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        pass(&rig, CHECK_EVERY).await;
        assert!(version_after(&rig, first).await > first);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        pass(&rig, CHECK_EVERY).await;
        wait_for(|| warnings(&logged) >= 2).await;
        assert_eq!(warnings(&logged), 2, "a new failure warns again");
    }

    /// A store whose listing panics while `panicking` is set, and counts the listings.
    struct Panicking {
        panicking: Arc<std::sync::atomic::AtomicBool>,
        lists: Arc<AtomicUsize>,
    }

    const PANIC_MARK: &str = "held-test-unique-panic-mark";

    impl Secrets for Panicking {
        fn get(&self, _name: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }
        fn set(&self, _name: &str, _value: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _name: &str, _edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.lists.fetch_add(1, Ordering::SeqCst);
            if self.panicking.load(Ordering::SeqCst) {
                panic!("{PANIC_MARK}");
            }
            Ok(vec![])
        }
    }

    #[tokio::test(start_paused = true)]
    async fn run_warns_once_while_the_check_keeps_panicking() {
        let logged = crate::test_log::Logged::everywhere();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let panicking = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let lists = Arc::new(AtomicUsize::new(0));
        let clock = Arc::new(FakeClock::new());
        let me = MachineId::random();
        let task = tokio::spawn(run_with(
            store.clone(),
            me,
            Arc::new(Panicking {
                panicking: panicking.clone(),
                lists: lists.clone(),
            }),
            None,
            KeysMode::Static,
            None,
            None,
            clock.clone(),
        ));
        let rig = Rig {
            dir,
            store,
            secrets: Arc::new(FileSecrets::new(PathBuf::from("unused"))),
            clock,
            me,
            skill: PathBuf::from("unused"),
            task,
        };
        let warnings = || {
            logged
                .text()
                .lines()
                .filter(|line| {
                    line.contains(PANIC_MARK)
                        && line.contains("WARN")
                        && line.contains("not written")
                })
                .count()
        };
        // Three checks panic; each pass waits for its check to start.
        wait_for(|| lists.load(Ordering::SeqCst) >= 1).await;
        for checks in 2..=4 {
            pass(&rig, CHECK_EVERY).await;
            wait_for(|| lists.load(Ordering::SeqCst) >= checks).await;
        }
        assert!(lists.load(Ordering::SeqCst) >= 4, "checks ran");
        wait_for(|| warnings() >= 1).await;
        assert_eq!(warnings(), 1, "{}", logged.text());

        panicking.store(false, Ordering::SeqCst);
        pass(&rig, CHECK_EVERY).await;
        assert!(
            version_after(&rig, None).await.is_some(),
            "a later check writes"
        );
    }

    /// Waits in real time, up to 5 s, for `done`.
    async fn wait_for(done: impl Fn() -> bool) {
        for _ in 0..1_000 {
            if done() {
                return;
            }
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn check_gives_not_stored_for_a_record_that_is_not_stored_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        let secrets = FileSecrets::new(dir.path().join("secrets.json"));
        let me = MachineId::random();
        let stale = MachineHeld {
            logins: vec!["old".into()],
            skill: true,
            ..Default::default()
        };
        let applied = store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner: me,
                    version: 1_000,
                    body: FactoryBody::Held(stale.clone()),
                },
                me,
            )
            .unwrap();
        assert_eq!(applied, Applied::Stored);

        let result = check(
            &store,
            me,
            &secrets,
            &Mutex::default(),
            false,
            None,
            KeysMode::Static,
            None,
        );

        assert!(matches!(result, Err(HeldError::NotStored(_))), "{result:?}");
        assert_eq!(store.lock().unwrap().held(me).unwrap(), Some(stale));
    }

    mod gateway_url {
        use super::*;
        use crate::secrets::{GATEWAY_URL, MemorySecrets};

        const STORED: &str = "http://stored-unique.test/gateway";
        const INSTALL: &str = "http://install-unique.test/gateway";

        fn url_of(secrets: &MemorySecrets, install: Option<&str>) -> GatewayUrlSource {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            check(
                &store,
                MachineId::random(),
                secrets,
                &Mutex::default(),
                false,
                install,
                KeysMode::Static,
                None,
            )
            .unwrap()
            .gateway
            .unwrap()
            .url
        }

        #[test]
        fn no_url_in_either_place_is_none() {
            let secrets = MemorySecrets::default();
            assert_eq!(url_of(&secrets, None), GatewayUrlSource::None);
            assert_eq!(url_of(&secrets, Some("")), GatewayUrlSource::None);
            secrets.set(GATEWAY_URL, "").unwrap();
            assert_eq!(url_of(&secrets, None), GatewayUrlSource::None);
        }

        #[test]
        fn a_stored_url_with_no_install_url_is_stored() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            assert_eq!(url_of(&secrets, None), GatewayUrlSource::Stored);
        }

        #[test]
        fn the_install_url_is_install_and_wins_over_a_stored_one() {
            let secrets = MemorySecrets::default();
            assert_eq!(url_of(&secrets, Some(INSTALL)), GatewayUrlSource::Install);
            secrets.set(GATEWAY_URL, STORED).unwrap();
            assert_eq!(url_of(&secrets, Some(INSTALL)), GatewayUrlSource::Install);
        }

        #[test]
        fn the_record_holds_where_the_url_comes_from_and_never_the_url() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            for install in [None, Some(INSTALL)] {
                let held = check(
                    &store,
                    MachineId::random(),
                    &secrets,
                    &Mutex::default(),
                    false,
                    install,
                    KeysMode::Static,
                    None,
                )
                .unwrap();
                let json = serde_json::to_string(&held).unwrap();
                assert!(!json.contains("unique.test"), "{json}");
            }
        }
    }
    mod session_keys {
        use foundry_proto::factory::{KeysMode, SessionKeys};

        use super::*;
        use crate::secrets::{GATEWAY_URL, MemorySecrets};

        const STORED: &str = "http://stored-unique.test/gateway";
        const INSTALL: &str = "http://install-unique.test/gateway";
        const MODES: [KeysMode; 3] = [KeysMode::Issued, KeysMode::IssuedOrStatic, KeysMode::Static];

        fn keys_of(
            secrets: &MemorySecrets,
            install: Option<&str>,
            keys: KeysMode,
        ) -> Option<SessionKeys> {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            check(
                &store,
                MachineId::random(),
                secrets,
                &Mutex::default(),
                false,
                install,
                keys,
                None,
            )
            .unwrap()
            .session_keys
        }

        fn reported(mode: KeysMode) -> Option<SessionKeys> {
            Some(SessionKeys {
                mode,
                epoch: None,
                refused: None,
            })
        }

        #[test]
        fn a_machine_with_an_install_url_reports_its_mode_with_no_epoch_and_no_refusal() {
            let secrets = MemorySecrets::default();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, Some(INSTALL), mode), reported(mode));
            }
        }

        #[test]
        fn a_machine_with_a_stored_url_reports_its_mode() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY_URL, STORED).unwrap();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, None, mode), reported(mode));
            }
        }

        #[test]
        fn a_machine_with_no_gateway_url_reports_none_in_every_mode() {
            let secrets = MemorySecrets::default();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, None, mode), None);
                assert_eq!(keys_of(&secrets, Some(""), mode), None);
            }
            secrets.set(GATEWAY_URL, "").unwrap();
            for mode in MODES {
                assert_eq!(keys_of(&secrets, None, mode), None);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn the_loop_writes_the_mode_into_the_record() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Mutex::new(
                Store::open(dir.path().join("foundry.db")).unwrap(),
            ));
            let me = MachineId::random();
            let task = tokio::spawn(run_with(
                store.clone(),
                me,
                Arc::new(MemorySecrets::default()),
                Some(INSTALL.to_owned()),
                KeysMode::Issued,
                None,
                None,
                Arc::new(FakeClock::new()),
            ));
            let read = || {
                store
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .held(me)
                    .unwrap()
            };
            wait_for(|| read().is_some()).await;
            task.abort();
            assert_eq!(read().unwrap().session_keys, reported(KeysMode::Issued));
        }
    }
    mod clearing_gateway_keys {
        use super::*;
        use crate::secrets::{GATEWAY, GATEWAY_MANAGEMENT, MemorySecrets};

        fn keys_of(secrets: &MemorySecrets) -> (bool, bool) {
            let dir = tempfile::tempdir().unwrap();
            let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
            let keys = check(
                &store,
                MachineId::random(),
                secrets,
                &Mutex::default(),
                false,
                None,
                KeysMode::Static,
                None,
            )
            .unwrap()
            .gateway
            .unwrap();
            (keys.key, keys.management)
        }

        #[test]
        fn a_cleared_gateway_key_is_reported_not_set() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY, "sk-1").unwrap();
            secrets.set(GATEWAY_MANAGEMENT, "m-1").unwrap();
            assert_eq!(keys_of(&secrets), (true, true));
            secrets.set(GATEWAY, "").unwrap();
            assert_eq!(keys_of(&secrets), (false, true));
        }

        #[test]
        fn a_cleared_management_key_is_reported_not_set() {
            let secrets = MemorySecrets::default();
            secrets.set(GATEWAY, "sk-1").unwrap();
            secrets.set(GATEWAY_MANAGEMENT, "").unwrap();
            assert_eq!(keys_of(&secrets), (true, false));
        }

        struct KeyUnreadable {
            inner: MemorySecrets,
            key: &'static str,
        }

        impl Secrets for KeyUnreadable {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                if name == self.key {
                    return Err(SecretsError::Unreadable {
                        path: PathBuf::from("secrets.json"),
                    });
                }
                self.inner.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
                self.inner.set(name, value)
            }
            fn update(
                &self,
                name: &str,
                edit: crate::secrets::Edit<'_>,
            ) -> Result<(), SecretsError> {
                self.inner.update(name, edit)
            }
            fn names(&self) -> Result<Vec<String>, SecretsError> {
                self.inner.names()
            }
        }

        #[test]
        fn a_gateway_key_that_cannot_be_read_leaves_both_keys_unknown() {
            for key in [GATEWAY, GATEWAY_MANAGEMENT] {
                let inner = MemorySecrets::default();
                inner.set(GATEWAY, "sk-1").unwrap();
                inner.set(GATEWAY_MANAGEMENT, "m-1").unwrap();
                let secrets = KeyUnreadable { inner, key };
                let dir = tempfile::tempdir().unwrap();
                let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
                let held = check(
                    &store,
                    MachineId::random(),
                    &secrets,
                    &Mutex::default(),
                    false,
                    None,
                    KeysMode::Static,
                    None,
                )
                .unwrap();
                assert_eq!(held.gateway, None, "{key}");
            }
        }
    }
    mod review {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        struct Paths {
            checkout: PathBuf,
            link: PathBuf,
            version: PathBuf,
            help: PathBuf,
            log: PathBuf,
            python: PathBuf,
        }

        const HELP: &str =
            "usage: review_gate pr-state [-h] --repo REPO --pr PR [--poster LOGIN]\n";

        fn paths(dir: &Path) -> Paths {
            let checkout = dir.join("checkout");
            std::fs::create_dir_all(checkout.join("review_gate")).unwrap();
            std::fs::write(checkout.join("review_gate/__main__.py"), "").unwrap();
            let folder = checkout.join("skills/review-gate");
            std::fs::create_dir_all(&folder).unwrap();
            let link = dir.join("review-gate");
            std::os::unix::fs::symlink(&folder, &link).unwrap();
            let paths = Paths {
                checkout,
                link,
                version: dir.join("version"),
                help: dir.join("help"),
                log: dir.join("calls"),
                python: dir.join("python3"),
            };
            std::fs::write(&paths.version, "Python 3.11.4\n").unwrap();
            std::fs::write(&paths.help, HELP).unwrap();
            std::fs::write(
                &paths.python,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$PWD\" \"$PYTHONPATH\" \"$*\" >> '{}'\nif [ \"$1\" = --version ]; then cat '{}'; else cat '{}'; fi\n",
                    paths.log.display(),
                    paths.version.display(),
                    paths.help.display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&paths.python, std::fs::Permissions::from_mode(0o755))
                .unwrap();
            paths
        }

        fn review_rig(edit: impl FnOnce(&Paths)) -> (Rig, Paths, Arc<AtomicUsize>) {
            let dir = tempfile::tempdir().unwrap();
            let paths = paths(dir.path());
            edit(&paths);
            let review = ReviewCheck {
                link: paths.link.clone(),
                python: paths.python.clone(),
            };
            let (rig, lists) = rig_in(dir, Some(review));
            (rig, paths, lists)
        }

        fn calls(paths: &Paths) -> Vec<String> {
            std::fs::read_to_string(&paths.log)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        async fn first_review(edit: impl FnOnce(&Paths)) -> bool {
            let (rig, _paths, lists) = review_rig(edit);
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            held(&rig).unwrap().review
        }

        async fn after_the_probe(rig: &Rig, lists: &AtomicUsize, before: usize) {
            let woken = before + 4;
            for _ in 0..1_000 {
                if lists.load(Ordering::SeqCst) >= woken {
                    break;
                }
                pass(rig, Duration::ZERO).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                lists.load(Ordering::SeqCst) >= woken,
                "a check ran after the probe"
            );
            let_a_check_run();
        }

        async fn a_check_runs(rig: &Rig, lists: &AtomicUsize, by: Duration) {
            let before = lists.load(Ordering::SeqCst);
            pass(rig, by).await;
            wait_for(|| lists.load(Ordering::SeqCst) > before).await;
            assert!(lists.load(Ordering::SeqCst) > before, "a check ran");
            let_a_check_run();
        }

        fn hanging_python(paths: &Paths) {
            std::fs::write(
                &paths.python,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$PWD\" \"$PYTHONPATH\" \"$*\" >> '{}'\nif [ \"$1\" = --version ]; then echo 'Python 3.12.1'; exit 0; fi\necho $$ > '{}'\nsleep 37\necho '{}'\n",
                    paths.log.display(),
                    paths.log.with_extension("pid").display(),
                    HELP.trim(),
                ),
            )
            .unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_with_the_checkout_a_cli_naming_poster_and_python_3_11_can_review() {
            assert!(first_review(|_| {}).await);
        }

        #[tokio::test(start_paused = true)]
        async fn the_probe_runs_the_cli_from_the_checkout_with_it_on_pythonpath_and_minus_p() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            let checkout = paths.checkout.canonicalize().unwrap();
            let checkout = checkout.display();
            let calls = calls(&paths);
            assert_eq!(calls.len(), 2, "{calls:?}");
            assert!(calls[0].ends_with("|--version"), "{calls:?}");
            assert_eq!(
                calls[1],
                format!("{checkout}|{checkout}|-P -m review_gate pr-state --help")
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_whose_checkout_has_no_review_gate_main_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::remove_file(paths.checkout.join("review_gate/__main__.py")).unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_to_a_folder_one_level_below_the_checkout_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::remove_file(&paths.link).unwrap();
                    std::os::unix::fs::symlink(paths.checkout.join("skills"), &paths.link).unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_to_a_file_two_levels_below_the_checkout_cannot_review_and_runs_no_cli() {
            let (rig, paths, lists) = review_rig(|paths| {
                let folder = paths.checkout.join("skills/review-gate");
                std::fs::remove_dir(&folder).unwrap();
                std::fs::write(&folder, "").unwrap();
            });
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(!held(&rig).unwrap().review);
            assert!(calls(&paths).is_empty(), "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn no_link_cannot_review_and_runs_no_cli() {
            let (rig, paths, lists) =
                review_rig(|paths| std::fs::remove_file(&paths.link).unwrap());
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(!held(&rig).unwrap().review);
            assert!(calls(&paths).is_empty(), "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_whose_pr_state_help_does_not_name_poster_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::write(
                        &paths.help,
                        "usage: review_gate pr-state [-h] --repo REPO\n",
                    )
                    .unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_fails_cannot_review_even_when_it_names_poster() {
            assert!(
                !first_review(|paths| {
                    std::fs::write(
                        &paths.python,
                        format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'Python 3.12.1'; exit 0; fi\necho '{}'\nexit 2\n", HELP.trim()),
                    )
                    .unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn python_3_10_cannot_review() {
            assert!(
                !first_review(|paths| {
                    std::fs::write(&paths.version, "Python 3.10.14\n").unwrap();
                })
                .await
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_without_python3_cannot_review() {
            assert!(!first_review(|paths| std::fs::remove_file(&paths.python).unwrap()).await);
        }

        #[tokio::test(start_paused = true)]
        async fn the_python_and_cli_checks_run_at_start_and_not_again_on_a_tick_before_an_hour() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2);

            std::fs::write(&paths.help, "usage: review_gate pr-state [-h]\n").unwrap();
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, Duration::from_secs(3_589)).await;
            assert_eq!(rig.clock.now(), Duration::from_secs(3_599));
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
            assert!(held(&rig).unwrap().review, "the last probe still stands");
        }

        #[tokio::test(start_paused = true)]
        async fn the_python_and_cli_checks_run_again_on_the_tick_an_hour_after_the_last() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);

            std::fs::write(&paths.help, "usage: review_gate pr-state [-h]\n").unwrap();
            let before = lists.load(Ordering::SeqCst);
            pass(&rig, Duration::from_secs(3_600)).await;
            after_the_probe(&rig, &lists, before).await;
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 4, "{:?}", calls(&paths));

            std::fs::write(&paths.help, HELP).unwrap();
            a_check_runs(&rig, &lists, Duration::from_secs(3_599)).await;
            assert_eq!(calls(&paths).len(), 4, "{:?}", calls(&paths));
            assert!(
                !held(&rig).unwrap().review,
                "the failed probe stands for the hour"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn the_last_finished_probe_stands_while_the_hourly_probe_runs() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);

            hanging_python(&paths);
            let checks = lists.load(Ordering::SeqCst);
            pass(&rig, Duration::from_secs(3_600)).await;
            let pid = paths.log.with_extension("pid");
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            let pid: i32 = std::fs::read_to_string(&pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let alive = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            wait_for(|| lists.load(Ordering::SeqCst) >= checks + 2).await;
            let_a_check_run();
            assert!(alive(), "the hourly probe still runs");
            assert!(
                lists.load(Ordering::SeqCst) >= checks + 2,
                "the hour's check ran"
            );
            assert!(
                held(&rig).unwrap().review,
                "the last finished probe stands while the next runs"
            );

            rig.clock.advance(PROBE_LIMIT);
            wait_for(|| !alive()).await;
            assert!(!alive());
        }

        #[tokio::test(start_paused = true)]
        async fn a_second_probe_never_starts_while_one_still_runs() {
            let (rig, paths, lists) = review_rig(|paths| {
                std::fs::write(
                    &paths.python,
                    format!(
                        "#!/bin/sh\nP='{pid}'\nif [ \"$1\" = --version ]; then\n  if [ -s \"$P\" ] && kill -0 \"$(cat \"$P\")\" 2>/dev/null; then echo overlap >> '{overlap}'; fi\n  echo 'Python 3.12.1'; exit 0\nfi\necho $$ > \"$P\"\nsleep 37\n",
                        pid = paths.log.with_extension("pid").display(),
                        overlap = paths.log.with_extension("overlap").display(),
                    ),
                )
                .unwrap();
            });
            let pid_file = paths.log.with_extension("pid");
            let pid = || {
                std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|pid| pid.trim().parse::<i32>().ok())
            };
            let alive =
                |pid: i32| nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            wait_for(|| pid().is_some()).await;
            let first = pid().unwrap();
            version_after(&rig, None).await.expect("a record at once");
            assert!(alive(first));

            pass(&rig, Duration::from_secs(3_600)).await;
            wait_for(|| !alive(first)).await;
            for _ in 0..1_000 {
                if pid().is_some_and(|pid| pid != first) {
                    break;
                }
                pass(&rig, Duration::ZERO).await;
                std::thread::sleep(Duration::from_millis(5));
            }
            let second = pid().unwrap();
            assert_ne!(
                second, first,
                "the hour's probe started once the first ended"
            );
            assert!(
                !paths.log.with_extension("overlap").exists(),
                "a probe started while the last one still ran"
            );
            assert!(lists.load(Ordering::SeqCst) >= 4);

            rig.clock.advance(PROBE_LIMIT);
            wait_for(|| !alive(second)).await;
            assert!(!alive(second));
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_hangs_holds_back_no_record_and_is_stopped_after_30_seconds_on_the_clock()
         {
            let (rig, paths, lists) = review_rig(hanging_python);
            let pid = paths.log.with_extension("pid");
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            let pid: i32 = std::fs::read_to_string(&pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let alive = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
            assert!(
                version_after(&rig, None).await.is_some(),
                "the record is written while the probe hangs"
            );
            assert!(!held(&rig).unwrap().review);

            rig.clock.advance(Duration::from_millis(29_900));
            let_a_check_run();
            assert!(alive(), "the probe still runs at 29.9 s");

            rig.clock.advance(Duration::from_millis(100));
            wait_for(|| !alive()).await;
            assert!(!alive(), "the probe is stopped at 30 s");
            after_the_probe(&rig, &lists, 0).await;
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn a_link_pointed_at_another_checkout_stops_review_at_the_next_tick_without_a_probe()
        {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            let other = rig.dir.path().join("other");
            std::fs::create_dir_all(other.join("review_gate")).unwrap();
            std::fs::write(other.join("review_gate/__main__.py"), "").unwrap();
            std::fs::create_dir_all(other.join("skills/review-gate")).unwrap();
            std::fs::remove_file(&paths.link).unwrap();
            std::os::unix::fs::symlink(other.join("skills/review-gate"), &paths.link).unwrap();

            let before = version(&rig);
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, before).await > before);
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
        }

        #[tokio::test(start_paused = true)]
        async fn a_removed_link_stops_review_at_the_next_tick_without_a_probe() {
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            assert!(held(&rig).unwrap().review);
            std::fs::remove_file(&paths.link).unwrap();

            let before = version(&rig);
            pass(&rig, CHECK_EVERY).await;
            assert!(version_after(&rig, before).await > before);
            assert!(!held(&rig).unwrap().review);
            assert_eq!(calls(&paths).len(), 2, "{:?}", calls(&paths));
        }

        async fn warned(edit: impl FnOnce(&Paths)) -> String {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let (rig, _paths, lists) = review_rig(edit);
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            assert!(!held(&rig).unwrap().review);
            logged.text()
        }

        fn warned_once(text: &str, why: &str) {
            assert_eq!(
                text.matches("this machine cannot run review rounds")
                    .count(),
                1,
                "{text}"
            );
            assert!(text.contains("WARN"), "{text}");
            assert!(text.contains(why), "{text}");
        }

        #[tokio::test(start_paused = true)]
        async fn python_3_10_warns_once_naming_the_version_it_found() {
            let text = warned(|paths| {
                std::fs::write(&paths.version, "Python 3.10.14\n").unwrap();
            })
            .await;
            warned_once(&text, "Python 3.10.14");
        }

        #[tokio::test(start_paused = true)]
        async fn a_missing_python_warns_that_it_did_not_start() {
            let text = warned(|paths| std::fs::remove_file(&paths.python).unwrap()).await;
            warned_once(&text, "did not start");
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_fails_warns_with_its_exit_code_and_last_error_line() {
            let text = warned(|paths| {
                std::fs::write(
                    &paths.python,
                    "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'Python 3.12.1'; exit 0; fi\necho 'Traceback' >&2\necho \"ModuleNotFoundError: No module named 'review_gate'\" >&2\nexit 1\n",
                )
                .unwrap();
            })
            .await;
            warned_once(&text, "exited with code 1");
            assert!(
                text.contains("ModuleNotFoundError: No module named 'review_gate'"),
                "{text}"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn help_without_poster_warns_that_it_names_no_poster() {
            let text = warned(|paths| {
                std::fs::write(&paths.help, "usage: review_gate pr-state [-h]\n").unwrap();
            })
            .await;
            warned_once(&text, "does not name --poster");
        }

        #[tokio::test(start_paused = true)]
        async fn a_missing_link_warns_naming_the_link() {
            let mut link = PathBuf::new();
            let text = warned(|paths| {
                link.clone_from(&paths.link);
                std::fs::remove_file(&paths.link).unwrap();
            })
            .await;
            warned_once(&text, &link.display().to_string());
        }

        #[tokio::test(start_paused = true)]
        async fn a_cli_that_hangs_warns_that_it_did_not_finish_in_30_seconds() {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let (rig, paths, lists) = review_rig(hanging_python);
            let pid = paths.log.with_extension("pid");
            wait_for(|| pid.exists() && !std::fs::read_to_string(&pid).unwrap().is_empty()).await;
            version_after(&rig, None).await.expect("a record at once");
            settle().await;
            assert!(
                !logged.text().contains("review rounds"),
                "{}",
                logged.text()
            );

            rig.clock.advance(PROBE_LIMIT);
            after_the_probe(&rig, &lists, 0).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            warned_once(&logged.text(), "did not finish in 30 s");
        }

        #[tokio::test(start_paused = true)]
        async fn a_removed_link_warns_and_its_return_is_logged() {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let (rig, paths, lists) = review_rig(|_| {});
            version_after(&rig, None).await.expect("a record at once");
            after_the_probe(&rig, &lists, 0).await;
            settle().await;
            assert!(held(&rig).unwrap().review);
            assert!(
                !logged.text().contains("review rounds"),
                "{}",
                logged.text()
            );

            let folder = std::fs::read_link(&paths.link).unwrap();
            std::fs::remove_file(&paths.link).unwrap();
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            assert!(!held(&rig).unwrap().review);
            warned_once(&logged.text(), &paths.link.display().to_string());

            std::os::unix::fs::symlink(folder, &paths.link).unwrap();
            a_check_runs(&rig, &lists, CHECK_EVERY).await;
            settle().await;
            assert!(held(&rig).unwrap().review);
            assert!(
                logged
                    .text()
                    .contains("this machine can run review rounds again"),
                "{}",
                logged.text()
            );
        }

        #[test]
        fn python_3_11_and_later_is_new_enough() {
            for (text, new_enough) in [
                ("Python 3.11.0\n", true),
                ("Python 3.11.4", true),
                ("Python 3.12.1\n", true),
                ("Python 3.13.0a1\n", true),
                ("Python 4.0.0\n", true),
                ("Python 3.10.14\n", false),
                ("Python 3.9.18\n", false),
                ("Python 2.7.18\n", false),
                ("Python\n", false),
                ("", false),
                ("3.12.1\n", false),
            ] {
                assert_eq!(python_can_review(text), new_enough, "{text:?}");
            }
        }

        #[test]
        fn review_link_is_under_the_given_home() {
            assert_eq!(
                review_link(Some("/home/svc".into())),
                Some(Path::new("/home/svc/.claude/skills/review-gate").to_path_buf())
            );
        }
    }
}
