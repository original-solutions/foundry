#!/bin/bash
set -u
here=$(cd "$(dirname "$0")" && pwd)
out=${PROFILE_OUT:-$PWD/profile-out}
mkdir -p "$out"
{
  uname -a; sw_vers 2>/dev/null; sysctl -n hw.ncpu 2>/dev/null || nproc
  type -a git; git --version
  echo "--- system config"; git config --system --list --show-origin
  echo "--- global config"; git config --global --list --show-origin
  echo "TMPDIR=${TMPDIR:-}"; df -h /tmp "${TMPDIR:-/tmp}"; mount
} > "$out/env.txt" 2>&1
cat "$out/env.txt"
echo "=== bench"
python3 -I "$here/bench.py" 2>&1 | tee "$out/bench.txt"
sel='test(/^workspaces::/)'
run_group() {
  local name=$1; shift
  echo "=== group $name"
  local t0=$(python3 -c 'import time; print(time.time())')
  env "$@" cargo nextest run -p foundryd --lib --locked --no-fail-fast -E "$sel" > "$out/group-$name.txt" 2>&1
  local rc=$?
  local t1=$(python3 -c 'import time; print(time.time())')
  echo "exit $rc wall $(python3 -c "print(round($t1-$t0,1))")"
  grep -E '^ *(Summary|FAIL)' "$out/group-$name.txt" | head -20
}
run_group default PROFILE=1
run_group fsync-none GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsync GIT_CONFIG_VALUE_0=none
run_group serial PROFILE=1 NEXTEST_TEST_THREADS=1
echo "=== singles"
while read -r t; do
  [ -z "$t" ] && continue
  short=${t##*::}
  for mode in plain trace fsyncnone; do
    dir="$out/trace/$short"
    case $mode in
      plain) envs=(PROFILE=1) ;;
      trace) rm -rf "$dir"; mkdir -p "$dir"; envs=(GIT_TRACE2_EVENT="$dir/") ;;
      fsyncnone) envs=(GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsync GIT_CONFIG_VALUE_0=none) ;;
    esac
    line=$(env "${envs[@]}" cargo nextest run -p foundryd --lib --locked -E "test(=$t)" 2>&1 | grep -E '^ *(PASS|FAIL|SIGKILL|TIMEOUT) ' | head -1)
    echo "$mode $line"
  done
  python3 -I "$here/summarize.py" "$dir"
done < "$here/tests.txt" 2>&1 | tee "$out/singles.txt"
