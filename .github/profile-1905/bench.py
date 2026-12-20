import os, subprocess, sys, tempfile, time

def run(argv, cwd, env=None):
    subprocess.run(argv, cwd=cwd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)

def timed(label, n, fn):
    t = time.perf_counter()
    for i in range(n):
        fn(i)
    ms = (time.perf_counter() - t) * 1000 / n
    print(f"{ms:8.2f} ms  {label} (x{n})", flush=True)

ID = ['-c', 'user.name=t', '-c', 'user.email=t@t.invalid', '-c', 'commit.gpgsign=false', '-c', 'init.defaultBranch=main']

def variant(name, extra):
    env = dict(os.environ)
    for i, (k, v) in enumerate(extra):
        env[f'GIT_CONFIG_KEY_{i}'] = k
        env[f'GIT_CONFIG_VALUE_{i}'] = v
    env['GIT_CONFIG_COUNT'] = str(len(extra))
    root = tempfile.mkdtemp(prefix='fb', dir='/tmp')
    g = ['git'] + ID
    run(g + ['init', '-q', '--bare', 'remote.git'], root, env)
    run(g + ['clone', '-q', 'remote.git', 'src'], root, env)
    src = os.path.join(root, 'src')
    open(os.path.join(src, 'a'), 'w').write('a\n')
    run(g + ['add', '-A'], src, env)
    run(g + ['commit', '-qm', 'a'], src, env)
    run(g + ['push', '-q', 'origin', 'main'], src, env)
    timed(f'[{name}] git rev-parse HEAD', 50, lambda i: run(g + ['rev-parse', 'HEAD'], src, env))
    timed(f'[{name}] git status --porcelain', 50, lambda i: run(g + ['status', '--porcelain'], src, env))
    timed(f'[{name}] git init --bare', 20, lambda i: run(g + ['init', '-q', '--bare', f'i{i}.git'], root, env))
    timed(f'[{name}] git commit --allow-empty', 20, lambda i: run(g + ['commit', '-q', '--allow-empty', '-m', 'e'], src, env))
    timed(f'[{name}] git update-ref', 20, lambda i: run(g + ['update-ref', f'refs/heads/u{i}', 'HEAD'], src, env))
    timed(f'[{name}] git push (one commit)', 20, lambda i: (run(g + ['commit', '-q', '--allow-empty', '-m', 'p'], src, env), run(g + ['push', '-q', 'origin', 'main'], src, env)))
    timed(f'[{name}] git clone (local path)', 10, lambda i: run(g + ['clone', '-q', 'remote.git', f'c{i}'], root, env))
    timed(f'[{name}] git fetch (file://, new repo)', 10, lambda i: (run(g + ['init', '-q', '--bare', f'f{i}.git'], root, env), run(g + ['-C', f'f{i}.git', 'fetch', '-q', 'file://' + os.path.join(root, 'remote.git'), '+refs/heads/*:refs/heads/*'], root, env)))
    timed(f'[{name}] git worktree add + remove', 10, lambda i: (run(g + ['worktree', 'add', '-q', '-b', f'w{i}', os.path.join(root, f'w{i}'), 'main'], src, env), run(g + ['worktree', 'remove', os.path.join(root, f'w{i}')], src, env)))

d = tempfile.mkdtemp(prefix='fb', dir='/tmp')
timed('/usr/bin/true', 100, lambda i: run(['/usr/bin/true'], d))
timed('/bin/sh -c true', 100, lambda i: run(['/bin/sh', '-c', 'true'], d))
timed('git --version', 100, lambda i: run(['git', '--version'], d))
variant('default', [])
variant('core.fsync=none', [('core.fsync', 'none')])
variant('core.fsyncMethod=writeout-only', [('core.fsyncMethod', 'writeout-only')])
