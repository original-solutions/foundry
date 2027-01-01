use super::{Secrets, SecretsError};

pub const GITLAB_PREFIX: &str = "gitlab:";
pub const BITBUCKET_PREFIX: &str = "bitbucket:";
pub const SERVICE_PREFIX: &str = "service:";

pub(crate) const PREFIXES: [&str; 3] = [GITLAB_PREFIX, BITBUCKET_PREFIX, SERVICE_PREFIX];

pub(crate) const GITHUB_HOST: &str = "github.com";
pub(crate) const GITLAB_HOST: &str = "gitlab.com";
pub(crate) const BITBUCKET_HOST: &str = "bitbucket.org";

const ACCOUNT_MAX: usize = 255;
const HOST_MAX: usize = 253;
const LABEL_MAX: usize = 63;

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

pub(crate) fn service_tokens(secrets: &dyn Secrets) -> Result<Vec<String>, SecretsError> {
    let mut names = secrets.names()?;
    names.retain(|name| is_service_token(name));
    names.sort();
    Ok(names)
}
