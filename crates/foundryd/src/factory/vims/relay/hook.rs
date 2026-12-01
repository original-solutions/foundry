use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::scripts::{JOURNAL, Kind};
use crate::sessions::claude::{self, shell_quote};

macro_rules! hider {
    () => {
        r##"import re

HIDDEN = "•••"
USER_HIDDEN = "***"
WORD_MASK = "\x00"
USER_MASK = "\x01"
WHITESPACE = "\t\n\x0b\x0c\r \x85\xa0                　"
WORD_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-"
WORD = re.compile("[" + re.escape(WORD_CHARS) + "]+")
LETTER = re.compile(r"[A-Za-z]")
DIGIT = re.compile(r"[0-9]")
USERINFO = re.compile("://[^/?#" + WHITESPACE + "]*@")
SCHEME = re.compile(r"https?://", re.IGNORECASE | re.ASCII)
URL_CHARS = re.compile(r"[A-Za-z0-9\-._~:/?#@!$&*+=%]*")
HEX = re.compile(r"[0-9A-Fa-f]+")
NUMBER = re.compile(r"[0-9]+")
PULL = re.compile(r"https://github\.com/([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)/pull/([1-9][0-9]{0,15})")
ANCHORS = ("issuecomment-", "discussion_r", "pullrequestreview-")
COMMIT_PAGES = ("commit", "commits", "blob", "tree", "blame", "raw")
STOP_LINES = ("FACTORY-STOP: needs-info", "FACTORY-STOP: stuck")
DONE = "FACTORY-DONE: "
LARGEST_PULL = 2**53 - 1


def words(text, mask=False):
    def word(match):
        found = match.group()
        if len(found) >= 24 and LETTER.search(found) and DIGIT.search(found):
            return WORD_MASK * len(found) if mask else HIDDEN
        return found

    return WORD.sub(word, text)


def is_number(text):
    return NUMBER.fullmatch(text) is not None


def is_commit(text):
    return len(text) in (40, 64) and HEX.fullmatch(text) is not None


def first(text, marks):
    found = [at for at in (text.find(mark) for mark in marks) if at >= 0]
    return min(found) if found else len(text)


def diff_lines(lines):
    def one(line):
        return line[:1] in ("L", "R") and is_number(line[1:])

    if not lines:
        return True
    if "-" in lines:
        start, end = lines.split("-", 1)
        return one(start) and one(end)
    return one(lines)


def anchor(fragment):
    for name in ANCHORS:
        if fragment.startswith(name):
            return is_number(fragment[len(name):])
    if not fragment.startswith("diff-"):
        return False
    diff = fragment[len("diff-"):]
    cut = first(diff, "LR")
    return is_commit(diff[:cut]) and diff_lines(diff[cut:])


def commit_place(segments):
    rest = segments[3:]
    if not rest:
        return None
    if rest[0] in COMMIT_PAGES:
        return (4, False)
    if rest[0] == "compare":
        return (4, True)
    if len(rest) >= 3 and rest[0] == "pull" and is_number(rest[1]):
        if rest[2] == "commits":
            return (6, False)
        if rest[2] == "files":
            return (6, True)
    return None


def commit(segment, mask):
    found = segment
    for suffix in (".patch", ".diff"):
        if segment.endswith(suffix):
            found = segment[: -len(suffix)]
            break
    return segment if is_commit(found) else words(segment, mask)


def github(rest, mask):
    cut = first(rest, "?#")
    path, rest = rest[:cut], rest[cut:]
    segments = path.split("/")
    place = commit_place(segments)
    out = []
    for n, segment in enumerate(segments):
        if n:
            out.append("/")
        if place is None or place[0] != n:
            out.append(words(segment, mask))
            continue
        sides = None
        if place[1]:
            for between in ("...", ".."):
                if between in segment:
                    sides = segment.split(between, 1) + [between]
                    break
        if sides:
            out += [commit(sides[0], mask), sides[2], commit(sides[1], mask)]
        else:
            out.append(commit(segment, mask))
    cut = first(rest, "#")
    out.append(words(rest[:cut], mask))
    if rest[cut:]:
        fragment = rest[cut + 1:]
        out += ["#", fragment if anchor(fragment) else words(fragment, mask)]
    return "".join(out)


def split_url(text):
    scheme = text.find("://") + 3
    rest = text[scheme:]
    cut = first(rest, "/?#")
    authority = rest[:cut]
    at = authority.rfind("@") + 1
    return scheme, authority[:at], authority[at:], scheme + cut


def url(text, mask):
    scheme, userinfo, host, path = split_url(text)
    out = [text[:scheme], words(userinfo, mask), words(host, mask)]
    rest = text[path:]
    out.append(github(rest, mask) if host.lower() == "github.com" else words(rest, mask))
    return "".join(out)


def urls(text):
    found_all = []
    at = 0
    while True:
        found = SCHEME.search(text, at)
        if found is None:
            return found_all
        body = URL_CHARS.match(text, found.end()).group().rstrip(".:!?")
        at = found.end() + len(body)
        found_all.append((found.start(), at))


def scan(text, mask):
    out = []
    start = 0
    for begin, end in urls(text):
        out += [words(text[start:begin], mask), url(text[begin:end], mask)]
        start = end
    out.append(words(text[start:], mask))
    return "".join(out)


def plain(text):
    return scan(USERINFO.sub("://" + USER_HIDDEN + "@", text), False)


def star(text):
    return USERINFO.sub(lambda found: "://" + "*" * (len(found.group()) - 4) + "@", text)


def masked(text):
    users = [(found.start() + 3, found.end() - 1) for found in USERINFO.finditer(text)]
    covered = scan(star(text), True)
    out = []
    at = 0
    for start, end in users:
        out += [covered[at:start], USER_MASK * (end - start)]
        at = end
    out.append(covered[at:])
    return "".join(out)


def result_line(line, repo):
    if line in STOP_LINES:
        return True
    if not repo or not line.startswith(DONE):
        return False
    found = PULL.fullmatch(line[len(DONE):])
    return (
        found is not None
        and int(found.group(3)) <= LARGEST_PULL
        and (found.group(1) + "/" + found.group(2)).lower() == repo.lower()
    )


def hide(text, repo):
    trimmed = text.rstrip(WHITESPACE)
    cut = trimmed.rfind("\n") + 1
    if trimmed and result_line(trimmed[cut:], repo):
        return plain(text[:cut]) + text[cut:]
    return plain(text)
"##
    };
}

