"""Independent discovery from the original checkout, never from Rust tables."""
import json
import os
import re
import shlex
import shutil
import subprocess
import tempfile
from collections import Counter, defaultdict
from hashlib import sha256
from pathlib import Path

CHECKS = Path(__file__).resolve().parent
ROOT = CHECKS.parents[1]
PIN = '8d38e5f5e57a5fc9c526d1a19d15505f4ab8c65b'
MODES = ('embedded', 'standalone')


def git(root, *args):
    return subprocess.check_output(['git', '--no-optional-locks', '-C', root, *args], text=True).strip()


def digest(data):
    return sha256(json.dumps(data, sort_keys=True, separators=(',', ':')).encode()).hexdigest()


def profiles(original):
    # Reuse only the network-disabled constructor harness, with disposable output.
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp)
        (stage/'backend').symlink_to(original/'backend')
        (stage/"node_modules").symlink_to(original/"node_modules")
        tool = stage/'rust/robot/tools/profiles.cjs'
        tool.parent.mkdir(parents=True)
        (tool.parent.parent/'src').mkdir()
        shutil.copyfile(ROOT/'rust/robot/tools/profiles.cjs', tool)
        env = {'PATH': os.environ['PATH'], 'TMPDIR': tmp, 'HOME': tmp,
                   'VALETUDO_LOG_PATH': str(stage/'log'), 'VALETUDO_CONFIG_PATH': str(stage/'config')}
        subprocess.run(['node', tool], cwd=stage, check=True, env=env, stdout=subprocess.PIPE, timeout=60)
        return json.loads((stage/'rust/robot/src/profiles.json').read_text())


def matrix(data):
    rows = {}
    for model in data['models']:
        name = model['implementation']
        if name in rows:
            raise ValueError('Duplicate model ' + name)
        rows[name] = {k: v for k, v in model.items() if k not in MODES}
        for mode in MODES:
            key = name + '/' + mode
            caps = [data['catalog'][i] for i in model[mode]]
            rows[key] = [cap['name'] for cap in caps]
            for cap in caps:
                cid = key + '/' + cap['name']
                if cid in rows:
                    raise ValueError('Duplicate registration ' + cid)
                rows[cid] = cap
    return rows


def anchor(original, path, token):
    for line, text in enumerate((original/path).read_text().splitlines(), 1):
        if token in text:
            return f'{path}:{line}'
    raise ValueError(f'No anchor for {token} in {path}')


def endpoints(original, sites):
    mounts = defaultdict(list)
    for site in sites:
        if site['kind'] != 'mount':
            continue
        prefix = site['value'].rstrip('/')
        if prefix == '/swagger':
            yield 'USE /swagger/', site
            continue
        if prefix == '/capabilities':
            mounts['CapabilitiesRouter'].append(mounts['RobotRouter'][0] + prefix)
            continue
        text = (original/site['file']).read_text().splitlines()
        code = ' '.join(text[site['line']-1:site['line']+2]).split('getRouter()')[0]
        router = re.search(r'(?:new |this\.)(\w+Router)\b', code)[1]
        mounts[router[0].upper()+router[1:]].append(prefix)
    dispatch = (original/'backend/lib/webserver/CapabilitiesRouter.js').read_text()
    for cap, router in re.findall(r'\[capabilities\.(\w+)\.TYPE\]: capabilityRouters\.(\w+)', dispatch):
        prefix = mounts['CapabilitiesRouter'][0] + '/' + cap
        for key in ('CapabilityRouter', router):
            mounts[key].append(prefix)
    mounts['WebServer'].append('')
    for site in sites:
        if site['kind'] == 'endpoint':
            router = Path(site['file']).stem
            if router in ('MSmartDummycloud', 'MiioValetudoRobot', 'MideaValetudoRobot'):
                service = 'fds' if site['value'].startswith('/api/miio/') else router
                yield service + '/' + site['name'].upper() + ' ' + site['value'], site
                continue
            if not mounts[router]:
                raise ValueError('Unmapped router ' + router)
            for prefix in mounts[router]:
                yield site['name'].upper() + ' ' + prefix + site['value'], site


