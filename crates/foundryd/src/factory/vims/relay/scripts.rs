use std::borrow::Cow;

use foundry_proto::ids::{MachineId, SessionId};

use crate::factory::vims::Exec;
use crate::sessions::claude;
use crate::skills::deliver::script_for;

pub const ROOT: &str = "/root/.foundry";
pub const JOURNAL: &str = "events.ndjson";
pub const HOOKS: &str = "hooks.json";

pub const EXIT_NOT_OWNER: i32 = 3;
pub const EXIT_SESSION_EXISTS: i32 = 4;
pub const EXIT_NOT_READY: i32 = 5;
pub const EXIT_WORK_FOUND: i32 = 6;
pub const EXIT_SENT_ALREADY: i32 = 7;
pub const EXIT_NOT_RUNNING: i32 = 8;

pub const READ_LIMIT: u64 = 65536;

pub fn session_dir(session: SessionId) -> String {
    format!("{ROOT}/{session}")
}

pub fn tmux_name(session: SessionId) -> String {
    format!("foundry-{session}")
}

pub fn body_path(dir: &str, n: u32) -> String {
    format!("{dir}/body-{n}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub generation: u64,
    pub machine: MachineId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub dir: String,
    pub session: SessionId,
    pub owner: Owner,
}

impl Caller {
    pub fn new(session: SessionId, owner: Owner) -> Self {
        Self {
            dir: session_dir(session),
            session,
            owner,
        }
    }

    fn args(&self) -> Vec<String> {
        vec![
            self.dir.clone(),
            tmux_name(self.session),
            self.owner.generation.to_string(),
            self.owner.machine.to_string(),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Manual,
    Factory {
        effort: String,
        extra: Vec<String>,
        builder: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub checkout: String,
    pub model: String,
    pub resume: Option<String>,
    pub kind: Kind,
    pub hooks: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
}

macro_rules! prelude {
    () => {
        r#"mask=$(umask)
umask 077
dir=$1
name=$2
gen=$3
machine=$4
shift 4
case "$gen" in '' | *[!0123456789]*) echo "the generation is not a number"; exit 2 ;; esac
case "$machine" in '' | *[!0123456789abcdef-]*) echo "the machine id is not an id"; exit 2 ;; esac
t() {
  (umask "$mask" && tmux "$@") 8>&- 9>&-
}
lock() {
  exec 9>> "$dir/lock" || { echo "the session's lock could not be opened"; exit 1; }
}
owned() {
  if [ ! -d "$dir" ]; then
    echo "no fence has passed for this session"
    exit 3
  fi
  lock
  flock -s 9 || { echo "the session's lock could not be taken"; exit 1; }
  if [ ! -s "$dir/owner" ]; then
    echo "no fence has passed for this session"
    exit 3
  fi
  read -r og om < "$dir/owner"
  if [ "$og" != "$gen" ] || [ "$om" != "$machine" ]; then
    echo "generation $og on machine $om owns this session"
    exit 3
  fi
}
running() {
  t has-session -t "$name" 2> /dev/null || { echo "the session is not running"; exit "${1:-1}"; }
}
put() {
  if [ -d "$2" ]; then
    echo "$2 is a folder"
    return 1
  fi
  mv -f "$1" "$2"
}
claimed() {
  if [ -d "$1" ]; then
    echo "$2 was claimed by an earlier attempt"
    exit 7
  fi
}
claim() {
  local said
  if said=$(mkdir "$1" 2>&1); then
    return 0
  fi
  claimed "$1" "$2"
  echo "$2 could not be claimed: $said"
  exit 1
}
"#
    };
}

pub const FENCE_SCRIPT: &str = concat!(
    "# foundry:relay-fence\n",
    prelude!(),
    r#"higher() {
  [ "${#1}" -gt "${#2}" ] || { [ "${#1}" -eq "${#2}" ] && (export LC_ALL=C; [[ "$1" > "$2" ]]); }
}
may() {
  og=
  om=
  [ -s "$dir/owner" ] || return 0
  read -r og om < "$dir/owner"
  case "$og" in '' | *[!0123456789]*) return 0 ;; esac
  if [ "$og" = "$gen" ] && [ "$om" = "$machine" ]; then
    return 0
  fi
  higher "$gen" "$og"
}
refuse() {
  echo "fence refused: generation $og on machine $om owns this session"
  exit 3
}
mkdir -p "$dir" && chmod 700 "$dir" || { echo "the session folder could not be made"; exit 1; }
lock
flock -s 9 || { echo "the session's lock could not be taken"; exit 1; }
may || refuse
flock -u 9
got=
for ((i = 0; i < 30; i++)); do
  if flock -x -n 9; then got=1; break; fi
  t detach-client -s "$name" > /dev/null 2>&1
  if flock -x -w 1 9; then got=1; break; fi
done
[ -n "$got" ] || { echo "the session's lock stayed held"; exit 1; }
may || refuse
printf '%s %s\n' "$gen" "$machine" > "$dir/.owner.part" && put "$dir/.owner.part" "$dir/owner" || {
  echo "the owner could not be written"
  exit 1
}
t detach-client -s "$name" > /dev/null 2>&1
echo "fenced for generation $gen on machine $machine"
"#
);

