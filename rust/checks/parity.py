"""Offline, revision-bound parity inventory and comparison journal."""
import argparse
from collections import Counter
import fcntl
import hashlib
import json
import os
from pathlib import Path
import tempfile

from parity_inventory import ROOT, PIN, digest, discover, git, matrix


def unique(pairs):
    row = {}
    for key, value in pairs:
        if key in row:
            raise ValueError('Duplicate key ' + key)
        row[key] = value
    return row


def read(path):
    return json.loads(path.read_text(), object_pairs_hook=unique)


def candidate():
    h = hashlib.sha256()
    paths = git(ROOT, 'ls-files', '-z', '--cached', '--others', '--exclude-standard').split('\0')
    for name in sorted(filter(None, paths)):
        path = ROOT/name
        if not path.is_file():
            raise ValueError('Missing candidate file ' + name)
        h.update(os.fsencode(name) + b'\0')
        h.update(str(path.stat().st_mode).encode() + b'\0')
        h.update(hashlib.sha256(path.read_bytes()).digest())
    return dict(revision=git(ROOT, 'rev-parse', 'HEAD'), tree=h.hexdigest(), original=PIN)


def save(path, data):
    # A crash before replace leaves the preceding successful checkpoint intact.
    with tempfile.NamedTemporaryFile(dir=path.parent, mode='w', delete=False) as out:
        json.dump(dict(data, resultsDigest=digest(data['results'])), out, sort_keys=True, separators=(',', ':'))
        out.flush()
        os.fsync(out.fileno())
    os.replace(out.name, path)


def validate(state, identity, cases):
    if state['candidate'] != identity:
        raise ValueError('Stale candidate or reference. Preserve this journal and start a fresh one.')
    existing = state['cases']
    missing = sorted(cases.keys() - existing.keys())
    extra = sorted(existing.keys() - cases.keys())
    changed = sorted(k for k in existing.keys() & cases.keys() if existing[k] != cases[k])
    if missing or extra or changed:
        raise ValueError(json.dumps(dict(missing=missing, extra=extra, changed=changed)))
    if state['resultsDigest'] != digest(state['results']):
        raise ValueError('Corrupt result journal')
    for key, result in state['results'].items():
        if key not in cases or not result['command'] or not result['fixture']:
            raise ValueError('Invalid result ' + key)
        for side in ('original', 'rust'):
            if not isinstance(result[side], str) or len(bytes.fromhex(result[side])) != 32:
                raise ValueError('Invalid observation ' + key)
        if result['original'] != result['rust'] and not result.get('difference'):
            raise ValueError('Unexplained result ' + key)


def record(state, key, result):
    if key not in state['cases']:
        raise ValueError('Untracked ' + key)
    previous = state['results'].setdefault(key, result)
    if previous != result:
        raise ValueError('Conflicting observations for ' + key)


def compare_matrix(state, data):
    pending = dict(matrix(data))
    expected_keys = {cid.split('/', 1)[1] for cid in state['cases']
                     if cid.startswith(('model/', 'mode/', 'registration/'))}
    extras = sorted(pending.keys() - expected_keys)
    if extras:
        # Reject the whole batch. No unmatched Rust-only ID has an upstream
        # row, so saving even the matching subset could yield a clean audit.
        return extras
    failures = []
    for cid, case in state['cases'].items():
        domain, key = cid.split('/', 1)
        if domain not in ('model', 'mode', 'registration'):
            continue
        expected = case['fixture']
        actual = digest(pending.pop(key, None))
        result = dict(original=expected, rust=actual, fixture='rust/robot/src/profiles.json',
                      command='python3 -B rust/checks/parity.py matrix')
        if expected != actual:
            result['difference'] = 'Profile mismatch'
            failures.append(cid)
        record(state, cid, result)
    return failures


def summary(state):
    counts = {}
    outstanding = []
    for key in sorted(state['cases']):
        domain = key.split('/')[0]
        row = state['results'].get(key)
        status = 'unknown' if row is None else 'different' if row['original'] != row['rust'] else 'matched'
        counts.setdefault(domain, Counter())[status] += 1
        if status != 'matched':
            outstanding.append(key)
    return dict(candidate=state['candidate'], counts=counts, outstanding=outstanding)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['init', 'inspect', 'matrix', 'audit', 'observe'])
    parser.add_argument('--state', type=Path, default=ROOT/'rust/app/target/parity.json')
    parser.add_argument('--case')
    parser.add_argument('--observations', type=Path)
    parser.add_argument('--original', type=Path, default=os.getenv('VALETUDO_ORIGINAL'))
    args = parser.parse_args()
    if not args.original or not args.original.is_absolute():
        parser.error('Set VALETUDO_ORIGINAL to the absolute original checkout')
    if args.action == 'observe' and not args.observations:
        parser.error('observe requires --observations')
    if args.action == 'inspect' and not args.case:
        parser.error('inspect requires --case')
    path = args.state.resolve()
    if path.is_relative_to(args.original.resolve()):
        parser.error('Keep the journal outside the original')
    if path.is_relative_to(ROOT) and not path.is_relative_to(ROOT/'rust/app/target'):
        parser.error('Use rust/app/target or an external scratch directory')
    path.parent.mkdir(parents=True, exist_ok=True)
    with Path(str(path)+'.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        identity = candidate()
        cases = discover(args.original.resolve())
        if args.action in ('init', 'matrix') and not path.exists():
            save(path, dict(candidate=identity, cases=cases, results={}))
        state = read(path)
        validate(state, identity, cases)
        if args.action == 'inspect':
            print(json.dumps(dict(case=cases[args.case], result=state['results'].get(args.case, 'unknown'))))
            return 0
        if args.action == 'matrix':
            failures = compare_matrix(state, read(ROOT/'rust/robot/src/profiles.json'))
            if candidate() != identity:
                raise ValueError('Candidate changed during comparison')
            save(path, state)
            if failures:
                raise ValueError('Matrix differences: ' + ', '.join(failures))
        if args.action == 'observe':
            batch = read(args.observations)
            if batch['candidate'] != identity:
                raise ValueError('Stale observations')
            for key, pair in batch['results'].items():
                if pair.get('status') != 'completed' or any(pair.get(side) is None for side in ('original', 'rust')):
                    raise ValueError('Missing observation ' + key)
                if key.split('/')[0] in ('model', 'mode', 'registration'):
                    raise ValueError('Use matrix for ' + key)
                result = dict(command=pair['command'], fixture=pair['fixture'],
                              original=digest(pair['original']), rust=digest(pair['rust']))
                if result['original'] != result['rust']:
                    result['difference'] = 'Unequal observations'
                record(state, key, result)
            state['resultsDigest'] = digest(state['results'])
            validate(state, identity, cases)
            if candidate() != identity:
                raise ValueError('Candidate changed during comparison')
            save(path, state)
        report = summary(state)
        if args.action != 'audit':
            del report['outstanding']
        print(json.dumps(report, sort_keys=True))
        return int(bool(report.get('outstanding')))


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except (OSError, ValueError, KeyError, TypeError) as exc:
        raise SystemExit(str(exc))
