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
WORD = re.compile(r"[A-Za-z0-9_-]+")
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


def url(text, mask):
    scheme = text.find("://") + 3
    out = [text[:scheme]]
    rest = text[scheme:]
    cut = first(rest, "/?#")
    authority, rest = rest[:cut], rest[cut:]
    at = authority.rfind("@") + 1
    userinfo, host = authority[:at], authority[at:]
    out += [words(userinfo, mask), words(host, mask)]
    out.append(github(rest, mask) if host.lower() == "github.com" else words(rest, mask))
    return "".join(out)


def scan(text, mask):
    out = []
    start = 0
    at = 0
    while True:
        found = SCHEME.search(text, at)
        if found is None:
            break
        body = URL_CHARS.match(text, found.end()).group().rstrip(".:!?")
        end = found.end() + len(body)
        out += [words(text[start:found.start()], mask), url(text[found.start():end], mask)]
        start = at = end
    out.append(words(text[start:], mask))
    return "".join(out)


def plain(text):
    return scan(USERINFO.sub("://" + USER_HIDDEN + "@", text), False)


def masked(text):
    users = [(found.start() + 3, found.end() - 1) for found in USERINFO.finditer(text)]
    starred = USERINFO.sub(lambda found: "://" + "*" * (len(found.group()) - 4) + "@", text)
    covered = scan(starred, True)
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

ESCAPE = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")


WORD_CHARS = frozenset("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")


def bridge(char):
    return char in " \t\r" or (ord(char) > 127 and not char.isalnum())


def gaps(seen):
    found = []
    at = seen.find("\n")
    while at >= 0:
        start = at
        while start > 0 and bridge(seen[start - 1]):
            start -= 1
        end = at + 1
        while end < len(seen) and bridge(seen[end]):
            end += 1
        found.append((start, end))
        at = seen.find("\n", at + 1)
    return found


def run_before(seen, end):
    start = end
    while start > 0 and seen[start - 1] in WORD_CHARS:
        start -= 1
    return start


def run_after(seen, start):
    end = start
    while end < len(seen) and seen[end] in WORD_CHARS:
        end += 1
    return end


def join_rows(seen, covered, rows):
    for start, end in rows:
        head = run_before(seen, start)
        tail = run_after(seen, end)
        before, after = seen[head:start], seen[end:tail]
        if not before or not after or len(before) + len(after) < 24:
            continue
        joined = before + after
        if not (LETTER.search(joined) and DIGIT.search(joined)):
            continue
        hidden_before = WORD_MASK in covered[head:start]
        hidden_after = WORD_MASK in covered[end:tail]
        if len(before) >= 24 and not hidden_before or len(after) >= 24 and not hidden_after:
            continue
        if hidden_before and not DIGIT.search(after) or hidden_after and not DIGIT.search(before):
            continue
        covered[head:start] = [WORD_MASK] * (start - head)
        covered[end:tail] = [WORD_MASK] * (tail - end)


def join_users(seen, covered, rows):
    keep = []
    at = 0
    for start, end in rows:
        keep.extend(range(at, start))
        at = end
    keep.extend(range(at, len(seen)))
    joined = masked("".join(seen[index] for index in keep))
    index = joined.find(USER_MASK)
    while index >= 0:
        covered[keep[index]] = USER_MASK
        index = joined.find(USER_MASK, index + 1)


def pane(text):
    view = []
    where = []
    size = len(text)
    at = 0
    while at < size:
        if text[at] == "\x1b":
            found = ESCAPE.match(text, at)
            if found:
                at = found.end()
                continue
        view.append(text[at])
        where.append(at)
        at += 1
    seen = "".join(view)
    covered = list(masked(seen))
    rows = gaps(seen)
    join_rows(seen, covered, rows)
    join_users(seen, covered, rows)
    marks = bytearray(size)
    for index, mark in enumerate(covered):
        if mark == WORD_MASK:
            marks[where[index]] = 1
        elif mark == USER_MASK:
            marks[where[index]] = 2
    out = []
    at = 0
    while at < size:
        value = marks[at]
        end = at + 1
        while end < size and marks[end] == value:
            end += 1
        if value == 1:
            out.append(HIDDEN)
        elif value == 2:
            out.append(USER_HIDDEN)
        else:
            out.append(text[at:end])
        at = end
    return "".join(out)


screen = sys.stdin.buffer.read().decode("utf-8", "surrogateescape")
sys.stdout.buffer.write(pane(screen).encode("utf-8", "surrogateescape"))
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
