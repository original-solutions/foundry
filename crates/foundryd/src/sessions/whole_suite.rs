use std::collections::VecDeque;

pub(super) const REFUSED: &str = "This session does not run the whole suite: it runs outside the session after you push. Run only the tests that cover what you changed, with `-p <crate> -E 'test(<name>)'`.";

const RESERVED: [&str; 9] = [
    "do", "then", "else", "elif", "if", "while", "until", "!", "{",
];

const SHELLS: [&str; 4] = ["bash", "sh", "zsh", "dash"];

struct Wrapper {
    name: &'static str,
    valued: &'static [&'static str],
    operands: usize,
}

const WRAPPERS: [Wrapper; 10] = [
    Wrapper {
        name: "nohup",
        valued: &[],
        operands: 0,
    },
    Wrapper {
        name: "time",
        valued: &["-f", "-o", "--format", "--output"],
        operands: 0,
    },
    Wrapper {
        name: "nice",
        valued: &["-n", "--adjustment"],
        operands: 0,
    },
    Wrapper {
        name: "env",
        valued: &["-u", "--unset", "-C", "--chdir"],
        operands: 0,
    },
    Wrapper {
        name: "timeout",
        valued: &["-s", "--signal", "-k", "--kill-after"],
        operands: 1,
    },
    Wrapper {
        name: "setsid",
        valued: &[],
        operands: 0,
    },
    Wrapper {
        name: "stdbuf",
        valued: &["-i", "-o", "-e", "--input", "--output", "--error"],
        operands: 0,
    },
    Wrapper {
        name: "ionice",
        valued: &["-c", "-n", "--class", "--classdata"],
        operands: 0,
    },
    Wrapper {
        name: "command",
        valued: &[],
        operands: 0,
    },
    Wrapper {
        name: "exec",
        valued: &["-a"],
        operands: 0,
    },
];

const VALUED: [&str; 60] = [
    "--archive-file",
    "--archive-format",
    "--artifact-dir",
    "--bench",
    "--bin",
    "--binaries-metadata",
    "--build-dir-remap",
    "--build-jobs",
    "--cargo-message-format",
    "--cargo-metadata",
    "--cargo-profile",
    "--color",
    "--config",
    "--config-file",
    "--debugger",
    "--example",
    "--exclude",
    "--extract-to",
    "--failure-output",
    "--features",
    "--final-status-level",
    "--flaky-result",
    "--jobs",
    "--lockfile-path",
    "--manifest-path",
    "--max-fail",
    "--max-progress-running",
    "--message-format",
    "--message-format-version",
    "--no-tests",
    "--partition",
    "--platform-filter",
    "--profile",
    "--retries",
    "--run-ignored",
    "--show-progress",
    "--status-level",
    "--stress-count",
    "--stress-duration",
    "--success-output",
    "--target",
    "--target-dir",
    "--target-dir-remap",
    "--test",
    "--test-threads",
    "--tool-config-file",
    "--tracer",
    "--user-config-file",
    "--workspace-remap",
    "-C",
    "-E",
    "-F",
    "-P",
    "-Z",
    "-j",
    "-m",
    "-p",
    "--package",
    "--filterset",
    "--filter-expr",
];

pub(super) fn runs_it(command: &str) -> bool {
    simple_commands(command)
        .iter()
        .any(|words| whole_suite(words))
}

fn whole_suite(words: &[String]) -> bool {
    let words = unwrapped(words);
    let Some((program, rest)) = words.split_first() else {
        return false;
    };
    match file_name(program) {
        "cargo" => cargo_runs_it(rest),
        shell if SHELLS.contains(&shell) => shell_text(rest).is_some_and(runs_it),
        _ => false,
    }
}

