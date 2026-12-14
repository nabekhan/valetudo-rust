"""Integration checks against the pinned source. Only temporary journals change."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

import parity


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def test_extra_model():
    def model(name):
        return dict(implementation=name, standalone=[], embedded=[])

    original = dict(models=[model('A')], catalog=[])
    cases = {('mode/' if '/' in key else 'model/') + key: dict(fixture=parity.digest(value))
             for key, value in parity.matrix(original).items()}
    state = dict(cases=cases, results={}, candidate={})
    original['models'].append(model('B'))
    failures = parity.compare_matrix(state, original)
    check('B' in failures, 'Candidate-only model missed')
    check(parity.summary(state)['outstanding'], 'Failed matrix left a clean audit')


def test(folder):
    test_extra_model()
    path = folder/'journal.json'

    def run(action, *extra, expected=0):
        process = subprocess.run([sys.executable, '-B', Path(parity.__file__), action, '--state', path, *extra],
                                 text=True, capture_output=True)
        check(process.returncode == expected, (action, process.returncode, process.stderr[:500]))
        return process

    run('matrix')
    saved = parity.read(path)
    report = parity.summary(saved)
    for domain in ('model', 'mode', 'registration', 'behavior', 'export', 'config', 'ui', 'endpoint', 'lifecycle'):
        check(report['counts'][domain], domain)
    check(report['counts']['model'] == {'matched': 56}, 'model count')
    check(report['counts']['mode'] == {'matched': 112}, 'mode count')
    check(report['counts']['behavior'] == {'unknown': 3514}, 'registration cannot prove behavior')
    for cid in ['endpoint/GET /api/v2/robot/capabilities/BasicControlCapability/properties',
                'endpoint/GET /api/v2/robot/state/sse', 'endpoint/USE /swagger/',
                'endpoint/MiioValetudoRobot/GET /gslb',
                'endpoint/fds/PUT /api/miio/fds_upload_handler{/:filename}',
                'endpoint/MSmartDummycloud/POST /v1/ota/version/check',
                'endpoint/MideaValetudoRobot/POST /v1/ota/version/check',
                'config/release/embedded', 'config/development/embedded']:
        check(cid in saved['cases'], cid)

    sites = {c['reference'] for cid, c in saved['cases'].items() if cid.startswith(('ui/', 'lifecycle/'))}
    for site in ('frontend/src/options/MapManagement.tsx:48',
                 'frontend/src/options/MapManagement.tsx:68', 'backend/lib/NTPClient.js:20',
                 'backend/lib/webserver/WebServer.js:175', 'backend/lib/robots/MiioValetudoRobot.js:164',
                 'backend/lib/msmart/MSmartDummycloud.js:71', 'backend/lib/msmart/MSmartDummycloud.js:562',
                 'backend/lib/miio/Dummycloud.js:29', 'backend/lib/robots/MiioValetudoRobot.js:44',
                 'backend/lib/utils/SSDPServer.js:84', 'backend/lib/duststreaming/DuststreamerReceiver.js:38'):
        check(site in sites, site)

    key = 'export/BasicControlCapability'
    damaged = parity.read(path)
    del damaged['cases'][key]
    parity.save(path, damaged)
    failure = run('audit', expected=1)
    check(json.loads(failure.stderr)['missing'] == [key], failure.stderr)
    report['omission'] = dict(missing=key, exit=failure.returncode)
    parity.save(path, saved)

    interrupted = parity.read(path)
    interrupted['results'][key] = {'unfinished': True}
    with patch('parity.os.replace', side_effect=KeyboardInterrupt):
        try:
            parity.save(path, interrupted)
        except KeyboardInterrupt:
            pass
        else:
            raise AssertionError('No interruption')
    run('matrix')
    check(parity.read(path) == saved, 'Restart lost or duplicated results')
    failed = run('audit', expected=1)
    check(json.loads(failed.stdout) == report_without_demo(report), 'Unexpected outstanding IDs')
    report['restart'] = dict(preserved=len(saved['results']), unknown=key, finalAudit=failed.returncode)

    batch = folder/'pairs.json'
    pair = dict(original='simulated', rust='simulated', status='completed', fixture='test', command='synthetic')
    def submit(expected=0):
        batch.write_text(json.dumps(dict(candidate=saved['candidate'], results={key: pair})))
        return run('observe', '--observations', batch, expected=expected)
    submit()
    submit()
    check(len(parity.read(path)['results']) == len(saved['results'])+1, 'Repeated observation')
    pair['rust'] = 'changed'
    check('Conflicting' in submit(1).stderr, 'Conflicting rerun accepted')
    pair['status'] = 'skipped'
    check('Missing observation' in submit(1).stderr, 'Skip accepted')
    changed = parity.read(path)
    changed['candidate']['tree'] = 'stale'
    parity.save(path, changed)
    check('Stale candidate' in run('init', expected=1).stderr, 'Stale results reused')
    return report


def report_without_demo(report):
    return {key: value for key, value in report.items() if key != 'omission'}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--coverage', type=Path)
    args = parser.parse_args()
    target = parity.ROOT/'rust/app/target'
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as directory:
        evidence = test(Path(directory))
    if args.coverage:
        args.coverage.write_text(json.dumps(evidence, sort_keys=True, indent=2)+'\n')
    del evidence['outstanding']
    print(json.dumps(evidence, sort_keys=True))
