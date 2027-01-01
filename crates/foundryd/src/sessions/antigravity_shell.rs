use std::path::{Path, PathBuf};

use super::{SessionError, claude, grok};
use crate::antigravity::account_env;

const FOLDER: &str = "antigravity-shell";
const ZSH: &str = ".zshenv";
const BASH: &str = "bash_env";
const USER_HOME: &str = "FOUNDRY_USER_HOME";
const CARRIED: [(&str, &str); 5] = [
    ("ZDOTDIR", "FOUNDRY_USER_ZDOTDIR"),
    ("BASH_ENV", "FOUNDRY_USER_BASH_ENV"),
    (
        "DBUS_SESSION_BUS_ADDRESS",
        "FOUNDRY_USER_DBUS_SESSION_BUS_ADDRESS",
    ),
    ("XDG_RUNTIME_DIR", "FOUNDRY_USER_XDG_RUNTIME_DIR"),
    ("SSH_CONNECTION", "FOUNDRY_USER_SSH_CONNECTION"),
];
const READ_AS_ZSH_DOES: &str = r#"if [ -r "${ZDOTDIR-$HOME}/.zshenv" ]; then
  . "${ZDOTDIR-$HOME}/.zshenv"
fi
"#;
const READ_AS_BASH_DOES: &str = r#"if shopt -q login_shell; then
  if [ -r "$HOME/.bash_profile" ]; then
    . "$HOME/.bash_profile"
  elif [ -r "$HOME/.bash_login" ]; then
    . "$HOME/.bash_login"
  elif [ -r "$HOME/.profile" ]; then
    . "$HOME/.profile"
  fi
fi
if [ -n "${BASH_ENV-}" ]; then
  eval "if [ -r \"$BASH_ENV\" ]; then . \"$BASH_ENV\"; fi"
fi
"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountShell {
    home: String,
    user_home: String,
    folder: PathBuf,
    carried: Vec<(&'static str, Option<String>)>,
}

impl AccountShell {
    pub fn new(
        data: &Path,
        home: &str,
        user_home: &str,
        inherited: impl Fn(&str) -> Option<String>,
    ) -> Self {
        Self {
            home: home.to_owned(),
            user_home: user_home.to_owned(),
            folder: data.join(FOLDER),
            carried: CARRIED
                .iter()
                .map(|(name, carrier)| (*carrier, inherited(name)))
                .collect(),
        }
    }

    pub fn argv(&self) -> Vec<String> {
        let unset = self
            .carried
            .iter()
            .filter(|(_, value)| value.is_none())
            .flat_map(|(carrier, _)| ["-u".to_owned(), (*carrier).to_owned()]);
        let file = |name: &str| self.folder.join(name).to_string_lossy().into_owned();
        let set = [
            (USER_HOME, self.user_home.clone()),
            ("ZDOTDIR", self.folder.to_string_lossy().into_owned()),
            ("BASH_ENV", file(BASH)),
        ];
        let carried = self
            .carried
            .iter()
            .filter_map(|(carrier, value)| Some((*carrier, value.clone()?)));
        let assigned = set
            .into_iter()
            .chain(carried)
            .map(|(name, value)| format!("{name}={value}"));
        account_env(&self.home)
            .argv()
            .into_iter()
            .chain(std::iter::once("env".to_owned()))
            .chain(unset)
            .chain(assigned)
            .collect()
    }

    pub fn write(&self) -> Result<(), SessionError> {
        claude::private_dir(&self.folder)?;
        let put_back = put_back();
        let zsh = format!("{put_back}{READ_AS_ZSH_DOES}");
        let bash = format!("{put_back}{READ_AS_BASH_DOES}");
        grok::keep(&self.folder, ZSH, zsh.as_bytes(), 0o600)?;
        grok::keep(&self.folder, BASH, bash.as_bytes(), 0o600)
    }
}

fn put_back() -> String {
    let home = format!("export HOME=\"${USER_HOME}\"\nunset {USER_HOME}\n");
    let others = CARRIED.iter().map(|(name, carrier)| {
        format!(
            "if [ -n \"${{{carrier}+x}}\" ]; then\n  export {name}=\"${carrier}\"\nelse\n  unset {name}\nfi\nunset {carrier}\n"
        )
    });
    std::iter::once(home).chain(others).collect()
}

#[cfg(test)]
mod tests;
