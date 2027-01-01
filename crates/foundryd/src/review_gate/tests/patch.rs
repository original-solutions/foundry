use std::collections::BTreeSet;
use std::path::Path;

use super::super::finding::{Earlier, Severity, State};
use super::super::patch::{Change, Heads};
use super::super::quote::Takes;
use super::earlier;

pub(super) struct Repo {
    pub(super) dir: tempfile::TempDir,
    pub(super) copies: tempfile::TempDir,
}

pub(super) fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn numbered(from: u32, to: u32) -> String {
    (from..=to).map(|line| format!("line {line}\n")).collect()
}

impl Repo {
    pub(super) fn new() -> Repo {
        let repo = Repo {
            dir: tempfile::tempdir().expect("a folder"),
            copies: tempfile::tempdir().expect("a folder"),
        };
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        repo.commit(&[("a.txt", &numbered(1, 40))]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(self.dir.path(), args)
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let at = self.dir.path().join(path);
        std::fs::create_dir_all(at.parent().expect("a folder")).expect("made");
        std::fs::write(at, text).expect("written");
    }

    fn save(&self) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", "a change"]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub(super) fn commit(&self, files: &[(&str, &str)]) -> String {
        for (path, text) in files {
            self.write(path, text);
        }
        self.save()
    }

    pub(super) fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    pub(super) fn branch(&self, name: &str) {
        self.git(&["checkout", "--quiet", "-b", name]);
    }

    fn go(&self, name: &str) {
        self.git(&["checkout", "--quiet", name]);
    }

    async fn read_from(
        &self,
        base: &str,
        head: &str,
        since: Option<&str>,
    ) -> Result<Change, String> {
        Change::read(
            self.copies.path(),
            self.dir.path(),
            Heads { base, head, since },
        )
        .await
    }

    async fn read(&self, base: &str, head: &str) -> Change {
        self.read_from(base, head, None).await.expect("a change")
    }

    async fn again(&self, base: &str, head: &str, since: &str) -> Change {
        self.read_from(base, head, Some(since))
            .await
            .expect("a change")
    }
}

fn settled(sites: &[&str]) -> Earlier {
    earlier("f1", State::Settled, Severity::Action, sites)
}

mod hiding {
    use super::*;

