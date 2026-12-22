use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use foundry_proto::factory::HubSkill;
use foundry_proto::settings::{SKILL_DESCRIPTION_MAX, skill_name_ok};

use crate::file_stamp::FileStamp;

const HUB: &str = ".claude/skills";
pub const STAGE: &str = "hub-stage";
pub const FACTORY_BUILD: &str = "factory-build";

macro_rules! factory_build_install {
    () => {
        concat!(
            "git clone ",
            crate::git_auth::github_web!(),
            "rawphp/skills ~/rawphp-skills && cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
        )
    };
}

pub(crate) use factory_build_install;

pub const FACTORY_BUILD_INSTALL: &str = factory_build_install!();

pub fn service_home(home: Option<OsString>) -> Option<PathBuf> {
    home.filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(passwd_home)
}

fn passwd_home() -> Option<PathBuf> {
    let user = nix::unistd::User::from_uid(nix::unistd::getuid()).ok()??;
    (!user.dir.as_os_str().is_empty()).then_some(user.dir)
}

pub fn path(home: Option<OsString>) -> Option<PathBuf> {
    Some(service_home(home)?.join(HUB))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub path: PathBuf,
    pub listing: Listing,
}

pub fn find(home: Option<OsString>) -> Option<Listed> {
    let path = path(home)?;
    let listing = list(&path)?;
    Some(Listed { path, listing })
}

#[derive(Clone, Debug)]
pub struct Seen {
    pub stage: PathBuf,
    pub folders: Vec<PathBuf>,
    pub sources: Vec<PathBuf>,
    pub skills: Vec<Found>,
}

pub fn see(data_dir: &Path, listed: Listed) -> io::Result<Seen> {
    let Listed { path: hub, listing } = listed;
    let stage = stage(data_dir, &hub)?;
    let mut folders = vec![stage.clone(), hub.clone()];
    if let Ok(resolved) = fs::canonicalize(&hub) {
        folders.push(resolved);
    }
    let staged = stage.join(HUB);
    if !folders.contains(&staged) {
        folders.push(staged);
    }
    folders.dedup();
    let mut sources: Vec<PathBuf> = Vec::new();
    for found in &listing.skills {
        if !sources.contains(&found.source) {
            sources.push(found.source.clone());
        }
    }
    Ok(Seen {
        stage,
        folders,
        sources,
        skills: listing.skills,
    })
}

pub fn stage(data_dir: &Path, hub: &Path) -> io::Result<PathBuf> {
    let stage = data_dir.join(STAGE);
    let config = stage.join(".claude");
    private_dir(&config)?;
    let link = config.join("skills");
    if fs::read_link(&link).ok().as_deref() != Some(hub) {
        let tmp = config.join(format!(".skills.{}.tmp", uuid::Uuid::new_v4()));
        std::os::unix::fs::symlink(hub, &tmp)?;
        if let Err(error) = fs::rename(&tmp, &link) {
            let _ = fs::remove_file(&tmp);
            return Err(io::Error::new(
                error.kind(),
                format!("{}: replace the hub link: {error}", link.display()),
            ));
        }
    }
    fs::canonicalize(&stage)
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub skill: HubSkill,
    pub source: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub skills: Vec<Found>,
    pub skipped: Vec<String>,
}

#[derive(Debug)]
struct Cached {
    stamp: FileStamp,
    description: String,
    alias: Option<String>,
}

#[derive(Debug, Default)]
pub struct Hub {
    cache: HashMap<String, Cached>,
    #[cfg(test)]
    pub parses: usize,
}

impl Listing {
    pub fn has(&self, name: &str) -> bool {
        self.skills.iter().any(|found| found.skill.name == name)
    }
}

#[cfg(test)]
static LISTED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub fn times_listed(hub: &Path) -> usize {
    LISTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|listed| *listed == hub)
        .count()
}

pub fn list(hub: &Path) -> Option<Listing> {
    #[cfg(test)]
    LISTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(hub.to_path_buf());
    Hub::default().check(hub)
}

impl Hub {
    pub fn check(&mut self, hub: &Path) -> Option<Listing> {
        if !fs::metadata(hub).ok()?.is_dir() {
            return None;
        }
        let mut listing = Listing::default();
        let mut seen = Vec::new();
        for child in fs::read_dir(hub).ok()?.flatten() {
            let Some(name) = child.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let file = child.path().join("SKILL.md");
            let Ok(meta) = fs::metadata(&file) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if !skill_name_ok(&name) {
                listing.skipped.push(name);
                continue;
            }
            let Ok(source) = fs::canonicalize(child.path()) else {
                continue;
            };
            let stamp = FileStamp::of(&meta);
            let fresh = self
                .cache
                .get(&name)
                .is_none_or(|cached| cached.stamp != stamp);
            if fresh {
                #[cfg(test)]
                {
                    self.parses += 1;
                }
                let (description, alias) = read(&file, &name);
                self.cache.insert(
                    name.clone(),
                    Cached {
                        stamp,
                        description,
                        alias,
                    },
                );
            }
            seen.push(name.clone());
            let cached = &self.cache[&name];
            listing.skills.push(Found {
                skill: HubSkill {
                    name,
                    description: cached.description.clone(),
                    alias: cached.alias.clone(),
                },
                source,
            });
        }
        self.cache.retain(|name, _| seen.contains(name));
        listing
            .skills
            .sort_by(|a, b| a.skill.name.cmp(&b.skill.name));
        listing.skipped.sort();
        Some(listing)
    }
}

