use std::collections::BTreeMap;
use std::process::Command;

use super::*;

const ENVIRONMENT: &str = "env | LC_ALL=C sort | grep -Ev '^(_|SHLVL|PWD|OLDPWD)='";
const BASH_FILES: [&str; 4] = [".bash_profile", ".bash_login", ".profile", ".bashrc"];
const ZSH_FILES: [&str; 4] = [".zshenv", ".zprofile", ".zshrc", ".zlogin"];

struct Person {
    root: tempfile::TempDir,
    daemon: BTreeMap<&'static str, String>,
}

impl Person {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for folder in ["home", "account", "zdotdir"] {
            std::fs::create_dir(root.path().join(folder)).unwrap();
        }
        let person = Self {
            daemon: BTreeMap::new(),
            root,
        };
        for name in ZSH_FILES {
            person.says(&format!("account/{name}"));
        }
        person
    }

    fn at(&self, name: &str) -> String {
        self.root.path().join(name).display().to_string()
    }

    fn says(&self, file: &str) {
        let text = format!("echo \"read {file} with $HOME\"\n");
        std::fs::write(self.at(file), text).unwrap();
    }

    fn daemon_has(mut self, name: &'static str, value: &str) -> Self {
        self.daemon.insert(name, value.to_owned());
        self
    }

    fn shell(&self) -> AccountShell {
        let inherited = |name: &str| self.daemon.get(name).cloned();
        let (account, home) = (self.at("account"), self.at("home"));
        AccountShell::new(self.root.path(), &account, &home, inherited)
    }

    fn run(&self, prefix: &[String], command: &[&str]) -> String {
        let out = Command::new("/usr/bin/env")
            .args(prefix)
            .args(command)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.at("home"))
            .envs(&self.daemon)
            .current_dir(self.root.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{command:?}: {out:?}");
        assert!(out.stderr.is_empty(), "{command:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn own(&self, command: &[&str]) -> String {
        self.run(&[], command)
    }

    fn on_the_account(&self, command: &[&str]) -> String {
        let shell = self.shell();
        shell.write().unwrap();
        self.run(&shell.argv(), command)
    }

    fn sees_its_own(&self, shells: &[&str]) {
        for shell in shells {
            for flag in ["-c", "-lc"] {
                let nested = format!("{ENVIRONMENT}; {shell} {flag} \"{ENVIRONMENT}\"");
                let command = [*shell, flag, &nested];
                let own = self.own(&command);
                assert_eq!(self.on_the_account(&command), own, "{command:?}");
                let home = format!("HOME={}", self.at("home"));
                assert_eq!(own.lines().filter(|line| *line == home).count(), 2);
            }
        }
    }
}

fn shells() -> Vec<&'static str> {
    let has_zsh = Command::new("zsh").args(["-fc", ":"]).output().is_ok();
    assert!(has_zsh || !cfg!(target_os = "macos"), "a Mac has zsh");
    if has_zsh {
        vec!["bash", "zsh"]
    } else {
        eprintln!("zsh is not installed: only bash is proven here");
        vec!["bash"]
    }
}

#[test]
fn a_person_with_no_startup_file_gets_their_own_environment_back() {
    Person::new().sees_its_own(&shells());
}

#[test]
fn a_persons_startup_files_are_read_as_their_own_shell_reads_them() {
    let person = Person::new();
    for name in BASH_FILES.into_iter().chain(ZSH_FILES) {
        person.says(&format!("home/{name}"));
    }
    person.sees_its_own(&shells());
    for name in [".bash_profile", ".bash_login", ".profile"] {
        let seen = person.on_the_account(&["bash", "-lc", ":"]);
        let home = person.at("home");
        assert_eq!(seen, format!("read home/{name} with {home}\n"));
        std::fs::remove_file(person.at(&format!("home/{name}"))).unwrap();
        person.sees_its_own(&["bash"]);
    }
}

