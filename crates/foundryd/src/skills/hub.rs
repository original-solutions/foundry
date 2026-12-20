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
        fn a_hub_lists_its_skills_sorted_and_skips_only_bad_names_with_a_skill_file() {
            let dir = tempfile::tempdir().unwrap();
            let hub = dir.path().join("hub");
            let elsewhere = dir.path().join("elsewhere");
            std::fs::create_dir_all(&hub).unwrap();
            skill(&hub, "zeta", &described("zeta", "last one"));
            skill(&elsewhere, "linked-real", &described("pretty-name", "linked"));
            symlink(elsewhere.join("linked-real"), hub.join("alpha")).unwrap();
            symlink(dir.path().join("nowhere"), hub.join("dangling")).unwrap();
            std::fs::create_dir_all(hub.join("empty-folder")).unwrap();
            skill(&hub, ".system", &described("system", "hidden"));
            skill(&hub, "Bad_Name", &described("bad", "bad"));
            std::fs::write(hub.join("a-file"), "x").unwrap();

            let listing = list(&hub).unwrap();

            let names: Vec<_> = listing.skills.iter().map(|f| f.skill.name.as_str()).collect();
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
