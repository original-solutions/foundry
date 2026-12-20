import collections, glob, os, sys

SLOW = [
    "review_modes::both_paths_read_state_again::a_review_that_fails_keeps_its_code_when_no_saved_round_on_the_head_can_be_its_result",
    "review_round::the_limit_counts_the_whole_round_not_each_program",
    "review_round::post_keeps_its_time_after_the_programs_before_it",
    "review_modes::post_reads_state_again::a_saved_round_on_the_head_with_no_status_or_score_word_posts_nothing_and_is_seven",
    "clean_repository::a_stored_head_the_clean_repo_lacks_is_fetched_from_the_clone_by_a_second_fetch",
    "review_modes::both_paths_read_state_again::a_review_that_fails_while_another_round_is_saved_on_the_head_is_that_round",
    "review_modes::whole_mode_ends_with_a_saved_round::a_whole_round_on_any_other_step_one_read_runs_the_review_as_before",
    "review_modes::both_paths_read_state_again::a_failed_read_before_post_posts_nothing_and_is_a_lost_round",
    "review_round::each_failing_program_exits_with_its_own_code",
    "review_modes::prepare_failures_write_the_result_the_whole_round_writes",
    "review_round::a_round_killed_by_any_signal_takes_its_running_program_down_with_it",
    "review_modes::review_maps_the_verdict_to_a_code",
]

d = sys.argv[1]
rows = collections.defaultdict(lambda: collections.defaultdict(lambda: [0, 0]))
for path in glob.glob(os.path.join(d, "*.tsv")):
    for line in open(path):
        parts = line.rstrip("\n").split("\t")
        if len(parts) != 4:
            continue
        test, kind, name, micros = parts
        test = test.replace("review::tests::", "")
        if kind == "exec":
            key = "exec " + ("stub " + name if name in ("pr-state", "review", "post") else name)
        elif kind == "spawn":
            key = "spawn " + ("stub" if name in ("pr-state", "review", "post") else "git")
        else:
            key = kind + " " + name
        cell = rows[test][key]
        cell[0] += 1
        cell[1] += int(micros)

print("== per test (count, seconds) ==")
for test in SLOW + sorted(t for t in rows if t not in SLOW):
    if test not in rows:
        print(test, "(no rows)")
        continue
    keys = rows[test]
    git_exec = sum(v[1] for k, v in keys.items() if k.startswith("exec git"))
    git_n = sum(v[0] for k, v in keys.items() if k.startswith("exec git"))
    stub_exec = sum(v[1] for k, v in keys.items() if k.startswith("exec stub"))
    stub_n = sum(v[0] for k, v in keys.items() if k.startswith("exec stub"))
    tgit = sum(v[1] for k, v in keys.items() if k.startswith("test-git"))
    tgit_n = sum(v[0] for k, v in keys.items() if k.startswith("test-git"))
    run = sum(v[1] for k, v in keys.items() if k.startswith("run_mode"))
    run_n = sum(v[0] for k, v in keys.items() if k.startswith("run_mode"))
    fix = sum(v[1] for k, v in keys.items() if k.startswith("fixture"))
    fix_n = sum(v[0] for k, v in keys.items() if k.startswith("fixture"))
    print(
        f"{test}\n  fixtures {fix_n} {fix/1e6:.2f}s | test git {tgit_n} {tgit/1e6:.2f}s | rounds {run_n} {run/1e6:.2f}s"
        f" | round git {git_n} {git_exec/1e6:.2f}s | stub {stub_n} {stub_exec/1e6:.2f}s"
    )
    for k in sorted(keys):
        n, us = keys[k]
        print(f"    {k:40s} {n:5d} {us/1e6:8.3f}s  {us/1e3/n:7.1f}ms each")

print("== whole group by kind ==")
total = collections.defaultdict(lambda: [0, 0])
for test, keys in rows.items():
    for k, (n, us) in keys.items():
        total[k][0] += n
        total[k][1] += us
for k in sorted(total):
    n, us = total[k]
    print(f"  {k:40s} {n:6d} {us/1e6:9.3f}s  {us/1e3/n:7.1f}ms each")