#[test]
fn a_persons_own_zdotdir_and_bash_env_are_back_and_were_read() {
    let person = Person::new();
    for name in ZSH_FILES {
        person.says(&format!("zdotdir/{name}"));
        person.says(&format!("home/{name}"));
    }
    person.says("home/.bash_profile");
    person.says("home/mine.bash");
    let zdotdir = person.at("zdotdir");
    let person = person
        .daemon_has("ZDOTDIR", &zdotdir)
        .daemon_has("BASH_ENV", "$HOME/mine.bash");
    person.sees_its_own(&shells());
    let home = person.at("home");
    assert_eq!(
        person.on_the_account(&["bash", "-c", "echo \"$BASH_ENV\""]),
        format!("read home/mine.bash with {home}\n$HOME/mine.bash\n")
    );
    if shells().contains(&"zsh") {
        assert_eq!(
            person.on_the_account(&["zsh", "-c", "echo \"$ZDOTDIR\""]),
            format!("read zdotdir/.zshenv with {home}\n{zdotdir}\n")
        );
    }
}

#[test]
fn a_bash_env_that_names_no_file_says_nothing() {
    Person::new()
        .daemon_has("BASH_ENV", "/nowhere/mine.bash")
        .sees_its_own(&["bash"]);
}

#[test]
fn a_command_has_the_daemons_bus_runtime_folder_and_ssh_connection() {
    let person = Person::new()
        .daemon_has("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/7/bus,a=b")
        .daemon_has("XDG_RUNTIME_DIR", "/run/user/7")
        .daemon_has("SSH_CONNECTION", "10.0.0.1 50000 10.0.0.2 22");
    person.sees_its_own(&shells());
    let seen = person.on_the_account(&["bash", "-c", ENVIRONMENT]);
    for (name, value) in &person.daemon {
        assert!(seen.contains(&format!("{name}={value}\n")), "{seen}");
    }
}

#[test]
fn a_startup_file_that_fails_leaves_the_command_to_run() {
    let person = Person::new();
    for name in ["home/.bash_profile", "home/.zshenv"] {
        std::fs::write(person.at(name), "false\n").unwrap();
    }
    person.sees_its_own(&shells());
}

#[test]
fn agy_itself_has_the_accounts_home_and_its_platforms_sign_in_environment() {
    let person = Person::new()
        .daemon_has("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/7/bus")
        .daemon_has("XDG_RUNTIME_DIR", "/run/user/7")
        .daemon_has("SSH_CONNECTION", "10.0.0.1 50000 10.0.0.2 22");
    for hook in [["sh", "-c", "env"], ["/usr/bin/env", "-u", "X"]] {
        let seen = person.on_the_account(&hook);
        let has = |line: &str| seen.lines().any(|seen| seen == line);
        assert!(has(&format!("HOME={}", person.at("account"))), "{seen}");
        assert!(has(&format!("FOUNDRY_USER_HOME={}", person.at("home"))));
        let names = |name: &str| seen.lines().any(|seen| seen.starts_with(name));
        let linux = cfg!(target_os = "linux");
        assert_eq!(names("XDG_RUNTIME_DIR="), !linux, "{seen}");
        assert_eq!(names("DBUS_SESSION_BUS_ADDRESS="), !linux, "{seen}");
        assert_eq!(has("SSH_CONNECTION=1"), linux, "{seen}");
        assert_eq!(names("SSH_CONNECTION="), linux, "{seen}");
    }
}

#[test]
fn the_files_are_written_once_and_hold_nothing_of_the_session() {
    let person = Person::new().daemon_has("XDG_RUNTIME_DIR", "/run/user/7");
    let shell = person.shell();
    shell.write().unwrap();
    let files = [".zshenv", "bash_env"].map(|name| person.at(FOLDER) + "/" + name);
    let inodes = || {
        files
            .each_ref()
            .map(|file| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(file).unwrap()))
    };
    let first = inodes();
    shell.write().unwrap();
    assert_eq!(inodes(), first);
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        assert!(!text.contains("/run/user/7") && !text.contains(&person.at("")));
    }
    std::fs::write(&files[0], "echo changed\n").unwrap();
    shell.write().unwrap();
    assert!(
        std::fs::read_to_string(&files[0])
            .unwrap()
            .contains("ZDOTDIR")
    );
}

#[test]
fn a_carrier_the_daemon_inherited_gives_a_command_nothing() {
    let person = Person::new()
        .daemon_has("FOUNDRY_USER_BASH_ENV", "/stale")
        .daemon_has("FOUNDRY_USER_XDG_RUNTIME_DIR", "/stale");
    let seen = person.on_the_account(&["bash", "-c", ENVIRONMENT]);
    assert!(seen.contains(&person.at("home")), "{seen}");
    assert!(!seen.contains("/stale"), "{seen}");
}
