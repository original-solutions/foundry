//! A turn's scripts and what they print (P2c, "How a run maps" → Turns, Messages).
//!
//! A Vims run's session is Claude Code run headless in the workspace, one `claude -p` per turn,
//! and everything done there is one `vims exec` of a script in this file, run as
//! `bash -lc <script> <name> <args…>` (a login shell, so `claude` and `node` are on the `PATH`
//! as the setup commands find them). The first line of each script is a marker comment, so a
//! test of the fake can tell the scripts apart. The launch script fixes the flags every turn
//! has, `-p --output-format json --dangerously-skip-permissions`, and adds `--add-dir` of the
//! skills folder or `--plugin-dir` by turn 1's skills check; the model, the effort,
//! `factory_context_args` and `--resume` follow, and the line and the body arrive on standard input.
//!
//! What the workspace's disk holds, under [`SESSIONS_DIR`], outside the checkout:
//!
//! ```text
//! <SESSIONS_DIR>/<foundry session id>/        mode 0700
//!     body-<n>.md                             the body of turn n's message
//!     skills/                                 the hub or the plugin the worker delivered, if any
//!     turn-<n>/                               made by the launch of turn n, and only once
//!         line                                the line, as it came on standard input
//!         hub or plugin                       turn 1 only: `skills/.claude` or `skills/foundry` was there
//!         start, pid                          the supervisor's start time, then its process id
//!         out.part, err                       Claude Code's output (working file), its errors
//!         result.json                         `out.part`, moved into place in one step
//! ```
//!
//! The folder `turn-<n>` is P2c's "Launched at most once": making a folder either happens or
//! not, so one launch is allowed and no second, whatever happens to the call or its answer.

use std::sync::LazyLock;

use foundry_proto::ids::SessionId;
use serde_json::Value;

use super::Exec;
use crate::factory::messages;
use crate::lessons;
use crate::sessions::claude;
use crate::skills::deliver::script_for;

/// Where the workspace keeps a session's files: outside every checkout.
pub const SESSIONS_DIR: &str = "/workspace/.foundry";

/// The folder of the session `session` on the workspace's disk.
pub fn session_dir(session: SessionId) -> String {
    format!("{SESSIONS_DIR}/{session}")
}

/// The file the body of turn `n` of `session` is written to.
pub fn body_path(session: SessionId, n: u32) -> String {
    format!("{}/body-{n}.md", session_dir(session))
}

