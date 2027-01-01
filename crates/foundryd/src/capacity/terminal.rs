use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};

use foundry_proto::factory::RunId;
use foundry_proto::ids::{ProjectId, WorkspaceId};

use super::request::{PLACE, PLACE_SINCE, PROJECT};
use super::rules::Place;
use crate::plain_file::read_through_links;
use crate::store::Store;

const WRAPPER: &str = "RUSTC_WRAPPER";
const WRAPPERS: [&str; 2] = [WRAPPER, "CARGO_BUILD_RUSTC_WRAPPER"];
const CARGO_HOME: &str = "CARGO_HOME";
const HOME: &str = "HOME";
const CONFIGS: [&str; 2] = ["config", "config.toml"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Turn {
    place: Place,
    since: u64,
    project: Option<ProjectId>,
}

impl Turn {
    pub(crate) fn read(
        store: &Store,
        place: Place,
        workspace: WorkspaceId,
        run: Option<&RunId>,
    ) -> Self {
        let now = Self::now(place);
        let began = run.and_then(|run| found("its run's start", store.first_run_event(run)));
        let held = found("its workspace", store.workspace(workspace));
        Self {
            since: began.map_or(now.since, |event| event.ms),
            project: held.map(|held| held.body.project),
            ..now
        }
    }

    fn now(place: Place) -> Self {
        Self {
            place,
            since: crate::wall::system_ms(),
            project: None,
        }
    }

    pub(crate) fn or_now(place: Place, read: Result<Self, impl Display>) -> Self {
        found("the store", read.map(Some)).unwrap_or_else(|| Self::now(place))
    }

    pub(crate) fn of_project(mut self, project: Option<ProjectId>) -> Self {
        self.project = self.project.or(project);
        self
    }

    fn named(&self) -> Vec<(String, String)> {
        let mut named = vec![
            (PLACE.to_owned(), self.place.name().to_owned()),
            (PLACE_SINCE.to_owned(), self.since.to_string()),
        ];
        named.extend(
            self.project
                .map(|project| (PROJECT.to_owned(), project.to_string())),
        );
        named
    }
}

fn found<T>(what: &str, read: Result<Option<T>, impl Display>) -> Option<T> {
    read.unwrap_or_else(|error| {
        tracing::warn!("cannot read {what} for a terminal's place in the compile queue: {error}");
        None
    })
}

pub(crate) struct Terminal {
    pub(crate) home: PathBuf,
    pub(crate) folder: PathBuf,
    pub(crate) turn: Turn,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) may_wrap: bool,
    pub(crate) inherited: Vec<(String, String)>,
}

pub(crate) fn inherited(read: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    WRAPPERS
        .into_iter()
        .chain([CARGO_HOME, HOME])
        .filter_map(|name| Some((name.to_owned(), read(name)?)))
        .collect()
}

impl Terminal {
    pub(crate) async fn environment(mut self) -> Vec<(String, String)> {
        let mut env = std::mem::take(&mut self.env);
        let given = env.clone();
        env.extend(self.turn.named());
        if cfg!(target_os = "linux") && self.may_wrap {
            let wrapper = tokio::task::spawn_blocking(move || {
                wrapper(&self.home, &self.folder, |name| {
                    given
                        .iter()
                        .rev()
                        .chain(&self.inherited)
                        .find(|(held, _)| held == name)
                        .map(|(_, value)| value.clone())
                })
            })
            .await;
            env.extend(
                wrapper
                    .ok()
                    .flatten()
                    .map(|wrapper| (WRAPPER.to_owned(), wrapper)),
            );
        }
        env
    }
}

fn wrapper(
    home: &Path,
    folder: &Path,
    variable: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let copy = crate::home::hold_copy(home);
    if !copy.is_file() || WRAPPERS.iter().any(|name| variable(name).is_some()) {
        return None;
    }
    let held = |name| variable(name).filter(|value| !value.is_empty());
    let cargo = held(CARGO_HOME)
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(held(HOME)?).join(".cargo")));
    let real = folder.canonicalize().ok()?;
    let above = folder
        .ancestors()
        .chain(real.ancestors())
        .map(|folder| folder.join(".cargo"));
    let named = cargo
        .into_iter()
        .chain(above)
        .flat_map(|folder| CONFIGS.map(|name| folder.join(name)))
        .any(|config| names_a_wrapper(&config));
    if named {
        return None;
    }
    copy.to_str().map(str::to_owned)
}

