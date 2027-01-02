use super::{GITHUB_APP_PREFIX, GITHUB_PREFIX, Secrets, SecretsError};

pub const GITLAB_PREFIX: &str = "gitlab:";
pub const BITBUCKET_PREFIX: &str = "bitbucket:";
pub const SERVICE_PREFIX: &str = "service:";

pub(crate) const PREFIXES: [&str; 3] = [GITLAB_PREFIX, BITBUCKET_PREFIX, SERVICE_PREFIX];

pub(crate) const GITHUB_HOST: &str = "github.com";
pub(crate) const GITLAB_HOST: &str = "gitlab.com";
pub(crate) const BITBUCKET_HOST: &str = "bitbucket.org";

const HTTPS: &str = "https://";
const TOKEN_USER: &str = "oauth2";
const BITBUCKET_USER: &str = "x-bitbucket-api-token-auth";

pub(crate) const ACCOUNT_MAX: usize = 255;
pub(crate) const HOST_MAX: usize = 253;
pub(crate) const LABEL_MAX: usize = 63;
pub(crate) const ACCOUNT_RULE: &str = "letters, digits, -, _ and ., at most 255 characters";
pub(crate) const HOST_RULE: &str = "letters, digits and -, in parts joined by dots that neither start nor end with -, at most 63 characters a part and 253 in all, and not github.com, gitlab.com or bitbucket.org";

