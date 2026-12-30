use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::path::Path;

use foundry_proto::factory::Provider;

use crate::claude_auth::CONFIG_DIR_VAR;
use crate::codex_auth::HOME_VAR;

const SIGN_IN_VARS: &str = "{sign-in variables}";

const INSTALL_FIRST: &str = r#"name=$1 url=$2 shell=$3 program=$4 scratch=$5
shift 5
printf '%s is not installed on this machine. Installing it from %s.\n' "$name" "$url"
if curl -fsSL --proto-redir '=https' "$url" -o "$scratch/install" &&
  (unset {sign-in variables}; export CODEX_NON_INTERACTIVE=1 GROK_BIN_DIR="$HOME/.local/bin"; exec "$shell" "$scratch/install" </dev/null) &&
  command -v "$program" >/dev/null 2>&1
then
  rm -f -- "$scratch/install"
  exec "$@"
fi
rm -rf -- "$scratch"
tty=$(stty -g) && stty -icanon min 0 time 0 && cat >/dev/null
stty "$tty"
printf '%s could not be installed. Press Enter to close.\n' "$name"
read -r _
exit 1"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installer {
    pub name: &'static str,
    pub url: Cow<'static, str>,
    pub shell: &'static str,
}

impl Installer {
    const fn new(name: &'static str, url: &'static str, shell: &'static str) -> Self {
        Self {
            name,
            url: Cow::Borrowed(url),
            shell,
        }
    }

    pub(crate) fn then(
        &self,
        program: &str,
        scratch: &Path,
        argv: &[String],
        env: &[(String, String)],
    ) -> Vec<String> {
        let mut unset = vec![HOME_VAR, CONFIG_DIR_VAR];
        unset.extend(env.iter().map(|(name, _)| name.as_str()));
        let mut first = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            INSTALL_FIRST.replace(SIGN_IN_VARS, &unset.join(" ")),
            "sh".to_owned(),
            self.name.to_owned(),
            self.url.clone().into_owned(),
            self.shell.to_owned(),
            program.to_owned(),
            scratch.display().to_string(),
        ];
        first.extend_from_slice(argv);
        first
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installers {
    pub claude: Installer,
    pub codex: Installer,
    pub antigravity: Installer,
    pub grok: Installer,
}

pub const INSTALLERS: Installers = Installers {
    claude: Installer::new("Claude", "https://claude.ai/install.sh", "bash"),
    codex: Installer::new("Codex", "https://chatgpt.com/codex/install.sh", "sh"),
    antigravity: Installer::new(
        "Antigravity",
        "https://antigravity.google/cli/install.sh",
        "bash",
    ),
    grok: Installer::new("Grok", "https://x.ai/cli/install.sh", "bash"),
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Latest {
    pub claude: Cow<'static, str>,
    pub codex: Cow<'static, str>,
    pub antigravity: Cow<'static, str>,
    pub grok: Cow<'static, str>,
}

pub const LATEST: Latest = Latest {
    claude: Cow::Borrowed("https://downloads.claude.ai/claude-code-releases/latest"),
    codex: Cow::Borrowed("https://releases.openai.com/codex/channels/latest"),
    antigravity: Cow::Borrowed(
        "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{platform}.json",
    ),
    grok: Cow::Borrowed("https://x.ai/cli/stable"),
};

impl Latest {
    pub(crate) fn of(&self, provider: Provider) -> Option<String> {
        let url = match provider {
            Provider::Claude => &self.claude,
            Provider::Codex => &self.codex,
            Provider::Antigravity => &self.antigravity,
            Provider::Grok => &self.grok,
            Provider::Unknown => return None,
        };
        let platform = platform(std::env::consts::OS, std::env::consts::ARCH);
        Some(url.replace("{platform}", &platform))
    }
}

fn platform(os: &str, arch: &str) -> String {
    let os = if os == "macos" { "darwin" } else { os };
    let arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}_{arch}")
}

pub(crate) fn update_vars() -> Vec<(&'static str, OsString)> {
    let bin = std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/bin"));
    [("CODEX_NON_INTERACTIVE", OsString::from("1"))]
        .into_iter()
        .chain(bin.map(|bin| ("GROK_BIN_DIR", bin.into_os_string())))
        .collect()
}

pub(crate) fn path_with_local_bin(
    search: Option<&OsStr>,
    user_home: Option<&OsStr>,
) -> Option<OsString> {
    let search = search?;
    let user_home = Path::new(user_home?);
    if !user_home.is_absolute() {
        return None;
    }
    let local_bin = user_home.join(".local/bin");
    let mut dirs: Vec<_> = std::env::split_paths(search).collect();
    if dirs.contains(&local_bin) {
        return None;
    }
    dirs.push(local_bin);
    std::env::join_paths(dirs).ok()
}

#[cfg(test)]
impl Installers {
    pub(crate) fn from(url: &str) -> Self {
        let all = INSTALLERS;
        let from = |installer: Installer| Installer {
            url: Cow::Owned(url.to_owned()),
            ..installer
        };
        Self {
            claude: from(all.claude),
            codex: from(all.codex),
            antigravity: from(all.antigravity),
            grok: from(all.grok),
        }
    }

