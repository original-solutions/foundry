import os, platform, shutil, subprocess, sys, tempfile, time

N = int(sys.argv[2]) if len(sys.argv) > 2 else 100
src = open(sys.argv[1]).read()
stub_text = src.split('const STUB: &str = r#"', 1)[1].split('\n"#;', 1)[0] + "\n"

def show(cmd):
    try:
        out = subprocess.run(cmd, shell=True, capture_output=True, text=True).stdout.strip()
    except Exception as e:
        out = str(e)
    print(f"$ {cmd}\n{out}")

print("platform", platform.platform(), "cpus", os.cpu_count())
for c in ["command -v git", "git --version", "ls -l /bin/sh", "readlink /private/var/select/sh || true",
          "/bin/sh --version 2>&1 | head -1", "command -v ps ls grep sort env cat", "ls -l $(command -v ps)"]:
    show(c)

root = tempfile.mkdtemp()
ws = os.path.join(root, "ws")
os.makedirs(ws)
g = ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]
subprocess.run(g + ["init", "-q"], cwd=ws, check=True)
open(os.path.join(ws, "a.txt"), "w").write("a\n")
subprocess.run(g + ["add", "-A"], cwd=ws, check=True)
subprocess.run(g + ["commit", "-q", "-m", "base"], cwd=ws, check=True)
stub = os.path.join(root, "stub")
os.makedirs(os.path.join(stub, "calls"))
os.makedirs(os.path.join(stub, "bin"))
py = os.path.join(stub, "bin", "python3")
open(py, "w").write(stub_text.replace("@STUB@", stub))
os.chmod(py, 0o755)
os.makedirs(os.path.join(ws, ".factory"), exist_ok=True)

def bench(label, argv, cwd=ws, reset=None):
    times = []
    for _ in range(N):
        if reset:
            reset()
        t = time.perf_counter()
        subprocess.run(argv, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        times.append(time.perf_counter() - t)
    times.sort()
    mean = sum(times) / len(times)
    print(f"{label:45s} mean {mean*1e3:7.2f}ms  median {times[len(times)//2]*1e3:7.2f}ms  p90 {times[int(len(times)*0.9)]*1e3:7.2f}ms")

def clear_calls():
    c = os.path.join(stub, "calls")
    shutil.rmtree(c)
    os.makedirs(c)

bench("/usr/bin/true", ["/usr/bin/true"])
bench("/bin/sh -c :", ["/bin/sh", "-c", ":"])
bench("sh -c 'ls | grep -c x'", ["/bin/sh", "-c", "ls | grep -c x"])
bench("ls", ["ls"])
bench("env", ["env"])
bench("ps -o stat= -p 1", ["ps", "-o", "stat=", "-p", "1"])
bench("git --version", ["git", "--version"])
bench("git rev-parse --verify HEAD^{commit}", ["git", "rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
bench("git diff --name-only HEAD...HEAD", ["git", "diff", "--name-only", "--no-renames", "HEAD...HEAD", "--"])
bench("git -c ... init -q (fresh dir)", None or ["sh", "-c", "d=$(mktemp -d) && git init -q \"$d\" && rm -rf \"$d\""])
bench("stub pr-state (calls dir reset)", [py, "-P", "-m", "review_gate", "pr-state", "--repo", "o/r"], reset=clear_calls)
open(os.path.join(stub, "verdict.json"), "w").write("{}")
os.makedirs(os.path.join(ws, ".factory", "out"), exist_ok=True)
bench("stub review (calls dir reset)", [py, "-P", "-m", "review_gate", "review", "--out", ".factory/out", "--state-file", "/nonexistent"], reset=clear_calls)
shutil.rmtree(root)
