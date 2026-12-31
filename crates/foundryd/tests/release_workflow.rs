use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_yaml_ng::Value;

const RELEASE: &str = include_str!("../../../.github/workflows/release.yml");
const DEP_CHECKSUM: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/scripts/release.py")
}

#[test]
fn release_workflow_gates_publish_on_verify_release_environment_and_attestations() {
    let tree: Value = serde_yaml_ng::from_str(RELEASE).unwrap();
    let jobs = tree["jobs"].as_mapping().expect("jobs mapping");

    let verify = serde_yaml_ng::to_string(&jobs[Value::from("verify")]).unwrap();
    assert!(verify.contains("git fetch --no-tags origin main"));
    assert!(
        verify.contains(
            r#"python3 .github/scripts/release.py verify-tag --tag "$TAG" --repo "$REPO""#
        )
    );

    let publish = &jobs[Value::from("publish")];
    let needs: Vec<&str> = publish["needs"]
        .as_sequence()
        .expect("publish.needs sequence")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(needs.contains(&"verify"), "publish needs verify: {needs:?}");
    assert!(needs.contains(&"build"), "publish needs build: {needs:?}");
    assert_eq!(publish["environment"].as_str(), Some("release"));

    let perms = publish["permissions"]
        .as_mapping()
        .expect("publish.permissions");
    assert_eq!(perms[Value::from("contents")].as_str(), Some("write"));
    assert_eq!(perms[Value::from("id-token")].as_str(), Some("write"));
    assert_eq!(perms[Value::from("attestations")].as_str(), Some("write"));

    for job_name in ["verify", "build"] {
        let job = &jobs[Value::from(job_name)];
        let text = serde_yaml_ng::to_string(job).unwrap();
        assert!(
            !text.contains("RELEASE_SIGNING_KEY"),
            "{job_name} must not touch RELEASE_SIGNING_KEY"
        );
        assert!(
            job.get("permissions").is_none(),
            "{job_name} inherits top-level read permissions"
        );
    }
    assert!(RELEASE.contains("actions/attest-build-provenance@"));
}

#[test]
fn no_release_job_restores_or_writes_a_cache() {
    let tree: Value = serde_yaml_ng::from_str(RELEASE).unwrap();
    let mut steps = 0;
    for (name, job) in tree["jobs"].as_mapping().unwrap() {
        let name = name.as_str().unwrap();
        for step in job["steps"].as_sequence().unwrap() {
            steps += 1;
            let uses = step["uses"].as_str().unwrap_or_default();
            assert!(!uses.contains("cache"), "{name} uses {uses}");
            assert!(
                step["with"].get("cache").is_none(),
                "{name}: {uses} restores a cache, and saves one when the job ends"
            );
        }
    }
    assert!(steps > 10, "{steps} steps read");
}