pub const LAUNCH_SCRIPT: &str = concat!(
    "# foundry:relay-launch\n",
    prelude!(),
    crate::factory::vims::stdin_take!(),
    crate::factory::vims::trust!(),
    r#"len=$1
checkout=$2
shift 2
digits "$len" "the length of standard input"
owned
exec 8>> "$dir/launch.lock" && flock -x 8 || { echo "the launch lock could not be taken"; exit 1; }
if t has-session -t "$name" 2> /dev/null; then
  echo "the session is running already, so nothing was launched"
  exit 4
fi
for a; do
  [ "$a" = "$dir/skills" ] && [ ! -f "$a/.claude/skills/factory-build/SKILL.md" ] && { echo ""#,
    crate::skills::hub_not_reached!(),
    crate::skills::deliver::install_there!(),
    r#""; exit 1; }
done
if ! { take "$len" "$dir/.hooks.part" && put "$dir/.hooks.part" "$dir/hooks.json"; } 2>&1; then
  rm -f "$dir/.hooks.part"
  echo "the hooks file could not be written"
  exit 1
fi
journal="$dir/events.ndjson"
size=0
if [ -f "$journal" ]; then
  size=$(wc -c < "$journal") || { echo "the journal could not be read"; exit 1; }
fi
printf '%s\n' "$((size))" > "$dir/launch-offset" || { echo "the launch offset could not be written"; exit 1; }
if [ -d "$dir/skills/.claude" ]; then
  trust "$dir/skills" > /dev/null 2>&1 || { echo "the skills folder could not be marked trusted"; exit 1; }
fi
if ! t new-session -d -s "$name" -x 200 -y 50 -c "$checkout" claude --settings "$dir/hooks.json" "$@" 2>&1; then
  t kill-session -t "$name" > /dev/null 2>&1
  echo "tmux could not start the session"
  exit 1
fi
echo launched
"#
);

macro_rules! guard {
    () => {
        r#"journal_state() {
  local guard
  guard=$(cat <<'FOUNDRY_GUARD'
import json
import sys

AGENT_KINDS = ("subagent", "workflow")
AT_WORK = ("running", "pending")
IDLE_MESSAGE = "Claude is waiting for your input"


def whole_lines(chunk):
    for raw in chunk.split(b"\n"):
        try:
            line = json.loads(raw)
        except ValueError:
            continue
        if isinstance(line, dict):
            yield line


def last_word(message):
    if not isinstance(message, str) or not message.strip():
        return False
    last = message.rstrip().rsplit("\n", 1)[-1].rstrip()
    return last.startswith("FACTORY-DONE") or last.startswith("FACTORY-STOP")


def agent_at_work(task):
    return (
        isinstance(task, dict)
        and task.get("type") in AGENT_KINDS
        and task.get("status") in AT_WORK
    )


try:
    with open(sys.argv[1], "rb") as journal:
        data = journal.read()
except FileNotFoundError:
    data = b""
data = data[: data.rfind(b"\n") + 1]
try:
    with open(sys.argv[2]) as mark:
        launched = int(mark.read().strip() or "0")
except (FileNotFoundError, ValueError):
    launched = 0
prompts = sum(
    1 for line in whole_lines(data) if line.get("hook_event_name") == "UserPromptSubmit"
)
state = "starting"
for line in whole_lines(data[launched:]):
    if state == "finished":
        break
    hook = line.get("hook_event_name")
    if hook == "SessionEnd":
        if line.get("reason") not in ("clear", "resume"):
            state = "finished"
    elif hook == "SessionStart":
        if state == "starting":
            state = "idle"
    elif hook in ("UserPromptSubmit", "PreToolUse", "PostToolUse"):
        state = "working"
    elif hook == "PostToolUseFailure":
        if state != "idle":
            state = "working"
    elif hook == "Notification":
        notice = (
            line.get("notification_type") == "idle_prompt"
            or line.get("message") == IDLE_MESSAGE
        )
        if not notice and state in ("starting", "working"):
            state = "waiting"
    elif hook == "Stop":
        tasks = line.get("background_tasks")
        in_flight = isinstance(tasks, list) and any(agent_at_work(t) for t in tasks)
        if in_flight and not last_word(line.get("last_assistant_message")):
            state = "working"
        else:
            state = "idle"
print(state, prompts)
FOUNDRY_GUARD
)
  read -r state count <<< "$(python3 -c "$guard" "$dir/events.ndjson" "$dir/launch-offset" < /dev/null)"
  if [ -z "$count" ]; then
    echo "the journal could not be read"
    exit 1
  fi
}
"#
    };
}