fn unwrapped(mut words: &[String]) -> &[String] {
    loop {
        while let Some((first, rest)) = words.split_first()
            && (RESERVED.contains(&first.as_str()) || assigns(first))
        {
            words = rest;
        }
        let Some((first, rest)) = words.split_first() else {
            return words;
        };
        let Some(wrapper) = WRAPPERS.iter().find(|w| w.name == file_name(first)) else {
            return words;
        };
        words = after_options(rest, wrapper.valued);
        words = words.get(wrapper.operands..).unwrap_or_default();
    }
}

fn after_options<'a>(mut words: &'a [String], valued: &[&str]) -> &'a [String] {
    while let Some((option, rest)) = words.split_first()
        && option.starts_with('-')
    {
        words = match valued.contains(&option.as_str()) {
            true => rest.get(1..).unwrap_or_default(),
            false => rest,
        };
    }
    words
}

fn file_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

fn assigns(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn shell_text(args: &[String]) -> Option<&str> {
    let reads_text = |arg: &String| {
        arg.strip_prefix('-')
            .is_some_and(|flags| !flags.starts_with('-') && flags.contains('c'))
    };
    let option = args.iter().position(reads_text)?;
    args[option + 1..]
        .iter()
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str)
}

fn cargo_runs_it(args: &[String]) -> bool {
    let mut flags = Vec::new();
    let mut plain = Vec::new();
    let mut args = args
        .iter()
        .map(String::as_str)
        .skip_while(|arg| arg.starts_with('+'))
        .take_while(|arg| *arg != "--");
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            plain.push(arg);
            continue;
        }
        flags.push(arg);
        if VALUED.contains(&arg) {
            args.next();
        }
    }
    let names_no_test = matches!(plain[..], ["nextest", "run" | "r"] | ["test" | "t"]);
    let every_member = flags.iter().any(|f| matches!(*f, "--workspace" | "--all"));
    names_no_test
        && !flags.iter().any(|f| narrows(f) || runs_no_test(f))
        && (every_member || !flags.iter().any(|f| picks_one(f)))
}

fn name_of(flag: &str) -> &str {
    flag.split_once('=').map_or(flag, |(name, _)| name)
}

fn picks_one(flag: &str) -> bool {
    matches!(name_of(flag), "--test" | "--bin" | "--example" | "--bench")
}

fn narrows(flag: &str) -> bool {
    matches!(name_of(flag), "--filterset" | "--filter-expr" | "--package")
        || flag.starts_with("-E")
        || flag.starts_with("-p")
}

fn runs_no_test(flag: &str) -> bool {
    matches!(flag, "--no-run" | "--doc" | "--help" | "-h")
}

fn simple_commands(command: &str) -> Vec<Vec<String>> {
    let mut reader = Reader {
        text: command.chars().collect(),
        at: 0,
        frames: vec![Frame::closed_by(None)],
        heredocs: VecDeque::new(),
        commands: Vec::new(),
    };
    while let Some(c) = reader.take() {
        match reader.frame().quoted {
            true => reader.quoted(c),
            false => reader.plain(c),
        }
    }
    while !reader.frames.is_empty() {
        reader.close_frame();
    }
    reader.commands
}

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Word,
    Dropped,
    Delimiter { tabs: bool },
}

struct Frame {
    closes: Option<char>,
    quoted: bool,
    sums: bool,
    words: Vec<String>,
    word: Option<String>,
    next: Next,
}

impl Frame {
    fn closed_by(closes: Option<char>) -> Self {
        Self {
            closes,
            quoted: false,
            sums: false,
            words: Vec::new(),
            word: None,
            next: Next::Word,
        }
    }

    fn word(&mut self) -> &mut String {
        self.word.get_or_insert_default()
    }
}

struct Heredoc {
    delimiter: String,
    tabs: bool,
}

struct Reader {
    text: Vec<char>,
    at: usize,
    frames: Vec<Frame>,
    heredocs: VecDeque<Heredoc>,
    commands: Vec<Vec<String>>,
}

impl Reader {
    fn take(&mut self) -> Option<char> {
        let c = self.text.get(self.at).copied();
        self.at += usize::from(c.is_some());
        c
    }

