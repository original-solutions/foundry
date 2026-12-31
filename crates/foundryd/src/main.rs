//! `foundryd`: the command line. Each command calls the module that owns it; one whose plan task
//! is not done yet exits 2.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::builder::NonEmptyStringValueParser;
use clap::{Parser, Subcommand};
use foundryd::checks::start;
use foundryd::factory::config;
use foundryd::sessions::antigravity_events;
use foundryd::{daemon, dashboard, factory, join, scripts, secrets, service, session_keys, status};
use serde_yaml_ng::{Mapping, Value};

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
    #[command(about = "The factory's runs, and a check of a repo's `.dw/config.yml`")]
    Factory {
        #[command(subcommand)]
        command: FactoryCommand,
    },
    #[command(about = "A check of a ticket tracker against Foundry's tracker contract")]
    Tracker {
        #[command(subcommand)]
        command: TrackerCommand,
    },
    #[command(about = "Whether this machine appends the fleet's lessons to its skills source")]
    Lessons {
        #[command(subcommand)]
        command: LessonsCommand,
    },
    #[command(
        about = "The checks this machine keeps for a pull request's review and the scripts it keeps for events; this version does not run them yet"
    )]
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    #[command(about = "This machine's identity, for enrolling it at the gateway's issuer")]
    Keys {
        #[command(subcommand)]
        command: KeysCommand,
    },
    #[command(hide = true)]
    ReviewRound {
        #[arg(required = true, num_args = 1..=3, value_name = "MODE_AND_REQUEST")]
        args: Vec<String>,
    },
    #[command(hide = true)]
    AgyEvent {
        #[arg(long)]
        session_dir: PathBuf,
        #[arg(long)]
        curl: PathBuf,
        source: antigravity_events::Source,
    },
    #[command(hide = true)]
    AgyStarted { pid: u32 },
    #[command(hide = true)]
    CheckStart {
        #[arg(long)]
        proxy: Option<PathBuf>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    #[command(hide = true)]
    ScriptKeeper,
}

#[derive(Subcommand)]
enum SecretCommand {
    #[command(about = "Store the gateway key (`gateway`), its management key \
            (`gateway-management`), the gateway URL (`gateway-url`, an http or https URL), the \
            notification webhook (`notify-webhook`, an http or https URL), the Vims access token \
            (`vims`), a project's tracker token (`tracker:<project>`, with the project's id), \
            a GitHub token (`github:<login>`) or a secret a check or a script names \
            (`plugin:<name>:<SECRET>`), read as one line from stdin, or a GitHub App \
            (`github-app:<owner>`), read to the end of stdin: the App ID on the first line and \
            its PEM private key (`-----BEGIN RSA PRIVATE KEY-----`) after it, as in \
            `{ echo 5972789; cat key.pem; } | foundryd secret set github-app:original-solutions`.")]
    Set {
        #[arg(
            help = "The secret's name: `gateway`, `gateway-management`, `gateway-url`, `notify-webhook`, `vims`, `tracker:<project>`, `github:<login>`, `github-app:<owner>` or `plugin:<name>:<SECRET>`, where a login, and an owner, is letters, digits, - and _, at most 39 characters"
        )]
        name: String,
    },
    #[command(
        about = "Clear the stored gateway key (`gateway`), gateway management key (`gateway-management`) or gateway URL (`gateway-url`); with no gateway URL stored, sessions on this machine use FOUNDRY_GATEWAY_URL when it is set and Claude Code's own login when it is not"
    )]
    Clear {
        #[arg(help = "The secret's name: `gateway`, `gateway-management` or `gateway-url`")]
        name: String,
    },
}

