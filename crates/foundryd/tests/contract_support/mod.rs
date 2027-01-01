use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const KEYS: [&str; 11] = [
    "sk-",
    "xai-",
    "eyJ",
    "AIza",
    "ya29.",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
];

pub fn printable<'a>(text: &str, secrets: impl IntoIterator<Item = &'a String>) -> String {
    let mut out = text.to_string();
    let mut longest_first: Vec<_> = secrets.into_iter().filter(|s| !s.is_empty()).collect();
    longest_first.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in longest_first {
        out = out.replace(secret.as_str(), "<removed>");
    }
    if let Some(home) = std::env::var("HOME").ok().filter(|home| home.len() > 1) {
        out = without_encoded(&out.replace(&home, "~"), &home);
    }
    let of_a_word = |c: char| c.is_ascii_alphanumeric() || "-_.*+@%".contains(c);
    let mut clean = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while !rest.is_empty() {
        let end = rest.find(|c| !of_a_word(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        clean.push_str(&printable_word(word));
        let mut chars = after.chars();
        clean.extend(chars.next());
        rest = chars.as_str();
    }
    clean
}

pub fn without_encoded(text: &str, home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = after_encoded(rest, home) {
            out.push('~');
            rest = after;
        } else {
            out.push('%');
            rest = &rest[1..];
        }
    }
    out + rest
}

fn after_encoded<'a>(text: &'a str, home: &str) -> Option<&'a str> {
    let mut rest = text.as_bytes();
    for byte in home.bytes() {
        let code = format!("%{byte:02X}");
        let is_code = rest
            .get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case(code.as_bytes()));
        rest = if is_code {
            &rest[3..]
        } else {
            rest.strip_prefix(&[byte])?
        };
    }
    text.get(text.len() - rest.len()..)
}

pub fn printable_word(word: &str) -> String {
    if let Some((name, host)) = word.split_once('@')
        && !name.is_empty()
        && host.contains('.')
    {
        return "<address>".to_string();
    }
    let begins = |at: &usize| {
        let before = &word[..*at];
        !before.ends_with(|c: char| c.is_ascii_alphanumeric()) || ["n", "r", "t"].contains(&before)
    };
    let key = KEYS
        .iter()
        .flat_map(|start| word.match_indices(start).map(|(at, _)| at))
        .filter(begins)
        .min();
    if let Some(at) = key.filter(|at| word.len() - at >= 12) {
        return format!("{}<removed>", &word[..at]);
    }
    let opaque = word
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|run| {
            run.len() >= 40
                && run.contains(|c: char| c.is_ascii_digit())
                && run.contains(|c: char| c.is_ascii_uppercase())
                && run.contains(|c: char| c.is_ascii_lowercase())
        });
    if opaque {
        return "<removed>".to_string();
    }
    word.to_string()
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn write_private(path: &Path, text: &str) {
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

pub fn git(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(["-c", "user.name=foundry"])
        .args(["-c", "user.email=foundry@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "git {args:?}: {said}");
    String::from_utf8_lossy(&done.stdout).trim().to_string()
}

pub fn on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("the contract needs `{name}` on PATH"))
}

pub fn filled(text: &str, values: &[(&str, String)]) -> String {
    values.iter().fold(text.to_string(), |text, (name, value)| {
        let quoted = serde_json::to_string(value).unwrap();
        text.replace(&format!("@{name}@"), &quoted[1..quoted.len() - 1])
    })
}

pub fn placeholders(text: &str) -> BTreeSet<String> {
    let named =
        |word: &&str| !word.is_empty() && word.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    text.lines()
        .flat_map(|line| line.split('@').skip(1).filter(named))
        .map(str::to_string)
        .collect()
}

pub fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                if chars.by_ref().any(|c| ('@'..='~').contains(&c)) {
                    out.push(' ');
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn terminal_replies(kept: &mut Vec<u8>, chunk: &[u8]) -> Vec<u8> {
    const QUERIES: [(&[u8], &[u8]); 2] = [(b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b[c", b"\x1b[?62c")];
    let old = kept.len();
    kept.extend_from_slice(chunk);
    let mut replies = Vec::new();
    for start in 0..kept.len() {
        for (query, reply) in QUERIES {
            if kept[start..].starts_with(query) && start + query.len() > old {
                replies.extend_from_slice(reply);
            }
        }
    }
    kept.drain(..kept.len().saturating_sub(3));
    replies
}

pub fn send_all(mut master: &File, bytes: &[u8]) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    let mut sent = 0;
    while sent < bytes.len() {
        match master.write(&bytes[sent..]) {
            Ok(n) => sent += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= until {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
