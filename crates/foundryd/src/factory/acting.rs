use foundry_proto::settings::SharedSettings;

use super::{Holding, Leases, Watched, watched_on};

pub(crate) fn acting_on(
    settings: &SharedSettings,
    leases: &Leases,
    repo: &str,
) -> Result<(Watched, Holding), String> {
    let Some(watched) = watched_on(settings, repo) else {
        return Err(format!(
            "no project whose factory is on works {repo}, so nothing was changed"
        ));
    };
    let Some((_, holding)) = leases.held_on(repo) else {
        return Err(format!(
            "this machine does not hold the lease of {repo}, so nothing was changed; try again"
        ));
    };
    Ok((watched, holding))
}

pub(crate) fn no_login(repo: &str) -> String {
    format!("this machine holds no GitHub login of {repo}, so nothing was changed")
}