fn names_a_wrapper(config: &Path) -> bool {
    let text = match read_through_links(config) {
        Ok(text) => text,
        Err(error) => {
            return !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            );
        }
    };
    text.parse::<toml::Table>().map_or(true, |table| {
        table
            .get("build")
            .and_then(|build| build.get("rustc-wrapper"))
            .is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMED: &str = "[build]\nrustc-wrapper = \"sccache\"\n";

    struct Held {
        root: tempfile::TempDir,
        env: Vec<(String, String)>,
        inherited: Vec<(String, String)>,
        may_wrap: bool,
    }

    impl Held {
        fn new() -> Self {
            let held = Self {
                root: tempfile::tempdir().unwrap(),
                env: Vec::new(),
                inherited: Vec::new(),
                may_wrap: true,
            };
            held.put("home/bin/foundry-hold", "");
            std::fs::create_dir_all(held.at("work/project/crate")).unwrap();
            let user = held.text("user");
            held.inherited("HOME", &user)
        }

        fn at(&self, path: &str) -> PathBuf {
            self.root.path().join(path)
        }

        fn text(&self, path: &str) -> String {
            self.at(path).to_str().unwrap().to_owned()
        }

        fn put(&self, path: &str, text: &str) {
            let path = self.at(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn inherited(mut self, name: &str, value: &str) -> Self {
            self.inherited.push((name.into(), value.into()));
            self
        }

        fn env(mut self, name: &str, value: &str) -> Self {
            self.env.push((name.into(), value.into()));
            self
        }

        async fn environment(&self) -> Vec<(String, String)> {
            Terminal {
                home: self.at("home"),
                folder: self.at("work/project/crate"),
                turn: Turn {
                    place: Place::Gate,
                    since: 17,
                    project: None,
                },
                env: self.env.clone(),
                may_wrap: self.may_wrap,
                inherited: self.inherited.clone(),
            }
            .environment()
            .await
        }

        async fn ours(&self) -> bool {
            let ours = (WRAPPER.to_owned(), self.text("home/bin/foundry-hold"));
            self.environment().await.contains(&ours)
        }
    }

    #[tokio::test]
    async fn on_linux_alone_a_terminal_where_nothing_else_is_named_has_the_wrapper() {
        assert_eq!(Held::new().ours().await, cfg!(target_os = "linux"));
    }

    #[tokio::test]
    async fn with_no_copy_there_is_no_wrapper() {
        let held = Held::new();
        std::fs::remove_file(held.at("home/bin/foundry-hold")).unwrap();
        assert!(!held.ours().await);
        std::fs::create_dir(held.at("home/bin/foundry-hold")).unwrap();
        assert!(!held.ours().await);
    }

    #[tokio::test]
    async fn a_sandbox_that_may_not_read_the_copy_gets_no_wrapper() {
        let mut held = Held::new();
        held.may_wrap = false;
        assert!(!held.ours().await);
    }

    #[tokio::test]
    async fn a_wrapper_already_in_the_environment_keeps_ours_out() {
        for name in ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"] {
            for value in ["sccache", ""] {
                let inherited = Held::new().inherited(name, value);
                assert!(!inherited.ours().await, "inherited {name}={value}");
                let given = Held::new().env(name, value);
                assert!(!given.ours().await, "given {name}={value}");
            }
        }
    }

    #[tokio::test]
    async fn a_wrapper_in_cargos_own_configuration_keeps_ours_out() {
        for name in ["config", "config.toml"] {
            let held = Held::new();
            held.put(&format!("user/.cargo/{name}"), NAMED);
            assert!(!held.ours().await, "the home's {name}");

            let held = Held::new();
            held.put(&format!("cargo/{name}"), NAMED);
            let cargo = held.text("cargo");
            assert!(!held.inherited(CARGO_HOME, &cargo).ours().await, "{name}");
        }
    }

    #[tokio::test]
    async fn an_empty_cargo_home_is_the_one_in_the_home() {
        let held = Held::new();
        held.put("user/.cargo/config.toml", NAMED);
        assert!(!held.inherited(CARGO_HOME, "").ours().await);
    }

    #[tokio::test]
    async fn a_wrapper_in_the_folder_or_one_above_keeps_ours_out() {
        for name in ["config", "config.toml"] {
            for folder in ["work/project/crate", "work/project", "work", "."] {
                let held = Held::new();
                held.put(&format!("{folder}/.cargo/{name}"), NAMED);
                assert!(!held.ours().await, "{folder}/.cargo/{name}");
            }
        }
    }

    #[tokio::test]
    async fn a_wrapper_above_the_folder_a_link_leads_to_keeps_ours_out() {
        let held = Held::new();
        std::fs::create_dir_all(held.at("other/real")).unwrap();
        std::fs::remove_dir(held.at("work/project/crate")).unwrap();
        std::os::unix::fs::symlink(held.at("other/real"), held.at("work/project/crate")).unwrap();
        held.put("other/.cargo/config.toml", NAMED);
        assert!(!held.ours().await);
    }

    #[tokio::test]
    async fn a_configuration_that_cannot_be_read_keeps_ours_out() {
        let held = Held::new();
        held.put("user/.cargo/config.toml", "[build\n");
        assert!(!held.ours().await, "not toml");

        let held = Held::new();
        std::fs::create_dir_all(held.at("user/.cargo/config.toml")).unwrap();
        assert!(!held.ours().await, "not a file");
    }

    #[tokio::test]
    async fn a_configuration_that_is_no_file_to_read_through_neither_blocks_nor_fills_memory() {
        let held = Held::new();
        std::fs::create_dir_all(held.at("work/.cargo")).unwrap();
        nix::unistd::mkfifo(
            &held.at("work/.cargo/config.toml"),
            nix::sys::stat::Mode::S_IRWXU,
        )
        .unwrap();
        assert!(!held.ours().await, "a pipe");

        let held = Held::new();
        std::fs::create_dir_all(held.at("work/.cargo")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", held.at("work/.cargo/config.toml")).unwrap();
        assert!(!held.ours().await, "a device");
    }

    #[tokio::test]
    async fn a_configuration_too_large_to_be_one_keeps_ours_out() {
        let held = Held::new();
        let most = usize::try_from(crate::plain_file::MOST_READ).unwrap();
        held.put("work/.cargo/config.toml", &"#".repeat(most + 1));
        assert!(!held.ours().await);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_configuration_behind_a_link_is_read_as_cargo_reads_it() {
        for (text, ours) in [("[build]\njobs = 4\n", true), (NAMED, false)] {
            let held = Held::new();
            held.put("dotfiles/cargo.toml", text);
            std::fs::create_dir_all(held.at("user/.cargo")).unwrap();
            std::os::unix::fs::symlink(
                held.at("dotfiles/cargo.toml"),
                held.at("user/.cargo/config.toml"),
            )
            .unwrap();
            assert_eq!(held.ours().await, ours, "{text}");
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_cargo_home_the_terminal_is_given_is_the_one_that_counts() {
        let held = Held::new();
        held.put("user/.cargo/config.toml", NAMED);
        let own = held.text("own");
        assert!(held.env(CARGO_HOME, &own).ours().await);

        let held = Held::new();
        held.put("own/config.toml", NAMED);
        let own = held.text("own");
        assert!(!held.env(CARGO_HOME, &own).ours().await);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_configuration_that_names_no_wrapper_leaves_ours() {
        let held = Held::new();
        held.put("user/.cargo/config.toml", "[build]\njobs = 4\n");
        held.put("work/.cargo/config", "[net]\noffline = true\n");
        assert!(held.ours().await);
    }

    #[tokio::test]
    async fn the_place_is_told_with_or_without_the_wrapper_and_what_was_given_stays() {
        for may_wrap in [true, false] {
            let mut held = Held::new().env("GIVEN", "kept");
            held.may_wrap = may_wrap;
            let env = held.environment().await;
            for (name, value) in [
                ("GIVEN", "kept"),
                ("FOUNDRY_PLACE", "gate"),
                ("FOUNDRY_PLACE_SINCE", "17"),
            ] {
                assert!(env.contains(&(name.into(), value.into())), "{name}");
            }
            assert!(env.iter().all(|(name, _)| name != "FOUNDRY_PROJECT"));
        }
    }

    mod the_place_read_from_the_store {
        use foundry_proto::factory::RunEvent;
        use foundry_proto::ids::MachineId;
        use foundry_proto::record::{AnyRecord, Record, Workspace};

        use super::*;

        fn store(dir: &tempfile::TempDir) -> Store {
            Store::open(dir.path().join("foundry.db")).unwrap()
        }

        fn run() -> RunId {
            "owner__repo__7__1".parse().unwrap()
        }

        #[test]
        fn a_run_gives_the_time_it_started_and_the_workspace_gives_the_project() {
            let dir = tempfile::tempdir().unwrap();
            let mut store = store(&dir);
            let me = MachineId::random();
            let run = run();
            let body = Workspace {
                id: WorkspaceId::random(),
                project: ProjectId::random(),
                name: "w".into(),
                branch: String::new(),
                base: "main".into(),
                setup: None,
            };
            store
                .write_own(|version| {
                    AnyRecord::Workspace(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body: body.clone(),
                    })
                })
                .unwrap();
            let events = [(1, 900), (2, 400)].map(|(generation, ms)| RunEvent {
                run: run.clone(),
                generation,
                ts: String::new(),
                ms,
                event: "claimed".into(),
                data: serde_json::json!({}),
                cause: None,
            });
            store.write_own_run_events(me, events.into()).unwrap();

            let turn = Turn::read(&store, Place::Other, body.id, Some(&run));
            assert_eq!(
                turn,
                Turn {
                    place: Place::Other,
                    since: 900,
                    project: Some(body.project),
                }
            );
            assert!(
                turn.named()
                    .contains(&("FOUNDRY_PROJECT".into(), body.project.to_string()))
            );
        }

        #[test]
        fn with_no_run_or_a_run_not_known_here_it_is_the_time_now() {
            let dir = tempfile::tempdir().unwrap();
            let store = store(&dir);
            let run = run();
            let before = crate::wall::system_ms();
            for run in [None, Some(&run)] {
                let turn = Turn::read(&store, Place::Person, WorkspaceId::random(), run);
                assert!(turn.since >= before && turn.since <= crate::wall::system_ms());
                assert_eq!(turn.project, None);
            }
        }
    }
}
