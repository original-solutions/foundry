use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use super::{Inner, WorkspaceError};
use crate::git_auth::{GitAuth, NoToken};
use crate::secrets::service_tokens::HostRemote;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Credential {
    Machine,
    Logins(Vec<String>),
    Project {
        login: String,
        machine: String,
    },
    Service {
        remote: HostRemote,
        otherwise: Box<Credential>,
    },
}

enum Explains {
    Nothing,
    Refused(String),
    Service { url: String },
}

pub(super) struct Access {
    auth: GitAuth,
    explains: Explains,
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
        let otherwise = match manual_login(settings, project) {
            Some(login) => Self::Project {
                login: login.to_owned(),
                machine: settings
                    .machine(me)
                    .map_or_else(|| "this machine".to_owned(), |m| m.name.clone()),
            },
            None => Self::Machine,
        };
        match settings
            .project(project)
            .and_then(|p| HostRemote::of(&p.repo))
        {
            Some(remote) => Self::Service {
                remote,
                otherwise: Box::new(otherwise),
            },
            None => otherwise,
        }
    }

    pub(super) fn login(&self) -> Option<String> {
        match self {
            Self::Machine => None,
            Self::Logins(logins) => Some(logins.join(", ")),
            Self::Project { login, .. } => Some(login.clone()),
            Self::Service { otherwise, .. } => otherwise.login(),
        }
    }
}

impl Access {
    pub(super) fn auth(&self) -> &GitAuth {
        &self.auth
    }

    pub(super) fn committer(&self) -> Option<String> {
        matches!(self.explains, Explains::Nothing).then(|| self.auth.login().to_owned())
    }

    pub(super) fn service_token(&self) -> Option<&str> {
        matches!(self.explains, Explains::Service { .. }).then(|| self.auth.login())
    }

    pub(super) fn url<'a>(&'a self, repo: &'a str) -> &'a str {
        match &self.explains {
            Explains::Service { url } => url,
            _ => repo,
        }
    }

    pub(super) fn explain(&self, error: WorkspaceError) -> WorkspaceError {
        let WorkspaceError::Git { command, stderr } = error else {
            return error;
        };
        let with = |more: &str| format!("{}\n{more}", stderr.trim_end());
        match &self.explains {
            Explains::Service { .. } => WorkspaceError::GitWithStoredToken {
                command,
                stderr: with(&used_stored_token(self.auth.login())),
            },
            Explains::Refused(refused) if token_refused(&stderr) => WorkspaceError::Git {
                command,
                stderr: with(refused),
            },
            _ => WorkspaceError::Git { command, stderr },
        }
    }
}

pub(crate) fn used_stored_token(name: &str) -> String {
    format!("Foundry used the stored token {name}.")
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
                explains: Explains::Nothing,
            })),
            Credential::Project { login, machine } => match self.auth(vec![login.clone()]).await {
                Ok(auth) => Ok(Some(Access {
                    auth,
                    explains: Explains::Refused(format!(
                        "GitHub refused the login {login} on {machine}. \
                             Sign in with GitHub again."
                    )),
                })),
                Err(WorkspaceError::NoToken(NoToken::Unset { .. })) => Ok(None),
                Err(e) => Err(e),
            },
            Credential::Service { remote, otherwise } => match self.service(remote).await? {
                Some(access) => Ok(Some(access)),
                None => Box::pin(self.access(*otherwise)).await,
            },
        }
    }

    async fn service(&self, remote: HostRemote) -> Result<Option<Access>, WorkspaceError> {
        let Some(secrets) = self.secrets.clone() else {
            return Ok(None);
        };
        let data = self.data.clone();
        let access = tokio::task::spawn_blocking(move || {
            let held = match remote.pick(&*secrets) {
                Ok(Some(held)) => held,
                Ok(None) => return Ok(None),
                Err(source) => {
                    return Err(NoToken::Host {
                        host: remote.host().to_owned(),
                        source,
                    });
                }
            };
            Ok(Some(Access {
                auth: GitAuth::for_host(remote.host(), held, &data)?,
                explains: Explains::Service { url: remote.url() },
            }))
        })
        .await?;
        Ok(access?)
    }
}

fn token_refused(stderr: &str) -> bool {
    stderr.contains("Authentication failed for")
        || stderr.contains("The requested URL returned error: 403")
}
