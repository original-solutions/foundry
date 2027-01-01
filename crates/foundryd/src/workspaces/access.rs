use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use super::{Inner, WorkspaceError};
use crate::git_auth::{GitAuth, NoToken};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Credential {
    Machine,
    Logins(Vec<String>),
    Project { login: String, machine: String },
}

pub(super) struct Access {
    auth: GitAuth,
    refused: Option<String>,
}

pub(crate) fn manual_login(settings: &SharedSettings, project: ProjectId) -> Option<&str> {
    let factory_on = settings.project_factory.get(&project).is_some_and(|f| f.on);
    settings
        .project(project)
        .filter(|_| !factory_on)
        .and_then(|p| p.login.as_deref())
}

impl Credential {
    pub(super) fn of(settings: &SharedSettings, project: ProjectId, me: MachineId) -> Self {
        if let Some(factory) = settings.project_factory.get(&project).filter(|f| f.on) {
            return Self::Logins(factory.logins.clone());
        }
        match manual_login(settings, project) {
            Some(login) => Self::Project {
                login: login.to_owned(),
                machine: settings
                    .machines
                    .iter()
                    .find(|m| m.id == me)
                    .map_or_else(|| "this machine".to_owned(), |m| m.name.clone()),
            },
            None => Self::Machine,
        }
    }

    pub(super) fn carried(
        settings: &SharedSettings,
        project: ProjectId,
        me: MachineId,
        login: Option<String>,
    ) -> Result<Self, WorkspaceError> {
        let Some(login) = login else {
            return Ok(Self::of(settings, project, me));
        };
        let factory = settings
            .project_factory
            .get(&project)
            .is_some_and(|factory| factory.on && factory.logins.contains(&login));
        let host = settings
            .project_host
            .get(&project)
            .is_some_and(|host| host.on && host.login == login);
        if factory || host {
            Ok(Self::Logins(vec![login]))
        } else {
            Err(WorkspaceError::LoginRefused(login))
        }
    }
}

impl Access {
    pub(super) fn auth(&self) -> &GitAuth {
        &self.auth
    }

    pub(super) fn committer(&self) -> Option<String> {
        self.refused.is_none().then(|| self.auth.login().to_owned())
    }

    pub(super) fn explain(&self, error: WorkspaceError) -> WorkspaceError {
        match (&self.refused, error) {
            (Some(refused), WorkspaceError::Git { command, stderr }) if token_refused(&stderr) => {
                WorkspaceError::Git {
                    command,
                    stderr: format!("{}\n{refused}", stderr.trim_end()),
                }
            }
            (_, error) => error,
        }
    }
}

impl Inner {
    pub(super) async fn access(
        &self,
        credential: Credential,
    ) -> Result<Option<Access>, WorkspaceError> {
        match credential {
            Credential::Machine => Ok(None),
            Credential::Logins(logins) => Ok(Some(Access {
                auth: self.auth(logins).await?,
                refused: None,
            })),
            Credential::Project { login, machine } => match self.auth(vec![login.clone()]).await {
                Ok(auth) => Ok(Some(Access {
                    auth,
                    refused: Some(format!(
                        "GitHub refused the login {login} on {machine}. \
                             Sign in with GitHub again."
                    )),
                })),
                Err(WorkspaceError::NoToken(NoToken::Unset { .. })) => Ok(None),
                Err(e) => Err(e),
            },
        }
    }
}

fn token_refused(stderr: &str) -> bool {
    stderr.contains("Authentication failed for")
        || stderr.contains("The requested URL returned error: 403")
}