    pub(crate) fn stand_in(script: &Path) -> Self {
        Self::from(&format!("file://{}", script.display()))
    }
}

#[cfg(test)]
impl Latest {
    pub(crate) fn stand_in(url: &str) -> Self {
        let at = |cli: &str| Cow::Owned(format!("{url}/{cli}"));
        Self {
            claude: at("claude"),
            codex: at("codex"),
            antigravity: at("antigravity"),
            grok: at("grok"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_is_given_the_names_an_install_exports() {
        let (_, exported) = INSTALL_FIRST.split_once("export ").unwrap();
        let (exported, _) = exported.split_once(';').unwrap();
        let home = std::env::var("HOME").unwrap();
        let given: Vec<_> = update_vars()
            .into_iter()
            .map(|(name, value)| format!("{name}={}", value.to_str().unwrap()))
            .collect();
        let exported = exported.replace("$HOME", &home).replace('"', "");
        assert_eq!(exported.split(' ').collect::<Vec<_>>(), given);
    }

    #[test]
    fn each_clis_latest_version_is_read_from_its_vendors_own_address() {
        let of = |provider| LATEST.of(provider);
        assert_eq!(
            of(Provider::Claude).as_deref(),
            Some("https://downloads.claude.ai/claude-code-releases/latest")
        );
        assert_eq!(
            of(Provider::Codex).as_deref(),
            Some("https://releases.openai.com/codex/channels/latest")
        );
        assert_eq!(
            of(Provider::Antigravity),
            Some(format!(
                "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{}.json",
                platform(std::env::consts::OS, std::env::consts::ARCH)
            ))
        );
        assert_eq!(
            of(Provider::Grok).as_deref(),
            Some("https://x.ai/cli/stable")
        );
        assert_eq!(of(Provider::Unknown), None);
    }

    #[test]
    fn antigravitys_manifest_is_named_for_the_system_and_the_processor() {
        for (os, arch, named) in [
            ("linux", "x86_64", "linux_amd64"),
            ("linux", "aarch64", "linux_arm64"),
            ("macos", "x86_64", "darwin_amd64"),
            ("macos", "aarch64", "darwin_arm64"),
        ] {
            assert_eq!(platform(os, arch), named);
        }
    }

    #[test]
    fn each_provider_is_installed_from_its_vendors_own_script() {
        let of = |installer: &Installer| {
            let Installer { name, url, shell } = installer.clone();
            (name, url.into_owned(), shell)
        };
        assert_eq!(
            [
                of(&INSTALLERS.claude),
                of(&INSTALLERS.codex),
                of(&INSTALLERS.antigravity),
                of(&INSTALLERS.grok),
            ],
            [
                ("Claude", "https://claude.ai/install.sh".to_owned(), "bash"),
                (
                    "Codex",
                    "https://chatgpt.com/codex/install.sh".to_owned(),
                    "sh"
                ),
                (
                    "Antigravity",
                    "https://antigravity.google/cli/install.sh".to_owned(),
                    "bash"
                ),
                ("Grok", "https://x.ai/cli/install.sh".to_owned(), "bash"),
            ]
        );
    }

    mod the_daemons_path {
        use super::*;

        fn with(search: Option<&str>, user_home: Option<&str>) -> Option<String> {
            path_with_local_bin(search.map(OsStr::new), user_home.map(OsStr::new))
                .map(|path| path.into_string().unwrap())
        }

        #[test]
        fn ends_with_the_users_local_bin_whether_or_not_the_folder_exists() {
            assert_eq!(
                with(Some("/usr/bin:/bin"), Some("/home/not-there")).as_deref(),
                Some("/usr/bin:/bin:/home/not-there/.local/bin")
            );
        }

        #[test]
        fn is_left_alone_when_it_has_that_folder_already() {
            for has in ["/u/.local/bin:/bin", "/bin:/u/.local/bin/"] {
                assert_eq!(with(Some(has), Some("/u")), None, "{has}");
            }
        }

        #[test]
        fn is_left_alone_when_it_or_the_home_is_not_known() {
            assert_eq!(with(None, Some("/u")), None);
            for user_home in [None, Some(""), Some("u")] {
                assert_eq!(with(Some("/bin"), user_home), None, "{user_home:?}");
            }
        }
    }
}