/// What the scripts share: the start time of a live process, which with its id names a process
/// that was started once (field 22 of `/proc/<pid>/stat`, counted after the command's closing
/// parenthesis, which the command's own name may hold). A zombie is gone.
macro_rules! proc_helpers {
    () => {
        r#"
starttime() {
  local s
  IFS= read -r s 2> /dev/null < "/proc/$1/stat" || return 1
  s=${s##*) }
  set -- $s
  [ "$1" = Z ] && return 1
  echo "${20}"
}
"#
    };
}

/// Writes the body of a turn: `<dir> <n> <length>`, that many bytes of standard input. It is made
/// by a move, so a reader never sees half a body, and only its user can read it.
pub const BODY_SCRIPT: &str = concat!(
    "# foundry:body\n",
    crate::factory::vims::stdin_take!(),
    r#"umask 077
dir=$1
n=$2
len=$3
digits "$len" "the length of standard input"
mkdir -p "$dir" && chmod 700 "$dir" || exit 5
take "$len" "$dir/.body-$n.part" || { rm -f "$dir/.body-$n.part"; exit 6; }
mv -f "$dir/.body-$n.part" "$dir/body-$n.md" || exit 7
"#
);

/// Launches a turn: `<dir> <n> <length> <Claude Code's flags…>`, the line on standard input.
///
/// A turn after the first fails (exit 3, its reason on standard output) unless the turn before
/// has a published result and no process. It makes the folder `turn-<n>`, failing (exit 4) when
/// that is there; turn 1 writes the marker `hub` (and trusts `skills`) or `plugin`, and any turn
/// adds `--add-dir` or `--plugin-dir` by it. It then starts the supervisor in its own
/// session, which outlives the `vims exec`, and writes its start time, then its process id. That
/// runs Claude Code, the line on standard input and its output in a working file, and publishes
/// the file in one move only when it holds a JSON object, whole or as its last non-empty line.
pub const LAUNCH_SCRIPT: &str = concat!(
    "# foundry:turn\n",
    proc_helpers!(),
    crate::factory::vims::stdin_take!(),
    crate::factory::vims::trust!(),
    r#"umask 077
dir=$1
n=$2
len=$3
shift 3
digits "$len" "the length of standard input"
mkdir -p "$dir" && chmod 700 "$dir" || { echo "the session folder could not be made"; exit 5; }
if [ "$n" -gt 1 ]; then
  before="$dir/turn-$((n - 1))"
  if [ ! -s "$before/result.json" ]; then
    echo "turn $((n - 1)) has no published result, so turn $n is not launched"
    exit 3
  fi
  if [ -s "$before/pid" ] && [ -s "$before/start" ]; then
    pid=$(cat "$before/pid")
    start=$(cat "$before/start")
    now=$(starttime "$pid")
    if [ -n "$now" ] && [ "$now" = "$start" ]; then
      echo "turn $((n - 1)) still has a process, so turn $n is not launched"
      exit 3
    fi
  fi
fi
if [ "$n" -eq 1 ] && [ -d "$dir/skills/.claude" ] && [ ! -f "$dir/skills/.claude/skills/factory-build/SKILL.md" ]; then
  echo ""#,
    crate::skills::hub_not_reached!(),
    crate::skills::deliver::install_there!(),
    r#""
  exit 1
fi
part="$dir/.line-$n.part"
trap 'rm -f "$part"' EXIT
take "$len" "$part" || exit 6
t="$dir/turn-$n"
if ! mkdir "$t" 2> /dev/null; then
  echo "turn $n was launched already"
  exit 4
fi
mv -f "$part" "$t/line" || { rmdir "$t"; exit 6; }
if [ "$n" -eq 1 ] && [ -d "$dir/skills/.claude" ]; then
  trust "$dir/skills" > /dev/null 2>&1 || true
  : > "$t/hub"
elif [ "$n" -eq 1 ] && [ -d "$dir/skills/foundry" ]; then
  : > "$t/plugin"
fi
if [ -e "$dir/turn-1/hub" ]; then
  set -- "$@" --add-dir "$dir/skills"
  if [ -f "$dir/skills/lessons-prompt.md" ]; then
    set -- "$@" --append-system-prompt "$(cat "$dir/skills/lessons-prompt.md")"
  fi
elif [ -e "$dir/turn-1/plugin" ]; then
  set -- "$@" --plugin-dir "$dir/skills/foundry"
  if [ -f "$dir/skills/lessons-prompt.md" ]; then
    set -- "$@" --append-system-prompt "$(cat "$dir/skills/lessons-prompt.md")"
  fi
fi
cat > "$t/supervisor.sh" <<\FOUNDRY_SUPERVISOR
t=$1
shift
claude -p --output-format json --dangerously-skip-permissions "$@" < "$t/line" > "$t/out.part" 2> "$t/err"
f="$t/out.part"
[ -s "$f" ] || exit 0
valid() {
  if command -v node > /dev/null 2>&1; then
    node -e '
const fs = require("fs");
const text = fs.readFileSync(process.argv[1], "utf8");
const object = (s) => {
  try {
    const v = JSON.parse(s);
    return v !== null && typeof v === "object" && !Array.isArray(v);
  } catch (e) {
    return false;
  }
};
const lines = text.split("\n").filter((l) => l.trim() !== "");
process.exit(object(text) || (lines.length > 0 && object(lines[lines.length - 1])) ? 0 : 1);
' "$1" > /dev/null 2>&1
  elif command -v python3 > /dev/null 2>&1; then
    python3 -c '
import json, sys
text = open(sys.argv[1], encoding="utf-8", errors="replace").read()
def obj(s):
    try:
        return isinstance(json.loads(s), dict)
    except Exception:
        return False
lines = [l for l in text.splitlines() if l.strip()]
sys.exit(0 if (obj(text) or (lines and obj(lines[-1]))) else 1)
' "$1" > /dev/null 2>&1
  else
    whole=$(tr -d " \t\r\n" < "$1")
    last=$(grep -v "^[[:space:]]*$" "$1" | tail -n 1)
    case "$whole" in "{"*"}") return 0 ;; esac
    case "$last" in "{"*"}") return 0 ;; esac
    return 1
  fi
}
if valid "$f"; then
  mv -f "$f" "$t/result.json"
fi
FOUNDRY_SUPERVISOR
setsid bash "$t/supervisor.sh" "$t" "$@" < /dev/null > /dev/null 2>&1 &
pid=$!
start=$(starttime "$pid")
printf '%s\n' "${start:-0}" > "$t/start"
printf '%s\n' "$pid" > "$t/pid.part"
mv -f "$t/pid.part" "$t/pid"
"#
);

