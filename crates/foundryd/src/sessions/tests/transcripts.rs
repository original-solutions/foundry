use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::*;

const SESSION: &str = "0c8f1f0e-6f0a-4a57-9f0e-3f6a3f1b2c4d";
const ANOTHER: &str = "9d1b7c52-11aa-4c0e-8a55-77e0a1c2d3e4";

struct Folder {
    _dir: tempfile::TempDir,
    base: PathBuf,
    projects: PathBuf,
}

impl Folder {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let projects = base.join("config/projects");
        std::fs::create_dir_all(projects.join("-work-demo")).unwrap();
        Self {
            _dir: dir,
            base,
            projects,
        }
    }

    fn named(&self, session: &str) -> PathBuf {
        self.projects.join(format!("-work-demo/{session}.jsonl"))
    }

    fn remove(&self, path: &Path) -> Result<Removed, Left> {
        remove(&self.projects, path, SESSION)
    }
}

fn says(session: &str) -> String {
    format!(
        "{{\"type\":\"summary\",\"leafUuid\":\"x\"}}\nnot json\n{{\"type\":\"user\",\"sessionId\":\"{session}\"}}\n"
    )
}

fn write(path: &Path, session: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, says(session)).unwrap();
}

#[test]
fn the_sessions_own_plain_file_is_deleted_and_its_neighbours_stay() {
    let folder = Folder::new();
    let (own, other) = (folder.named(SESSION), folder.named(ANOTHER));
    write(&own, SESSION);
    write(&other, ANOTHER);
    let saved = own.with_extension("").join("tool-results/1.txt");
    write(&saved, SESSION);

    assert_eq!(folder.remove(&own), Ok(Removed::Gone));

    assert!(!own.exists());
    assert!(other.exists());
    assert!(saved.exists());
}

#[test]
fn a_transcript_or_folder_that_is_gone_is_nothing_to_delete() {
    let folder = Folder::new();
    assert_eq!(folder.remove(&folder.named(SESSION)), Ok(Removed::NotThere));
    let no_project = folder.projects.join(format!("-gone/{SESSION}.jsonl"));
    assert_eq!(folder.remove(&no_project), Ok(Removed::NotThere));
    let nowhere = folder.base.join("none");
    assert_eq!(
        remove(&nowhere, &nowhere.join("a/b.jsonl"), SESSION),
        Ok(Removed::NotThere)
    );
}

#[test]
fn a_symlink_is_left_and_so_is_what_it_points_at() {
    let folder = Folder::new();
    let target = folder.base.join("kept.jsonl");
    write(&target, SESSION);
    let link = folder.named(SESSION);
    symlink(&target, &link).unwrap();

    assert_eq!(folder.remove(&link), Err(Left::Linked));

    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert!(target.exists());
}

#[test]
fn a_file_under_a_linked_project_folder_is_left() {
    let folder = Folder::new();
    let elsewhere = folder.base.join("elsewhere");
    let target = elsewhere.join(format!("{SESSION}.jsonl"));
    write(&target, SESSION);
    symlink(&elsewhere, folder.projects.join("-linked")).unwrap();
    let through = folder.projects.join(format!("-linked/{SESSION}.jsonl"));
    assert!(through.exists());

    assert_eq!(folder.remove(&through), Err(Left::Linked));

    assert!(target.exists());
}

#[test]
fn claude_codes_folder_itself_may_be_a_link() {
    let folder = Folder::new();
    let own = folder.named(SESSION);
    write(&own, SESSION);
    let linked = folder.base.join("linked-projects");
    symlink(&folder.projects, &linked).unwrap();

    let through = linked.join(format!("-work-demo/{SESSION}.jsonl"));
    assert_eq!(remove(&linked, &through, SESSION), Ok(Removed::Gone));
    assert!(!own.exists());

    write(&own, SESSION);
    assert_eq!(remove(&linked, &own, SESSION), Ok(Removed::Gone));
    assert!(!own.exists());
}

#[test]
fn a_path_outside_the_folder_is_left() {
    let folder = Folder::new();
    let name = format!("{SESSION}.jsonl");
    let outside = [
        folder.base.join("config").join(&name),
        folder.base.join("config/projects-2/-work-demo").join(&name),
        folder.projects.join(&name),
        folder.projects.join("-work-demo/subagents").join(&name),
    ];
    for path in &outside {
        write(path, SESSION);
        assert_eq!(folder.remove(path), Err(Left::Outside), "{path:?}");
        assert!(path.exists());
    }
    let climbs = folder.projects.join("-work-demo/../..").join(&name);
    assert!(climbs.exists());
    assert_eq!(folder.remove(&climbs), Err(Left::Outside));
    assert!(climbs.exists());
    assert_eq!(folder.remove(Path::new(&name)), Err(Left::Outside));
}

#[test]
fn a_file_with_another_sessions_id_is_left_by_name_and_by_content() {
    let folder = Folder::new();
    let named = folder.named(ANOTHER);
    write(&named, SESSION);
    assert_eq!(folder.remove(&named), Err(Left::AnotherSession));
    assert!(named.exists());

    let own = folder.named(SESSION);
    write(&own, ANOTHER);
    assert_eq!(folder.remove(&own), Err(Left::AnotherSession));
    std::fs::write(&own, "{\"type\":\"summary\"}\n").unwrap();
    assert_eq!(folder.remove(&own), Err(Left::AnotherSession));
    assert!(own.exists());
}

#[test]
fn a_hard_link_a_folder_and_a_pipe_are_left() {
    let folder = Folder::new();
    let own = folder.named(SESSION);
    let twin = folder.base.join("twin.jsonl");
    write(&twin, SESSION);
    std::fs::hard_link(&twin, &own).unwrap();
    assert_eq!(folder.remove(&own), Err(Left::NotAPlainFile));
    assert!(own.exists());

    std::fs::remove_file(&own).unwrap();
    std::fs::create_dir(&own).unwrap();
    assert_eq!(folder.remove(&own), Err(Left::NotAPlainFile));
    assert!(own.is_dir());

    std::fs::remove_dir(&own).unwrap();
    nix::unistd::mkfifo(&own, Mode::S_IRWXU).unwrap();
    assert_eq!(folder.remove(&own), Err(Left::NotAPlainFile));
    assert!(own.symlink_metadata().is_ok());
}

#[test]
fn a_file_swapped_after_it_was_checked_is_left() {
    let folder = Folder::new();
    let own = folder.named(SESSION);
    write(&own, SESSION);
    let read = nix::sys::stat::stat(&own).unwrap();
    let swapped = folder.named(ANOTHER);
    write(&swapped, ANOTHER);
    std::fs::rename(&swapped, &own).unwrap();
    let project = File::open(own.parent().unwrap()).unwrap();

    assert_eq!(
        unlink_same(&project, own.file_name().unwrap(), &read),
        Err(Left::Changed)
    );

    assert_eq!(std::fs::read_to_string(&own).unwrap(), says(ANOTHER));
}