    fn eat(&mut self, wanted: &str) -> bool {
        let ahead = self.text[self.at..].iter().copied();
        let found = ahead.take(wanted.len()).eq(wanted.chars());
        if found {
            self.at += wanted.len();
        }
        found
    }

    fn frame(&mut self) -> &mut Frame {
        if self.frames.is_empty() {
            self.frames.push(Frame::closed_by(None));
        }
        let top = self.frames.len() - 1;
        &mut self.frames[top]
    }

    fn quoted(&mut self, c: char) {
        match c {
            '"' => self.frame().quoted = false,
            '\\' => self.escaped_in_quotes(),
            '$' if self.eat("(") => self.substitution(),
            '`' => self.backtick(),
            _ => self.frame().word().push(c),
        }
    }

    fn escaped_in_quotes(&mut self) {
        match self.take() {
            Some('\n') | None => {}
            Some(c @ ('"' | '\\' | '$' | '`')) => self.frame().word().push(c),
            Some(c) => self.frame().word().extend(['\\', c]),
        }
    }

    fn plain(&mut self, c: char) {
        match c {
            '\\' => match self.take() {
                Some('\n') | None => {}
                Some(c) => self.frame().word().push(c),
            },
            '\'' => self.single_quoted(),
            '"' => {
                self.frame().word();
                self.frame().quoted = true;
            }
            '$' if self.eat("(") => self.substitution(),
            '`' => self.backtick(),
            '#' if self.frame().word.is_none() => self.skip_comment(),
            ' ' | '\t' | '\r' => self.end_word(),
            '\n' => {
                self.end_command();
                self.skip_heredocs();
            }
            '&' if self.eat(">") => self.redirect('>'),
            ';' | '|' | '&' => self.end_command(),
            '(' => {
                self.end_command();
                let sums = self.frame().sums;
                self.open_group(sums);
            }
            ')' if self.frame().closes == Some(')') => self.close_frame(),
            ')' => self.end_command(),
            '<' | '>' => self.angle(c),
            _ => self.frame().word().push(c),
        }
    }

    fn single_quoted(&mut self) {
        let escapes = self.frame().word().ends_with('$');
        while let Some(c) = self.take() {
            match c {
                '\'' => return,
                '\\' if escapes => {
                    let escaped = self.take();
                    self.frame().word().extend(escaped);
                }
                _ => self.frame().word().push(c),
            }
        }
    }

    fn skip_comment(&mut self) {
        while self.text.get(self.at).is_some_and(|c| *c != '\n') {
            self.at += 1;
        }
    }

    fn substitution(&mut self) {
        self.frame().word().push_str("$()");
        self.open_group(false);
    }

    fn open_group(&mut self, sums: bool) {
        self.frames.push(Frame {
            sums,
            ..Frame::closed_by(Some(')'))
        });
        if self.eat("(") {
            self.frames.push(Frame {
                sums: true,
                ..Frame::closed_by(Some(')'))
            });
        }
    }

    fn backtick(&mut self) {
        if self.frame().closes == Some('`') {
            return self.close_frame();
        }
        self.frame().word().push_str("``");
        self.frames.push(Frame::closed_by(Some('`')));
    }

    fn angle(&mut self, c: char) {
        let names_a_descriptor = self
            .frame()
            .word
            .as_ref()
            .is_some_and(|word| word.chars().all(|c| c.is_ascii_digit()));
        if names_a_descriptor {
            self.frame().word = None;
        }
        if self.eat("(") {
            return self.substitution();
        }
        self.redirect(c);
    }

    fn redirect(&mut self, c: char) {
        self.end_word();
        self.frame().next = match c {
            _ if self.frame().sums => Next::Dropped,
            '<' if self.eat("<<") => Next::Dropped,
            '<' if self.eat("<-") => Next::Delimiter { tabs: true },
            '<' if self.eat("<") => Next::Delimiter { tabs: false },
            _ => {
                let _ = self.eat(">") || self.eat("&") || self.eat("|");
                Next::Dropped
            }
        };
    }

