//! `foundryd`: the command line. Each command calls the module that owns it; one whose plan task
//! is not done yet exits 2.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use foundryd::{daemon, dashboard, factory, join, secrets, service, status};

#[path = "workspaces/review.rs"]
mod review;

#[derive(Parser)]
#[command(name = "foundryd", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon.
    Run,
    /// Install the daemon as a launchd agent or a systemd unit.
    Install,
    /// Remove the launchd agent or systemd unit.
    Uninstall,
    /// Show this machine's daemon and its peers.
    Status,
    /// Open this machine's web UI in the default browser.
    Dashboard,
    /// Join a fleet with a one-time code from a machine already in it.
    Join {
        /// The address of a machine already in the fleet.
        address: String,
        /// The one-time code shown in that machine's UI.
        code: String,
    },
    /// Keep a secret in this machine's secret store.
    Secret {
        #[command(subcommand)]
        command: SecretCommand,
    },
    /// The GitHub logins this machine holds for the factory.
    Github {
        #[command(subcommand)]
        command: GithubCommand,
    },
    /// The factory's runs.
    Factory {
        #[command(subcommand)]
        command: FactoryCommand,
    },
    #[command(hide = true)]
    ReviewRound {
        #[arg(required = true, num_args = 1..=3, value_name = "MODE_AND_REQUEST")]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SecretCommand {
    /// Store the gateway key (`gateway`), its management key (`gateway-management`), the gateway
    /// URL (`gateway-url`, an http or https URL), the Vims access token (`vims`) or a GitHub
    /// token (`github:<login>`), read as one line from stdin, or a GitHub App (`github-app:<owner>`), read to the end of stdin: the App ID on the first
    /// line and its PEM private key (`-----BEGIN RSA PRIVATE KEY-----`) after it, as in
    /// `{ echo 5972789; cat key.pem; } | foundryd secret set github-app:original-solutions`.
    Set {
        /// The secret's name: `gateway`, `gateway-management`, `gateway-url`, `vims`, `github:<login>` or
        /// `github-app:<owner>`, where a login, and an owner, is letters, digits, - and _, at
        /// most 39 characters.
        name: String,
    },
    #[command(
        about = "Clear the stored gateway URL (`gateway-url`), so sessions on this machine use FOUNDRY_GATEWAY_URL when it is set and Claude Code's own login when it is not"
    )]
    Clear {
        #[arg(help = "The secret's name: only `gateway-url` can be cleared")]
        name: String,
    },
}

#[derive(Subcommand)]
enum GithubCommand {
    /// Name `login` as this machine's default, read when a project's factory is turned on while
    /// this machine is coordinator.
    Default {
        /// The GitHub login.
        login: String,
    },
}

#[derive(Subcommand)]
enum FactoryCommand {
    /// Write every run this machine holds into `dir`, in the runner's layout.
    Export {
        /// The directory to write into.
        dir: PathBuf,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Run => daemon::run(),
        Command::Status => status::status(),
        Command::Dashboard => dashboard::dashboard(),
        Command::Install => service::install(),
        Command::Uninstall => service::uninstall(),
        Command::Join { address, code } => join::join(&address, &code),
        Command::Secret {
            command: SecretCommand::Set { name },
        } => secrets::set_command(&name),
        Command::Secret {
            command: SecretCommand::Clear { name },
        } => secrets::clear_command(&name),
        Command::Github {
            command: GithubCommand::Default { login },
        } => secrets::github_default_command(&login),
        Command::Factory {
            command: FactoryCommand::Export { dir },
        } => factory::ledger::export::command(&dir),
        Command::ReviewRound { args } => review::command(&args),
    }
}