#[derive(Subcommand)]
enum PluginCommand {
    #[command(
        about = "Write a new script in a folder of that name here: Python that sets a badge when \
            a pull request opens"
    )]
    New {
        #[arg(help = "Its name: lowercase letters, digits and -, at most 40 characters")]
        name: String,
    },
    #[command(
        about = "Run a script once on a sample event, and print what each place would show",
        long_about = "Run a script once on a sample event, and print what each place would show, \
            its settings page, its log, and each field of its answer that breaks a rule. It needs \
            no install and no daemon. The script itself runs as you, so what it does outside \
            Foundry is real. It gets the secrets set for its name on this machine."
    )]
    Try {
        #[arg(help = "The folder that holds its `plugin.json`")]
        folder: PathBuf,
        #[arg(
            long,
            conflicts_with = "action",
            help = "The event to give it, such as `gate.failed` [default: the first one its `plugin.json` names]"
        )]
        event: Option<String>,
        #[arg(long, help = "The id of the action to press, instead of an event")]
        action: Option<String>,
        #[arg(
            long,
            value_name = "ID=VALUE",
            help = "A setting's value for this start, in place of its default; can be given again"
        )]
        set: Vec<String>,
    },
    #[command(
        about = "Keep a check or a script on this machine, by its digest",
        long_about = "Keep a check or a script on this machine, by its digest. Shows its name, \
            version, command, secrets and what keeping it agrees to, and copies its folder after \
            a yes: a check to `$FOUNDRY_HOME/plugins/<name>/<digest>/`, and a script, read-only, \
            to `$FOUNDRY_HOME/scripts/<name>/<digest>/`."
    )]
    Add {
        #[arg(help = "The folder that holds its `plugin.json`")]
        folder: PathBuf,
        #[arg(long, help = "Answer yes without being asked")]
        yes: bool,
    },
    #[command(
        about = "Show each check and script kept here, and whether each secret it names is set"
    )]
    List,
    #[command(about = "Remove every digest of a check or a script, and its secrets")]
    Remove {
        #[arg(help = "Its name")]
        name: String,
        #[arg(long, help = "Answer yes without being asked")]
        yes: bool,
    },
    #[command(
        about = "Stop every script on this machine at once, and then across the fleet",
        long_about = "Stop every script on this machine at once, and then across the fleet. It \
            works when the web does not answer, names the machines that have not confirmed, and \
            hides what scripts show on runs. `off` brings each script back with its own switch \
            as it was. Checks, trackers and Foundry's own plugins go on."
    )]
    SafeMode {
        #[arg(value_parser = ["on", "off"], help = "`on` or `off`")]
        choice: String,
    },
    #[command(
        about = "Print the last 20 starts of a script on this machine",
        long_about = "Print the last 20 starts of a script on this machine, the newest last. Each \
            is shown with what started it, what the script answered and the last 64 KiB of its \
            log. A script is started only on the machine that coordinates."
    )]
    Log {
        #[arg(help = "Its name")]
        name: String,
    },
}

#[derive(Subcommand)]
enum TrackerCommand {
    #[command(
        about = "Check that a tracker keeps the seven promises of the tracker contract",
        long_about = "Check that a tracker keeps the seven promises of the tracker contract. It \
            prints a line for each promise, with PASS or FAIL and what was seen, and exits 1 when \
            any fails. It says what it needs before it changes anything: a scope made for testing, \
            two tickets that nobody needs, a token on standard input or in a file, and a person to \
            press Ready where a token cannot. It changes only the tickets you name, and closes \
            both. It releases its claims when it ends, on a failure too."
    )]
    Check {
        #[arg(help = "The tracker's address, https://")]
        address: String,
        #[arg(long, value_name = "ID", help = "The id of a scope made for testing")]
        scope: Option<String>,
        #[arg(
            long = "ticket",
            value_name = "KEY",
            help = "An open ticket of that scope that nobody needs. Name two"
        )]
        tickets: Vec<String>,
        #[arg(
            long,
            value_name = "PATH",
            help = "A file whose first line is the token. Without it, the token is read from \
                standard input"
        )]
        token_file: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum LessonsCommand {
    #[command(
        about = "Turn on or off the appending of held lessons to this machine's skills source folders",
        long_about = "Turn on or off the appending of held lessons to this machine's skills source \
            folders. With it on, the daemon appends each held lesson for a skill in this \
            machine's skills hub to `references/field-lessons.md` in the skill's source folder, \
            when that folder is in a git work tree, and then removes the lesson from the \
            fleet's settings. It never commits. Turn it on on one machine only."
    )]
    WriteHere {
        #[arg(value_parser = ["on", "off"], help = "`on` or `off`")]
        choice: String,
    },
}

#[derive(Subcommand)]
enum KeysCommand {
    #[command(about = "Print `<machine id> <public key>`, the line the gateway's operator enrolls")]
    Show,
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
    #[command(
        about = "Check that a `.dw/config.yml` loads, with the loader the factory itself uses",
        long_about = "Check that a `.dw/config.yml` loads, with the loader the factory itself uses. \
            Each problem prints as `<file>: <field>: <message>`, or `<file>: <message>` for a \
            problem with the whole file, where `<file>` is the file checked, and the check exits 1 \
            when any prints. Each key the factory reads and ignores prints a note, which leaves the exit \
            code alone. A merge setting the factory will not act on prints a note too. \
            So does each workflow of the repository the file is in that runs on a push to a \
            `foundry-queue-build/` branch. The merge queue of this build makes no such branch: \
            only a machine on an older build that coordinates the fleet builds candidates there. \
            The check exits 0 when the file loads.\n\n\
            It cannot check rules that compare the file with the fleet's settings, such as a \
            project's logins against its `instructors`. It reads no network and no secret."
    )]
    Check {
        #[arg(
            default_value = config::PATH,
            help = "The file to check"
        )]
        path: PathBuf,
    },
    #[command(
        about = "Print a starter `.dw/config.yml` to stdout, which `factory check` accepts",
        long_about = "Print a starter `.dw/config.yml` to stdout, which `factory check` accepts. \
            It names `--login` as the only instructor, runs each `--gate` command in the order \
            given and starts from `--base`, with an empty `provision`, `limits.gate_retries` 2 and \
            `autonomy: pr`, and every other limit left to its default. It writes no file: send \
            stdout to `.dw/config.yml` and commit that file to the repo's default branch \
            yourself.\n\n\
            It reads no network, no secret and no file."
    )]
    Init {
        #[arg(
            long,
            value_parser = NonEmptyStringValueParser::new(),
            help = "The GitHub login whose comments instruct the factory, the only entry of `instructors`"
        )]
        login: String,
        #[arg(
            long,
            required = true,
            value_parser = NonEmptyStringValueParser::new(),
            help = "A command the gate runs from the repo's root; repeat it for each command, in order"
        )]
        gate: Vec<String>,
        #[arg(
            long,
            default_value = "main",
            value_parser = NonEmptyStringValueParser::new(),
            help = "The branch each run starts from and opens its pull request against"
        )]
        base: String,
    },
}

