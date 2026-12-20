import json, os, sys, collections, datetime

def ts(s):
    return datetime.datetime.strptime(s.replace('Z', ''), '%Y-%m-%dT%H:%M:%S.%f').timestamp()

def load(d):
    procs = []
    for name in os.listdir(d):
        p = {'sid': None, 'argv': [], 'cmd': '?', 'start': None, 'end': None, 't': None, 'children': []}
        for line in open(os.path.join(d, name), errors='replace'):
            try:
                e = json.loads(line)
            except ValueError:
                continue
            ev = e.get('event')
            p['sid'] = e.get('sid', p['sid'])
            if ev == 'start':
                p['argv'] = e.get('argv', [])
                p['start'] = ts(e['time'])
            elif ev == 'cmd_name':
                p['cmd'] = e.get('name', '?')
            elif ev == 'child_start':
                p['children'].append((e.get('child_class'), e.get('argv', [])))
            elif ev in ('exit', 'atexit'):
                p['end'] = ts(e['time'])
                p['t'] = e.get('t_abs')
        if p['sid']:
            procs.append(p)
    return procs

def union(intervals):
    total, cur = 0.0, None
    for a, b in sorted(intervals):
        if cur is None or a > cur[1]:
            if cur:
                total += cur[1] - cur[0]
            cur = [a, b]
        else:
            cur[1] = max(cur[1], b)
    if cur:
        total += cur[1] - cur[0]
    return total

def summary(d):
    procs = load(d)
    top = [p for p in procs if '/' not in p['sid']]
    nested = [p for p in procs if '/' in p['sid']]
    spans = [(p['start'], p['end']) for p in top if p['start'] and p['end']]
    by = collections.defaultdict(lambda: [0, 0.0])
    for p in top:
        k = p['cmd']
        by[k][0] += 1
        by[k][1] += p['t'] or 0
    nongit = collections.Counter()
    for p in procs:
        for cls, argv in p['children']:
            if not argv or argv[0] != 'git':
                nongit[(cls or '?') + ':' + (' '.join(argv[:2]) if argv else '?')] += 1
    first = min((s for s, _ in spans), default=0)
    last = max((e for _, e in spans), default=0)
    return {
        'top': len(top),
        'nested': len(nested),
        'top_internal_s': round(sum(p['t'] or 0 for p in top), 3),
        'nested_internal_s': round(sum(p['t'] or 0 for p in nested), 3),
        'top_union_s': round(union(spans), 3),
        'first_to_last_s': round(last - first, 3),
        'by_cmd': {k: (v[0], round(v[1], 3)) for k, v in sorted(by.items(), key=lambda x: -x[1][1])},
        'nongit_children': dict(nongit),
    }

if __name__ == '__main__':
    for d in sys.argv[1:]:
        print(os.path.basename(d.rstrip('/')), json.dumps(summary(d)))