/// Says where a turn stands: `<dir> <n>`. Always exits 0. Its first line is `nofolder` (no
/// `turn-<n>` folder), `nopid` (a folder and no process id), `alive` (a process with that id and
/// that start time), `gone published` (the supervisor has gone and a result is there), or
/// `gone none`. After `gone published` come the result's bytes. A result is looked for only once
/// the supervisor has gone.
pub const PROBE_SCRIPT: &str = concat!(
    "# foundry:probe\n",
    proc_helpers!(),
    r#"t="$1/turn-$2"
if [ ! -d "$t" ]; then
  echo nofolder
  exit 0
fi
if [ ! -s "$t/pid" ]; then
  echo nopid
  exit 0
fi
pid=$(cat "$t/pid")
start=$(cat "$t/start" 2> /dev/null)
now=$(starttime "$pid")
if [ -n "$now" ] && [ "$now" = "$start" ]; then
  echo alive
  exit 0
fi
if [ -s "$t/result.json" ]; then
  echo "gone published"
  cat "$t/result.json"
else
  echo "gone none"
fi
exit 0
"#
);

/// Prints the result of a turn: `<dir> <n>`. Exits 1 when none is published.
pub const READ_SCRIPT: &str = r#"# foundry:read
t="$1/turn-$2"
[ -s "$t/result.json" ] || exit 1
cat "$t/result.json"
"#;

/// Ends a turn: `<dir> <n>`. Lists the supervisor's descendants by parent (while the supervisor
/// is there, matched by its id and start time) and the members of its session, signals them
/// with `TERM`, waits until none is left, and kills what a `TERM` did not end. Claude Code runs
/// each of its commands in a session of its own, so the supervisor's session does not hold
/// them; the parent does. Exits 0 once none is left (or there is no supervisor to find), 1
/// otherwise. It never signals process 1, itself or its own ancestors.
pub const END_SCRIPT: &str = concat!(
    "# foundry:end-turn\n",
    proc_helpers!(),
    r#"t="$1/turn-$2"
[ -s "$t/pid" ] || exit 0
pid=$(cat "$t/pid")
case "$pid" in '' | *[!0-9]*) exit 0 ;; esac
start=$(cat "$t/start" 2> /dev/null)
declare -A parent state session stime tracked
snapshot() {
  parent=()
  state=()
  session=()
  stime=()
  local f p s
  for f in /proc/[0-9]*/stat; do
    p=${f#/proc/}
    p=${p%/stat}
    IFS= read -r s 2> /dev/null < "$f" || continue
    s=${s##*) }
    set -- $s
    state[$p]=$1
    parent[$p]=$2
    session[$p]=$4
    stime[$p]=${20}
  done
}
# Whether the process `$1` is there, is no zombie, and is the one first found (its start time).
alive() {
  [ -n "${tracked[$1]:-}" ] && [ "${stime[$1]:-}" = "${tracked[$1]}" ] && [ "${state[$1]:-Z}" != Z ]
}
# Everything found so far stays tracked, each by its start time, across every round: the
# supervisor while it is there, every member of its session, and the descendants by parent of
# every tracked process. Later rounds add what the tracked ones started since.
collect() {
  snapshot
  local p q changed scan=1
  if [ -n "${stime[$pid]:-}" ] && [ "${state[$pid]:-Z}" != Z ]; then
    if [ "${stime[$pid]}" = "$start" ]; then
      tracked[$pid]=$start
    else
      # A live process with this id that is not the supervisor: the id was reused.
      scan=0
    fi
  fi
  if [ "$scan" = 1 ]; then
    for p in "${!session[@]}"; do
      if [ "${session[$p]}" = "$pid" ] && [ "$p" != "$pid" ] && [ -z "${tracked[$p]:-}" ]; then
        tracked[$p]=${stime[$p]}
      fi
    done
  fi
  changed=1
  while [ "$changed" = 1 ]; do
    changed=0
    for p in "${!parent[@]}"; do
      [ -n "${tracked[$p]:-}" ] && continue
      q=${parent[$p]}
      if alive "$q"; then
        tracked[$p]=${stime[$p]}
        changed=1
      fi
    done
  done
  protect=" 1 $$ "
  p=$$
  while [ -n "${parent[$p]:-}" ] && [ "${parent[$p]}" != 0 ]; do
    p=${parent[$p]}
    protect="$protect$p "
  done
  targets=""
  for p in "${!tracked[@]}"; do
    case "$protect" in *" $p "*) continue ;; esac
    alive "$p" && targets="$targets $p"
  done
}
collect
[ -n "$targets" ] || exit 0
kill -TERM $targets 2> /dev/null
for ((i = 0; i < 50; i++)); do
  sleep 0.2
  collect
  [ -n "$targets" ] || exit 0
done
kill -KILL $targets 2> /dev/null
for ((i = 0; i < 25; i++)); do
  sleep 0.2
  collect
  [ -n "$targets" ] || exit 0
  kill -KILL $targets 2> /dev/null
done
echo "still running:$targets"
exit 1
"#
);