fn read(file: &Path, folder: &str) -> (String, Option<String>) {
    let Some(value) = fs::read_to_string(file)
        .ok()
        .and_then(|text| frontmatter(&text))
    else {
        return (String::new(), None);
    };
    let field = |key: &str| value.get(key).and_then(serde_yaml_ng::Value::as_str);
    let description = field("description")
        .map(|d| d.chars().take(SKILL_DESCRIPTION_MAX).collect())
        .unwrap_or_default();
    let alias = field("name")
        .filter(|name| *name != folder)
        .map(str::to_owned);
    (description, alias)
}

fn frontmatter(text: &str) -> Option<serde_yaml_ng::Value> {
    let mut lines = text.lines().map(|line| line.trim_end_matches('\r'));
    if lines.next() != Some("---") {
        return None;
    }
    let mut yaml = Vec::new();
    for line in lines {
        if line == "---" {
            return serde_yaml_ng::from_str(&yaml.join("\n")).ok();
        }
        yaml.push(line);
    }
    None
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use foundry_proto::factory::HubSkill;
    use foundry_proto::settings::SKILL_DESCRIPTION_MAX;

    use super::*;

    fn skill(dir: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("SKILL.md"), text).unwrap();
    }

    fn described(name: &str, description: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\nbody\n")
    }

    fn hub_skill(name: &str, description: &str, alias: Option<&str>) -> HubSkill {
        HubSkill {
            name: name.to_owned(),
            description: description.to_owned(),
            alias: alias.map(str::to_owned),
        }
    }

    mod skills_hub {
        use super::*;

        fn linked_hub(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
            let (home, real, elsewhere) = (
                root.join("home"),
                root.join("real-hub"),
                root.join("elsewhere"),
            );
            skill(&real, "plain", &described("plain", "d"));
            skill(&elsewhere, "linked", &described("linked", "d"));
            symlink(elsewhere.join("linked"), real.join("linked")).unwrap();
            std::fs::create_dir_all(home.join(".claude")).unwrap();
            symlink(&real, home.join(".claude/skills")).unwrap();
            (home, real, elsewhere)
        }

        #[test]
        fn the_factory_build_name_is_the_one_a_listing_is_asked_for() {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            skill(
                &home.join(".claude/skills"),
                "other",
                &described("other", "d"),
            );
            let found = find(Some(home.clone().into())).unwrap();
            assert_eq!(found.path, home.join(".claude/skills"));
            assert!(!found.listing.has(FACTORY_BUILD));
            assert!(found.listing.has("other"));

            skill(
                &home.join(".claude/skills"),
                FACTORY_BUILD,
                "# Factory build",
            );
            assert!(
                find(Some(home.into()))
                    .unwrap()
                    .listing
                    .has("factory-build")
            );
        }

        #[test]
        fn find_is_none_with_no_hub_or_a_hub_that_is_a_file() {
            let dir = tempfile::tempdir().unwrap();
            assert!(find(Some(dir.path().join("nowhere").into())).is_none());
            let home = dir.path().join("filehome");
            std::fs::create_dir_all(home.join(".claude")).unwrap();
            std::fs::write(home.join(".claude/skills"), "x").unwrap();
            assert!(find(Some(home.into())).is_none());
        }

        #[test]
        fn the_service_home_is_home_unless_it_is_empty() {
            assert_eq!(
                service_home(Some("/home/svc".into())),
                Some(PathBuf::from("/home/svc"))
            );
            assert_eq!(service_home(Some("".into())), service_home(None));
        }

        #[test]
        fn seeing_a_hub_stages_it_and_names_the_stage_the_hub_both_ways_and_each_source() {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            let (home, real, elsewhere) = linked_hub(&root);
            let data = root.join("data");

            let seen = see(&data, find(Some(home.clone().into())).unwrap()).unwrap();

            let stage = std::fs::canonicalize(&data).unwrap().join(STAGE);
            assert_eq!(seen.stage, stage);
            let hub = home.join(".claude/skills");
            for path in [&stage, &hub, &real] {
                assert!(seen.folders.contains(path), "{path:?} {:?}", seen.folders);
            }
            assert_eq!(
                std::fs::read_link(stage.join(".claude/skills")).unwrap(),
                hub
            );
            assert_eq!(seen.sources, [elsewhere.join("linked"), real.join("plain")]);
            let names: Vec<_> = seen.skills.iter().map(|f| f.skill.name.as_str()).collect();
            assert_eq!(names, ["linked", "plain"]);
            for parent in [&home, &home.join(".claude"), &root, &elsewhere] {
                assert!(!seen.folders.contains(parent), "{parent:?}");
                assert!(!seen.sources.contains(parent), "{parent:?}");
            }
        }

        #[test]
        fn path_is_the_claude_skills_folder_under_the_service_home() {
            assert_eq!(
                path(Some("/home/svc".into())),
                Some(Path::new("/home/svc/.claude/skills").to_path_buf())
            );
            assert_eq!(path(Some("".into())), path(None));
        }

        #[test]
        fn the_stage_links_its_skills_folder_to_the_hub_path_as_given() {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let real = dir.path().join("real");
            skill(&real, "one", &described("one", "d"));
            symlink(&real, dir.path().join("hub")).unwrap();
            let hub = dir.path().join("hub");

            let staged = stage(&data, &hub).unwrap();

            assert_eq!(staged, std::fs::canonicalize(&data).unwrap().join(STAGE));
            let link = staged.join(".claude/skills");
            assert_eq!(std::fs::read_link(&link).unwrap(), hub);
            assert!(link.join("one/SKILL.md").is_file());
        }

        #[test]
        fn an_up_to_date_link_is_left_alone_and_another_target_replaces_it() {
            use std::os::unix::fs::MetadataExt;
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let (first, second) = (dir.path().join("first"), dir.path().join("second"));
            skill(&first, "one", &described("one", "d"));
            skill(&second, "two", &described("two", "d"));

            let staged = stage(&data, &first).unwrap();
            let link = staged.join(".claude/skills");
            let before = std::fs::symlink_metadata(&link).unwrap().ino();
            stage(&data, &first).unwrap();
            assert_eq!(std::fs::symlink_metadata(&link).unwrap().ino(), before);

            stage(&data, &second).unwrap();

            assert_eq!(std::fs::read_link(&link).unwrap(), second);
            assert!(link.join("two/SKILL.md").is_file());
            assert!(first.join("one/SKILL.md").is_file());
            let leftovers: Vec<_> = std::fs::read_dir(staged.join(".claude"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name())
                .collect();
            assert_eq!(leftovers, ["skills"]);
        }

        #[test]
        fn a_hub_lists_its_skills_sorted_and_skips_only_bad_names_with_a_skill_file() {
            let dir = tempfile::tempdir().unwrap();
            let hub = dir.path().join("hub");
            let elsewhere = dir.path().join("elsewhere");
            std::fs::create_dir_all(&hub).unwrap();
            skill(&hub, "zeta", &described("zeta", "last one"));
            skill(
                &elsewhere,
                "linked-real",
                &described("pretty-name", "linked"),
            );
            symlink(elsewhere.join("linked-real"), hub.join("alpha")).unwrap();
            symlink(dir.path().join("nowhere"), hub.join("dangling")).unwrap();
            std::fs::create_dir_all(hub.join("empty-folder")).unwrap();
            skill(&hub, ".system", &described("system", "hidden"));
            skill(&hub, "Bad_Name", &described("bad", "bad"));
            std::fs::write(hub.join("a-file"), "x").unwrap();

            let listing = list(&hub).unwrap();

            let names: Vec<_> = listing
                .skills
                .iter()
                .map(|f| f.skill.name.as_str())
                .collect();
            assert_eq!(names, ["alpha", "zeta"]);
            assert_eq!(
                listing.skills[0].skill,
                hub_skill("alpha", "linked", Some("pretty-name"))
            );
            assert_eq!(listing.skills[1].skill, hub_skill("zeta", "last one", None));
            assert_eq!(
                listing.skills[0].source,
                std::fs::canonicalize(elsewhere.join("linked-real")).unwrap()
            );
            assert_eq!(listing.skipped, ["Bad_Name"]);
        }

        #[test]
        fn a_missing_hub_and_a_hub_that_is_a_file_give_none() {
            let dir = tempfile::tempdir().unwrap();
            assert!(list(&dir.path().join("none")).is_none());
            std::fs::write(dir.path().join("file"), "x").unwrap();
            assert!(list(&dir.path().join("file")).is_none());
        }

        #[test]
        fn a_hub_that_is_a_symlink_to_a_folder_works() {
            let dir = tempfile::tempdir().unwrap();
            let real = dir.path().join("real");
            skill(&real, "one", &described("one", "d"));
            symlink(&real, dir.path().join("hub")).unwrap();
            let listing = list(&dir.path().join("hub")).unwrap();
            assert_eq!(listing.skills.len(), 1);
        }

        #[test]
        fn a_description_is_cut_to_the_limit_in_characters() {
            let dir = tempfile::tempdir().unwrap();
            let long = "é".repeat(SKILL_DESCRIPTION_MAX + 50);
            skill(dir.path(), "wide", &described("wide", &long));
            let listing = list(dir.path()).unwrap();
            assert_eq!(
                listing.skills[0].skill.description.chars().count(),
                SKILL_DESCRIPTION_MAX
            );
        }

        #[test]
        fn a_skill_file_without_frontmatter_or_description_lists_with_an_empty_description() {
            let dir = tempfile::tempdir().unwrap();
            skill(dir.path(), "plain", "no frontmatter");
            skill(dir.path(), "nodesc", "---\nname: nodesc\n---\n");
            let listing = list(dir.path()).unwrap();
            assert_eq!(listing.skills[0].skill, hub_skill("nodesc", "", None));
            assert_eq!(listing.skills[1].skill, hub_skill("plain", "", None));
        }

        #[test]
        fn an_unchanged_hub_reads_no_skill_file_again_and_a_changed_one_is_read() {
            let dir = tempfile::tempdir().unwrap();
            skill(dir.path(), "one", &described("one", "first"));
            skill(dir.path(), "two", &described("two", "second"));
            let mut hub = Hub::default();
            hub.check(dir.path()).unwrap();
            assert_eq!(hub.parses, 2);
            hub.check(dir.path()).unwrap();
            assert_eq!(hub.parses, 2);

            std::fs::write(
                dir.path().join("one/SKILL.md"),
                described("one", "first, longer now"),
            )
            .unwrap();
            let listing = hub.check(dir.path()).unwrap();
            assert_eq!(hub.parses, 3);
            assert_eq!(listing.skills[0].skill.description, "first, longer now");
        }

        #[test]
        fn a_skill_that_went_away_is_dropped_and_read_again_when_it_returns() {
            let dir = tempfile::tempdir().unwrap();
            skill(dir.path(), "one", &described("one", "d"));
            let mut hub = Hub::default();
            hub.check(dir.path()).unwrap();
            std::fs::remove_dir_all(dir.path().join("one")).unwrap();
            assert!(hub.check(dir.path()).unwrap().skills.is_empty());
            skill(dir.path(), "one", &described("one", "d"));
            assert_eq!(hub.check(dir.path()).unwrap().skills.len(), 1);
            assert_eq!(hub.parses, 2);
        }
    }

    mod factory_build_install {
        use super::super::*;

        #[test]
        fn the_install_command_clones_rawphp_skills_and_installs_factory_build_into_the_hub() {
            assert_eq!(
                FACTORY_BUILD_INSTALL,
                "git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
            );
        }

        #[test]
        fn the_macro_the_box_scripts_read_says_the_same_command() {
            assert_eq!(factory_build_install!(), FACTORY_BUILD_INSTALL);
        }

        mod run_again {
            use std::os::unix::fs::PermissionsExt;
            use std::path::Path;
            use std::process::Command;

            use super::FACTORY_BUILD_INSTALL;

            fn executable(path: &Path, body: &str) {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            fn install(home: &Path) -> std::process::Output {
                let bin = home.join("bin");
                executable(
                    &bin.join("git"),
                    "echo \"fatal: destination path '$3' already exists and is not an empty directory.\" >&2\nexit 128",
                );
                let path = std::env::var("PATH").unwrap_or_default();
                Command::new("bash")
                    .arg("-c")
                    .arg(FACTORY_BUILD_INSTALL)
                    .env("HOME", home)
                    .env("PATH", format!("{}:{path}", bin.display()))
                    .output()
                    .unwrap()
            }

            #[test]
            fn a_machine_that_cloned_before_still_runs_install_sh_when_the_clone_fails() {
                let home = tempfile::tempdir().unwrap();
                executable(
                    &home.path().join("rawphp-skills/factory-build/install.sh"),
                    "printf '%s' \"$AGENTS_SKILLS_HUB\" > \"$HOME/installed\"",
                );
                let out = install(home.path());
                assert!(out.status.success(), "{out:?}");
                assert_eq!(
                    std::fs::read_to_string(home.path().join("installed")).unwrap(),
                    format!("{}/.claude/skills", home.path().display())
                );
            }

            #[test]
            fn a_machine_with_no_clone_runs_nothing_when_the_clone_fails() {
                let home = tempfile::tempdir().unwrap();
                let out = install(home.path());
                assert!(!out.status.success(), "{out:?}");
                assert!(!home.path().join("installed").exists());
            }
        }
    }
}