def leaves(value, path=''):
    if isinstance(value, dict) and value:
        for key, child in value.items():
            yield from leaves(child, path + '/' + key)
    else:
        yield path, value


def discover(original):
    if git(original, 'rev-parse', 'HEAD') != PIN or git(original, 'status', '--porcelain'):
        raise ValueError('Expected clean original at ' + PIN)
    files = git(original, 'ls-files', 'backend', 'frontend/src').splitlines()
    sources = [p for p in files if p.startswith(('backend/lib/', 'frontend/src/', 'backend/index.js'))
               and p.endswith(('.tsx', '.ts', '.js', '.jsx'))]
    sites = json.loads(subprocess.check_output(
        ['node', CHECKS/'parity-source.cjs'], input=json.dumps(sources), text=True, cwd=original))
    cases = {}

    def add(cid, ref, fixture):
        if cid in cases:
            raise ValueError('Duplicate case ' + cid)
        command = 'python3 -B rust/checks/parity.py '
        if cid.startswith(('model/', 'mode/', 'registration/')):
            command += 'matrix'
        else:
            command += 'inspect --case ' + shlex.quote(cid)
        cases[cid] = {'reference': ref, 'fixture': fixture, 'command': command}

    exports = 'backend/lib/core/capabilities/index.js'
    names = re.findall(r'^\s*(\w+): require\(', (original/exports).read_text(), re.MULTILINE)
    for name in names:
        add('export/'+name, anchor(original, exports, name+':'), name)
    models = {Path(f).stem: f for f in files if f.startswith('backend/lib/robots/') and f.endswith('ValetudoRobot.js')}
    for key, value in matrix(profiles(original)).items():
        name, *details = key.split('/')
        ref = anchor(original, models[name], 'class '+name)
        domain = ('model', 'mode', 'registration')[len(details)]
        add(domain+'/'+key, ref, digest(value))
        if len(details) == 2:
            cap = details[-1]
            if cap not in names:
                raise ValueError('Unexported ' + cap)
            add('behavior/'+key, [ref, anchor(original, exports, cap+':')], key)
    defaults = 'backend/lib/res/default_config.json'
    for path, value in leaves(json.loads((original/defaults).read_text())):
        for build in ('development', 'release'):
            add('config/'+build+path, defaults+'#'+path, digest(value))
    # Collect WebServer mounts before nested routers.
    sites.sort(key=lambda site: not site['file'].endswith('/WebServer.js'))
    for route, site in endpoints(original, sites):
        add('endpoint/'+route, f"{site['file']}:{site['line']}", route)
    # Sequence outcomes have their own IDs. Matching a resulting map or
    # recovered store alone cannot certify individual event callbacks.
    for name, path, token in [
        ('clock', 'scheduler/Scheduler.js', 'evaluateTimers() {'),
        ('updater_jobs', 'updater/Updater.js', 'triggerCheck(force) {'),
        ('recovery', 'PhoenixManager.js', 'restoreState() {'),
        ('miio', 'miio/RetryWrapper.js', 'sendMessageHelper(msg, options) {'),
        ('mqtt_publish', 'mqtt/MqttController.js', 'async publish(topic, message, options) {'),
        ('mqtt', 'mqtt/MqttController.js', 'async handleUncleanDisconnect() {'),
        *[(model+'ValetudoRobot', f'robots/{vendor.lower()}/{vendor}ValetudoRobot.js',
           'async parseMap(data) {') for vendor, model in
          [('Roborock', 'RoborockS7'), ('Dreame', 'DreameD9'), ('Viomi', 'ViomiV8')]],
    ]:
        add('lifecycle/replay/'+name, anchor(original, 'backend/lib/'+path, token), name)
    occurrences = Counter()
    for site in sites:
        kind = site['kind']
        if kind not in ('ui', 'lifecycle'):
            continue
        signature = [site['name'], site['value']]
        base = '/'.join((kind, site['file'], digest(signature)[:16]))
        occurrences[base] += 1
        add(f'{base}/{occurrences[base]}', f"{site['file']}:{site['line']}",
            ' '.join(' '.join(signature).split())[:160])
    return cases
