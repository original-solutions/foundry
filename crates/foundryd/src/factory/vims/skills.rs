use super::{Exec, LIMIT};

pub const SCRIPT: &str = concat!(
    "# foundry:skills\n",
    crate::factory::vims::stdin_take!(),
    r#"dir=$1; tag=$(printf %s "$2" | tr / -); len=$3
umask 077
[ -d "$dir/.claude" ] && exit 0
[ -d "$dir/foundry" ] && exit 0
digits "$len" "the length of standard input"
p="$dir.part.$tag"
rm -rf "$p" "$p.tar"
mkdir -p "$p" || exit 1
take "$len" "$p.tar" || { rm -rf "$p" "$p.tar"; exit 1; }
tar -x -f "$p.tar" -C "$p" && mv "$p" "$dir"
rm -rf "$p" "$p.tar" "$dir/${p##*/}"
[ -d "$dir/.claude" ]
"#
);

pub fn vims_exec(dir: &str, key: &str, tar: Vec<u8>) -> Exec {
    Exec::script_with_stdin(
        SCRIPT,
        "foundry-skills",
        [dir.to_owned(), key.to_owned()],
        tar,
        [],
    )
    .timeout(Some(LIMIT.as_secs()))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::io::{Read as _, Write as _};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};

    use tempfile::TempDir;

    use super::*;
    use crate::skills::tar_folder;

    const KEY: &str = "foundry:acme__widgets__7__1:build:skills:1";
    const TAG: &str = KEY;
    const OTHER_KEY: &str = "foundry:acme__widgets__7__1:build:skills:2";

    const TAR: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$TAR_LOG"