    #[tokio::test]
    async fn attributes_that_turn_a_diff_off_hide_nothing() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let head = repo.commit(&[
            (
                ".gitattributes",
                "*.rs -diff\n*.key binary\n*.md -text diff=none\n",
            ),
            ("evil.rs", "steal();\n"),
            ("evil.key", "private words\n"),
            ("evil.md", "marked down\n"),
        ]);
        let change = repo.read(&base, &head).await;
        for line in ["+steal();", "+private words", "+marked down", "+*.rs -diff"] {
            assert!(change.patch.contains(line), "{line}: {}", change.patch);
        }
        assert!(!change.changed.contains("binary"), "{}", change.changed);
    }

    #[tokio::test]
    async fn attributes_in_the_clone_and_in_the_base_hide_nothing() {
        let repo = Repo::new();
        let base = repo.commit(&[(".gitattributes", "*.rs binary\n")]);
        repo.write(".git/info/attributes", "*.rs -diff\n");
        repo.branch("pr");
        let head = repo.commit(&[("evil.rs", "steal();\n")]);
        let change = repo.read(&base, &head).await;
        assert!(change.patch.contains("+steal();"), "{}", change.patch);
    }

    #[tokio::test]
    async fn a_diff_driver_and_a_text_conversion_hide_nothing() {
        let repo = Repo::new();
        let base = repo.commit(&[("evil.rs", "fine();\n"), ("evil.txt", "fine\n")]);
        repo.git(&["config", "diff.quiet.command", "true"]);
        repo.git(&["config", "diff.same.textconv", "echo same #"]);
        repo.git(&["config", "diff.external", "true"]);
        repo.branch("pr");
        let head = repo.commit(&[
            (".gitattributes", "*.rs diff=quiet\nevil.txt diff=same\n"),
            ("evil.rs", "steal();\n"),
            ("evil.txt", "changed words\n"),
        ]);
        let change = repo.read(&base, &head).await;
        assert!(change.patch.contains("+steal();"), "{}", change.patch);
        assert!(change.patch.contains("+changed words"), "{}", change.patch);
    }

    #[tokio::test]
    async fn a_symlink_is_shown_as_what_it_points_to_and_is_never_followed() {
        let repo = Repo::new();
        let base = repo.commit(&[("conf", "plain\n")]);
        repo.branch("pr");
        std::fs::remove_file(repo.dir.path().join("conf")).expect("removed");
        std::os::unix::fs::symlink("/etc/passwd", repo.dir.path().join("conf")).expect("linked");
        let head = repo.save();
        let change = repo.read(&base, &head).await;
        assert!(change.patch.contains("+/etc/passwd"), "{}", change.patch);
        assert!(change.patch.contains("new file mode 120000"));
        assert!(!change.patch.contains("root:"));
        let texts = change
            .texts(&BTreeSet::from(["conf".to_owned()]), Vec::new())
            .await
            .expect("the texts");
        assert!(texts.head.is_empty(), "{texts:?}");
    }

    #[tokio::test]
    async fn a_replace_ref_and_a_graft_hide_nothing() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("clean");
        let clean = repo.commit(&[("ok.rs", "fine();\n")]);
        repo.go("main");
        repo.branch("pr");
        let head = repo.commit(&[("evil.rs", "steal();\n")]);
        repo.git(&["replace", &head, &clean]);
        repo.write(".git/info/grafts", format!("{head}\n"));
        let change = repo.read(&base, &head).await;
        assert!(change.patch.contains("+steal();"), "{}", change.patch);
        assert!(!change.patch.contains("fine();"), "{}", change.patch);
    }

    #[tokio::test]
    async fn bytes_that_are_not_text_and_odd_names_are_shown() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        repo.write("latin.txt", b"caf\xe9 steal\n");
        repo.write("h\u{e9}llo.txt", "named\n");
        let head = repo.save();
        let change = repo.read(&base, &head).await;
        assert!(change.patch.contains("+caf\\xE9 steal"), "{}", change.patch);
        assert!(change.patch.contains("b/h\u{e9}llo.txt"));
        assert!(change.changed.contains("h\u{e9}llo.txt"));
        let texts = change
            .texts(&BTreeSet::from(["latin.txt".to_owned()]), Vec::new())
            .await
            .expect("the texts");
        assert_eq!(
            texts.finds("caf\\xE9 steal", "latin.txt:1", Takes::Code),
            Ok(())
        );
    }
}

mod own {
    use super::*;

    #[tokio::test]
    async fn a_pull_request_with_the_base_merged_in_shows_only_its_own_change() {
        let repo = Repo::new();
        repo.branch("pr");
        repo.commit(&[("mine.rs", "mine();\n")]);
        repo.go("main");
        let base = repo.commit(&[("theirs.rs", "theirs();\n")]);
        repo.go("pr");
        repo.git(&["merge", "--quiet", "--no-edit", "main"]);
        let head = repo.commit(&[("more.rs", "more();\n")]);
        let change = repo.read(&base, &head).await;
        assert!(change.patch.contains("+mine();") && change.patch.contains("+more();"));
        assert!(!change.patch.contains("theirs"), "{}", change.patch);
        assert!(!change.changed.contains("theirs"), "{}", change.changed);
    }

    #[tokio::test]
    async fn a_base_that_has_moved_on_is_not_shown_as_taken_away() {
        let repo = Repo::new();
        repo.branch("pr");
        let head = repo.commit(&[("mine.rs", "mine();\n")]);
        repo.go("main");
        let base = repo.commit(&[("theirs.rs", "theirs();\n")]);
        let change = repo.read(&base, &head).await;
        assert!(!change.patch.contains("theirs"), "{}", change.patch);
    }

