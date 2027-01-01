//! The variables of a Foundry build session's shell, which no test may inherit.
//!
//! A factory build session runs this suite in the shell Foundry started it in, and that shell
//! carries the session's git and token variables: its token, its askpass, git config that turns
//! credential helpers off, `GIT_ALLOW_PROTOCOL=https`, and the daemon's own `FOUNDRY_HOME` and
//! gateway. The tests assume a clean parent: a git a fixture runs, or one the code under test
//! runs in this process, would refuse a `file://` remote, and a check that a child gets no
//! token or askpass from Foundry would find the shell's (#601). Each test binary that includes
//! this file drops them from its own environment as it loads, before any test runs.
//!
//! Unit tests have it as `crate::test_env`. An integration test binary takes it with
//! `#[path = "…/src/test_env.rs"] mod test_env;` at its root.

use std::ffi::OsStr;

/// What a build session's shell carries that the tests must not inherit: every variable
/// `sessions::factory::factory_env` gives a factory session (a test there holds this list to
/// it), `FOUNDRY_BIN`, which a session a person starts has, and what a daemon's may carry:
/// `FOUNDRY_HOME`, those `service.rs` copies, the gateway's two and `ANTHROPIC_API_KEY`.
/// `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>` are matched by [`CONFIG_PREFIXES`].
const VARS: [&str; 18] = [
    "FOUNDRY_GIT_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GIT_ASKPASS",
    "GIT_ALLOW_PROTOCOL",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "FOUNDRY_HOME",
    "FOUNDRY_BIN",
    "FOUNDRY_GATEWAY_URL",
    "FOUNDRY_GATEWAY_KEYS",
    "FOUNDRY_PORT",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
];

/// The numbered config variables that go with `GIT_CONFIG_COUNT`.
const CONFIG_PREFIXES: [&str; 2] = ["GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"];

/// Whether `name` is one of a build session's variables.
pub(crate) fn carried(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    VARS.contains(&name)
        || CONFIG_PREFIXES
            .iter()
            .any(|prefix| name.strip_prefix(prefix).is_some_and(is_index))
}

fn is_index(rest: &str) -> bool {
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

/// Drops a build session's variables from this process's environment (#601: a build session's
/// shell carries them, and every child a test or the code under test starts would inherit
/// them). It runs as the binary loads, so no fixture has to remove them from each child it
/// starts, and a git the code under test starts in this process, which no fixture sees, gets
/// none either. A test about one of them sets it on the child it starts.
extern "C" fn drop_session_vars() {
    for (name, _) in std::env::vars_os() {
        if carried(&name) {
            // SAFETY: this runs from the binary's initialisers, before `main`, so the process
            // has one thread and nothing else reads or writes the environment.
            unsafe { std::env::remove_var(&name) };
        }
    }
}

/// [`drop_session_vars`] as an initialiser: the loader runs it before `main`, before the test
/// harness starts a thread.
#[used]
// SAFETY: these sections hold a list of initialiser pointers, and this is one: an `extern "C"`
// function that takes nothing and returns nothing, which ignores the arguments the loader may
// pass.
#[cfg_attr(target_os = "linux", unsafe(link_section = ".init_array"))]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
static DROP_SESSION_VARS: extern "C" fn() = drop_session_vars;

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    /// The variables #601 names, as they are in a build session's shell, written out here
    /// rather than read from [`VARS`], so a name dropped from that list fails the next tests.
    const ISSUE_601: [(&str, &str); 9] = [
        ("FOUNDRY_GIT_TOKEN", "ghs_fake"),
        ("GH_TOKEN", "ghs_fake"),
        ("GITHUB_TOKEN", "ghs_fake"),
        ("GIT_ASKPASS", "/usr/bin/false"),
        ("GIT_ALLOW_PROTOCOL", "https"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "credential.helper"),
        ("GIT_CONFIG_VALUE_0", "!false"),
        ("FOUNDRY_HOME", "/nowhere"),
    ];

    const GATEWAY: [(&str, &str); 2] = [
        ("ANTHROPIC_BASE_URL", "http://gw.invalid"),
        ("ANTHROPIC_AUTH_TOKEN", "made-up-key"),
    ];

    const INHERITED: [(&str, &str); 2] = [
        ("ANTHROPIC_API_KEY", "made-up-api-key"),
        ("FOUNDRY_BIN", "/nowhere/foundryd"),
    ];

    /// The test the next one starts in a child: it fails naming each of the variables this
    /// process holds. Names only, since a value may be a token.
    #[test]
    fn this_test_process_holds_none_of_a_build_sessions_variables() {
        let held: Vec<String> = std::env::vars_os()
            .map(|(name, _)| name)
            .filter(|name| {
                carried(name)
                    || ISSUE_601
                        .iter()
                        .chain(&GATEWAY)
                        .chain(&INHERITED)
                        .any(|(var, _)| name == var)
            })
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        assert!(held.is_empty(), "the test process holds {held:?}");
    }

    #[test]
    fn a_test_binary_started_with_a_build_sessions_variables_drops_them_before_its_tests_run() {
        let probe = "test_env::tests::this_test_process_holds_none_of_a_build_sessions_variables";
        let out = Command::new(std::env::current_exe().unwrap())
            .args([probe, "--exact", "--test-threads=1"])
            .envs(VARS.map(|name| (name, "made-up")))
            .envs(ISSUE_601)
            .envs(GATEWAY)
            .envs(INHERITED)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // It ran the one test, rather than passing with none.
        assert!(stdout.contains("1 passed"), "{stdout}");
    }

    #[test]
    fn the_numbered_config_variables_are_carried_and_names_that_only_start_alike_are_not() {
        for name in ["GIT_CONFIG_VALUE_12"]
            .into_iter()
            .chain(ISSUE_601.map(|(name, _)| name))
            .chain(INHERITED.map(|(name, _)| name))
        {
            assert!(carried(OsStr::new(name)), "{name}");
        }
        for name in [
            "GIT_CONFIG_KEY_",
            "GIT_CONFIG_KEY_x",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
            "GH_TOKENS",
            "HOME",
            "PATH",
        ] {
            assert!(!carried(OsStr::new(name)), "{name}");
        }
    }

    mod gateway_keys {
        use super::*;

        #[test]
        fn the_key_mode_is_a_build_sessions_variable() {
            assert!(carried(OsStr::new("FOUNDRY_GATEWAY_KEYS")));
        }
    }

    mod issued_keys {
        use super::*;

        #[test]
        fn the_key_helpers_lifetime_is_a_build_sessions_variable() {
            assert!(carried(OsStr::new("CLAUDE_CODE_API_KEY_HELPER_TTL_MS")));
        }
    }
}
