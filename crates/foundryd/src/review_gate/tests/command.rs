use std::path::Path;

use clap::Parser;
use foundry_proto::ids::ProjectId;
use foundry_proto::settings::Project;

use super::super::command::{TryArgs, asked, project, unanswered};
use super::patch::git_in;

#[derive(Parser)]
struct Line {
    #[command(flatten)]
    args: TryArgs,
}

fn args(words: &[&str]) -> TryArgs {
    Line::try_parse_from([&["try"], words].concat())
        .map(|line| line.args)
        .unwrap_or_else(|error| panic!("{error}"))
}

fn id() -> ProjectId {
    ProjectId(uuid::Uuid::new_v4())
}

fn a_project(name: &str, repo: &str) -> Project {
    Project {
        id: id(),
        name: name.to_owned(),
        repo: repo.to_owned(),
        login: None,
    }
}

fn repo() -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    git_in(dir.path(), &["init", "--quiet"]);
    let save = |text: &str| {
        std::fs::write(dir.path().join("a.txt"), text).unwrap();
        git_in(dir.path(), &["add", "a.txt"]);
        git_in(dir.path(), &["commit", "--quiet", "--message", "a change"]);
        git_in(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned()
    };
    let base = save("one\n");
    let head = save("two\n");
    (dir, base, head)
}

fn in_repo(dir: &Path, more: &[&str]) -> TryArgs {
    let folder = dir.to_str().unwrap();
    args(&[&["--project", "p", "--repo", folder], more].concat())
}

#[test]
fn a_project_is_found_by_its_name_its_repository_or_its_id() {
    let projects = [
        a_project("one", "https://github.com/Acme/One.git"),
        a_project("two", "https://github.com/acme/two"),
    ];
    for named in ["one", "acme/one", "https://github.com/acme/one.git"] {
        assert_eq!(project(&projects, named), Ok(projects[0].id), "{named}");
    }
    let by_id = projects[1].id.to_string();
    assert_eq!(project(&projects, &by_id), Ok(projects[1].id));
    assert!(project(&projects, "three").unwrap_err().contains("three"));
}

#[test]
fn a_name_two_projects_have_is_not_guessed() {
    let projects = [
        a_project("one", "https://github.com/a/app"),
        a_project("two", "https://github.com/b/app"),
    ];
    let why = project(&projects, "app").unwrap_err();
    assert!(why.contains("more than one"), "{why}");
}

#[test]
fn names_of_commits_become_their_ids_and_the_files_are_read() {
    let (dir, base, head) = repo();
    let file = |name: &str, text: &str| {
        let at = dir.path().join(name);
        std::fs::write(&at, text).unwrap();
        at.to_str().unwrap().to_owned()
    };
    let text = file("text.md", "A title\n\nA body");
    let issue = file("issue.md", "what was asked");
    let (one, two) = (file("c1.md", "first"), file("c2.md", "second"));
    let findings = file(
        "findings.json",
        r#"[{"id":"f1","state":"open","title":"t","scenario":"s","severity":"action","sites":["a.txt:1"]}]"#,
    );
    let project = id();
    let args = in_repo(
        dir.path(),
        &[
            "--base",
            "HEAD~1",
            "--head",
            "HEAD",
            "--since",
            "HEAD~1",
            "--text",
            &text,
            "--issue",
            &issue,
            "--comments",
            &one,
            &two,
            "--findings",
            &findings,
            "--persona",
            "security",
            "reliability",
        ],
    );
    let asked = asked(&args, project).unwrap();
    assert_eq!(asked.project, project);
    assert_eq!((&asked.base, &asked.head), (&base, &head));
    assert_eq!(asked.since.as_ref(), Some(&base));
    assert!(asked.checkout.is_absolute(), "{:?}", asked.checkout);
    assert!(asked.checkout.join("objects").is_dir());
    assert_eq!(asked.text, "A title\n\nA body");
    assert_eq!(asked.issue, "what was asked");
    assert_eq!(asked.comments, ["first", "second"]);
    assert_eq!(asked.earlier[0].id, "f1");
    assert_eq!(asked.personas, ["security", "reliability"]);
}

#[test]
fn a_review_is_of_the_pull_request_named_or_of_none() {
    let (dir, ..) = repo();
    let commits = ["--base", "HEAD~1", "--head", "HEAD"];
    let none = in_repo(dir.path(), &commits);
    assert_eq!(asked(&none, id()).unwrap().pull_request, None);
    let named = [&commits[..], &["--pull-request", "7"]].concat();
    let named = in_repo(dir.path(), &named);
    assert_eq!(asked(&named, id()).unwrap().pull_request, Some(7));
}

#[test]
fn a_name_that_is_no_commit_is_refused_by_name() {
    let (dir, ..) = repo();
    for wrong in ["nowhere", "--all", "HEAD:a.txt"] {
        let args = in_repo(
            dir.path(),
            &["--base", "HEAD~1", &format!("--head={wrong}")],
        );
        let why = asked(&args, id()).unwrap_err();
        assert!(why.contains(wrong), "{why}");
    }
}

#[test]
fn a_folder_that_is_no_repository_and_a_file_that_is_missing_are_named() {
    let empty = tempfile::tempdir().unwrap();
    let args = in_repo(empty.path(), &["--base", "a", "--head", "b"]);
    let why = asked(&args, id()).unwrap_err();
    assert!(why.contains("not a git repository"), "{why}");
    let (dir, ..) = repo();
    let args = in_repo(
        dir.path(),
        &[
            "--base",
            "HEAD",
            "--head",
            "HEAD",
            "--issue",
            "/nowhere/i.md",
        ],
    );
    let why = asked(&args, id()).unwrap_err();
    assert!(why.contains("/nowhere/i.md"), "{why}");
}

#[test]
fn a_start_that_takes_too_long_says_what_the_daemon_may_still_be_doing() {
    let late = || ureq::Error::Timeout(ureq::Timeout::Global);
    let starting = unanswered(7, "http://x/tries", true, &late());
    for part in ["10 minutes", "may still be", "archives", "starts no review"] {
        assert!(starting.contains(part), "{part}: {starting}");
    }
    let looking = unanswered(7, "http://x/tries", false, &late());
    assert!(
        looking.starts_with("cannot read http://x/tries: "),
        "{looking}"
    );
    let refused = ureq::Error::Io(std::io::ErrorKind::ConnectionRefused.into());
    for error in [refused, ureq::Error::ConnectionFailed] {
        let why = unanswered(7, "http://x/tries", true, &error);
        assert_eq!(why, "no daemon is running on 127.0.0.1:7");
    }
}
