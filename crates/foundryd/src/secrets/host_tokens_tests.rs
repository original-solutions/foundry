use super::*;

const MARKER: &str = "glpat-held-0123456789abcdef";
const NAMING: &str = "a token for a git host is named gitlab:<login>, bitbucket:<account> or \
                      service:<hostname>; a login or an account is 1 to 255 lowercase letters, \
                      digits, -, _ and ., and a hostname is a lowercase DNS name with no scheme, \
                      port or path, for a host other than GitHub, GitLab and Bitbucket";

fn file() -> (tempfile::TempDir, FileSecrets) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = FileSecrets::new(dir.path().join("secrets.json"));
    (dir, secrets)
}

fn longest_host() -> String {
    let label = "a".repeat(63);
    format!("{label}.{label}.{label}.{}", "b".repeat(61))
}

fn good() -> Vec<String> {
    let mut names: Vec<String> = [
        "gitlab:alice",
        "gitlab:a",
        "gitlab:a.b-c_9",
        "bitbucket:acme-team",
        "service:git.example.test",
        "service:forge",
        "service:my-forge.example.test",
        "service:www.gitlab.com",
    ]
    .map(str::to_owned)
    .to_vec();
    names.push(format!("gitlab:{}", "a".repeat(255)));
    names.push(format!("bitbucket:{}", "a".repeat(255)));
    names.push(format!("service:{}", longest_host()));
    names
}

fn bad() -> Vec<String> {
    let mut names: Vec<String> = [
        "gitlab:",
        "gitlab:Alice",
        "gitlab:al ice",
        "gitlab:al/ice",
        "gitlab:al@ice",
        "gitlab:al\u{e9}",
        "gitlab",
        "bitbucket:",
        "bitbucket:Acme",
        "bitbucket:a:b",
        "service:",
        "service:github.com",
        "service:gitlab.com",
        "service:bitbucket.org",
        "service:Git.example.test",
        "service:https://git.example.test",
        "service:git.example.test:8443",
        "service:git.example.test/acme",
        "service:git.example.test.",
        "service:.example.test",
        "service:git..test",
        "service:-git.test",
        "service:git-.test",
        "service:git_lab.test",
        "service:user@git.test",
        "service:git.test\n",
        "forge:alice",
    ]
    .map(str::to_owned)
    .to_vec();
    names.push(format!("gitlab:{}", "a".repeat(256)));
    names.push(format!("bitbucket:{}", "a".repeat(256)));
    names.push(format!("service:{}b", longest_host()));
    names.push(format!("service:{}.test", "a".repeat(64)));
    names
}

#[test]
fn each_kind_of_host_token_is_stored_by_both_doors() {
    assert_eq!(longest_host().len(), 253);
    for name in good() {
        let (_dir, secrets) = file();
        assert_eq!(store_value(&secrets, &name, MARKER).unwrap(), name);
        assert_eq!(secrets.get(&name).unwrap().as_deref(), Some(MARKER));
        set_from(&secrets, &name, "glpat-by-hand\n".as_bytes()).unwrap();
        assert_eq!(
            secrets.get(&name).unwrap().as_deref(),
            Some("glpat-by-hand")
        );
    }
}

