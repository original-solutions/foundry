use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus};
use std::thread;

use super::cage;
use super::relay::relay;
use crate::git_auth::with_only_path;

pub(super) const STARTED: &[u8] = b"foundry-check-started\n";

const NOT_READY: u8 = 125;
const NO_COMMAND: u8 = 127;
const SIGNALLED: i32 = 128;

pub(super) fn handed(secrets: &BTreeMap<&str, &str>, input: &[u8]) -> io::Result<Vec<u8>> {
    let secrets = serde_json::to_vec(secrets)?;
    let size = u32::try_from(secrets.len()).map_err(io::Error::other)?;
    Ok([&size.to_be_bytes()[..], &secrets, input].concat())
}

pub fn command(proxy: Option<&Path>, command: &[String]) -> ExitCode {
    match ready(proxy) {
        Ok((secrets, proxy)) => ExitCode::from(run(command, &secrets, proxy.as_deref())),
        Err(error) => {
            eprintln!("the check could not be prepared: {error}");
            ExitCode::from(NOT_READY)
        }
    }
}

fn ready(proxy: Option<&Path>) -> io::Result<(BTreeMap<String, String>, Option<String>)> {
    let mut stdin = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut size = [0; 4];
    stdin.read_exact(&mut size)?;
    let mut secrets = vec![0; usize::try_from(u32::from_be_bytes(size)).map_err(io::Error::other)?];
    stdin.read_exact(&mut secrets)?;
    let secrets = serde_json::from_slice(&secrets)
        .map_err(|_| io::Error::other("its secrets could not be read"))?;
    let proxy = proxy.map(|socket| bridge(socket.to_owned())).transpose()?;
    let mut stdout = io::stdout();
    stdout.write_all(STARTED)?;
    stdout.flush()?;
    Ok((secrets, proxy))
}

fn bridge(socket: PathBuf) -> io::Result<String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let address = listener.local_addr()?;
    thread::Builder::new().spawn(move || {
        for client in listener.incoming().flatten() {
            let Ok(server) = UnixStream::connect(&socket) else {
                continue;
            };
            let _ = thread::Builder::new().spawn(move || relay(client, server));
        }
    })?;
    Ok(format!("http://{address}"))
}

fn run(command: &[String], secrets: &BTreeMap<String, String>, proxy: Option<&str>) -> u8 {
    let Some((program, words)) = command.split_first() else {
        eprintln!("the package names no command");
        return NO_COMMAND;
    };
    let mut check = with_only_path(program);
    check
        .args(words)
        .envs(secrets)
        .env("HOME", cage::HOME)
        .env("PATH", cage::PATH)
        .env("TMPDIR", cage::TEMP);
    if let Some(proxy) = proxy {
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
            check.env(name, proxy);
        }
    }
    match check.status() {
        Ok(status) => code_of(status),
        Err(error) => {
            eprintln!("the check's command did not start: {error}");
            NO_COMMAND
        }
    }
}

fn code_of(status: ExitStatus) -> u8 {
    let code = status
        .code()
        .unwrap_or_else(|| SIGNALLED + status.signal().unwrap_or_default());
    u8::try_from(code).unwrap_or(u8::MAX)
}