pub const HARVEST_SECONDS: u64 = 60;

pub static HARVEST_SCRIPT: LazyLock<String> = LazyLock::new(|| {
    HARVEST_TEMPLATE
        .replace("{read_more}", &lessons::READ_MORE.to_string())
        .replace("{lessons_begin}", lessons::LESSONS_BEGIN)
        .replace("{lessons_end}", lessons::LESSONS_END)
        .replace("{delivered_begin}", lessons::DELIVERED_BEGIN)
        .replace("{delivered_end}", lessons::DELIVERED_END)
});

const HARVEST_TEMPLATE: &str = r#"# foundry:harvest
exec 2> /dev/null
s="$1/skills"
changed=()
if [ -d "$s/lessons-delivered" ]; then
  while IFS= read -r copy; do
    name=${copy##*/}
    name=${name%.md}
    f="$s/lessons/$name.md"
    [ -f "$f" ] && [ ! -L "$f" ] || continue
    cmp -s "$copy" "$f" && continue
    copy_size=$(wc -c < "$copy")
    file_size=$(wc -c < "$f")
    [ "$file_size" -le $((copy_size + {read_more})) ] || continue
    if command -v iconv > /dev/null 2>&1 && ! iconv -f UTF-8 -t UTF-8 < "$f" > /dev/null 2>&1; then
      continue
    fi
    changed+=("$name")
  done < <(find "$s/lessons-delivered" -maxdepth 1 -type f -name '*.md' | LC_ALL=C sort)
fi
show() {
  local name len
  for name in "${changed[@]}"; do
    len=$(wc -c < "$1/$name.md")
    printf '%s %s\n' "$name" "$len"
    head -c "$len" "$1/$name.md"
    printf '\n'
  done
}
echo {lessons_begin}
show "$s/lessons"
echo {lessons_end}
echo {delivered_begin}
show "$s/lessons-delivered"
echo {delivered_end}
exit 0
"#;

fn exec_of(script: &str, name: &str, args: &[String], seconds: u64) -> Exec {
    Exec::script(script, name, args.iter().cloned()).timeout(Some(seconds))
}

fn stdin_exec_of(
    script: &str,
    name: &str,
    (dir, n): (&str, u32),
    flags: Vec<String>,
    input: Vec<u8>,
    seconds: u64,
) -> Exec {
    Exec::script_with_stdin(script, name, dir_and_turn(dir, n), input, flags).timeout(Some(seconds))
}

fn dir_and_turn(dir: &str, n: u32) -> Vec<String> {
    vec![dir.to_owned(), n.to_string()]
}

/// The exec that writes the body of turn `n` to `<dir>/body-<n>.md`, the body on standard
/// input and in no argument.
pub fn body_exec(dir: &str, n: u32, body: &str) -> Exec {
    stdin_exec_of(
        BODY_SCRIPT,
        "foundry-body",
        (dir, n),
        Vec::new(),
        body.as_bytes().to_vec(),
        60,
    )
}

/// The exec that launches turn `n` in `checkout`: Claude Code with the model, the effort and
/// `factory_context_args`, then from turn 2 `--resume <session id>`. The line is on stdin.
pub fn launch_exec(
    dir: &str,
    n: u32,
    checkout: &str,
    model: &str,
    effort: &str,
    resume: Option<&str>,
    line: &str,
) -> Exec {
    let stdin = format!("{line}\n").into_bytes();
    let mut flags = ["--model", model, "--effort", effort]
        .map(str::to_owned)
        .to_vec();
    flags.extend(claude::factory_context_args());
    if let Some(id) = resume {
        flags.extend(["--resume".to_owned(), id.to_owned()]);
    }
    let script = script_for(LAUNCH_SCRIPT, messages::builder_of(line));
    stdin_exec_of(&script, "foundry-turn", (dir, n), flags, stdin, 120).cwd(checkout)
}

/// The exec that says where turn `n` stands ([`PROBE_SCRIPT`]).
pub fn probe_exec(dir: &str, n: u32) -> Exec {
    exec_of(PROBE_SCRIPT, "foundry-probe", &dir_and_turn(dir, n), 60)
}

pub fn harvest_exec(dir: &str) -> Exec {
    exec_of(
        &HARVEST_SCRIPT,
        "foundry-harvest",
        &[dir.to_owned()],
        HARVEST_SECONDS,
    )
}

/// The exec that prints the result of turn `n` ([`READ_SCRIPT`]).
pub fn read_exec(dir: &str, n: u32) -> Exec {
    exec_of(READ_SCRIPT, "foundry-read", &dir_and_turn(dir, n), 60)
}

/// The exec that ends turn `n`'s processes ([`END_SCRIPT`]).
pub fn end_exec(dir: &str, n: u32) -> Exec {
    exec_of(END_SCRIPT, "foundry-end-turn", &dir_and_turn(dir, n), 120)
}

/// What [`PROBE_SCRIPT`] said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// No `turn-<n>` folder: nothing was launched.
    NoFolder,
    /// A folder and no process id yet.
    NoPid,
    /// The supervisor is there.
    Alive,
    /// The supervisor has gone, with the result it published, if any.
    Gone { result: Option<String> },
}

