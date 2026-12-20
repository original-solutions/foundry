use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use foundry_proto::factory::HubSkill;
use foundry_proto::settings::{SKILL_DESCRIPTION_MAX, skill_name_ok};

use crate::factory::held::service_home;
use crate::file_stamp::FileStamp;

const HUB: &str = ".claude/skills";
pub const STAGE: &str = "hub-stage";

pub fn path(home: Option<OsString>) -> Option<PathBuf> {
    Some(service_home(home)?.join(HUB))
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

pub fn list(hub: &Path) -> Option<Listing> {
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
}