fn job_steps(job: &str) -> Vec<(String, String)> {
    let tree: Value = serde_yaml_ng::from_str(RELEASE).unwrap();
    tree["jobs"][job]["steps"]
        .as_sequence()
        .unwrap_or_else(|| panic!("{job} has steps"))
        .iter()
        .map(|step| {
            (
                step["name"].as_str().unwrap_or_default().to_string(),
                step["run"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

fn step_named(steps: &[(String, String)], name: &str) -> (usize, String) {
    let at = steps
        .iter()
        .position(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("a step named {name}"));
    (at, steps[at].1.clone())
}

#[test]
fn release_build_checks_both_binaries_their_arch_and_the_embedded_web_ui() {
    let build = job_steps("build");
    let (web_at, web) = step_named(
        &build,
        "Build web UI and install Rust toolchain in parallel",
    );
    let (pack_at, pack) = step_named(&build, "Build, verify binaries, and pack");

    assert!(web_at < pack_at);
    assert!(web.contains(r#"[ -z "$script" ] || [ ! -s "web/dist/$script" ]"#));
    assert!(web.contains(r#"echo "WEB_SCRIPT=$script" >> "$GITHUB_ENV""#));

    let after_build = pack
        .split_once("cargo build --release --locked -p foundryd -p foundry-holder")
        .expect("the pack step builds both binaries")
        .1;
    let (checks, packed) = after_build
        .split_once("tar -czf")
        .expect("the pack step packs the archive");
    for check in [
        r#"[ ! -f "$bin" ] || [ ! -x "$bin" ]"#,
        r#"[ "$printed" != "foundryd ${TAG#v}" ]"#,
        r#"[ "$holder_printed" != "foundry-holder ${TAG#v}" ]"#,
        r#"actual_arch=$(lipo -archs "$bin")"#,
        r#"[ "$actual_arch" != "$ARCH" ]"#,
        r#"desc=$(file -b "$bin")"#,
        r#"grep -Fq "$ARCH""#,
        r#"[ -z "$WEB_SCRIPT" ] || ! grep -aFq "$WEB_SCRIPT" "$daemon""#,
    ] {
        assert!(
            checks.contains(check),
            "before it packs, build runs {check}"
        );
    }
    assert_eq!(checks.matches("exit 1").count(), 6);
    assert!(
        packed.contains(r#"sha256sum "foundryd-$NAME.tar.gz" > "foundryd-$NAME.tar.gz.sha256""#)
    );
    assert!(
        packed
            .contains(r#"shasum -a 256 "foundryd-$NAME.tar.gz" > "foundryd-$NAME.tar.gz.sha256""#)
    );
}

#[test]
fn publish_checks_digests_before_it_signs_and_entry_modes_before_it_publishes() {
    let publish = job_steps("publish");
    let (digests_at, digests) = step_named(&publish, "Verify archive digests from build jobs");
    let (sign_at, _) = step_named(&publish, "Sign every archive");
    let (check_at, check) = step_named(&publish, "Check every archive and signature");
    let (attest_at, _) = step_named(&publish, "Attest build provenance");
    let (publish_at, publish_run) = step_named(&publish, "Publish");

    assert!(digests_at < sign_at);
    assert!(sign_at < check_at);
    assert!(check_at < attest_at);
    assert!(attest_at < publish_at);
    assert!(publish_run.contains("gh release create"));

    assert!(
        digests.contains("for name in aarch64-macos x86_64-macos aarch64-linux x86_64-linux; do")
    );
    assert!(digests.contains(r#"[ ! -f "$sum_file" ]"#));
    assert!(digests.contains(r#"(cd dist && sha256sum -c "foundryd-$name.tar.gz.sha256")"#));
    assert_eq!(digests.matches("exit 1").count(), 1);

    assert!(check.contains(r#"bad_modes=$(tar -tzvf "$archive" | grep -Ev '^-rwx' || true)"#));
    let after_modes = check.split_once("bad_modes=").unwrap().1;
    assert!(after_modes.contains(r#"[ -n "$bad_modes" ]"#));
    assert!(after_modes.contains("exit 1"));
}

fn publish_with_gh(gh: &str) -> (bool, String) {
    let (_, run) = step_named(&job_steps("publish"), "Publish");
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("gh.log");
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/asset"), "a").unwrap();
    fs::write(dir.path().join("SHA256SUMS.txt"), "sum\n").unwrap();
    fs::write(dir.path().join("gh"), gh).unwrap();
    fs::set_permissions(dir.path().join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    let out = Command::new("bash")
        .args(["-e", "-c", &run])
        .current_dir(dir.path())
        .env("PATH", path)
        .env("GH_LOG", &log)
        .env("TAG", "v1.3.0")
        .env("GITHUB_REPOSITORY", "o/r")
        .env("RUNNER_TEMP", dir.path())
        .env("GITHUB_STEP_SUMMARY", dir.path().join("summary"))
        .output()
        .expect("bash runs the publish step");
    (
        out.status.success(),
        fs::read_to_string(&log).unwrap_or_default(),
    )
}

#[test]
fn publish_starts_the_notes_at_the_last_published_release() {
    let (ok, gh) = publish_with_gh(
        "#!/bin/sh\necho \"$@\" >> \"$GH_LOG\"\n[ \"$2\" != view ] || echo v1.2.0\n",
    );
    assert!(ok, "{gh}");
    let create = gh
        .lines()
        .find(|line| line.starts_with("release create v1.3.0 "))
        .expect("the step creates the release");
    assert!(
        create.contains("--generate-notes --notes-start-tag v1.2.0"),
        "{create}"
    );
}

#[test]
fn publish_creates_nothing_when_it_cannot_read_the_last_published_release() {
    let (ok, gh) =
        publish_with_gh("#!/bin/sh\necho \"$@\" >> \"$GH_LOG\"\n[ \"$2\" != view ] || exit 1\n");
    assert!(!ok);
    assert!(!gh.contains("release create"), "{gh}");
}

const KEY_LINE: &str = "const RELEASE_KEY_HEX: &str = \"1111111111111111111111111111111111111111111111111111111111111111\";\n";

fn cargo_toml(version: &str) -> String {
    format!(
        "[workspace]\nmembers = [\"crates/foundryd\"]\n\n[workspace.package]\nversion = \"{version}\"\nedition = \"2024\"\n\n[workspace.dependencies]\ndep = \"0.1.0\"\n\n[profile.release]\nopt-level = 3\n"
    )
}

fn cargo_lock(version: &str) -> String {
    format!(
        "version = 4\n\n[[package]]\nname = \"dep\"\nversion = \"0.1.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{DEP_CHECKSUM}\"\n\n[[package]]\nname = \"foundry-holder\"\nversion = \"{version}\"\n\n[[package]]\nname = \"foundryd\"\nversion = \"{version}\"\ndependencies = [\n \"dep\",\n]\n"
    )
}

struct Tagged {
    dir: tempfile::TempDir,
    main: String,
}

struct Verdict {
    ok: bool,
    said: String,
    gh: String,
}

impl Tagged {
    fn on_main_at(version: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut repo = Tagged {
            dir,
            main: String::new(),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write("Cargo.toml", &cargo_toml(version));
        repo.write("Cargo.lock", &cargo_lock(version));
        repo.write("crates/foundryd/src/update.rs", KEY_LINE);
        repo.write("crates/foundryd/src/main.rs", "fn main() {}\n");
        repo.main = repo.commit();
        repo.main_is(&repo.main.clone());
        repo.git(&["checkout", "-q", "--detach"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(self.dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "c"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn main_is(&self, sha: &str) {
        self.git(&["update-ref", "refs/remotes/origin/main", sha]);
    }

    fn bump_to(&self, version: &str) {
        self.write("Cargo.toml", &cargo_toml(version));
        self.write("Cargo.lock", &cargo_lock(version));
    }

    fn verify(&self, tag: &str) -> Verdict {
        self.verify_with(tag, "1", "1")
    }

    fn verify_with(&self, tag: &str, release_view_exit: &str, green_runs: &str) -> Verdict {
        let bin = self.dir.path().join(".git/fake-bin");
        let log = self.dir.path().join(".git/gh.log");
        fs::create_dir_all(&bin).unwrap();
        let _ = fs::remove_file(&log);
        fs::write(
            bin.join("gh"),
            "#!/bin/sh\necho \"$@\" >> \"$GH_LOG\"\ncase \"$1\" in\n  release) exit \"$GH_RELEASE_VIEW_EXIT\" ;;\n  api) echo \"$GH_GREEN_RUNS\" ;;\nesac\n",
        )
        .unwrap();
        fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = Command::new("python3")
            .arg(script())
            .args(["verify-tag", "--tag", tag, "--repo", "o/r"])
            .current_dir(self.dir.path())
            .env("PATH", path)
            .env("GH_LOG", &log)
            .env("GH_RELEASE_VIEW_EXIT", release_view_exit)
            .env("GH_GREEN_RUNS", green_runs)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("python3 runs release.py");
        Verdict {
            ok: out.status.success(),
            said: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            gh: fs::read_to_string(&log).unwrap_or_default(),
        }
    }
}

fn refused(verdict: &Verdict, why: &str) {
    assert!(!verdict.ok, "passed: {}", verdict.said);
    assert!(verdict.said.contains(why), "{}", verdict.said);
}

#[test]
fn verify_tag_passes_a_tag_on_main_and_asks_for_that_commits_green_run() {
    let repo = Tagged::on_main_at("1.2.3");

    let verdict = repo.verify("v1.2.3");

    assert!(verdict.ok, "{}", verdict.said);
    assert!(verdict.gh.contains("release view v1.2.3 --repo o/r"));
    assert!(
        verdict.gh.contains(&format!(
            "repos/o/r/actions/workflows/check.yml/runs?branch=main&event=push&head_sha={}&status=completed",
            repo.main
        )),
        "{}",
        verdict.gh
    );
}

#[test]
fn verify_tag_passes_a_version_only_child_of_main_and_asks_for_the_parents_green_run() {
    let repo = Tagged::on_main_at("1.2.3");
    repo.bump_to("1.2.4");
    let head = repo.commit();

    let verdict = repo.verify("v1.2.4");

    assert!(verdict.ok, "{}", verdict.said);
    assert!(
        verdict.gh.contains(&format!("head_sha={}&", repo.main)),
        "{}",
        verdict.gh
    );
    assert!(!verdict.gh.contains(&head), "{}", verdict.gh);
}

#[test]
fn verify_tag_refuses_a_tag_that_is_not_strict_semver_or_not_the_cargo_version() {
    let repo = Tagged::on_main_at("1.2.3");

    for tag in ["1.2.3", "v1.2", "v1.2.3-rc1", "v01.2.3", "v1.2.3\n"] {
        refused(&repo.verify(tag), "is not strict semver vX.Y.Z");
    }
    refused(
        &repo.verify("v1.2.4"),
        "tag v1.2.4 does not match Cargo.toml version '1.2.3'",
    );
}

#[test]
fn verify_tag_refuses_a_cargo_lock_whose_workspace_version_is_not_the_tags() {
    let repo = Tagged::on_main_at("1.2.3");
    repo.write("Cargo.toml", &cargo_toml("1.2.4"));
    repo.commit();

    refused(
        &repo.verify("v1.2.4"),
        "Cargo.lock package foundry-holder has version '1.2.3', expected '1.2.4'",
    );
}

#[test]
fn verify_tag_refuses_a_tag_that_already_has_a_release_or_whose_base_has_no_green_run() {
    let repo = Tagged::on_main_at("1.2.3");

    refused(
        &repo.verify_with("v1.2.3", "0", "1"),
        "a GitHub Release already exists for tag v1.2.3",
    );
    for green in ["0", "", "not a number"] {
        refused(
            &repo.verify_with("v1.2.3", "1", green),
            "has no green check.yml push run",
        );
    }
}

#[test]
fn verify_tag_refuses_a_child_of_main_that_changes_more_than_the_versions() {
    let lock = cargo_lock("1.2.4");
    let toml = cargo_toml("1.2.4");
    let cases = [
        (
            "Cargo.lock",
            lock.replace("version = \"0.1.0\"", "version = \"0.1.1\""),
            "Cargo.lock diff modifies third-party dependencies",
        ),
        (
            "Cargo.lock",
            lock.replace(" \"dep\",\n", " \"dep\",\n \"foundry-holder\",\n"),
            "Cargo.lock workspace package foundryd changed more than version",
        ),
        (
            "Cargo.lock",
            format!("{lock}\n[[package]]\nname = \"zz\"\nversion = \"1.2.4\"\n"),
            "Cargo.lock diff changes the workspace packages",
        ),
        (
            "Cargo.toml",
            toml.replace("opt-level = 3", "opt-level = 0"),
            "Cargo.toml diff changes more than [workspace.package].version",
        ),
        (
            "Cargo.toml",
            toml.replace("dep = \"0.1.0\"", "dep = \"0.1.1\""),
            "Cargo.toml diff changes more than [workspace.package].version",
        ),
        (
            "crates/foundryd/src/main.rs",
            "fn main() { loop {} }\n".to_string(),
            "changed files other than Cargo.toml and Cargo.lock",
        ),
    ];

    for (file, text, why) in cases {
        assert_ne!(text, lock);
        assert_ne!(text, toml);
        let repo = Tagged::on_main_at("1.2.3");
        repo.bump_to("1.2.4");
        repo.write(file, &text);
        repo.commit();

        refused(&repo.verify("v1.2.4"), why);
    }
}

#[test]
fn verify_tag_refuses_a_merge_commit_and_a_child_whose_parent_is_not_on_main() {
    let repo = Tagged::on_main_at("1.2.3");
    repo.bump_to("1.2.4");
    let child = repo.commit();
    let merge = repo.git(&[
        "commit-tree",
        "HEAD^{tree}",
        "-p",
        &repo.main,
        "-p",
        &child,
        "-m",
        "merge",
    ]);
    repo.git(&["checkout", "-q", "--detach", &merge]);
    refused(
        &repo.verify("v1.2.4"),
        "is not on main and is not a single-parent child of main",
    );

    repo.git(&["checkout", "-q", "--detach", &child]);
    repo.bump_to("1.2.5");
    repo.commit();
    refused(
        &repo.verify("v1.2.5"),
        &format!("tagged commit parent {child} is not an ancestor of origin/main"),
    );
}

#[test]
fn verify_tag_refuses_a_release_key_that_is_not_the_one_on_main() {
    let repo = Tagged::on_main_at("1.2.3");
    let tagged = repo.main.clone();
    repo.write("crates/foundryd/src/update.rs", &KEY_LINE.replace('1', "2"));
    let rotated = repo.commit();
    repo.main_is(&rotated);
    repo.git(&["checkout", "-q", "--detach", &tagged]);

    refused(
        &repo.verify("v1.2.3"),
        "RELEASE_KEY_HEX on tag does not match origin/main",
    );

    repo.git(&["checkout", "-q", "--detach", &rotated]);
    assert!(repo.verify("v1.2.3").ok);
}
