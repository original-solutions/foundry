use std::fs::File;
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::signal::unix::{SignalKind, signal};

use super::acts::{Act, Hands, plain};
use super::check::{Pace, Plan, check};
use super::client::{Address, Token};

const NEEDS: &str = "\
This check reads and changes a real tracker. It needs:
  - a scope made for testing, named with --scope
  - two open tickets of that scope that nobody needs, each named with --ticket. The check changes
    only these. It leaves comments on the first, and it closes both.
  - a token of the tracker, as one line on standard input or in the file --token-file names
  - a person signed in to the tracker who may press Ready on both tickets, because a token cannot.
    The check says what to do and waits up to 15 minutes for each.
  - a second person in the scope, for the first ticket to be assigned to for a while
  - a comment on the first ticket by a person who may not press Ready on it while it is assigned to
    the token's person, and who did not write the other comment the check asks for. If everybody
    may press it, the check says what to write in its place, and it does not check that part.
It releases its claims and removes its two connections when it ends, on a failure and on Ctrl-C
too. It takes up to 2 minutes for that. A second Ctrl-C ends it at once and may leave a claim.
";
const LONGEST_TOKEN_LINE: u64 = 64 * 1024;
const FAILED: u8 = 1;
const USAGE: u8 = 2;

pub struct Ask {
    pub address: String,
    pub scope: Option<String>,
    pub tickets: Vec<String>,
    pub token_file: Option<PathBuf>,
}

struct Printer;

impl Hands for Printer {
    fn ask(&mut self, act: &Act) {
        say(&format!("DO     {act}"));
    }
}

pub fn command(ask: Ask) -> ExitCode {
    say(NEEDS);
    let plan = match plan(ask) {
        Ok(plan) => plan,
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "foundryd tracker check: {why}");
            return ExitCode::from(USAGE);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    if let Err(error) = stop_on_a_signal(Arc::clone(&stop), left_at_once(&plan)) {
        let _ = writeln!(
            std::io::stderr(),
            "foundryd tracker check: signals cannot be watched: {error}"
        );
        return ExitCode::FAILURE;
    }
    let report = check(&plan, Pace::default(), &stop, &mut Printer);
    for line in report.lines() {
        say(&line);
    }
    if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn plan(ask: Ask) -> Result<Plan, String> {
    let address = Address::for_test(&ask.address).map_err(|error| error.to_string())?;
    let scope = ask.scope.ok_or("name a scope made for testing, --scope")?;
    let [first, second] = <[String; 2]>::try_from(ask.tickets)
        .map_err(|_| "name two tickets, --ticket <KEY> --ticket <KEY>")?;
    let token = match ask.token_file {
        Some(path) => token_in(&path)?,
        None if std::io::stdin().is_terminal() => {
            return Err("send the token on standard input, or name its file, --token-file".into());
        }
        None => first_line(std::io::stdin().lock())?,
    };
    let token = Token::parse(&token).map_err(|error| error.to_string())?;
    Ok(Plan {
        address,
        token,
        scope,
        first,
        second,
    })
}

fn token_in(path: &Path) -> Result<String, String> {
    let file = File::open(path)
        .map_err(|error| format!("the token file cannot be opened: {}", error.kind()))?;
    first_line(BufReader::new(file))
}

fn first_line(from: impl BufRead) -> Result<String, String> {
    let mut line = String::new();
    from.take(LONGEST_TOKEN_LINE)
        .read_line(&mut line)
        .map_err(|error| format!("the token cannot be read: {}", error.kind()))?;
    Ok(line)
}

fn left_at_once(plan: &Plan) -> String {
    format!(
        "Stopped at once. {} and {} may still be claimed: a person who may press Ready on them can \
         release them in the tracker. The tracker may still count the two connections of this check.",
        plain(&plan.first),
        plain(&plan.second)
    )
}

fn stop_on_a_signal(stop: Arc<AtomicBool>, left: String) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let entered = runtime.enter();
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    drop(entered);
    std::thread::Builder::new()
        .name("tracker-check-signals".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                let mut asked = false;
                loop {
                    let hung_up = tokio::select! {
                        _ = interrupt.recv() => false,
                        _ = terminate.recv() => false,
                        _ = hangup.recv() => true,
                    };
                    if asked && !hung_up {
                        say(&left);
                        std::process::exit(i32::from(FAILED));
                    }
                    asked |= !hung_up;
                    if stop.swap(true, Ordering::SeqCst) && hung_up {
                        continue;
                    }
                    say(
                        "Stopping. The check releases its claims first, for up to 2 minutes. \
                         A second Ctrl-C stops it at once.",
                    );
                }
            });
        })?;
    Ok(())
}

fn say(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", text.trim_end()).and_then(|()| out.flush());
}