#[test]
fn any_other_name_is_refused_and_neither_it_nor_the_value_is_said() {
    for name in bad() {
        let (_dir, secrets) = file();
        let stored = store_value(&secrets, &name, MARKER).unwrap_err();
        let set = set_from(&secrets, &name, format!("{MARKER}\n").as_bytes()).unwrap_err();
        if is_meant_for_a_git_host(&name) {
            assert_eq!(stored.to_string(), NAMING, "{name}");
            assert_eq!(set.to_string(), NAMING, "{name}");
        } else {
            assert!(matches!(stored, StoreError::UnknownName), "{name}");
            assert!(matches!(set, SetError::UnknownName), "{name}");
        }
        for said in [stored.to_string(), set.to_string()] {
            assert!(!said.contains(MARKER), "{said}");
            if name.len() > "bitbucket:".len() {
                assert!(!said.contains(&name), "{said}");
            }
        }
        assert_eq!(secrets.names().unwrap(), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn a_name_that_only_looks_meant_for_a_git_host_is_told_the_rule_by_every_door() {
    for name in [
        "GitLab:alice",
        "GITLAB:alice",
        "Bitbucket:acme",
        "Service:git.example.com",
        "gitlab",
        "bitbucket",
        "service",
        "git.example.com",
        "Git.Example.com",
        "https://git.example.com",
        "HTTPS://Git.Example.com/acme/app.git",
        "git.example.com:8443",
        "git.example.com/acme",
        "git.example.com.",
        "git_lab.example.com",
        "alice@git.example.com",
        "git@git.example.com:acme/app.git",
        "ssh://git@forge:22/acme/app",
        "forge:8443",
        "http://forge",
        "[::1]:8443",
        "github.example.com",
        "https://notgithub.com",
    ] {
        let (_dir, secrets) = file();
        let stored = store_value(&secrets, name, MARKER).unwrap_err();
        let set = set_from(&secrets, name, format!("{MARKER}\n").as_bytes()).unwrap_err();
        let cleared = clear_value(&secrets, name).unwrap_err();
        for said in [stored.to_string(), set.to_string(), cleared.to_string()] {
            assert_eq!(said, NAMING, "{name}");
        }
        assert_eq!(secrets.names().unwrap(), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn a_name_not_meant_for_a_git_host_is_refused_as_it_was() {
    for name in [
        "",
        "nope",
        "forge:alice",
        "forge:",
        "services",
        "github.com",
        "https://github.com/acme/app",
        "git@github.com:acme/app.git",
        "github:a.b",
        "GitHub:a/b",
        "github-app:bad/name",
        "GitHub-App:a.b",
    ] {
        let (_dir, secrets) = file();
        let stored = store_value(&secrets, name, MARKER).unwrap_err();
        let set = set_from(&secrets, name, format!("{MARKER}\n").as_bytes()).unwrap_err();
        let cleared = clear_value(&secrets, name).unwrap_err();
        assert!(matches!(stored, StoreError::UnknownName), "{name}");
        assert!(matches!(set, SetError::UnknownName), "{name}");
        assert!(matches!(cleared, StoreError::NotClearable), "{name}");
    }
}

#[test]
fn a_clear_removes_a_host_token_and_is_fine_with_one_that_is_not_held() {
    for name in good() {
        let (_dir, secrets) = file();
        clear_value(&secrets, &name).unwrap();
        store_value(&secrets, &name, MARKER).unwrap();
        clear_value(&secrets, &name).unwrap();
        assert_eq!(secrets.get(&name).unwrap(), None, "{name}");
        assert_eq!(secrets.names().unwrap(), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn a_clear_of_any_other_name_is_refused_and_one_for_a_git_host_is_told_the_rule() {
    let (_dir, secrets) = file();
    secrets.set("github:octocat", MARKER).unwrap();
    for name in bad().into_iter().chain(["github:octocat".to_owned()]) {
        let refused = clear_value(&secrets, &name).unwrap_err();
        if is_meant_for_a_git_host(&name) {
            assert_eq!(refused.to_string(), NAMING, "{name}");
        } else {
            assert!(matches!(refused, StoreError::NotClearable), "{name}");
        }
    }
    assert_eq!(
        secrets.get("github:octocat").unwrap().as_deref(),
        Some(MARKER)
    );
}

#[test]
fn a_host_token_is_hidden_while_held_and_after_it_is_replaced_or_cleared() {
    for name in ["gitlab:alice", "bitbucket:acme", "service:git.example.test"] {
        let (_dir, inner) = file();
        let secrets = Kept::new(inner);
        let second = "glpat-second-0123456789abcdef";
        let hidden = |value: &str| {
            let said = hide_known(&format!("git said {value} is wrong"), &secrets);
            assert!(!said.contains(value), "{name}: {said}");
        };
        store_value(&secrets, name, MARKER).unwrap();
        hidden(MARKER);
        store_value(&secrets, name, second).unwrap();
        hidden(MARKER);
        hidden(second);
        clear_value(&secrets, name).unwrap();
        hidden(MARKER);
        hidden(second);
    }
}