pub const PROMPT_SCRIPT: &str = concat!(
    "# foundry:relay-prompt\n",
    prelude!(),
    crate::factory::vims::stdin_take!(),
    guard!(),
    r#"len=$1
digits "$len" "the length of standard input"
owned
claimed "$dir/prompted" "the first prompt"
running
journal_state
if [ "$state" != idle ]; then
  echo "the session is $state, not idle, so the first prompt was not typed"
  exit 5
fi
part="$dir/.prompt.part"
trap 'rm -f "$part"' EXIT
if ! take "$len" "$part" 2>&1; then
  echo "the prompt could not be read"
  exit 1
fi
claim "$dir/prompted" "the first prompt"
t load-buffer -b "$name" - < "$part" 2>&1 || {
  rmdir "$dir/prompted"
  echo "the prompt could not be loaded"
  exit 1
}
t paste-buffer -p -d -b "$name" -t "$name" 2>&1 || {
  t delete-buffer -b "$name" > /dev/null 2>&1
  rmdir "$dir/prompted"
  echo "the prompt could not be pasted"
  exit 1
}
t send-keys -t "$name" Enter 2>&1 || { echo "the prompt was pasted and Enter could not be typed"; exit 1; }
echo prompted
"#
);

pub const SEND_SCRIPT: &str = concat!(
    "# foundry:relay-send\n",
    prelude!(),
    crate::factory::vims::stdin_take!(),
    guard!(),
    r#"len=$1
n=$2
want=$3
body=$4
digits "$len" "the length of standard input"
digits "$n" "the message"
digits "$want" "the prompt count"
owned
claimed "$dir/sent-$n" "message $n"
running
journal_state
if [ "$state" != idle ] || [ "$count" != "$want" ]; then
  echo "the session is $state with $count prompts, not idle with $want, so message $n was not sent"
  exit 5
fi
if ! IFS= read -r -d '' line; then
  echo "standard input ended before the line of message $n did"
  exit 1
fi
if [ -z "$line" ]; then
  echo "message $n has no line"
  exit 2
fi
case "$line" in
  *[[:cntrl:]]*)
    echo "the line of message $n holds a control character"
    exit 2
    ;;
