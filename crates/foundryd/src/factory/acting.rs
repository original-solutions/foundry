use foundry_proto::settings::SharedSettings;

use super::{Holding, Leases, Watched, watched_on};

pub(crate) fn not_worked(repo: &str) -> String {
    format!("no project whose factory is on works {repo}")
}

pub(crate) fn no_project(repo: &str) -> String {
    format!("{}, so nothing was changed", not_worked(repo))
}

pub(crate) fn acting_on(
    settings: &SharedSettings,
    leases: &Leases,
    repo: &str,
) -> Result<(Watched, Holding), String> {
    let Some(watched) = watched_on(settings, repo) else {
        return Err(no_project(repo));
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

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::ProjectFactory;
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::Project;
    use uuid::Uuid;

    use super::*;
    use crate::factory::Leased;
    use crate::factory::lease::LeaseState;
    use crate::factory::pass::IssuesRead;
    use crate::factory::testing::Fixed;
    use crate::factory::worker::{AlwaysHeld, Guard, Lost};

    const REPO: &str = "rawphp/softfac";
    const PROJECT: ProjectId = ProjectId(Uuid::from_u128(0x1));

    fn settings(on: bool) -> SharedSettings {
        let mut settings = SharedSettings {
            projects: vec![Project {
                id: PROJECT,
                name: "softfac".into(),
                repo: format!("https://github.com/{REPO}"),
                login: None,
            }],
            ..SharedSettings::default()
        };
        settings.project_factory.insert(
            PROJECT,
            ProjectFactory {
                on,
                logins: vec!["bot".into()],
                ..ProjectFactory::default()
            },
        );
        settings
    }

    fn held_under(guard: Arc<dyn Guard>) -> Leases {
        let state = LeaseState::Held { generation: 4 };
        let leases = Leases::default();
        leases.put(
            PROJECT,
            Leased {
                repo: REPO.into(),
                lease: Arc::new(Fixed {
                    state: state.clone(),
                    guard,
                }),
                state: Arc::new(Mutex::new(Some(state))),
                issues: IssuesRead::default(),
            },
        );
        leases
    }

    fn refused(settings: &SharedSettings, leases: &Leases) -> String {
        match acting_on(settings, leases, REPO) {
            Ok((watched, _)) => panic!("{} was reached", watched.repo),
            Err(why) => why,
        }
    }

    #[test]
    fn a_repo_no_factory_works_is_refused_though_its_lease_is_held() {
        assert_eq!(
            refused(&settings(false), &held_under(Arc::new(AlwaysHeld(4)))),
            "no project whose factory is on works rawphp/softfac, so nothing was changed"
        );
    }

    #[test]
    fn a_lease_never_taken_or_lost_since_its_last_tick_is_refused() {
        for leases in [Leases::default(), held_under(Arc::new(Lost))] {
            assert_eq!(
                refused(&settings(true), &leases),
                "this machine does not hold the lease of rawphp/softfac, so nothing was changed; \
                 try again"
            );
        }
    }

    #[test]
    fn the_project_and_the_lease_are_given_whatever_case_the_repo_is_written_in() {
        let leases = held_under(Arc::new(AlwaysHeld(4)));
        for repo in [REPO, "RawPHP/Softfac"] {
            let (watched, (guard, generation)) = acting_on(&settings(true), &leases, repo).unwrap();
            assert_eq!(watched.project, PROJECT);
            assert_eq!(generation, 4);
            assert_eq!(guard.check().unwrap(), 4);
        }
    }
}