    #[tokio::test]
    async fn a_later_review_gets_what_is_new_without_what_the_base_brought() {
        let repo = Repo::new();
        let old_base = repo.head();
        repo.branch("pr");
        let since = repo.commit(&[("mine.rs", "mine();\n")]);
        repo.go("main");
        let base = repo.commit(&[("theirs.rs", "theirs();\n")]);
        repo.go("pr");
        repo.git(&["merge", "--quiet", "--no-edit", "main"]);
        let head = repo.commit(&[("more.rs", "more();\n")]);
        let change = repo.again(&base, &head, &since).await;
        let new = change.since.as_deref().expect("what is new");
        assert!(new.contains("+more();"), "{new}");
        assert!(!new.contains("theirs") && !new.contains("mine"), "{new}");
        assert!(change.patch.contains("+mine();"));
        assert_eq!(change.whole, None);
        assert_ne!(old_base, base);
    }

    #[tokio::test]
    async fn a_rebased_pull_request_shows_only_its_own_change() {
        let repo = Repo::new();
        repo.branch("pr");
        let since = repo.commit(&[("mine.rs", "mine();\n")]);
        repo.go("main");
        let base = repo.commit(&[("theirs.rs", "theirs();\n")]);
        repo.go("pr");
        repo.git(&["rebase", "--quiet", "main"]);
        let head = repo.commit(&[("more.rs", "more();\n")]);
        let change = repo.again(&base, &head, &since).await;
        assert!(!change.patch.contains("theirs"), "{}", change.patch);
        let new = change.since.as_deref().expect("what is new");
        assert!(new.contains("+more();"), "{new}");
        assert!(!new.contains("theirs") && !new.contains("mine"), "{new}");
    }

    #[tokio::test]
    async fn what_is_new_is_read_whole_when_it_cannot_be_worked_out() {
        let repo = Repo::new();
        repo.branch("pr");
        let since = repo.commit(&[("a.txt", "mine\n")]);
        repo.go("main");
        let base = repo.commit(&[("a.txt", "theirs\n")]);
        repo.git(&["checkout", "--quiet", "-B", "pr", "main"]);
        let head = repo.commit(&[("a.txt", "both\n")]);
        let change = repo.again(&base, &head, &since).await;
        assert_eq!(change.since, None);
        assert!(change.whole.is_some());
        assert!(change.patch.contains("+both"));

        let gone = repo
            .again(&base, &head, "0123456789012345678901234567890123456789")
            .await;
        assert_eq!(gone.since, None);
        assert!(gone.whole.is_some());

        let same = repo.again(&base, &head, &head).await;
        assert_eq!(same.since, None);
        assert!(same.whole.is_some());
    }

    #[tokio::test]
    async fn a_first_review_has_no_reason_to_give() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let head = repo.commit(&[("mine.rs", "mine();\n")]);
        let change = repo.read(&base, &head).await;
        assert_eq!((change.since, change.whole), (None, None));
    }
}

mod whole {
    use super::*;

    #[tokio::test]
    async fn a_binary_file_is_named_and_the_rest_is_shown() {
        let repo = Repo::new();
        let base = repo.commit(&[("old.bin", "a\0b")]);
        repo.branch("pr");
        repo.write("logo.png", b"\x89PNG\0\x01\x02");
        repo.git(&["mv", "old.bin", "moved.bin"]);
        repo.write("text.rs", "text();\n");
        let head = repo.save();
        let change = repo.read(&base, &head).await;
        assert!(change.binary.contains(&"logo.png".to_owned()));
        assert!(!change.binary.contains(&"text.rs".to_owned()));
        assert!(
            change
                .changed
                .lines()
                .any(|line| line.contains("logo.png") && line.contains("binary")),
            "{}",
            change.changed
        );
        assert!(change.patch.contains("+text();"));
    }

