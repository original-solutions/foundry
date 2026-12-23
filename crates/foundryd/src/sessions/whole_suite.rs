pub(super) const REFUSED: &str = "This session does not run the whole suite: it runs outside the session after you push. Run only the tests that cover what you changed, with `-p <crate> -E 'test(<name>)'`.";

pub(super) fn runs_it(_command: &str) -> bool {
    false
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
            a_narrowed_run_before_it:
                "cargo nextest run -p foundryd && cargo nextest run --workspace",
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
            no_workspace: "cargo test",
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