esac
rest=$((len - $(printf '%s' "$line" | wc -c) - 1))
if [ "$rest" -lt 0 ]; then
  echo "standard input is shorter than the line of message $n"
  exit 2
fi
if [ "$body" != body ] && [ "$rest" -ne 0 ]; then
  echo "standard input holds $rest bytes after the line of message $n, which has no body"
  exit 2
fi
if [ "$body" = body ]; then
  part="$dir/.body-$n.part"
  trap 'rm -f "$part"' EXIT
  if ! take "$rest" "$part" 2>&1; then
    echo "the body of message $n could not be read"
    exit 1
  fi
fi
claim "$dir/sent-$n" "message $n"
if [ "$body" = body ] && ! put "$part" "$dir/body-$n" 2>&1; then
  rmdir "$dir/sent-$n"
  echo "the body of message $n could not be written"
  exit 1
fi
t send-keys -l -t "$name" -- "$line" 2>&1 || {
  rmdir "$dir/sent-$n"
  echo "the line of message $n could not be typed"
  exit 1
}
t send-keys -t "$name" Enter 2>&1 || { echo "the line of message $n was typed and Enter could not be"; exit 1; }
echo "sent message $n"
"#
);

pub const ATTACH_SCRIPT: &str = concat!(
    "# foundry:relay-attach\n",
    prelude!(),
    r#"access=$1
owned
running
case "$access" in
  read-only) t attach-session -r -f ignore-size -t "$name" ;;
  read-write) t attach-session -t "$name" ;;
  *) echo "an attach is read-only or read-write"; exit 2 ;;
esac
"#
);

pub const CAPTURE_SCRIPT: &str = concat!(
    "# foundry:relay-capture\n",
    prelude!(),
    "hider=$(cat <<'FOUNDRY_HIDER'\n",
    super::hook::hide_program!(),
    r#"FOUNDRY_HIDER
)
owned
running
t capture-pane -p -J -t "$name" 2>&1 | python3 -I -c "$hider"
[ "${PIPESTATUS[0]}${PIPESTATUS[1]}" = 00 ] || exit 1
"#
);

pub const SEED_SCRIPT: &str = concat!(
    "# foundry:relay-seed\n",
    prelude!(),
    "hider=$(cat <<'FOUNDRY_HIDER'\n",
    super::hook::hider!(),
    r#"

import re
import sys

ESCAPE = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
screen = sys.stdin.buffer.read().decode("utf-8", "surrogateescape")
shown = []
for line in screen.splitlines(keepends=True):
    bare = ESCAPE.sub("", line)
    hidden = hide(bare, "")
    shown.append(line if hidden == bare else hidden)
sys.stdout.buffer.write("".join(shown).encode("utf-8", "surrogateescape"))
FOUNDRY_HIDER
)
owned
running 8
t capture-pane -p -J -e -S -10000 -t "$name" 2>&1 | python3 -I -c "$hider"
[ "${PIPESTATUS[0]}${PIPESTATUS[1]}" = 00 ] || exit 1
"#
);

pub const KILL_SCRIPT: &str = concat!(
    "# foundry:relay-kill\n",
    prelude!(),
    r#"owned
if ! t has-session -t "$name" 2> /dev/null; then
  echo "the session had ended"
  exit 0
fi
t kill-session -t "$name" 2>&1 || { echo "the session could not be killed"; exit 1; }
echo killed
"#
);