macro_rules! hide_program {
    () => {
        concat!(
            $crate::factory::vims::relay::hook::hider!(),
            r##"

import sys

screen = sys.stdin.buffer.read().decode("utf-8", "surrogateescape")
sys.stdout.buffer.write(hide(screen, "").encode("utf-8", "surrogateescape"))
"##
        )
    };
}

pub(crate) use {hide_program, hider};

pub const HIDE: &str = hide_program!();

pub const APPEND: &str = concat!(
    hider!(),
    r##"

import fcntl
import json
import os
import sys

SESSION_ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
LARGEST_MARKER = 2**32 - 1
NOTICE = "<task-notification>"


def clean(text):
    return text.encode("utf-8", "replace").decode("utf-8")


def shown(value, repo):
    if isinstance(value, str):
        return hide(clean(value), repo)
    if isinstance(value, list):
        return [shown(item, repo) for item in value]
    if isinstance(value, dict):
        return {shown(key, repo): shown(item, repo) for key, item in value.items()}
    return value


def marker(prompt, folder):
    named = re.compile(
        r"\[foundry message ([1-9][0-9]{0,9})\]|"
        + re.escape(folder + "/body-")
        + r"([1-9][0-9]{0,9})(?![0-9A-Za-z_-])"
    )
    found = None
    for match in named.finditer(prompt):
        n = int(match.group(1) or match.group(2))
        if n <= LARGEST_MARKER:
            found = n
    return found


def journal_line(event, folder, repo):
    name = event.get("hook_event_name")
    if not isinstance(name, str):
        return None
    line = {"hook_event_name": shown(name, repo)}

    def keep(key):
        value = event.get(key)
        if isinstance(value, str):
            line[key] = shown(value, repo)

    if name == "SessionStart":
        session = event.get("session_id")
        if isinstance(session, str) and SESSION_ID.fullmatch(session):
            line["session_id"] = session
    elif name == "SessionEnd":
        keep("reason")
    elif name == "Notification":
        keep("notification_type")
        keep("message")
    elif name == "Stop":
        keep("last_assistant_message")
    elif name == "PermissionRequest":
        keep("tool_name")
        if event.get("tool_input") is not None:
            line["tool_input"] = shown(event["tool_input"], repo)
    elif name == "UserPromptSubmit":
        prompt = event.get("prompt")
        prompt = prompt if isinstance(prompt, str) else ""
        if prompt.startswith(NOTICE):
            line["task_notification"] = True
        else:
            n = marker(prompt, folder)
            if n is not None:
                line["marker"] = n
    tasks = event.get("background_tasks")
    if isinstance(tasks, list):
        line["background_tasks"] = [
            {
                key: shown(task[key], repo)
                for key in ("type", "status")
                if isinstance(task.get(key), str)
            }
            for task in tasks
            if isinstance(task, dict)
        ]
    return line


def append(path, data):
    fd = os.open(path, os.O_RDWR | os.O_APPEND | os.O_CREAT, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        size = os.fstat(fd).st_size
        if size and os.pread(fd, 1, size - 1) != b"\n":
            data = b"\n" + data
        view = memoryview(data)
        while view:
            view = view[os.write(fd, view):]
    finally:
        os.close(fd)


def main():
    folder, path, repo = sys.argv[1], sys.argv[2], sys.argv[3]
    try:
        event = json.loads(sys.stdin.buffer.read().decode("utf-8", "replace"))
    except ValueError:
        return
    if not isinstance(event, dict):
        return
    line = journal_line(event, folder, repo)
    if line is None:
        return
    data = json.dumps(line, ensure_ascii=True, separators=(",", ":")) + "\n"
    append(path, data.encode("ascii"))


main()
"##
);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JournalLine {
    pub hook_event_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_assistant_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_tasks: Option<Vec<BackgroundTask>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub task_notification: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTask {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

pub fn command(folder: &str, repo: &str) -> String {
    format!(
        "python3 -I -c {} {} {} {} > /dev/null 2>&1; true",
        shell_quote(APPEND),
        shell_quote(folder),
        shell_quote(&format!("{folder}/{JOURNAL}")),
        shell_quote(repo)
    )
}

pub fn settings(kind: &Kind, folder: &str, repo: &str) -> Value {
    let command = command(folder, repo);
    match kind {
        Kind::Manual => claude::settings_around(&command),
        Kind::Factory { .. } => claude::factory_settings_around(&command),
    }
}

#[cfg(test)]
mod tests;
