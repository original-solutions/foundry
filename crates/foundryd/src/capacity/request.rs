use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use super::rules::Place;

pub(super) const PLACE: &str = "FOUNDRY_PLACE";
pub(super) const PLACE_SINCE: &str = "FOUNDRY_PLACE_SINCE";
pub(super) const PROJECT: &str = "FOUNDRY_PROJECT";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Kind {
    pub(crate) project: String,
    #[serde(rename = "crate")]
    pub(crate) name: String,
    pub(crate) source: String,
    pub(crate) test: bool,
    pub(crate) code: bool,
    pub(crate) level: String,
    pub(crate) compiler: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) place: Place,
    pub(crate) since: u64,
    pub(crate) kind: Kind,
}

impl Request {
    pub(crate) fn read(
        command: &[OsString],
        folder: &Path,
        variable: impl Fn(&str) -> Option<OsString>,
    ) -> Option<Self> {
        let (compiler, arguments) = command.split_first()?;
        let manifest = PathBuf::from(variable("CARGO_MANIFEST_DIR").filter(|it| !it.is_empty())?);
        if is_downloaded(&manifest, &variable) {
            return None;
        }
        let source = arguments.iter().find(|argument| is_source(argument))?;
        let name = values(arguments, "--crate-name").pop().unwrap_or_default();
        let bin = values(arguments, "--crate-type")
            .iter()
            .any(|kind| kind == "bin");
        if bin && name.starts_with("build_script_") {
            return None;
        }
        let text = |name: &str| {
            variable(name)
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Some(Self {
            place: Place::named(&text(PLACE)),
            since: text(PLACE_SINCE).parse().unwrap_or(u64::MAX),
            kind: Kind {
                project: text(PROJECT),
                name,
                source: from_manifest(&folder.join(source), &folder.join(&manifest)),
                test: arguments.iter().any(|argument| argument == "--test"),
                code: makes_code(arguments),
                level: level(arguments),
                compiler: Path::new(compiler)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            },
        })
    }
}

fn is_source(argument: &OsStr) -> bool {
    let bytes = argument.as_bytes();
    !bytes.starts_with(b"-") && bytes.ends_with(b".rs")
}

fn is_downloaded(manifest: &Path, variable: &impl Fn(&str) -> Option<OsString>) -> bool {
    let set = |name: &str| variable(name).filter(|value| !value.is_empty());
    let Some(home) = set("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|home| Path::new(&home).join(".cargo")))
    else {
        return false;
    };
    ["registry", "git"].iter().any(|held| {
        let held = home.join(held);
        manifest.starts_with(&held) || real(manifest).starts_with(real(&held))
    })
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn from_manifest(source: &Path, manifest: &Path) -> String {
    let (source, manifest) = (real(source), real(manifest));
    let source: Vec<Component<'_>> = source.components().collect();
    let manifest: Vec<Component<'_>> = manifest.components().collect();
    let shared = source
        .iter()
        .zip(&manifest)
        .take_while(|(one, other)| one == other)
        .count();
    let mut path = PathBuf::new();
    path.extend(manifest[shared..].iter().map(|_| Component::ParentDir));
    path.extend(&source[shared..]);
    path.to_string_lossy().into_owned()
}

fn values(arguments: &[OsString], flag: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut arguments = arguments.iter().map(|argument| argument.to_string_lossy());
    while let Some(argument) = arguments.next() {
        if argument == flag {
            found.extend(arguments.next().map(String::from));
        } else if let Some(value) = argument
            .strip_prefix(flag)
            .and_then(|rest| rest.strip_prefix('='))
        {
            found.push(value.to_owned());
        }
    }
    found
}

fn makes_code(arguments: &[OsString]) -> bool {
    let emits = values(arguments, "--emit");
    emits.is_empty()
        || emits
            .iter()
            .flat_map(|emit| emit.split(','))
            .any(|emit| !matches!(emit.split('=').next(), Some("dep-info" | "metadata")))
}

fn level(arguments: &[OsString]) -> String {
    let mut level = "0".to_owned();
    let mut arguments = arguments.iter().map(|argument| argument.to_string_lossy());
    while let Some(argument) = arguments.next() {
        let option = match &*argument {
            "-O" => "opt-level=3".to_owned(),
            "-C" | "--codegen" => arguments.next().map(String::from).unwrap_or_default(),
            other => other
                .strip_prefix("--codegen=")
                .or_else(|| other.strip_prefix("-C"))
                .unwrap_or_default()
                .to_owned(),
        };
        if let Some(value) = option.strip_prefix("opt-level=") {
            value.clone_into(&mut level);
        }
    }
    level
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    fn read(line: &str, set: &[(&str, &str)]) -> Option<Request> {
        Request::read(&words(line), Path::new("/work/tree"), |name| {
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    const MEMBER: (&str, &str) = ("CARGO_MANIFEST_DIR", "/work/tree/crates/acme");
    const BUILD: &str = "/bin/rustc --crate-name acme --edition=2024 crates/acme/src/lib.rs --crate-type lib --emit=dep-info,metadata,link";

    #[test]
    fn a_compile_of_the_work_waits_and_a_question_or_a_download_does_not() {
        let cargo = ("CARGO_HOME", "/caches/cargo");
        let home = ("HOME", "/home/acme");
        for (waits, line, set) in [
            (true, BUILD, vec![MEMBER]),
            (
                true,
                &BUILD.replace("/bin/rustc", "clippy-driver rustc"),
                vec![MEMBER],
            ),
            (
                true,
                &BUILD.replace("--crate-type lib", "--test"),
                vec![MEMBER],
            ),
            (false, BUILD, vec![]),
            (false, BUILD, vec![("CARGO_MANIFEST_DIR", "")]),
            (false, "rustc -vV", vec![MEMBER]),
            (
                false,
                "rustc - --crate-name ___ --print=file-names --crate-type bin --print=cfg",
                vec![MEMBER],
            ),
            (false, "rustc --emit=link --out=a.rs", vec![MEMBER]),
            (false, "", vec![MEMBER]),
            (
                false,
                "rustc --crate-name build_script_build crates/acme/build.rs --crate-type bin",
                vec![MEMBER],
            ),
            (
                false,
                "rustc --crate-name build_script_main crates/acme/main.rs --crate-type=bin",
                vec![MEMBER],
            ),
            (
                true,
                "rustc --crate-name build_script_tools src/lib.rs --crate-type lib",
                vec![MEMBER],
            ),
            (
                false,
                BUILD,
                vec![
                    ("CARGO_MANIFEST_DIR", "/caches/cargo/registry/src/a/serde"),
                    cargo,
                ],
            ),
            (
                false,
                BUILD,
                vec![
                    ("CARGO_MANIFEST_DIR", "/caches/cargo/git/checkouts/a/b"),
                    cargo,
                ],
            ),
            (
                true,
                BUILD,
                vec![
                    ("CARGO_MANIFEST_DIR", "/caches/cargo/registry-of-mine/a"),
                    cargo,
                ],
            ),
            (
                false,
                BUILD,
                vec![
                    (
                        "CARGO_MANIFEST_DIR",
                        "/home/acme/.cargo/registry/src/a/serde",
                    ),
                    home,
                ],
            ),
            (
                false,
                BUILD,
                vec![
                    (
                        "CARGO_MANIFEST_DIR",
                        "/home/acme/.cargo/registry/src/a/serde",
                    ),
                    home,
                    ("CARGO_HOME", ""),
                ],
            ),
            (
                true,
                BUILD,
                vec![
                    ("CARGO_MANIFEST_DIR", "/home/acme/.cargo/registry/src/a/b"),
                    home,
                    cargo,
                ],
            ),
        ] {
            assert_eq!(read(line, &set).is_some(), waits, "{line} {set:?}");
        }
    }

    #[test]
    fn a_manifest_reached_through_a_link_into_the_registry_does_not_wait() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().join("cargo/registry/src/a/serde");
        std::fs::create_dir_all(&held).unwrap();
        std::os::unix::fs::symlink(dir.path().join("cargo"), dir.path().join("link")).unwrap();
        let manifest = dir.path().join("link/registry/src/a/serde");
        let cargo = dir.path().join("cargo");
        assert_eq!(
            read(
                BUILD,
                &[
                    ("CARGO_MANIFEST_DIR", manifest.to_str().unwrap()),
                    ("CARGO_HOME", cargo.to_str().unwrap()),
                ]
            ),
            None
        );
    }

    #[test]
    fn the_place_and_the_project_come_from_the_environment() {
        let set = [
            MEMBER,
            ("FOUNDRY_PLACE", "gate"),
            ("FOUNDRY_PLACE_SINCE", "1700000000123"),
            ("FOUNDRY_PROJECT", "project-1"),
        ];
        let request = read(BUILD, &set).unwrap();
        assert_eq!(
            (request.place, request.since),
            (Place::Gate, 1_700_000_000_123)
        );
        assert_eq!(request.kind.project, "project-1");

        let bare = read(BUILD, &[MEMBER]).unwrap();
        assert_eq!((bare.place, bare.since), (Place::Other, u64::MAX));

        let odd = [
            MEMBER,
            ("FOUNDRY_PLACE", "king"),
            ("FOUNDRY_PLACE_SINCE", "-4"),
        ];
        let odd = read(BUILD, &odd).unwrap();
        assert_eq!((odd.place, odd.since), (Place::Other, u64::MAX));
    }

    #[test]
    fn a_kind_is_told_by_each_thing_that_changes_what_a_compile_needs() {
        let kind = |line: &str| read(line, &[MEMBER]).unwrap().kind;
        let build = kind(BUILD);
        assert_eq!(
            build,
            Kind {
                project: String::new(),
                name: "acme".to_owned(),
                source: "src/lib.rs".to_owned(),
                test: false,
                code: true,
                level: "0".to_owned(),
                compiler: "rustc".to_owned(),
            }
        );
        let test = kind(&BUILD.replace("--crate-type lib", "--test"));
        assert_eq!(
            test,
            Kind {
                test: true,
                ..build.clone()
            }
        );
        let check = kind(&BUILD.replace("metadata,link", "metadata"));
        assert_eq!(
            check,
            Kind {
                code: false,
                ..build.clone()
            }
        );
        let clippy = kind(&BUILD.replace("/bin/rustc", "/x/clippy-driver rustc"));
        assert_eq!(
            clippy,
            Kind {
                compiler: "clippy-driver".to_owned(),
                ..build.clone()
            }
        );
        let other = kind(&BUILD.replace("src/lib.rs", "tests/cli.rs"));
        assert_eq!(
            other,
            Kind {
                source: "tests/cli.rs".to_owned(),
                ..build
            }
        );
    }

    #[test]
    fn the_optimisation_level_is_the_last_one_named() {
        for (flags, level) in [
            ("", "0"),
            ("-C opt-level=2", "2"),
            ("-Copt-level=s", "s"),
            ("--codegen opt-level=1", "1"),
            ("--codegen=opt-level=1", "1"),
            ("-O", "3"),
            ("-O -C opt-level=1 -C debuginfo=2", "1"),
        ] {
            let kind = read(&format!("{BUILD} {flags}"), &[MEMBER]).unwrap().kind;
            assert_eq!(kind.level, level, "{flags}");
        }
    }

    #[test]
    fn code_is_made_when_more_than_metadata_is_emitted() {
        for (emit, code) in [
            ("", true),
            ("--emit=dep-info,metadata", false),
            ("--emit dep-info=/a/b.d,metadata=/a/link", false),
            ("--emit=metadata --emit=link", true),
            ("--emit=obj", true),
        ] {
            let line = format!("rustc --crate-name a src/lib.rs {emit}");
            assert_eq!(read(&line, &[MEMBER]).unwrap().kind.code, code, "{emit}");
        }
    }

    #[test]
    fn the_source_is_named_from_the_manifest_and_never_by_the_worktree() {
        let source = |tree: &Path, file: &str| {
            let manifest = tree.join("crates/acme");
            std::fs::create_dir_all(manifest.join("src")).unwrap();
            std::fs::create_dir_all(tree.join("shared")).unwrap();
            std::fs::write(manifest.join("src/lib.rs"), "").unwrap();
            std::fs::write(tree.join("shared/main.rs"), "").unwrap();
            Request::read(&words(&format!("rustc {file}")), tree, |name| {
                (name == "CARGO_MANIFEST_DIR").then(|| manifest.clone().into_os_string())
            })
            .unwrap()
            .kind
            .source
        };
        for (file, named) in [
            ("crates/acme/src/lib.rs", "src/lib.rs"),
            ("shared/main.rs", "../../shared/main.rs"),
        ] {
            let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            assert_eq!(source(one.path(), file), named);
            assert_eq!(source(other.path(), file), named);
        }
    }
}