    #[tokio::test]
    async fn a_rename_names_both_paths() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        repo.git(&["mv", "a.txt", "b.txt"]);
        let head = repo.save();
        let change = repo.read(&base, &head).await;
        assert!(
            change
                .changed
                .lines()
                .any(|line| line.contains("a.txt") && line.contains("b.txt")),
            "{}",
            change.changed
        );
    }

    #[tokio::test]
    async fn a_change_that_cannot_be_given_whole_says_what_is_missing() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let head = repo.commit(&[("mine.rs", "mine();\n")]);

        let gone = "0123456789012345678901234567890123456789";
        let why = repo.read_from(&base, gone, None).await.err();
        assert!(why.is_some_and(|why| why.contains("the change")));

        let why = repo.read_from(&head, &head, None).await.err();
        assert!(why.is_some_and(|why| why.contains("changes nothing")));

        repo.git(&["checkout", "--quiet", "--orphan", "apart"]);
        let apart = repo.commit(&[("other.rs", "other();\n")]);
        let why = repo.read_from(&base, &apart, None).await.err();
        assert!(why.is_some_and(|why| why.contains("no merge base")));
    }

    #[test]
    fn a_text_file_git_calls_binary_for_its_size_is_named_as_missing() {
        use super::super::super::patch::too_big;
        assert_eq!(too_big("huge.sql", 511 * 1024 * 1024), Ok(()));
        let why = too_big("huge.sql", 512 * 1024 * 1024).expect_err("refused");
        assert!(why.contains("huge.sql"), "{why}");
    }

    #[tokio::test]
    async fn the_copy_is_taken_away_when_the_change_is_dropped() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let head = repo.commit(&[("mine.rs", "mine();\n")]);
        let change = repo.read(&base, &head).await;
        let held = || {
            std::fs::read_dir(repo.copies.path())
                .expect("listed")
                .count()
        };
        assert_eq!(held(), 1);
        drop(change);
        assert_eq!(held(), 0);
    }
}

mod rules_file {
    use super::*;

    #[tokio::test]
    async fn it_is_the_one_the_base_has() {
        let repo = Repo::new();
        let base = repo.commit(&[(".review.md", "the base's rules\n")]);
        repo.branch("pr");
        let head = repo.commit(&[(".review.md", "the pull request's rules\n")]);
        let change = repo.read(&base, &head).await;
        assert_eq!(change.rules.as_deref(), Some("the base's rules\n"));
    }

    #[tokio::test]
    async fn a_repo_need_not_have_one_but_a_link_is_refused() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let head = repo.commit(&[("mine.rs", "mine();\n")]);
        assert_eq!(repo.read(&base, &head).await.rules, None);

        repo.go("main");
        std::os::unix::fs::symlink("a.txt", repo.dir.path().join(".review.md")).expect("linked");
        let base = repo.save();
        let why = repo.read_from(&base, &head, None).await.err();
        assert!(why.is_some_and(|why| why.contains(".review.md")));
    }
}

mod lines {
    use super::*;

    async fn look(since: &str, now: &str, sites: &[&str]) -> Earlier {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let old = repo.commit(&[("b.txt", since)]);
        let head = repo.commit(&[("b.txt", now), ("more.rs", "more();\n")]);
        let change = repo.again(&base, &head, &old).await;
        change.moved(vec![settled(sites)]).await.remove(0)
    }

    fn shown(one: &Earlier) -> (Vec<String>, Vec<String>) {
        let all = |sites: &[super::super::super::finding::Site]| {
            sites.iter().map(ToString::to_string).collect()
        };
        (all(&one.finding.sites), all(&one.changed))
    }

    #[tokio::test]
    async fn lines_that_did_not_change_keep_their_finding_settled_under_new_numbers() {
        let now = format!("first\nsecond\n{}", numbered(1, 20));
        let one = look(&numbered(1, 20), &now, &["b.txt:5-7"]).await;
        assert_eq!(shown(&one), (vec!["b.txt:7-9".to_owned()], vec![]));
        assert!(one.settled());
    }

    #[tokio::test]
    async fn a_changed_line_ends_the_settling() {
        let now = numbered(1, 20).replace("line 6\n", "line six\n");
        let one = look(&numbered(1, 20), &now, &["b.txt:5-7", "b.txt:15"]).await;
        assert_eq!(
            shown(&one),
            (
                vec!["b.txt:5-7".to_owned(), "b.txt:15".to_owned()],
                vec!["b.txt:5-7".to_owned()]
            )
        );
        assert!(!one.settled());
    }

