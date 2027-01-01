use std::process::{Child, Command};

use super::*;

const COMPILER: &str = r#"#!/bin/bash
echo "starts $WHO" >> "$BENCH/log"
echo 0 > "$FOUNDRY_HOLD_MACHINE/used.$$"
while [ -d "$BENCH" ] && [ ! -e "$BENCH/$WHO.go" ]; do sleep 0.02; done
echo "ends $WHO" >> "$BENCH/log"
"#;

const AGENT: &str = r#"export BENCH="$1" FOUNDRY_HOME="$2"
export FOUNDRY_HOLD_MACHINE="$BENCH/machine" WHO="${WHO:-$FOUNDRY_PLACE}"
export CARGO_MANIFEST_DIR="$BENCH/$WHO"
mkdir -p "$CARGO_MANIFEST_DIR" && cd "$CARGO_MANIFEST_DIR" && : > lib.rs
"$RUSTC_WRAPPER" "$BENCH/rustc" --crate-name "$WHO" lib.rs
"#;

struct Ends(Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Bench {
    bench: TempDir,
    home: PathBuf,
}

impl Bench {
    fn beside(home: &Path) -> Self {
        let bench = tempfile::tempdir().unwrap();
        let machine = bench.path().join("machine");
        std::fs::create_dir(&machine).unwrap();
        for name in ["total", "available"] {
            std::fs::write(machine.join(name), (32_u64 << 30).to_string()).unwrap();
        }
        let compiler = bench.path().join("rustc");
        std::fs::write(&compiler, COMPILER).unwrap();
        std::fs::set_permissions(&compiler, std::fs::Permissions::from_mode(0o755)).unwrap();
        let copy = crate::home::hold_copy(home);
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(built("foundryd"), &copy).unwrap();
        Self {
            bench,
            home: home.to_path_buf(),
        }
    }

    fn agent(&self) -> Vec<String> {
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        let (bench, home) = (text(self.bench.path()), text(&self.home));
        vec![
            "bash".into(),
            "-c".into(),
            AGENT.into(),
            "sh".into(),
            bench,
            home,
        ]
    }

    fn compiles_first(&self) -> Ends {
        let agent = self.agent();
        let first = Command::new(&agent[0])
            .args(&agent[1..])
            .env("WHO", "first")
            .env("RUSTC_WRAPPER", crate::home::hold_copy(&self.home))
            .spawn();
        Ends(first.unwrap())
    }

    fn let_end(&self, who: &str) {
        std::fs::write(self.bench.path().join(format!("{who}.go")), "").unwrap();
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.bench.path().join("log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    async fn until_it_logs(&self, line: &str) {
        until(line, || self.log().iter().any(|said| said == line)).await;
    }

    async fn until_waiting(&self, compiles: u32) {
        until(&format!("{compiles} compiles to wait"), || {
            crate::capacity::waiting(&self.home).compiles == compiles
        })
        .await;
    }
}

#[tokio::test]
async fn a_persons_compile_goes_before_a_factory_sessions_that_waited_longer() {
    let f = Fx::new("- wait_input\n").await;
    let bench = Bench::beside(f.data.path());
    let config = Config {
        claude: bench.agent(),
        ..f.config.clone()
    };
    let sessions = f.again_with(Some(f.secrets.clone()), config);
    sessions.set_inherited(&[("HOME", f.git_home.path().to_str().unwrap())]);

    let first = bench.compiles_first();
    bench.until_it_logs("starts first").await;

    let start = f.start_for(ProjectId::random());
    sessions
        .start_factory(WorkspaceId::random(), f.worktree.path(), start, f.line())
        .await
        .unwrap();
    bench.until_waiting(1).await;
    sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();
    bench.until_waiting(2).await;
    assert_eq!(bench.log(), ["starts first"]);

    bench.let_end("first");
    bench.until_it_logs("starts person").await;
    bench.let_end("person");
    bench.until_it_logs("starts other").await;
    bench.let_end("other");
    bench.until_it_logs("ends other").await;
    drop(first);
    assert_eq!(
        bench.log(),
        [
            "starts first",
            "ends first",
            "starts person",
            "ends person",
            "starts other",
            "ends other",
        ]
    );
}