fn is_account(account: &str) -> bool {
    (1..=ACCOUNT_MAX).contains(&account.len())
        && account
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

fn is_label(label: &str) -> bool {
    (1..=LABEL_MAX).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(crate) fn is_hostname(host: &str) -> bool {
    host.len() <= HOST_MAX && host.split('.').all(is_label)
}

pub(crate) fn is_service_token(name: &str) -> bool {
    if let Some(account) = name
        .strip_prefix(GITLAB_PREFIX)
        .or_else(|| name.strip_prefix(BITBUCKET_PREFIX))
    {
        return is_account(account);
    }
    name.strip_prefix(SERVICE_PREFIX).is_some_and(|host| {
        is_hostname(host) && ![GITHUB_HOST, GITLAB_HOST, BITBUCKET_HOST].contains(&host)
    })
}

pub(crate) fn has_service_prefix(name: &str) -> bool {
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

fn is_github_address(name: &str) -> bool {
    let address = name.split_once("://").map_or(name, |(_, rest)| rest);
    let host = address.split(['/', ':']).next().unwrap_or_default();
    host.rsplit('@').next() == Some(GITHUB_HOST)
}

fn ends_in_a_port(name: &str) -> bool {
    name.rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn is_meant_for_a_git_host(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let names_a_kind = PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix) || name == prefix.trim_end_matches(':'));
    let names_github = name.starts_with(GITHUB_PREFIX)
        || name.starts_with(GITHUB_APP_PREFIX)
        || is_github_address(&name);
    names_a_kind || (!names_github && (name.contains(['.', '/', '@']) || ends_in_a_port(&name)))
}

pub(crate) fn service_tokens(secrets: &dyn Secrets) -> Result<Vec<String>, SecretsError> {
    let mut names = secrets.names()?;
    names.retain(|name| is_service_token(name));
    names.sort();
    Ok(names)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostRemote {
    host: String,
    user: Option<String>,
    path: String,
}

pub(crate) struct HostToken {
    pub(crate) name: String,
    pub(crate) user: String,
    pub(crate) token: String,
}

impl HostRemote {
    pub(crate) fn of(repo: &str) -> Option<Self> {
        let (authority, path) = repo.strip_prefix(HTTPS)?.split_once('/')?;
        let (user, host) = match authority.split_once('@') {
            Some((user, host)) => (user, host),
            None => ("", authority),
        };
        if user.contains(':') {
            return None;
        }
        let host = host.to_ascii_lowercase();
        if !is_hostname(&host) || host == GITHUB_HOST {
            return None;
        }
        let user = decoded(user)?;
        if user.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            host,
            user: (!user.is_empty()).then_some(user),
            path: path.to_owned(),
        })
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn url(&self) -> String {
        format!("{HTTPS}{}/{}", self.host, self.path)
    }

    pub(crate) fn pick(&self, secrets: &dyn Secrets) -> Result<Option<HostToken>, SecretsError> {
        let (prefix, user) = match self.host.as_str() {
            GITLAB_HOST => (GITLAB_PREFIX, TOKEN_USER),
            BITBUCKET_HOST => (BITBUCKET_PREFIX, BITBUCKET_USER),
            host => {
                let user = self.user.as_deref().unwrap_or(TOKEN_USER);
                return held(secrets, format!("{SERVICE_PREFIX}{host}"), user);
            }
        };
        if let Some(account) = &self.user {
            let name = format!("{prefix}{}", account.to_ascii_lowercase());
            if is_service_token(&name)
                && let Some(named) = held(secrets, name, user)?
            {
                return Ok(Some(named));
            }
        }
        for name in service_tokens(secrets)? {
            if name.starts_with(prefix)
                && let Some(first) = held(secrets, name, user)?
            {
                return Ok(Some(first));
            }
        }
        Ok(None)
    }
}

pub(crate) fn usable(token: &str) -> Option<&str> {
    let token = token.trim();
    (!token.is_empty() && !token.chars().any(char::is_control)).then_some(token)
}

fn held(
    secrets: &dyn Secrets,
    name: String,
    user: &str,
) -> Result<Option<HostToken>, SecretsError> {
    Ok(secrets
        .get(&name)?
        .as_deref()
        .and_then(usable)
        .map(|token| HostToken {
            token: token.to_owned(),
            user: user.to_owned(),
            name,
        }))
}

fn decoded(user: &str) -> Option<String> {
    let bytes = user.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| user.get(at + 1..at + 3))
            .flatten()
            .and_then(foundry_proto::hex::decode)
            .and_then(|byte| byte.first().copied());
        out.push(escaped.unwrap_or(bytes[at]));
        at += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    const TOKEN: &str = "madeUpHostToken1234567890";

    fn holding(names: &[&str]) -> MemorySecrets {
        let secrets = MemorySecrets::default();
        for name in names {
            secrets.set(name, TOKEN).unwrap();
        }
        secrets
    }

    fn picked(secrets: &MemorySecrets, repo: &str) -> Option<(String, String)> {
        HostRemote::of(repo)
            .unwrap()
            .pick(secrets)
            .unwrap()
            .map(|held| (held.name, held.user))
    }

    #[test]
    fn a_url_gives_its_host_its_user_and_a_url_with_neither_capitals_nor_user() {
        for (repo, host, user, url) in [
            (
                "https://gitlab.com/acme/private",
                "gitlab.com",
                None,
                "https://gitlab.com/acme/private",
            ),
            (
                "https://Alice@GitLab.COM/Acme/Private.git",
                "gitlab.com",
                Some("Alice"),
                "https://gitlab.com/Acme/Private.git",
            ),
            (
                "https://bob%40example.com@git.example.com/a%20b",
                "git.example.com",
                Some("bob@example.com"),
                "https://git.example.com/a%20b",
            ),
            (
                "https://50%@git.example.com/a",
                "git.example.com",
                Some("50%"),
                "https://git.example.com/a",
            ),
            (
                "https://@git.example.com/a",
                "git.example.com",
                None,
                "https://git.example.com/a",
            ),
        ] {
            let remote = HostRemote::of(repo).unwrap();
            assert_eq!(remote.host(), host, "{repo}");
            assert_eq!(remote.user.as_deref(), user, "{repo}");
            assert_eq!(remote.url(), url, "{repo}");
        }
    }

    #[test]
    fn a_url_a_host_token_never_serves_is_no_host_remote() {
        for repo in [
            "https://github.com/acme/shop",
            "https://GitHub.com/acme/shop",
            "https://alice@github.com/acme/shop",
            "http://gitlab.com/acme/private",
            "ssh://git@gitlab.com/acme/private",
            "git@gitlab.com:acme/private",
            "https://gitlab.com:443/acme/private",
            "https://gitlab.com:/acme/private",
            "https://alice:word@gitlab.com/acme/private",
            "https://alice:@gitlab.com/acme/private",
            "https://a@b@gitlab.com/acme/private",
            "https://gitlab.com",
            "https:///acme/private",
            "https://git lab.com/acme/private",
            "https://[::1]/acme/private",
            "https://a%0Ab@gitlab.com/acme/private",
            "https://a%ff@gitlab.com/acme/private",
            "/srv/git/private.git",
        ] {
            assert_eq!(HostRemote::of(repo), None, "{repo}");
        }
    }

    #[test]
    fn the_account_the_url_names_is_picked_else_the_first_in_name_order() {
        let secrets = holding(&[
            "gitlab:carol",
            "gitlab:alice",
            "bitbucket:zed",
            "bitbucket:team.one",
            "service:git.example.com",
            "github:rawphp",
        ]);
        for (repo, name, user) in [
            ("https://gitlab.com/a/b", "gitlab:alice", "oauth2"),
            ("https://carol@gitlab.com/a/b", "gitlab:carol", "oauth2"),
            ("https://CAROL@gitlab.com/a/b", "gitlab:carol", "oauth2"),
            ("https://nobody@gitlab.com/a/b", "gitlab:alice", "oauth2"),
            (
                "https://bitbucket.org/a/b",
                "bitbucket:team.one",
                "x-bitbucket-api-token-auth",
            ),
            (
                "https://zed@bitbucket.org/a/b",
                "bitbucket:zed",
                "x-bitbucket-api-token-auth",
            ),
            (
                "https://git.example.com/a/b",
                "service:git.example.com",
                "oauth2",
            ),
            (
                "https://Dev@Git.Example.com/a/b",
                "service:git.example.com",
                "Dev",
            ),
        ] {
            assert_eq!(
                picked(&secrets, repo),
                Some((name.to_owned(), user.to_owned())),
                "{repo}"
            );
        }
        assert_eq!(picked(&secrets, "https://example.com/a/b"), None);
        assert_eq!(picked(&secrets, "https://x.git.example.com/a/b"), None);
    }

    #[test]
    fn a_blank_token_is_passed_over_as_one_not_held() {
        let secrets = holding(&["gitlab:bob"]);
        secrets.set("gitlab:alice", "  ").unwrap();
        secrets.set("service:git.example.com", "  ").unwrap();
        assert_eq!(
            picked(&secrets, "https://alice@gitlab.com/a/b").unwrap().0,
            "gitlab:bob"
        );
        assert_eq!(picked(&secrets, "https://git.example.com/a/b"), None);
    }
}