    #[tokio::test]
    async fn a_changed_line_in_a_file_git_takes_for_binary_ends_the_settling() {
        let since = format!("{}\0\n", numbered(1, 20));
        let now = since.replace("line 6\n", "line six\n");
        let one = look(&since, &now, &["b.txt:5-7"]).await;
        assert_eq!(shown(&one).1, vec!["b.txt:5-7".to_owned()]);
        assert!(!one.settled());
    }

    #[tokio::test]
    async fn a_change_beside_the_lines_is_not_a_change_to_them() {
        let now = numbered(1, 20)
            .replace("line 4\n", "line four\n")
            .replace("line 8\n", "");
        let one = look(&numbered(1, 20), &now, &["b.txt:5-7"]).await;
        assert_eq!(shown(&one), (vec!["b.txt:5-7".to_owned()], vec![]));
    }

    #[tokio::test]
    async fn lines_put_between_them_are_a_change_and_lines_put_after_them_are_not() {
        let between = numbered(1, 20).replace("line 6\n", "line 6\nnew\n");
        let one = look(&numbered(1, 20), &between, &["b.txt:5-7"]).await;
        assert!(!one.settled());
        let after = numbered(1, 20).replace("line 7\n", "line 7\nnew\n");
        let one = look(&numbered(1, 20), &after, &["b.txt:5-7"]).await;
        assert!(one.settled());
        assert_eq!(shown(&one).0, vec!["b.txt:5-7".to_owned()]);
    }

    #[tokio::test]
    async fn a_moved_file_is_followed_and_a_deleted_one_is_changed() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let old = repo.commit(&[("b.txt", &numbered(1, 30)), ("c.txt", "short\n")]);
        repo.git(&["mv", "b.txt", "d.txt"]);
        repo.git(&["rm", "--quiet", "c.txt"]);
        let now = format!("first\n{}", numbered(1, 30));
        let head = repo.commit(&[("d.txt", &now)]);
        let change = repo.again(&base, &head, &old).await;
        let kept = change.moved(vec![settled(&["b.txt:5"])]).await.remove(0);
        assert_eq!(shown(&kept), (vec!["d.txt:6".to_owned()], vec![]));
        let gone = change.moved(vec![settled(&["c.txt:1"])]).await.remove(0);
        assert!(!gone.settled());

        let wanted = BTreeSet::from(["b.txt".to_owned(), "c.txt".to_owned()]);
        let texts = change.texts(&wanted, Vec::new()).await.expect("the texts");
        assert!(
            texts.finds_removed("line 5", "b.txt:5").is_err(),
            "a line that only moved with its file is not gone"
        );
        assert_eq!(texts.finds_removed("short", "c.txt:1"), Ok(()));
    }

    #[tokio::test]
    async fn a_file_put_back_under_the_old_name_is_not_followed() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let old = repo.commit(&[("b.txt", &numbered(1, 30))]);
        repo.commit(&[("d.txt", &numbered(1, 30))]);
        let head = repo.commit(&[("b.txt", &numbered(1, 30)), ("more.rs", "more();\n")]);
        let change = repo.again(&base, &head, &old).await;
        let kept = change.moved(vec![settled(&["b.txt:5"])]).await.remove(0);
        assert_eq!(shown(&kept), (vec!["b.txt:5".to_owned()], vec![]));
    }

    #[tokio::test]
    async fn with_no_last_head_the_lines_are_taken_as_given() {
        let repo = Repo::new();
        let base = repo.head();
        repo.branch("pr");
        let head = repo.commit(&[("mine.rs", "mine();\n")]);
        let change = repo.read(&base, &head).await;
        assert!(change.moved(vec![settled(&["mine.rs:1"])]).await[0].settled());
        let lost = repo
            .again(&base, &head, "0123456789012345678901234567890123456789")
            .await;
        let one = lost.moved(vec![settled(&["mine.rs:1"])]).await.remove(0);
        assert!(!one.settled(), "nothing shows that the lines are the same");
    }
}
