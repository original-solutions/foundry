use foundry_proto::factory::AccountStatus;

use super::start_on_an_account::{SCRIPT, account, chosen, held_login, seen, signed_in};
use super::*;

pub(super) fn hub_in(home: &Path) -> PathBuf {
    let skill = home.join(".claude/skills/one");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# one").unwrap();
    home.join(".claude/skills")
}

pub(super) fn args(seen: &str) -> Vec<String> {
    seen.lines()
        .filter_map(|l| l.trim_end().strip_prefix("ARG=").map(str::to_owned))
        .collect()
}

pub(super) fn rules(f: &Fixture, id: SessionId, key: &str) -> Vec<String> {
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
    settings["permissions"][key]
        .as_array()
        .map(|all| all.iter().map(|r| r.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

pub(super) fn trusted(json: &Path, path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(json) else {
        return false;
    };
    let state: serde_json::Value = serde_json::from_str(&text).unwrap();
    state["projects"][path.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true
}

pub(super) fn stage_of(f: &Fixture) -> PathBuf {
    std::fs::canonicalize(f.data.path())
        .unwrap()
        .join("hub-stage")
}

#[tokio::test]
async fn a_plain_start_on_the_default_account_gets_no_stage_but_keeps_the_hub_rules() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
    let home = tempfile::tempdir().unwrap();
    let hub = hub_in(home.path());
    f.sessions
        .inner
        .git_home
        .set(home.path().to_path_buf())
        .unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let seen = seen(&f, id).await;
    assert!(!args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
    assert!(
        rules(&f, id, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
        "{:?}",
        rules(&f, id, "deny")
    );
    assert!(!trusted(&f.claude_json(), &stage_of(&f)));
}

#[tokio::test]
async fn a_plain_start_on_another_account_gets_the_stage_trusted_in_that_accounts_state() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let home = tempfile::tempdir().unwrap();
    hub_in(home.path());
    f.sessions
        .inner
        .git_home
        .set(home.path().to_path_buf())
        .unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let seen = seen(&f, id).await;
    let args = args(&seen);
    let at = args.iter().position(|a| a == "--add-dir").unwrap();
    let stage = stage_of(&f);
    assert_eq!(args[at + 1], stage.to_string_lossy(), "{args:?}");
    assert!(
        trusted(&Path::new(&record.directory).join(".claude.json"), &stage),
        "{:?}",
        std::fs::read_to_string(Path::new(&record.directory).join(".claude.json"))
    );
    assert!(
        rules(&f, id, "allow").contains(&format!("Read(/{}/**)", stage.display())),
        "{:?}",
        rules(&f, id, "allow")
    );
}

#[tokio::test]
async fn a_start_on_a_machine_with_no_hub_gets_no_stage_no_flag_and_no_hub_rules() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);
    let home = tempfile::tempdir().unwrap();
    f.sessions
        .inner
        .git_home
        .set(home.path().to_path_buf())
        .unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let seen = seen(&f, id).await;
    assert!(!args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
    assert!(!stage_of(&f).exists());
    assert!(rules(&f, id, "deny").is_empty());
}

mod lessons {
    use super::*;

    const ARGS: &str = "- print_args\n- print: args-done\n- wait_input\n";

    fn put_lessons(home: &Path) {
        let refs = home.join(".claude/skills/one/references");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(
            refs.join("field-lessons.md"),
            "# one field lessons\n- from hub\n",
        )
        .unwrap();
    }

    async fn argv(f: &Fixture, id: SessionId) -> Vec<String> {
        Shown::until(f, id, |shown| shown.text.contains("args-done"))
            .await
            .args()
    }

    fn flag_values(args: &[String], flag: &str) -> Vec<String> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].clone())
            .collect()
    }

    #[tokio::test]
    async fn a_default_account_session_with_a_hub_gets_the_lessons_files_prompt_and_grant() {
        let f = Fixture::new(ARGS).await;
        hub_in(f.home.path());
        put_lessons(f.home.path());
        f.sessions
            .inner
            .git_home
            .set(f.home.path().to_path_buf())
            .unwrap();

        let id = f.start().await;

        let folder = std::fs::canonicalize(crate::skills::folder(f.data.path(), id)).unwrap();
        let args = argv(&f, id).await;
        assert_eq!(
            flag_values(&args, "--append-system-prompt"),
            [crate::lessons::lessons_prompt(&folder)]
        );
        assert!(flag_values(&args, "--plugin-dir").is_empty(), "{args:?}");
        assert_eq!(
            std::fs::read_to_string(crate::lessons::lessons_file(&folder, "one")).unwrap(),
            "# one field lessons\n- from hub\n"
        );
        assert_eq!(
            std::fs::read_to_string(crate::lessons::delivered_copy(&folder, "one")).unwrap(),
            "# one field lessons\n- from hub\n"
        );
        assert!(
            rules(&f, id, "allow").contains(&format!("Edit(/{}/lessons/*.md)", folder.display()))
        );
        assert!(
            rules(&f, id, "additionalDirectories")
                .contains(&folder.join("lessons").to_string_lossy().into_owned())
        );
        assert!(
            !rules(&f, id, "additionalDirectories")
                .iter()
                .any(|dir| dir.ends_with("/foundry")),
        );
    }

    #[tokio::test]
    async fn a_data_dir_reached_through_a_link_gives_the_resolved_folder_in_the_prompt_and_grant() {
        let parent = tempfile::Builder::new()
            .prefix("fl")
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        std::fs::create_dir(parent.path().join("real")).unwrap();
        std::os::unix::fs::symlink(parent.path().join("real"), parent.path().join("l")).unwrap();
        let f = Fixture::in_dir(ARGS, &parent.path().join("l")).await;
        hub_in(f.home.path());
        f.sessions
            .inner
            .git_home
            .set(f.home.path().to_path_buf())
            .unwrap();

        let id = f.start().await;

        let folder = std::fs::canonicalize(crate::skills::folder(f.data.path(), id)).unwrap();
        assert_ne!(folder, crate::skills::folder(f.data.path(), id));
        let args = argv(&f, id).await;
        assert_eq!(
            flag_values(&args, "--append-system-prompt"),
            [crate::lessons::lessons_prompt(&folder)]
        );
        assert!(
            rules(&f, id, "allow").contains(&format!("Edit(/{}/lessons/*.md)", folder.display())),
            "{:?}",
            rules(&f, id, "allow")
        );
        assert!(
            rules(&f, id, "additionalDirectories")
                .contains(&folder.join("lessons").to_string_lossy().into_owned())
        );
    }

    #[tokio::test]
    async fn a_session_on_a_machine_with_no_hub_gets_no_lessons_files_prompt_or_grant() {
        let f = Fixture::new(ARGS).await;
        f.sessions
            .inner
            .git_home
            .set(f.home.path().to_path_buf())
            .unwrap();

        let id = f.start().await;

        let args = argv(&f, id).await;
        assert!(
            flag_values(&args, "--append-system-prompt").is_empty(),
            "{args:?}"
        );
        assert!(flag_values(&args, "--plugin-dir").is_empty(), "{args:?}");
        assert!(rules(&f, id, "allow").is_empty());
        assert!(rules(&f, id, "additionalDirectories").is_empty());
        assert!(
            !crate::skills::folder(f.data.path(), id)
                .join("lessons")
                .exists()
        );
    }
}