count() {
  set -- "$1"/*
  [ -e "$1" ] || { echo 0; return; }
  echo $#
}
if [ -n "$TAR_BARRIER" ]; then
  : > "$TAR_BARRIER/$$"
  i=0
  while [ "$(count "$TAR_BARRIER")" -lt 2 ] && [ "$i" -lt 400 ]; do
    sleep 0.05
    i=$((i + 1))
  done
fi
exec "$REAL_TAR" "$@"
"#;

    struct Rig {
        root: TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("bin")).unwrap();
            fs::create_dir(root.path().join("barrier")).unwrap();
            let tar = root.path().join("bin/tar");
            fs::write(&tar, TAR).unwrap();
            fs::set_permissions(&tar, fs::Permissions::from_mode(0o755)).unwrap();
            Self { root }
        }

        fn session(&self) -> PathBuf {
            self.root.path().join("session")
        }

        fn dir(&self) -> PathBuf {
            self.session().join("skills")
        }

        fn log(&self) -> String {
            fs::read_to_string(self.root.path().join("tar.log")).unwrap_or_default()
        }

        fn tar(&self) -> Vec<u8> {
            let into = self.root.path().join("built");
            let plugin = into.join("foundry");
            for (path, text, mode) in [
                (".claude-plugin/plugin.json", r#"{"name":"foundry"}"#, 0o600),
                ("skills/review/SKILL.md", "# Review", 0o600),
                ("skills/weekly-deps/SKILL.md", "# Deps", 0o600),
                ("skills/weekly-deps/references/notes.md", "the notes", 0o600),
                (
                    "skills/weekly-deps/scripts/run.sh",
                    "#!/bin/sh\necho run\n",
                    0o700,
                ),
            ] {
                let file = plugin.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, text).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            }
            fs::create_dir_all(into.join(".claude")).unwrap();
            tar_folder(&into).unwrap()
        }

        fn spawn(&self, key: &str, len: usize, barrier: bool) -> Child {
            self.spawn_with(key, &len.to_string(), barrier)
        }

        fn spawn_with(&self, key: &str, len: &str, barrier: bool) -> Child {
            let mut path = vec![self.root.path().join("bin")];
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            Command::new("bash")
                .arg("-c")
                .arg(SCRIPT)
                .arg("foundry-skills")
                .arg(self.dir())
                .arg(key)
                .arg(len)
                .env("PATH", std::env::join_paths(path).unwrap())
                .env("REAL_TAR", real_tar())
                .env("TAR_LOG", self.root.path().join("tar.log"))
                .env(
                    "TAR_BARRIER",
                    if barrier {
                        self.root.path().join("barrier")
                    } else {
                        PathBuf::new()
                    },
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        }

        fn run(&self, key: &str, stdin: &[u8]) -> Output {
            self.run_in_order(key, stdin, false)
        }

        fn run_with_length(&self, key: &str, len: &str, stdin: &[u8]) -> Output {
            let mut child = self.spawn_with(key, len, false);
            let mut input = child.stdin.take().unwrap();
            match input.write_all(stdin) {
                Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    panic!("stdin: {error}")
                }
                _ => {}
            }
            drop(input);
            child.wait_with_output().unwrap()
        }

        fn run_after_exit(&self, key: &str, stdin: &[u8]) -> Output {
            self.run_in_order(key, stdin, true)
        }

        fn run_in_order(&self, key: &str, stdin: &[u8], exit_first: bool) -> Output {
            let mut child = self.spawn(key, stdin.len(), false);
            let mut input = child.stdin.take().unwrap();
            if exit_first {
                child.wait().unwrap();
            }
            match input.write_all(stdin) {
                Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    panic!("stdin: {error}")
                }
                _ => {}
            }
            drop(input);
            child.wait_with_output().unwrap()
        }
    }

    fn real_tar() -> PathBuf {
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("tar"))
            .find(|tar| tar.is_file())
            .expect("a tar on the PATH")
    }

    fn listed(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn entries(tar: &[u8]) -> Vec<String> {
        tar::Archive::new(tar)
            .entries()
            .unwrap()
            .map(|entry| String::from_utf8(entry.unwrap().path_bytes().into_owned()).unwrap())
            .collect()
    }

    #[test]
    fn the_tar_is_rooted_at_the_folder_s_children_so_its_paths_start_at_foundry() {
        let rig = Rig::new();
        let tar = rig.tar();
        let paths = entries(&tar);
        assert!(!paths.is_empty());
        for path in &paths {
            assert!(
                path.starts_with("foundry/") || path == "foundry" || path == ".claude",
                "{path}"
            );
        }
        for wanted in [
            "foundry/.claude-plugin/plugin.json",
            "foundry/skills/weekly-deps/SKILL.md",
            "foundry/skills/weekly-deps/references/notes.md",
            "foundry/skills/review/SKILL.md",
        ] {
            assert!(
                paths.iter().any(|path| path == wanted),
                "{wanted}: {paths:?}"
            );
        }
        assert_eq!(rig.tar(), tar, "the same folder gives the same bytes");
        let modes: Vec<(String, u32)> = tar::Archive::new(tar.as_slice())
            .entries()
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    String::from_utf8(entry.path_bytes().into_owned()).unwrap(),
                    entry.header().mode().unwrap(),
                )
            })
            .filter(|(path, _)| path.contains("weekly-deps/"))
            .collect();
        assert_eq!(
            modes,
            [
                ("foundry/skills/weekly-deps/SKILL.md".to_owned(), 0o644),
                ("foundry/skills/weekly-deps/references".to_owned(), 0o755),
                (
                    "foundry/skills/weekly-deps/references/notes.md".to_owned(),
                    0o644
                ),
                ("foundry/skills/weekly-deps/scripts".to_owned(), 0o755),
                (
                    "foundry/skills/weekly-deps/scripts/run.sh".to_owned(),
                    0o755
                ),
            ]
        );
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_an_error() {
        let rig = Rig::new();
        assert!(tar_folder(&rig.root.path().join("absent")).is_err());
    }

    #[test]
    fn the_exec_runs_the_script_with_the_folder_and_the_key_and_the_tar_on_stdin_within_the_cli_limit()
     {
        let exec = vims_exec("/workspace/.foundry/s/skills", KEY, b"tar bytes".to_vec());
        assert_eq!(
            exec.argv,
            [
                "bash",
                "-lc",
                SCRIPT,
                "foundry-skills",
                "/workspace/.foundry/s/skills",
                KEY,
                "9"
            ]
        );
        assert_eq!(exec.stdin, b"tar bytes");
        assert_eq!(exec.timeout_seconds, Some(LIMIT.as_secs()));
        assert!(!exec.no_wait);
        assert_eq!(exec.cwd, None);
        assert_eq!(SCRIPT.lines().next(), Some("# foundry:skills"));
    }

    #[test]
    fn a_successful_extract_leaves_plugin_json_through_a_flat_staging_folder_named_by_its_key() {
        let rig = Rig::new();
        let out = rig.run(KEY, &rig.tar());
        assert!(out.status.success(), "{out:?}");
        let plugin = rig.dir().join("foundry/.claude-plugin/plugin.json");
        assert_eq!(fs::read_to_string(plugin).unwrap(), r#"{"name":"foundry"}"#);
        let mut notes = String::new();
        fs::File::open(
            rig.dir()
                .join("foundry/skills/weekly-deps/references/notes.md"),
        )
        .unwrap()
        .read_to_string(&mut notes)
        .unwrap();
        assert_eq!(notes, "the notes");
        let run = rig.dir().join("foundry/skills/weekly-deps/scripts/run.sh");
        assert_ne!(fs::metadata(run).unwrap().permissions().mode() & 0o100, 0);
        let staging = format!("{}.part.{TAG}", rig.dir().display());
        assert!(
            rig.log().contains(&format!("-C {staging}")),
            "{}",
            rig.log()
        );
        assert!(!Path::new(&staging).exists());
        assert_eq!(
            listed(&rig.dir()),
            BTreeSet::from([".claude".to_owned(), "foundry".to_owned()])
        );
        assert_eq!(
            listed(&rig.session()),
            BTreeSet::from(["skills".to_owned()])
        );
    }

    #[test]
    fn the_script_exits_0_and_unpacks_nothing_when_the_folder_is_there() {
        let rig = Rig::new();
        fs::create_dir_all(rig.dir().join("foundry")).unwrap();
        let out = rig.run(KEY, b"not a tar");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(rig.log(), "");
        assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
    }

    #[test]
    fn the_script_exits_0_and_unpacks_nothing_when_the_folder_is_there_and_it_exited_before_its_stdin_is_written()
     {
        let rig = Rig::new();
        fs::create_dir_all(rig.dir().join("foundry")).unwrap();
        let out = rig.run_after_exit(KEY, b"not a tar");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(rig.log(), "");
        assert_eq!(listed(&rig.dir()), BTreeSet::from(["foundry".to_owned()]));
    }

    #[test]
    fn a_stdin_that_is_no_tar_fails_and_leaves_no_staging_folder() {
        let rig = Rig::new();
        let out = rig.run(KEY, b"not a tar");
        assert!(!out.status.success(), "{out:?}");
        assert!(!rig.dir().exists());
        assert_eq!(listed(&rig.session()), BTreeSet::new());
    }

    #[test]
    fn two_overlapping_execs_publish_one_complete_folder_and_leave_no_staging_folder() {
        let rig = Rig::new();
        let tar = rig.tar();
        let mut one = rig.spawn(KEY, tar.len(), true);
        let mut two = rig.spawn(OTHER_KEY, tar.len(), true);
        let feed = |child: &mut Child| {
            let mut stdin = child.stdin.take().unwrap();
            let tar = tar.clone();
            std::thread::spawn(move || stdin.write_all(&tar).unwrap())
        };
        let (a, b) = (feed(&mut one), feed(&mut two));
        let one = one.wait_with_output().unwrap();
        let two = two.wait_with_output().unwrap();
        a.join().unwrap();
        b.join().unwrap();
        assert!(one.status.success(), "{one:?}");
        assert!(two.status.success(), "{two:?}");
        assert_eq!(rig.log().lines().count(), 2, "both unpacked: {}", rig.log());
        assert_eq!(
            listed(&rig.dir()),
            BTreeSet::from([".claude".to_owned(), "foundry".to_owned()])
        );
        assert_eq!(
            listed(&rig.session()),
            BTreeSet::from(["skills".to_owned()])
        );
        assert!(
            rig.dir()
                .join("foundry/.claude-plugin/plugin.json")
                .is_file()
        );
        for skill in ["weekly-deps", "review"] {
            assert!(
                rig.dir()
                    .join(format!("foundry/skills/{skill}/SKILL.md"))
                    .is_file()
            );
        }
        assert_eq!(
            listed(&rig.dir().join("foundry/skills")),
            BTreeSet::from(["review".to_owned(), "weekly-deps".to_owned()])
        );
    }

    mod stdin_length {
        use std::time::{Duration, Instant};

        use super::*;

        fn run_open(rig: &Rig, len: &str, stdin: &[u8]) -> Output {
            let mut path = vec![rig.root.path().join("bin")];
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let mut child = Command::new("bash")
                .arg("-c")
                .arg(SCRIPT)
                .arg("foundry-skills")
                .arg(rig.dir())
                .arg(KEY)
                .arg(len)
                .env("PATH", std::env::join_paths(path).unwrap())
                .env("REAL_TAR", real_tar())
                .env("TAR_LOG", rig.root.path().join("tar.log"))
                .env("TAR_BARRIER", "")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = child.stdin.take().unwrap();
            input.write_all(stdin).unwrap();
            input.flush().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > deadline {
                    child.kill().unwrap();
                    let _ = child.wait();
                    panic!("the script did not finish while its standard input stayed open");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let out = child.wait_with_output().unwrap();
            drop(input);
            out
        }

        #[test]
        fn the_exec_passes_the_length_of_its_tar() {
            let tar = b"tar bytes".to_vec();
            let exec = vims_exec("/workspace/.foundry/s/skills", KEY, tar.clone());
            assert_eq!(exec.argv.len(), 7, "{:?}", exec.argv);
            assert_eq!(exec.argv[6], tar.len().to_string());
            assert_eq!(exec.argv[6], exec.stdin.len().to_string());
        }

        #[test]
        fn an_extract_finishes_and_publishes_the_folder_while_standard_input_stays_open() {
            let rig = Rig::new();
            let tar = rig.tar();
            let out = run_open(&rig, &tar.len().to_string(), &tar);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(
                fs::read_to_string(rig.dir().join("foundry/.claude-plugin/plugin.json")).unwrap(),
                r#"{"name":"foundry"}"#
            );
            assert_eq!(
                listed(&rig.dir()),
                BTreeSet::from([".claude".to_owned(), "foundry".to_owned()])
            );
            assert_eq!(
                listed(&rig.session()),
                BTreeSet::from(["skills".to_owned()])
            );
        }

        #[test]
        fn a_tar_that_falls_short_of_its_length_is_refused_and_publishes_nothing() {
            let rig = Rig::new();
            let tar = rig.tar();
            let out = rig.run_with_length(KEY, &(tar.len() + 10).to_string(), &tar);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stdout).contains(&format!(
                    "standard input ended after {} of {} bytes",
                    tar.len(),
                    tar.len() + 10
                )),
                "{out:?}"
            );
            assert_eq!(rig.log(), "");
            assert!(!rig.dir().exists());
            assert_eq!(listed(&rig.session()), BTreeSet::new());
            let again = rig.run(KEY, &tar);
            assert!(again.status.success(), "{again:?}");
            assert!(
                rig.dir()
                    .join("foundry/.claude-plugin/plugin.json")
                    .is_file()
            );
        }

        #[test]
        fn a_length_that_is_not_a_number_is_refused_and_publishes_nothing() {
            let rig = Rig::new();
            let tar = rig.tar();
            let out = rig.run_with_length(KEY, "12x", &tar);
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert_eq!(rig.log(), "");
            assert!(!rig.session().exists());
        }
    }
}