fn starter_config(login: &str, gate: &[String], base: &str) -> Value {
    let strings =
        |items: &[String]| Value::Sequence(items.iter().cloned().map(Value::String).collect());
    let mut limits = Mapping::new();
    limits.insert("gate_retries".into(), 2.into());
    let mut factory = Mapping::new();
    factory.insert("instructors".into(), strings(&[login.to_owned()]));
    factory.insert("base".into(), base.into());
    factory.insert("provision".into(), Value::Sequence(Vec::new()));
    factory.insert("gate".into(), strings(gate));
    factory.insert("limits".into(), Value::Mapping(limits));
    factory.insert("autonomy".into(), "pr".into());
    let mut root = Mapping::new();
    root.insert("factory".into(), Value::Mapping(factory));
    Value::Mapping(root)
}

fn factory_init(login: &str, gate: &[String], base: &str) -> ExitCode {
    match serde_yaml_ng::to_string(&starter_config(login, gate, base)) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(cause) => {
            eprintln!("foundryd factory init: the file cannot be written as YAML: {cause}");
            ExitCode::FAILURE
        }
    }
}

fn workflow_notes(path: &Path) {
    for workflow in config::workflows_on_queue_build(path) {
        println!(
            "note: {workflow}: runs on a push to a foundry-queue-build/ branch; this build makes none, so leave those branches out only while a machine on an older build can coordinate the fleet"
        );
    }
}

fn factory_check(path: &Path) -> ExitCode {
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("{}: cannot be read", path.display());
        return ExitCode::FAILURE;
    };
    match config::parse(&text) {
        Ok(loaded) => {
            if loaded.owner_set {
                println!("note: factory.owner: is ignored; the lease decides which machine acts");
            }
            if loaded.arbiter_set {
                println!(
                    "note: factory.arbiter: is ignored; turn rulings on in Settings → Director"
                );
            }
            for note in &loaded.merge_notes {
                println!("note: {note}");
            }
            workflow_notes(path);
            ExitCode::SUCCESS
        }
        Err(refused) => {
            for mut error in refused.errors {
                error.file = path.display().to_string();
                eprintln!("{error}");
            }
            workflow_notes(path);
            ExitCode::FAILURE
        }
    }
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
        Command::Factory {
            command: FactoryCommand::Check { path },
        } => factory_check(&path),
        Command::Factory {
            command: FactoryCommand::Init { login, gate, base },
        } => factory_init(&login, &gate, &base),
        Command::Tracker {
            command:
                TrackerCommand::Check {
                    address,
                    scope,
                    tickets,
                    token_file,
                },
        } => factory::tracker::command::command(factory::tracker::command::Ask {
            address,
            scope,
            tickets,
            token_file,
        }),
        Command::Lessons {
            command: LessonsCommand::WriteHere { choice },
        } => foundryd::lessons::write_here_command(choice == "on"),
        Command::Plugin { command } => match command {
            PluginCommand::New { name } => scripts::new::new_command(&name),
            PluginCommand::Try {
                folder,
                event,
                action,
                set,
            } => scripts::trial::try_command(&scripts::trial::Ask {
                folder,
                event,
                action,
                set,
            }),
            PluginCommand::Add { folder, yes } => scripts::command::add_command(&folder, yes),
            PluginCommand::List => scripts::command::list_command(),
            PluginCommand::Remove { name, yes } => scripts::command::remove_command(&name, yes),
            PluginCommand::SafeMode { choice } => {
                scripts::safe_mode::safe_mode_command(choice == "on")
            }
            PluginCommand::Log { name } => scripts::command::log_command(&name),
        },
        Command::Keys {
            command: KeysCommand::Show,
        } => session_keys::show_command(),
        Command::ReviewRound { args } => review::command(&args),
        Command::AgyEvent {
            session_dir,
            curl,
            source,
        } => antigravity_events::command(&session_dir, &curl, source),
        Command::AgyStarted { pid } => antigravity_events::started_command(pid),
        Command::CheckStart { proxy, command } => start::command(proxy.as_deref(), &command),
        Command::ScriptKeeper => scripts::keeper::command(),
    }
}