pub const READ_SCRIPT: &str = concat!(
    "# foundry:relay-read\n",
    prelude!(),
    crate::factory::vims::digits!(),
    r#"offset=$1
limit=$2
digits "$offset" "the offset"
digits "$limit" "the limit"
owned
if activity=$(t display-message -p -t "$name" '#{window_activity}' 2> /dev/null) && [ -n "$activity" ]; then
  echo "pane $activity"
elif ! t has-session -t "$name" 2> /dev/null; then
  echo nopane
else
  echo "the pane's activity could not be read"
  exit 1
fi
journal="$dir/events.ndjson"
cut=$(cat <<'FOUNDRY_CUT'
import sys

source = sys.stdin.buffer
chunk = source.read(int(sys.argv[1]))
if chunk and not chunk.endswith(b"\n"):
    chunk += source.readline()
sys.stdout.buffer.write(chunk)
while source.read(65536):
    pass
FOUNDRY_CUT
)
if [ -f "$journal" ]; then
  tail -c +"$((offset + 1))" "$journal" | python3 -c "$cut" "$limit"
  [ "${PIPESTATUS[0]}${PIPESTATUS[1]}" = 00 ] || exit 1
fi
"#
);

pub const CHECK_SCRIPT: &str = concat!(
    "# foundry:relay-check\n",
    prelude!(),
    r#"checkout=$1
branch=$2
owned
cd "$checkout" 2> /dev/null || { echo "the checkout is not there"; exit 1; }
heads=()
if [ -n "$branch" ] && git show-ref --verify --quiet "refs/heads/$branch"; then
  heads+=("refs/heads/$branch")
fi
head=$(git rev-parse --verify HEAD 2>&1) || { echo "the checkout has no HEAD: $head"; exit 1; }
heads+=("$head")
top=$(git rev-parse --show-toplevel 2>&1) || { echo "the checkout has no top: $top"; exit 1; }
trees=$(git worktree list --porcelain 2>&1) || { echo "git worktree failed: $trees"; exit 1; }
status=$(mktemp "$dir/.check-status.XXXXXX") || { echo "the check could not make its file"; exit 1; }
found=0
look() {
  local subs sub
  git -C "$1" status --porcelain=v1 -z --untracked-files=all > "$status" 2>&1 || {
    cat "$status"
    rm -f "$status"
    echo "git status failed"
    exit 1
  }
  while IFS= read -r -d '' entry; do
    case "$entry" in R* | C*) IFS= read -r -d '' _ ;; esac
    echo "uncommitted $2${entry:3}"
    found=1
  done < "$status"
  subs=$(git -C "$1" submodule foreach --quiet --recursive 'printf "%s\n" "$displaypath"' 2>&1) || {
    rm -f "$status"
    echo "git submodule failed: $subs"
    exit 1
  }
  while IFS= read -r sub; do
    [ -n "$sub" ] || continue
    echo "submodule $2$sub"
    found=1
  done <<< "$subs"
}
look . ""
while IFS= read -r line; do
  case "$line" in
    "HEAD "*) heads+=("${line#HEAD }") ;;
    "worktree "*)
      tree=${line#worktree }
      [ "$(git -C "$tree" rev-parse --is-inside-work-tree 2> /dev/null)" = true ] || continue
      [ "$(git -C "$tree" rev-parse --show-toplevel)" != "$top" ] || continue
      look "$tree" "$tree/"
      ;;
  esac
done <<< "$trees"
rm -f "$status"
log=$(git log --format='%h %s' "${heads[@]}" --branches --not --remotes -- 2>&1) || {
  echo "git log failed: $log"
  exit 1
}
while IFS= read -r commit; do
  [ -n "$commit" ] || continue
  echo "unpushed $commit"
  found=1
done <<< "$log"
stashes=$(git stash list --format=%gd 2>&1) || {
  echo "git stash failed: $stashes"
  exit 1
}
while IFS= read -r stash; do
  [ -n "$stash" ] || continue
  stash=${stash#stash@\{}
  echo "stash ${stash%\}}"
  found=1
done <<< "$stashes"
if [ "$found" = 1 ]; then
  exit 6
fi
echo clean
"#
);

fn exec_of(script: &str, name: &str, caller: &Caller, args: Vec<String>) -> Exec {
    Exec::script(script, name, caller.args().into_iter().chain(args)).timeout(Some(120))
}

fn stdin_exec_of(
    script: &str,
    name: &str,
    caller: &Caller,
    args: Vec<String>,
    input: Vec<u8>,
) -> Exec {
    Exec::script_with_stdin(script, name, caller.args(), input, args).timeout(Some(120))
}

pub fn fence_exec(caller: &Caller) -> Exec {
    exec_of(FENCE_SCRIPT, "foundry-relay-fence", caller, Vec::new())
}

pub fn launch_exec(caller: &Caller, launch: &Launch) -> Exec {
    let mut args = vec![
        launch.checkout.clone(),
        "--model".to_owned(),
        launch.model.clone(),
    ];
    if let Some(id) = &launch.resume {
        args.extend(["--resume".to_owned(), id.clone()]);
    }
    let mut script = Cow::Borrowed(LAUNCH_SCRIPT);
    if let Kind::Factory {
        effort,
        extra,
        builder,
    } = &launch.kind
    {
        script = script_for(LAUNCH_SCRIPT, builder);
        args.extend(claude::factory_args(effort));
        args.extend(extra.iter().cloned());
    }
    stdin_exec_of(
        &script,
        "foundry-relay-launch",
        caller,
        args,
        launch.hooks.as_bytes().to_vec(),
    )
}

pub fn prompt_exec(caller: &Caller, prompt: &str) -> Exec {
    stdin_exec_of(
        PROMPT_SCRIPT,
        "foundry-relay-prompt",
        caller,
        Vec::new(),
        prompt.as_bytes().to_vec(),
    )
}

pub fn send_exec(caller: &Caller, n: u32, prompts: u64, line: &str, body: Option<&str>) -> Exec {
    let mut stdin = format!("{line}\0").into_bytes();
    stdin.extend(body.unwrap_or_default().as_bytes());
    let has_body = if body.is_some() { "body" } else { "nobody" };
    stdin_exec_of(
        SEND_SCRIPT,
        "foundry-relay-send",
        caller,
        vec![n.to_string(), prompts.to_string(), has_body.to_owned()],
        stdin,
    )
}

pub fn attach_exec(caller: &Caller, access: Access) -> Exec {
    let access = match access {
        Access::ReadOnly => "read-only",
        Access::ReadWrite => "read-write",
    };
    exec_of(
        ATTACH_SCRIPT,
        "foundry-relay-attach",
        caller,
        vec![access.to_owned()],
    )
    .timeout(None)
    .no_wait(false)
}

pub fn capture_exec(caller: &Caller) -> Exec {
    exec_of(CAPTURE_SCRIPT, "foundry-relay-capture", caller, Vec::new())
}

pub fn seed_exec(caller: &Caller) -> Exec {
    exec_of(SEED_SCRIPT, "foundry-relay-seed", caller, Vec::new())
        .timeout(None)
        .no_wait(false)
}

pub fn kill_exec(caller: &Caller) -> Exec {
    exec_of(KILL_SCRIPT, "foundry-relay-kill", caller, Vec::new())
}

pub fn read_exec(caller: &Caller, offset: u64) -> Exec {
    exec_of(
        READ_SCRIPT,
        "foundry-relay-read",
        caller,
        vec![offset.to_string(), READ_LIMIT.to_string()],
    )
}

pub fn check_exec(caller: &Caller, checkout: &str, branch: &str) -> Exec {
    exec_of(
        CHECK_SCRIPT,
        "foundry-relay-check",
        caller,
        vec![checkout.to_owned(), branch.to_owned()],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading<'a> {
    pub pane: Option<u64>,
    pub journal: &'a str,
}

impl<'a> Reading<'a> {
    pub fn read(logs: &'a str) -> Option<Self> {
        let mut rest = logs;
        while let Some((line, after)) = rest.split_once('\n') {
            let pane = match line.split_once(' ') {
                None if line == "nopane" => Some(None),
                Some(("pane", activity)) => activity.trim().parse().ok().map(Some),
                _ => None,
            };
            if let Some(pane) = pane {
                return Some(Self {
                    pane,
                    journal: after,
                });
            }
            rest = after;
        }
        None
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
