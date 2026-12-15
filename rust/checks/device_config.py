"""Compare persisted device settings with the real JS Configuration class."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
from unittest.mock import patch

from parity_inventory import PIN, git
from smoke import ROOT, call, simulator
from vendor_smoke import packet


def recovery_collision(binary, original):
    # Same two inputs as the service-layer recovery test. The standalone
    # executable is stricter and must leave both files intact at both boots.
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        ref, native = home/'original.json', home/'native.json'
        backup = native.with_suffix('.json.backup')
        env = dict(HOME=tmp, TMPDIR=tmp, PATH=os.environ['PATH'], VALETUDO_LOG_PATH=str(home/'js.log'))
        first = b'invalid'
        for content in (first, b'another invalid file'):
            for path in (ref, native):
                path.write_bytes(content)
            subprocess.run(['node', '-e', 'new (require(process.argv[1]))()', original/'backend/lib/Configuration.js'],
                           cwd=tmp, env=dict(env, VALETUDO_CONFIG_PATH=str(ref)),
                           check=True, timeout=15, capture_output=True)
            assert ref.with_suffix('.json.backup').read_bytes() == content
            assert json.loads(ref.read_text())['mqtt']['enabled'] is False
            result = subprocess.run([binary], cwd=tmp, env=dict(env, VALETUDO_CONFIG_PATH=str(native), PORT='0'),
                                    timeout=10, capture_output=True)
            assert result.returncode != 0 and b'expected' in result.stderr, result.stderr[:180]
            assert native.read_bytes() == content
            if content == first:
                assert not backup.exists()
                backup.write_bytes(first)
            else:
                assert backup.read_bytes() == first
    print('Recovery difference: JS replaces the backup, standalone refuses both inputs and preserves files')


def compare(binary, original, label, seed, *, invalid=False, index=None):
    with tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        home = Path(tmp).resolve()
        config = home/'private'/'nested'/'config.json' if seed is None else home/'config.json'
        expected = home/'reference.json'
        if seed is not None:
            for file in (config, expected):
                file.write_text(json.dumps(seed))
        env = dict(HOME=tmp, TMPDIR=tmp, PATH=os.environ['PATH'], VALETUDO_LOG_PATH=str(home/'js.log'))
        subprocess.run(['node', '-e', 'new (require(process.argv[1]))()', original/'backend/lib/Configuration.js'],
                       cwd=tmp, env=dict(env, VALETUDO_CONFIG_PATH=str(expected)),
                       check=True, timeout=15, stdout=subprocess.PIPE)
        peer.bind(('127.0.0.1', 0))
        peer.settimeout(5)
        transport = home/'transport.json'
        transport.write_text(json.dumps(dict(deviceId=9, localSecret='29'*16, cloudSecret='2a'*16,
                                             localPort=peer.getsockname()[1], cloudPort=0, uploadPort=0)))
        transport.chmod(0o600)
        device = home/'observations.json'
        device.write_text(json.dumps({'files': {
            '/etc/miio/device.conf': 'did=9\nkey=test\nmodel=viomi.vacuum.v8',
            '/etc/YMsave01/os-release': 'VIOMI_VERSION=1.2_3456',
        }}))
        with patch.dict(os.environ, clear=True, **env, VALETUDO_DEVICE_PATH=str(device),
                        VALETUDO_TRANSPORT_PATH=str(transport)):
            if invalid:
                before = config.read_bytes()
                result = subprocess.run([binary], env=dict(os.environ, VALETUDO_CONFIG_PATH=str(config), PORT='0'),
                                        capture_output=True, timeout=10)
                assert result.returncode != 0 and b'Invalid embedded device configuration' in result.stderr
                assert config.read_bytes() == before and Path(str(expected)+'.backup').exists()
                backup = Path(str(config)+'.backup')
                backup.write_bytes(b'prior copy')
                again = subprocess.run([binary], env=dict(os.environ, VALETUDO_CONFIG_PATH=str(config), PORT='0'),
                                       capture_output=True, timeout=10)
                assert again.returncode != 0 and b'Invalid embedded device configuration' in again.stderr
                assert config.read_bytes() == before and backup.read_bytes() == b'prior copy'
                print('invalid input: reference backed up and reset, device refused without modifying settings or backup')
                return
            guard = None
            if index is not None:
                manifest = home/'valetudo-release.json'
                manifest.write_text(index)
                manifest.chmod(0o600)
                os.environ['VALETUDO_RUST_UPDATE'] = str(manifest)
                if label == 'malformed release index':
                    recovery = home/'recovery'
                    recovery.mkdir(mode=0o700)
                    os.environ['VALETUDO_RECOVERY_DIR'] = str(recovery)
                guard = binary.with_name('valetudo-guard')
            with simulator(config, binary=binary, guard=guard) as port:
                data, addr = peer.recvfrom(64)
                assert data == bytes.fromhex('21310020'+'ff'*28)
                peer.sendto(packet(), addr)
                assert json.loads(call(port, '/api/v2/robot'))['implementation'] == 'ViomiV8ValetudoRobot'
                assert json.loads(call(port, '/api/v2/valetudo'))['embedded'] is True
                if guard:
                    assert b'ValetudoUpdaterDisabledState' in call(port, '/api/v2/updater/state')
                    assert b'Native update index rejected' in call(port, '/api/v2/valetudo/log/content')
                    call(port, '/api/v2/updater/config', body={'updateProvider': 'github'})
                    assert b'ValetudoUpdaterDisabledState' in call(port, '/api/v2/updater/state')
                actual, reference = [json.loads(file.read_text()) for file in (config, expected)]
                differences = sorted(k for k in actual.keys() | reference.keys() if actual.get(k) != reference.get(k))
                assert actual == reference, (label, differences)
                assert config.stat().st_mode & 0o077 == 0
                print(label, 'differing settings', differences, 'loopback API and synthetic device online')
                return reference, actual


if __name__ == '__main__':
    root = Path(os.environ['VALETUDO_ORIGINAL'])
    assert git(root, 'rev-parse', 'HEAD') == PIN
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT/'rust/app/target/dist/valetudo'
    recovery_collision(binary, root)
    compare(binary, root, 'first boot', None)
    legacy = {
        'embedded': True, '_version': '2021.01.0', 'robot': {'implementation': 'auto'},
        'mqtt': {'enabled': False, 'interfaces': [], 'customizations': {'provideMapData': True}},
        'valetudo': {'customizations': {'friendlyName': 'Test'}},
        'unknown': True,
    }
    compare(binary, root, 'invalid', legacy, invalid=True)
    settings = json.loads((root/'backend/lib/res/default_config.json').read_text())
    settings['_version'] = legacy['_version']
    settings['mqtt']['interfaces'] = []
    settings['mqtt']['customizations']['provideMapData'] = True
    settings['valetudo'] = legacy['valetudo']
    settings['unknown'] = True
    compare(binary, root, 'upgrade', settings)

    compare(binary, root, 'malformed release index', settings, index='{')
    compare(binary, root, 'missing native variant', settings,
            index=json.dumps(dict(version='next', sha256sums={})))