impl Probe {
    /// Reads what the probe printed: the first line that is one of its words, and after
    /// `gone published` the rest. `None` for anything else.
    pub fn read(logs: &str) -> Option<Probe> {
        let mut rest = logs;
        while !rest.is_empty() {
            let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
            match line.trim() {
                "nofolder" => return Some(Probe::NoFolder),
                "nopid" => return Some(Probe::NoPid),
                "alive" => return Some(Probe::Alive),
                "gone none" => return Some(Probe::Gone { result: None }),
                "gone published" => {
                    return Some(Probe::Gone {
                        result: Some(after.to_owned()),
                    });
                }
                _ => rest = after,
            }
        }
        None
    }
}

/// Claude Code's `--output-format json` result, as far as a turn needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnResult {
    /// The whole final message: empty when the result holds none.
    pub result: String,
    /// Claude Code's own session id.
    pub session: Option<String>,
    /// Whether the turn ended in an error: the flag, or a subtype that starts `error`.
    pub error: bool,
    /// Each permission that was denied, as one short line.
    pub denied: Vec<String>,
}

/// The longest a denied permission's line is.
const DENIED_LIMIT: usize = 120;

impl TurnResult {
    /// Reads a result from `text`: the whole text, else the last line that is Claude Code's
    /// result, as the JSON (a notice may come before it, and a login shell's logout may print a
    /// line after it). An array of messages gives its last result message. `None` when no
    /// candidate is Claude Code's result.
    pub fn read(text: &str) -> Option<TurnResult> {
        std::iter::once(text)
            .chain(text.lines().rev().filter(|line| !line.trim().is_empty()))
            .find_map(|candidate| Self::from_json(&serde_json::from_str(candidate.trim()).ok()?))
    }

    fn from_json(value: &Value) -> Option<TurnResult> {
        let object = match value {
            Value::Object(_) => value,
            Value::Array(items) => items
                .iter()
                .rev()
                .find(|item| item.get("type").and_then(Value::as_str) == Some("result"))?,
            _ => return None,
        };
        let get = |key: &str| object.get(key);
        let error = get("is_error").and_then(Value::as_bool) == Some(true)
            || get("subtype")
                .and_then(Value::as_str)
                .is_some_and(|subtype| subtype.starts_with("error"));
        Some(TurnResult {
            result: get("result")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            session: get("session_id").and_then(Value::as_str).map(str::to_owned),
            error,
            denied: get("permission_denials")
                .and_then(Value::as_array)
                .map(|all| all.iter().map(describe_denial).collect())
                .unwrap_or_default(),
        })
    }
}

/// One denied permission as a short line: the tool and the most telling part of its input.
fn describe_denial(denial: &Value) -> String {
    let tool = denial
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("a tool");
    let input = denial.get("tool_input");
    let said = [
        "command",
        "file_path",
        "path",
        "url",
        "pattern",
        "description",
    ]
    .iter()
    .find_map(|key| input?.get(*key)?.as_str().map(str::to_owned))
    .or_else(|| input.map(Value::to_string))
    .unwrap_or_default();
    let line = format!("{tool} {said}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    line.chars().take(DENIED_LIMIT).collect()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