    fn end_word(&mut self) {
        let frame = self.frame();
        let Some(word) = frame.word.take() else {
            return;
        };
        match std::mem::replace(&mut frame.next, Next::Word) {
            Next::Word => frame.words.push(word),
            Next::Dropped => {}
            Next::Delimiter { tabs } => self.heredocs.push_back(Heredoc {
                delimiter: word,
                tabs,
            }),
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        let frame = self.frame();
        frame.next = Next::Word;
        let words = std::mem::take(&mut frame.words);
        if !words.is_empty() {
            self.commands.push(words);
        }
    }

    fn close_frame(&mut self) {
        self.end_command();
        self.frames.pop();
    }

    fn skip_heredocs(&mut self) {
        while let Some(heredoc) = self.heredocs.pop_front() {
            while self.at < self.text.len() {
                let line = self.line();
                let line = match heredoc.tabs {
                    true => line.trim_start_matches('\t'),
                    false => &line,
                };
                if line == heredoc.delimiter {
                    break;
                }
            }
        }
    }

    fn line(&mut self) -> String {
        let line: String = self.text[self.at..]
            .iter()
            .take_while(|c| **c != '\n')
            .collect();
        self.at = self.text.len().min(self.at + line.chars().count() + 1);
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! cases {
        ($expected:literal, $($name:ident: $command:expr,)+) => {
            $(
                #[test]
                fn $name() {
                    assert_eq!(runs_it($command), $expected, "{}", $command);
                }
            )+
        };
    }

    mod refused {
        use super::*;

        cases! {
            true,
            the_suite_into_a_log: "cargo nextest run --workspace --no-fail-fast > full.log 2>&1",
            under_nohup_in_the_background:
                "nohup cargo nextest run --workspace --no-fail-fast > full.log 2>&1 &",
            each_half_in_a_loop:
                "for k in 1 2; do nohup cargo nextest run --workspace --no-fail-fast --test-threads 7 --partition count:$k/2 > suite-$k.log 2>&1 & done",
            after_a_cd_and_an_assignment:
                "cd x && RUST_LOG=off cargo nextest run --workspace --locked -j 6 --partition hash:1/2",
            after_a_semicolon: "cd x; cargo nextest run --workspace",
            after_a_pipe: "yes | cargo nextest run --workspace",
            after_an_or: "false || cargo nextest run --workspace",
            in_a_subshell: "(cargo nextest run --workspace)",
            in_a_subshell_after_a_cd: "(cd x && cargo nextest run --workspace) > log",
            after_a_newline: "cd x\ncargo nextest run --workspace\n",
            after_time: "time cargo nextest run --workspace",
            after_time_with_a_format: "time -f %e cargo nextest run --workspace",
            after_nice: "nice cargo nextest run --workspace",
            after_nice_with_a_level: "nice -n 10 cargo nextest run --workspace",
            after_nice_with_an_old_level: "nice -10 cargo nextest run --workspace",
            after_env: "env A=b cargo nextest run --workspace",
            after_env_with_an_unset: "env -u A B=c cargo nextest run --workspace",
            after_timeout: "timeout -k 5 600 cargo nextest run --workspace",
            after_several_wrappers: "nohup nice time cargo nextest run --workspace",
            in_a_shell_string: "nohup bash -lc 'cd x && cargo nextest run --workspace' &",
            in_a_shell_string_with_an_option:
                "bash -eo pipefail -c \"cargo nextest run --workspace | tee log\"",
            piped_to_a_file: "cargo nextest run --workspace 2>&1 | tee full.log",
            piped_with_its_errors: "cargo nextest run --workspace |& tee full.log",
            with_both_streams_in_one_file: "cargo nextest run --workspace &> full.log",
            into_another_command: "cargo nextest run --workspace > >(tee full.log) 2>&1",
            before_another_command: "cargo nextest run --workspace && echo ok",
            in_a_substitution: "out=$(cargo nextest run --workspace 2>&1)",
            in_a_quoted_substitution: "echo \"$(cargo nextest run --workspace)\"",
            in_backticks: "echo `cargo nextest run --workspace`",
            in_a_condition: "if ! cargo nextest run --workspace; then echo red; fi",
            in_a_group: "{ cargo nextest run --workspace; } > log",
            over_two_lines: "cargo nextest run \\\n  --workspace",
            with_quoted_words: "'cargo' \"nextest\" run --workspace",
            after_a_heredoc: "cat > x <<EOF\nbody\nEOF\ncargo nextest run --workspace",
            on_the_line_that_opens_a_heredoc:
                "cat > x <<'EOF' && cargo nextest run --workspace\nbody\nEOF",
            after_a_here_string: "cat <<< body\ncargo nextest run --workspace",
            after_a_comment: "# the tests\ncargo nextest run --workspace",
            the_short_run: "cargo nextest r --workspace",
            cargo_test: "cargo test --workspace",
            cargo_t: "cargo t --workspace",
            all: "cargo nextest run --all",
            cargo_test_all: "cargo test --all --locked",
            a_toolchain: "cargo +nightly nextest run --workspace",
            an_option_of_cargo: "cargo --color never nextest run --workspace",
            cargo_by_its_path: "~/.cargo/bin/cargo test --workspace",
            lib_only: "cargo test --workspace --lib",
            a_partition: "cargo nextest run --workspace --partition=hash:1/2",
            jobs_joined: "cargo nextest run --workspace -j6",
            features: "cargo test --workspace --features a,b --target-dir out",
            a_name_after_the_dashes: "cargo test --workspace -- some_test",
            after_a_shift: "x=$((1<<2))\ncargo nextest run --workspace",
            after_a_shift_command: "((x = (1 << 2)))\ncargo nextest run --workspace",
            a_narrowed_run_before_it:
                "cargo nextest run -p foundryd && cargo nextest run --workspace",
            no_member_named: "cargo nextest run",
            no_member_named_for_cargo_test: "cargo test",
            no_member_named_for_the_short_forms: "cargo t && cargo nextest r",
            no_member_named_into_a_log: "cargo nextest run --no-fail-fast > full.log 2>&1",
            no_member_named_in_a_partition: "cargo nextest run --locked --partition hash:1/2",
            no_member_named_and_every_library: "cargo test --lib",
            no_member_named_and_every_target: "cargo test --all-targets",
            no_member_named_and_a_name_after_the_dashes: "cargo test -- some_test",
            the_root_manifest: "cargo test --manifest-path Cargo.toml",
            the_root_manifest_by_its_full_path:
                "cargo nextest run --manifest-path /x/Cargo.toml > full.log 2>&1",
            the_root_manifest_joined: "cargo test --manifest-path=Cargo.toml",
            the_root_manifest_by_the_short_option: "cargo test -m Cargo.toml",
            the_root_folder: "cargo -C . test",
            one_crates_manifest: "cargo test --manifest-path crates/x/Cargo.toml",
            one_crates_folder: "cargo -C crates/x test",
            a_manifest_and_every_member: "cargo test --workspace --manifest-path x/Cargo.toml",
            a_short_manifest_and_every_member: "cargo test --workspace -m x/Cargo.toml",
            a_folder_and_every_member: "cargo -C x test --workspace",
            a_test_target_and_every_member: "cargo test --workspace --test x",
            a_binary_and_every_member: "cargo test --workspace --bin x",
            an_example_and_every_member: "cargo test --workspace --example x",
            a_bench_and_every_member: "cargo test --workspace --bench x",
            a_test_target_and_all: "cargo test --all --test x",
            a_nextest_profile: "cargo nextest run --workspace --profile ci",
            a_short_nextest_profile: "cargo nextest run --workspace -P ci",
            a_cargo_profile: "cargo nextest run --workspace --cargo-profile x",
            retries: "cargo nextest run --workspace --retries 2",
            an_excluded_member: "cargo nextest run --workspace --exclude x",
            a_cargo_message_format:
                "cargo nextest run --workspace --cargo-message-format short",
            a_progress_limit: "cargo nextest run --workspace --max-progress-running 4",
            a_build_folder_remap: "cargo nextest run --workspace --build-dir-remap x",
            after_setsid: "setsid cargo nextest run --workspace",
            after_stdbuf: "stdbuf -oL cargo nextest run --workspace",
            after_stdbuf_with_a_mode: "stdbuf -o L cargo nextest run --workspace",
            after_ionice: "ionice -c 3 cargo nextest run --workspace",
            after_command: "command cargo nextest run --workspace",
            after_exec: "exec cargo nextest run --workspace",
            after_exec_with_a_name: "exec -a x cargo nextest run --workspace",
            after_a_string_that_ends_in_a_backslash:
                "echo 'x\\'; cargo test --workspace; echo 'y'",
            after_an_escaped_string: "echo $'it\\'s'; cargo test --workspace",
        }

        #[test]
        fn behind_each_shell_that_reads_a_string() {
            for shell in ["bash", "sh", "zsh", "dash"] {
                let command = format!("{shell} -c 'cargo nextest run --workspace'");
                assert!(runs_it(&command), "{command}");
            }
        }

        #[test]
        fn behind_each_word_the_shell_keeps_for_itself() {
            for command in [
                "for k in 1 2; do cargo nextest run --workspace; done",
                "if true; then cargo nextest run --workspace; fi",
                "if true; then :; else cargo nextest run --workspace; fi",
                "if false; then :; elif cargo nextest run --workspace; then :; fi",
                "if cargo nextest run --workspace; then :; fi",
                "while cargo nextest run --workspace; do :; done",
                "until cargo nextest run --workspace; do :; done",
                "! cargo nextest run --workspace",
                "{ cargo nextest run --workspace; }",
            ] {
                assert!(runs_it(command), "{command}");
            }
        }

        #[test]
        fn behind_each_wrapper_option_that_takes_a_value() {
            for wrapper in [
                "time -f x",
                "time -o x",
                "time --format x",
                "time --output x",
                "nice -n 5",
                "nice --adjustment 5",
                "env -u X",
                "env --unset X",
                "env -C x",
                "env --chdir x",
                "timeout -s INT 600",
                "timeout --signal INT 600",
                "timeout -k 5 600",
                "timeout --kill-after 5 600",
                "stdbuf -i L",
                "stdbuf -o L",
                "stdbuf -e L",
                "stdbuf --input L",
                "stdbuf --output L",
                "stdbuf --error L",
                "ionice -c 3",
                "ionice -n 7",
                "ionice --class 3",
                "ionice --classdata 7",
                "exec -a x",
            ] {
                let command = format!("{wrapper} cargo nextest run --workspace");
                assert!(runs_it(&command), "{command}");
            }
        }

        #[test]
        fn the_value_of_an_option_is_not_a_test_name() {
            for option in [
                "--archive-file",
                "--archive-format",
                "--artifact-dir",
                "--binaries-metadata",
                "--build-jobs",
                "--cargo-metadata",
                "--config",
                "--config-file",
                "--debugger",
                "--extract-to",
                "--failure-output",
                "--final-status-level",
                "--flaky-result",
                "--jobs",
                "--lockfile-path",
                "--max-fail",
                "--message-format",
                "--message-format-version",
                "--no-tests",
                "--platform-filter",
                "--run-ignored",
                "--show-progress",
                "--status-level",
                "--stress-count",
                "--stress-duration",
                "--success-output",
                "--target",
                "--target-dir-remap",
                "--tool-config-file",
                "--tracer",
                "--user-config-file",
                "--workspace-remap",
                "-F",
                "-Z",
            ] {
                let command = format!("cargo nextest run --workspace {option} x");
                assert!(runs_it(&command), "{command}");
            }
        }
    }

    mod allowed {
        use super::*;

        cases! {
            false,
            one_crate_and_a_filter: "cargo nextest run -p foundryd -E 'test(x)'",
            the_workspace_and_a_filter: "cargo nextest run --workspace -E 'test(x)'",
            the_workspace_built_only: "cargo nextest run --workspace --no-run",
            doctests: "cargo test --workspace --doc --locked",
            clippy: "cargo clippy --workspace --all-targets --locked -- -D warnings",
            a_build: "cargo build --workspace --bins",
            a_commit_message: "git commit -m 'cargo nextest run --workspace passed'",
            a_quoted_message_with_a_separator:
                "git commit -m 'x; cargo nextest run --workspace'",
            a_double_quoted_message_with_a_separator:
                "git commit -m \"x; cargo nextest run --workspace\"",
            a_heredoc_that_writes_a_file:
                "cat > notes.md <<'EOF'\ncargo nextest run --workspace\nEOF",
            a_heredoc_with_tabs:
                "cat > notes.md <<-EOF\n\tcargo nextest run --workspace\n\tEOF\necho ok",
            two_heredocs:
                "cat <<A - <<B > x\ncargo nextest run --workspace\nA\ncargo test --all\nB\necho ok",
            a_heredoc_in_a_quoted_substitution:
                "git commit -m \"$(cat <<'EOF'\nit's\ncargo nextest run --workspace\nEOF\n)\"",
            a_long_filter: "cargo nextest run --workspace --filterset 'test(x)'",
            a_joined_long_filter: "cargo nextest run --workspace --filterset='test(x)'",
            a_filter_expression: "cargo nextest run --workspace --filter-expr 'test(x)'",
            a_joined_short_filter: "cargo nextest run --workspace -E'test(x)'",
            a_package: "cargo test --workspace --package foundryd",
            a_joined_package: "cargo test --workspace --package=foundryd",
            a_joined_short_package: "cargo test --workspace -pfoundryd",
            a_test_name: "cargo nextest run --workspace some_test",
            a_test_name_for_cargo_test: "cargo test --workspace some_test -- --nocapture",
            a_test_name_after_a_partition:
                "cargo nextest run --workspace --partition hash:1/2 some_test",
            one_crate_and_nothing_else: "cargo test -p foundryd",
            a_name_and_no_member: "cargo test some_test",
            a_filter_and_no_member: "cargo nextest run -E 'test(x)'",
            built_only_and_no_member: "cargo test --no-run",
            doctests_and_no_member: "cargo test --doc",
            a_manifest_and_one_crate: "cargo test --manifest-path Cargo.toml -p foundryd",
            a_folder_and_a_filter: "cargo -C . nextest run -E 'test(x)'",
            a_manifest_and_a_test_name: "cargo test --manifest-path Cargo.toml some_test",
            a_test_target: "cargo test --test no_comments",
            a_joined_test_target: "cargo test --test=no_comments",
            a_binary: "cargo nextest run --bin x",
            an_example: "cargo test --example x",
            a_bench: "cargo test --bench x",
            help: "cargo nextest run --help",
            short_help: "cargo test -h",
            an_escaped_quote_in_a_message:
                "git commit -m $'it\\'s done; cargo test --workspace'",
            all_targets: "cargo test -p foundryd --all-targets --all-features",
            another_nextest_command: "cargo nextest list --workspace",
            echoed: "echo cargo nextest run --workspace",
            a_double_quoted_message: "gh pr comment -b \"`date`: cargo test --workspace\"",
            escaped_backticks: "gh pr comment -b \"ran \\`cargo test --workspace\\`\"",
            searched_for: "grep -rn 'x; cargo test --workspace' docs",
            a_comment: "ls # ; cargo test --workspace",
            a_file_named_for_it: "ls > cargo nextest run --workspace",
            nothing: "",
            an_open_quote: "echo 'cargo test --workspace",
        }
    }
}
